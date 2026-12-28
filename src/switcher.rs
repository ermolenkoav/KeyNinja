//! Decides which layout to select. Pure state machine: no OS calls, so every
//! transition can be unit-tested. The macOS module feeds it events and applies
//! the pending layout.

use crate::config::{Action, Config};

/// An app as seen by the rules.
pub struct App {
    pub pid: i32,
    /// Bundle id and localized name.
    pub ids: Vec<String>,
}

impl App {
    pub fn label(&self) -> String {
        self.ids.join(" | ")
    }
}

/// What an event did to the pending layout change.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// A new layout is pending.
    Switch,
    /// Nothing should be selected; an earlier pending change was dropped.
    Cancel,
    /// The event changes nothing; an earlier pending change stays.
    Keep,
}

/// What to restore when the search panel closes.
struct Restore {
    /// App that was frontmost when the panel opened.
    pid: Option<i32>,
    layout: Option<String>,
}

pub struct Switcher {
    config: Config,
    paused: bool,
    pending: Option<String>,
    panel_visible: bool,
    /// Set only while the panel is open and KeyNinja changed the layout for it.
    restore: Option<Restore>,
}

impl Switcher {
    pub fn new(config: Config) -> Self {
        Self { config, paused: false, pending: None, panel_visible: false, restore: None }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn panel_visible(&self) -> bool {
        self.panel_visible
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.pending = None;
        self.restore = None;
    }

    /// Takes the layout to select now, if any.
    pub fn take_pending(&mut self) -> Option<String> {
        self.pending.take()
    }

    pub fn app_activated(&mut self, app: &App) -> Outcome {
        self.pending = self.layout_for(app);
        if self.pending.is_some() { Outcome::Switch } else { Outcome::Cancel }
    }

    /// The search panel appeared over `front`. `current` is the active layout.
    pub fn panel_opened(&mut self, panel: &App, front: Option<&App>, current: Option<String>) -> Outcome {
        self.panel_visible = true;
        let Some(layout) = self.layout_for(panel) else {
            return Outcome::Keep;
        };
        // A change still waiting for its delay is what the app underneath should get.
        let previous = self.pending.replace(layout).or(current);
        self.restore = Some(Restore { pid: front.map(|a| a.pid), layout: previous });
        Outcome::Switch
    }

    /// The search panel disappeared and `front` is the frontmost app.
    pub fn panel_closed(&mut self, front: Option<&App>) -> Outcome {
        self.panel_visible = false;
        // The layout was not touched for the panel, so there is nothing to undo.
        let Some(restore) = self.restore.take() else {
            return Outcome::Keep;
        };
        // Another app was opened from the panel: its rule wins, if it has one.
        let rule = front.filter(|a| Some(a.pid) != restore.pid).and_then(|a| self.layout_for(a));
        self.pending = rule.or(restore.layout);
        if self.pending.is_some() { Outcome::Switch } else { Outcome::Cancel }
    }

    fn layout_for(&self, app: &App) -> Option<String> {
        if self.paused {
            return None;
        }
        match self.config.action_for(&app.ids) {
            Action::Switch(layout) => Some(layout.to_string()),
            Action::Nothing => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(pid: i32, id: &str) -> App {
        App { pid, ids: vec![id.into()] }
    }

    fn switcher(config: &str) -> Switcher {
        Switcher::new(Config::parse(config).unwrap())
    }

    const RULES: &str = "default = \"en\"\nignore = [\"ignored\"]\n[[rule]]\napps = [\"telegram\"]\nlayout = \"ru\"";

    fn open(s: &mut Switcher, front: &App, current: &str) -> Outcome {
        s.panel_opened(&app(1, "search"), Some(front), Some(current.into()))
    }

    #[test]
    fn panel_restores_manual_layout() {
        let (mut s, safari) = (switcher(RULES), app(2, "safari"));
        assert_eq!(open(&mut s, &safari, "de"), Outcome::Switch);
        assert_eq!(s.take_pending().as_deref(), Some("en"));
        assert_eq!(s.panel_closed(Some(&safari)), Outcome::Switch);
        assert_eq!(s.take_pending().as_deref(), Some("de"));
    }

    #[test]
    fn panel_restores_layout_of_ignored_app() {
        let (mut s, ignored) = (switcher(RULES), app(2, "ignored"));
        open(&mut s, &ignored, "de");
        s.take_pending();
        s.panel_closed(Some(&ignored));
        assert_eq!(s.take_pending().as_deref(), Some("de"));
    }

    #[test]
    fn ignored_panel_changes_nothing() {
        let mut s = switcher("default = \"en\"\nignore = [\"search\"]");
        let safari = app(2, "safari");
        assert_eq!(open(&mut s, &safari, "de"), Outcome::Keep);
        assert_eq!(s.panel_closed(Some(&safari)), Outcome::Keep);
        assert_eq!(s.take_pending(), None);
    }

    #[test]
    fn app_opened_from_panel_gets_its_rule() {
        let (mut s, telegram) = (switcher(RULES), app(3, "telegram"));
        open(&mut s, &app(2, "safari"), "de");
        s.app_activated(&telegram);
        s.panel_closed(Some(&telegram));
        assert_eq!(s.take_pending().as_deref(), Some("ru"));
    }

    #[test]
    fn ignored_app_opened_from_panel_gets_layout_from_before_panel() {
        let (mut s, ignored) = (switcher(RULES), app(3, "ignored"));
        open(&mut s, &app(2, "safari"), "de");
        s.app_activated(&ignored);
        s.panel_closed(Some(&ignored));
        assert_eq!(s.take_pending().as_deref(), Some("de"));
    }

    #[test]
    fn panel_keeps_delayed_change_of_app_underneath() {
        let (mut s, telegram) = (switcher(RULES), app(2, "telegram"));
        s.app_activated(&telegram);
        open(&mut s, &telegram, "en");
        assert_eq!(s.take_pending().as_deref(), Some("en"));
        s.panel_closed(Some(&telegram));
        assert_eq!(s.take_pending().as_deref(), Some("ru"));
    }

    #[test]
    fn newer_activation_replaces_pending_change() {
        let mut s = switcher(RULES);
        s.app_activated(&app(2, "telegram"));
        assert_eq!(s.app_activated(&app(3, "ignored")), Outcome::Cancel);
        assert_eq!(s.take_pending(), None);
    }

    #[test]
    fn pause_drops_pending_and_restore() {
        let (mut s, telegram) = (switcher(RULES), app(2, "telegram"));
        open(&mut s, &telegram, "ru");
        s.set_paused(true);
        assert_eq!(s.take_pending(), None);
        assert_eq!(s.panel_closed(Some(&telegram)), Outcome::Keep);
        assert_eq!(s.app_activated(&telegram), Outcome::Cancel);
    }
}
