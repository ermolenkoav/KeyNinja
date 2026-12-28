//! Autostart (LaunchAgent) and the single-instance lock.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const AGENT_LABEL: &str = "com.keyninja.agent";
/// CFBundleIdentifier from scripts/bundle-macos.sh.
const BUNDLE_ID: &str = "com.donstrike.keyninja";

fn library() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty()).ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library"))
}

fn create_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(dir) => std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display())),
        None => Ok(()),
    }
}

/// True if launchd started this process: the LaunchAgent, a Login Item or Finder.
/// A shell inherits its terminal's service name, which never matches ours.
pub fn started_by_launchd() -> bool {
    std::env::var("XPC_SERVICE_NAME")
        .is_ok_and(|s| s == AGENT_LABEL || s.starts_with(&format!("application.{BUNDLE_ID}.")))
}

/// Takes the per-user lock. Returns None if another KeyNinja holds it.
/// The lock is released when the returned file is dropped or the process dies.
pub fn single_instance() -> Result<Option<File>, String> {
    lock(&library()?.join("Application Support/KeyNinja/keyninja.lock"))
}

fn lock(path: &Path) -> Result<Option<File>, String> {
    create_parent(path)?;
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = File::options().write(true).create(true).truncate(false).open(path).map_err(err)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(err(e)),
    }
}

fn plist_path() -> Result<PathBuf, String> {
    Ok(library()?.join("LaunchAgents").join(format!("{AGENT_LABEL}.plist")))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn launchctl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("/bin/launchctl").args(args).output().map_err(|e| format!("launchctl: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(format!("launchctl {} failed with {}: {}", args.join(" "), out.status, stderr.trim()))
}

fn gui_domain() -> Result<String, String> {
    let out = Command::new("/usr/bin/id").arg("-u").output().map_err(|e| format!("id: {e}"))?;
    let uid: u32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .map_err(|_| "failed to determine the user id".to_string())?;
    Ok(format!("gui/{uid}"))
}

fn is_loaded(service: &str) -> Result<bool, String> {
    Command::new("/bin/launchctl")
        .args(["print", service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .map_err(|e| format!("launchctl: {e}"))
}

/// Stops the agent and waits until launchd has forgotten it: `bootout` may return
/// earlier, and a `bootstrap` right after it would fail.
fn unload(domain: &str) -> Result<(), String> {
    let service = format!("{domain}/{AGENT_LABEL}");
    if !is_loaded(&service)? {
        return Ok(());
    }
    let result = launchctl(&["bootout", &service]);
    for _ in 0..50 {
        if !is_loaded(&service)? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    result.and(Err(format!("{service} is still running")))
}

/// LaunchAgent definition. launchd restarts KeyNinja only after a crash
/// (non-zero exit); "Quit KeyNinja" exits with 0 and stays quit.
fn agent_plist(exe: &Path, config: &Path, log: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>run</string>
        <string>-c</string>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key><false/>
    </dict>
    <key>ProcessType</key><string>Interactive</string>
    <key>StandardErrorPath</key><string>{}</string>
</dict>
</plist>
"#,
        xml_escape(&exe.to_string_lossy()),
        xml_escape(&config.to_string_lossy()),
        xml_escape(&log.to_string_lossy())
    )
}

pub fn install(config: &Path) -> Result<(), String> {
    crate::config::load_or_create(config)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let log = library()?.join("Logs/KeyNinja.log");
    let path = plist_path()?;
    create_parent(&log)?;
    create_parent(&path)?;
    let domain = gui_domain()?;
    unload(&domain)?;
    std::fs::write(&path, agent_plist(&exe, config, &log)).map_err(|e| format!("{}: {e}", path.display()))?;
    let already_running = single_instance()?.is_none();
    launchctl(&["bootstrap", &domain, &path.to_string_lossy()])?;
    println!("Autostart installed: {}\nLog: {}", path.display(), log.display());
    if already_running {
        println!("KeyNinja is already running; the installed agent takes over at next login.");
    }
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    let path = plist_path()?;
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", path.display())),
        _ => {}
    }
    unload(&gui_domain()?)?;
    println!("Autostart removed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    
    #[test]
    fn agent_plist_restarts_only_after_crash() {
        let plist = agent_plist(Path::new("/Apps/Key & Ninja/keyninja"), Path::new("/tmp/<cfg>.toml"), Path::new("/tmp/a.log"));
        let mut child = Command::new("plutil")
            .args(["-extract", "KeepAlive.SuccessfulExit", "raw", "-o", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(plist.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "invalid plist:\n{plist}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "false");
    }

    #[test]
    fn lock_is_exclusive() {
        let dir = std::env::temp_dir().join(format!("keyninja-lock-{}", std::process::id()));
        let path = dir.join("lock");
        let held = lock(&path).unwrap();
        assert!(held.is_some());
        assert!(lock(&path).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
