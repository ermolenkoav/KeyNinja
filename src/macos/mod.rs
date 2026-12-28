//! macOS: NSWorkspace app activation notifications + Text Input Sources (Carbon).

mod menubar;

use crate::config::Config;
use crate::switcher::{App, Outcome, Switcher};
use block2::RcBlock;
use core_foundation::base::TCFType;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation_sys::base::{CFEqual, CFGetTypeID, CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::{CFDictionaryGetValue, CFDictionaryRef};
use core_foundation_sys::number::{
    CFBooleanGetTypeID, CFBooleanGetValue, CFBooleanRef, CFNumberGetTypeID, CFNumberGetValue, CFNumberRef,
    kCFNumberSInt32Type,
};
use core_foundation_sys::string::CFStringGetTypeID;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace,
    NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSOperationQueue, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

type TISInputSourceRef = *const c_void;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCreateInputSourceList(properties: CFDictionaryRef, include_all_installed: u8) -> CFArrayRef;
    fn TISCopyCurrentKeyboardInputSource() -> TISInputSourceRef;
    fn TISGetInputSourceProperty(source: TISInputSourceRef, key: CFStringRef) -> *const c_void;
    fn TISSelectInputSource(source: TISInputSourceRef) -> i32;

    static kTISPropertyInputSourceID: CFStringRef;
    static kTISPropertyLocalizedName: CFStringRef;
    static kTISPropertyInputSourceLanguages: CFStringRef;
    static kTISPropertyInputSourceCategory: CFStringRef;
    static kTISPropertyInputSourceIsSelectCapable: CFStringRef;
    static kTISCategoryKeyboardInputSource: CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    static kCGWindowOwnerPID: CFStringRef;
}

const CG_WINDOW_LIST_ON_SCREEN_ONLY: u32 = 1 << 0;
const CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

struct Source {
    raw: TISInputSourceRef,
    id: String,
    name: String,
    langs: Vec<String>,
}

fn prop_string(src: TISInputSourceRef, key: CFStringRef) -> Option<String> {
    unsafe {
        let v = TISGetInputSourceProperty(src, key);
        if v.is_null() || CFGetTypeID(v) != CFStringGetTypeID() {
            return None;
        }
        Some(CFString::wrap_under_get_rule(v as CFStringRef).to_string())
    }
}

/// Keyboard input sources enabled by the user.
/// The sources stay valid while `list` is alive (released in Drop).
struct SourceList {
    list: CFArrayRef,
    items: Vec<Source>,
}

impl SourceList {
    fn enabled() -> Self {
        let mut items = Vec::new();
        unsafe {
            let list = TISCreateInputSourceList(std::ptr::null(), 0);
            if list.is_null() {
                return Self { list, items };
            }
            for i in 0..CFArrayGetCount(list) {
                let src = CFArrayGetValueAtIndex(list, i) as TISInputSourceRef;
                let cat = TISGetInputSourceProperty(src, kTISPropertyInputSourceCategory);
                if cat.is_null() || CFEqual(cat, kTISCategoryKeyboardInputSource as CFTypeRef) == 0 {
                    continue;
                }
                let sel = TISGetInputSourceProperty(src, kTISPropertyInputSourceIsSelectCapable);
                if sel.is_null()
                    || CFGetTypeID(sel) != CFBooleanGetTypeID()
                    || !CFBooleanGetValue(sel as CFBooleanRef)
                {
                    continue;
                }
                let langs_ref = TISGetInputSourceProperty(src, kTISPropertyInputSourceLanguages) as CFArrayRef;
                let mut langs = Vec::new();
                if !langs_ref.is_null() {
                    for j in 0..CFArrayGetCount(langs_ref) {
                        let s = CFArrayGetValueAtIndex(langs_ref, j);
                        if CFGetTypeID(s) == CFStringGetTypeID() {
                            langs.push(CFString::wrap_under_get_rule(s as CFStringRef).to_string());
                        }
                    }
                }
                items.push(Source {
                    raw: src,
                    id: prop_string(src, kTISPropertyInputSourceID).unwrap_or_default(),
                    name: prop_string(src, kTISPropertyLocalizedName).unwrap_or_default(),
                    langs,
                });
            }
            Self { list, items }
        }
    }

    fn find(&self, spec: &str) -> Option<&Source> {
        find(&self.items, spec)
    }
}

/// Lookup order: exact ID -> name -> primary language -> any language.
fn find<'a>(items: &'a [Source], spec: &str) -> Option<&'a Source> {
    let eq = |a: &str| a.eq_ignore_ascii_case(spec);
    items
        .iter()
        .find(|s| eq(&s.id))
        .or_else(|| items.iter().find(|s| eq(&s.name)))
        .or_else(|| items.iter().find(|s| s.langs.first().is_some_and(|l| eq(l))))
        .or_else(|| items.iter().find(|s| s.langs.iter().any(|l| eq(l))))
}

impl Drop for SourceList {
    fn drop(&mut self) {
        if !self.list.is_null() {
            unsafe { CFRelease(self.list as CFTypeRef) };
        }
    }
}

fn current_source_id() -> Option<String> {
    unsafe {
        let cur = TISCopyCurrentKeyboardInputSource();
        if cur.is_null() {
            return None;
        }
        let id = prop_string(cur, kTISPropertyInputSourceID);
        CFRelease(cur as CFTypeRef);
        id
    }
}

/// Selects a layout. Ok(true) if switched, Ok(false) if it was already active.
fn select(spec: &str) -> Result<bool, String> {
    let sources = SourceList::enabled();
    let src = sources.find(spec).ok_or_else(|| {
        "layout not found among enabled input sources (see `keyninja list`)".to_string()
    })?;
    if current_source_id().as_deref() == Some(src.id.as_str()) {
        return Ok(false);
    }
    let status = unsafe { TISSelectInputSource(src.raw) };
    if status != 0 {
        return Err(format!("TISSelectInputSource returned {status}"));
    }
    Ok(true)
}

fn describe(app: &NSRunningApplication) -> App {
    let ids = [app.bundleIdentifier(), app.localizedName()];
    App { pid: app.processIdentifier(), ids: ids.into_iter().flatten().map(|s| s.to_string()).collect() }
}

fn frontmost() -> Option<App> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| describe(&a))
}

/// Feeds system events to the `Switcher` and applies its decisions. Main thread only.
/// `switcher` is never borrowed across a call into AppKit or Carbon.
pub struct Runtime {
    switcher: RefCell<Switcher>,
    /// Fires when the pending layout is due (only with `delay_ms`).
    timer: RefCell<Option<Retained<NSTimer>>>,
    delay_ms: u64,
    config_path: PathBuf,
    verbose: bool,
}

impl Runtime {
    fn paused(&self) -> bool {
        self.switcher.borrow().paused()
    }

    fn set_paused(self: &Rc<Self>, paused: bool) {
        self.switcher.borrow_mut().set_paused(paused);
        self.cancel_timer();
        if self.verbose {
            eprintln!("keyninja: {}", if paused { "paused" } else { "resumed" });
        }
        if !paused && let Some(app) = frontmost() {
            self.app_activated(&app);
        }
    }

    fn app_activated(self: &Rc<Self>, app: &App) {
        // Our own windows (e.g. About) must not change the layout.
        if app.pid as u32 == std::process::id() {
            return;
        }
        let outcome = self.switcher.borrow_mut().app_activated(app);
        self.apply(outcome, app.label());
    }

    /// Checks whether the search panel has appeared or disappeared.
    fn poll_search_panel(self: &Rc<Self>) {
        let panel = visible_search_panel().map(|a| describe(&a));
        if panel.is_some() == self.switcher.borrow().panel_visible() {
            return;
        }
        let front = frontmost();
        let (outcome, label) = match panel {
            Some(panel) => {
                let current = current_source_id();
                let outcome = self.switcher.borrow_mut().panel_opened(&panel, front.as_ref(), current);
                (outcome, panel.label())
            }
            None => (self.switcher.borrow_mut().panel_closed(front.as_ref()), "search panel closed".into()),
        };
        self.apply(outcome, label);
    }

    fn apply(self: &Rc<Self>, outcome: Outcome, label: String) {
        if outcome != Outcome::Switch {
            if self.verbose {
                eprintln!("[{label}] {}", if self.paused() { "paused" } else { "ignored" });
            }
            if outcome == Outcome::Cancel {
                self.cancel_timer();
            }
            return;
        }
        self.cancel_timer();
        if self.delay_ms == 0 {
            self.select_pending(&label);
            return;
        }
        let this = self.clone();
        let timer = start_timer(self.delay_ms as f64 / 1000.0, false, move || this.select_pending(&label));
        *self.timer.borrow_mut() = Some(timer);
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    fn select_pending(&self, label: &str) {
        let Some(layout) = self.switcher.borrow_mut().take_pending() else {
            return;
        };
        match select(&layout) {
            Ok(changed) if self.verbose => {
                eprintln!("[{label}] -> {layout}{}", if changed { "" } else { " (already active)" });
            }
            Ok(_) => {}
            Err(e) => eprintln!("keyninja: [{label}] failed to switch to '{layout}': {e}"),
        }
    }
}

/// Schedules `f` on the main run loop, including while a menu or alert is open.
fn start_timer(secs: f64, repeats: bool, f: impl Fn() + 'static) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| f());
    // SAFETY: the block is not Send, but it is created, run and released on the main
    // thread only: all callers run there and the timer is added to the main run loop.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(secs, repeats, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

/// Warns about configured layouts that are not enabled, so typos show up immediately.
fn check_layouts(config: &Config, verbose: bool) {
    let sources = SourceList::enabled();
    for spec in config.default.iter().chain(config.rules.iter().map(|r| &r.layout)) {
        match sources.find(spec) {
            Some(s) if verbose => eprintln!("keyninja: '{spec}' -> {} ({})", s.name, s.id),
            Some(_) => {}
            None => eprintln!("keyninja: warning: layout '{spec}' not found among enabled input sources (see `keyninja list`)"),
        }
    }
}

pub fn run(config: Config, config_path: PathBuf, verbose: bool) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("must run on the main thread")?;
    // Held until the process exits.
    let Some(_lock) = crate::agent::single_instance()? else {
        eprintln!("keyninja: already running");
        return Ok(());
    };
    check_layouts(&config, verbose);

    let app = NSApplication::sharedApplication(mtm);
    // Menu bar icon only: no Dock icon and no main menu.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let runtime = Rc::new(Runtime {
        delay_ms: config.delay_ms,
        switcher: RefCell::new(Switcher::new(config)),
        timer: RefCell::new(None),
        config_path,
        verbose,
    });
    let _menu = menubar::MenuBar::install(mtm, runtime.clone());

    if let Some(app) = frontmost() {
        runtime.app_activated(&app);
    }
    let poll_runtime = runtime.clone();
    let poll = start_timer(SEARCH_PANEL_POLL_SECS, true, move || poll_runtime.poll_search_panel());
    poll.setTolerance(0.1);

    let block = RcBlock::new(move |note: NonNull<NSNotification>| {
        let note = unsafe { note.as_ref() };
        let app = note
            .userInfo()
            .and_then(|info| unsafe { info.objectForKey(NSWorkspaceApplicationKey) })
            .and_then(|obj| obj.downcast::<NSRunningApplication>().ok());
        if let Some(app) = app {
            runtime.app_activated(&describe(&app));
        }
    });
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let _observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidActivateApplicationNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    eprintln!("keyninja: running, see the menu bar icon (Ctrl+C to quit)");
    app.run();
    Ok(())
}

/// Shows a startup error to a user who has no terminal to read it in.
pub fn show_error(message: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("KeyNinja could not start"));
    alert.setInformativeText(&NSString::from_str(message));
    app.activate();
    alert.runModal();
}

/// The Cmd+Space search panel is drawn by the Siri process. It is a non-activating
/// panel, so no activation notification is posted when it appears.
const SEARCH_PANEL: &str = "com.apple.campo";

/// How often the screen is checked for the search panel. Without Accessibility
/// access there is no notification for it, so it is polled.
const SEARCH_PANEL_POLL_SECS: f64 = 0.7;

/// Returns the search panel process if its panel is on screen.
fn visible_search_panel() -> Option<Retained<NSRunningApplication>> {
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(SEARCH_PANEL)).to_vec();
    if apps.is_empty() {
        return None;
    }
    unsafe {
        let windows = CGWindowListCopyWindowInfo(
            CG_WINDOW_LIST_ON_SCREEN_ONLY | CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        );
        if windows.is_null() {
            return None;
        }
        let mut found = None;
        for i in 0..CFArrayGetCount(windows) {
            let info = CFArrayGetValueAtIndex(windows, i) as CFDictionaryRef;
            let pid = CFDictionaryGetValue(info, kCGWindowOwnerPID as *const c_void);
            if pid.is_null() || CFGetTypeID(pid) != CFNumberGetTypeID() {
                continue;
            }
            let mut pid_value: i32 = 0;
            if !CFNumberGetValue(pid as CFNumberRef, kCFNumberSInt32Type, &mut pid_value as *mut i32 as *mut c_void) {
                continue;
            }
            if let Some(app) = apps.iter().find(|a| a.processIdentifier() == pid_value) {
                found = Some(app.clone());
                break;
            }
        }
        CFRelease(windows as CFTypeRef);
        found
    }
}

pub fn list() -> Result<(), String> {
    let current = current_source_id().unwrap_or_default();
    let sources = SourceList::enabled();
    if sources.items.is_empty() {
        return Err("no enabled keyboard layouts found".into());
    }
    println!("  {:<24} {:<6} ID", "Name", "Lang");
    for s in &sources.items {
        let mark = if s.id == current { '*' } else { ' ' };
        let lang = s.langs.first().map(String::as_str).unwrap_or("-");
        println!("{mark} {:<24} {lang:<6} {}", s.name, s.id);
    }
    println!("\n* = current. In the config, use the name, language or ID.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: &str, name: &str, langs: &[&str]) -> Source {
        let langs = langs.iter().map(|l| l.to_string()).collect();
        Source { raw: std::ptr::null(), id: id.into(), name: name.into(), langs }
    }

    #[test]
    fn find_prefers_id_then_name_then_primary_language() {
        let items = [
            source("layout.German", "German", &["de", "en"]),
            source("layout.ABC", "ABC", &["en", "de"]),
            source("layout.Odd", "de", &["fr", "nl"]),
        ];
        let id = |spec| find(&items, spec).map(|s| s.id.as_str());
        assert_eq!(id("LAYOUT.abc"), Some("layout.ABC"));
        assert_eq!(id("de"), Some("layout.Odd"));
        assert_eq!(id("en"), Some("layout.ABC"));
        assert_eq!(id("nl"), Some("layout.Odd"));
        assert_eq!(id("ru"), None);
    }
}
