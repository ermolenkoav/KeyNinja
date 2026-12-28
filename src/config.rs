use serde::Deserialize;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = r#"# KeyNinja configuration
#
# A layout can be specified as:
#   a language code ("en", "ru", "de"...), a layout name ("ABC", "Russian - PC")
#   or a full input source ID ("com.apple.keylayout.Russian").
#   Run `keyninja list` to see what is available.

# Layout used for every app that does not match a rule.
default = "en"

# Delay before switching, in ms (increase to 50-150 if an app overrides the layout itself; 2000 at most).
delay_ms = 0

# Apps where KeyNinja leaves the layout alone.
# "com.apple.campo" is the Cmd+Space search panel.
# ignore = ["com.apple.campo", "Raycast", "Alfred"]
ignore = []

# Rules. Each entry in `apps` is matched case-insensitively as a substring against
# the bundle id and app name.
# The first matching rule wins.
[[rule]]
apps = ["telegram", "mattermost"]
layout = "ru"

# Another language, for example:
# [[rule]]
# apps = ["com.example.GermanApp"]
# layout = "de"
"#;

/// Upper bound for `delay_ms`; anything longer is certainly a typo.
const MAX_DELAY_MS: u64 = 2000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub default: Option<String>,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub apps: Vec<String>,
    pub layout: String,
}

/// What to do when an application is activated.
#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    Switch(&'a str),
    Nothing,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.delay_ms > MAX_DELAY_MS {
            return Err(format!("delay_ms must be at most {MAX_DELAY_MS}, got {}", config.delay_ms));
        }
        Ok(config)
    }

    /// `ids` are all identifiers of the app (bundle id, name).
    pub fn action_for(&self, ids: &[impl AsRef<str>]) -> Action<'_> {
        let ids: Vec<String> = ids.iter().map(|s| s.as_ref().to_lowercase()).collect();
        let hit = |pattern: &String| {
            let p = pattern.to_lowercase();
            !p.is_empty() && ids.iter().any(|id| id.contains(&p))
        };
        if self.ignore.iter().any(hit) {
            return Action::Nothing;
        }
        for rule in &self.rules {
            if rule.apps.iter().any(hit) {
                return Action::Switch(&rule.layout);
            }
        }
        match &self.default {
            Some(d) => Action::Switch(d),
            None => Action::Nothing,
        }
    }
}

pub fn default_path() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("keyninja/config.toml");
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join(".config/keyninja/config.toml")
}

/// Loads the config, creating it with default contents if it does not exist.
pub fn load_or_create(path: &Path) -> Result<Config, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // `create_new` never overwrites an existing file.
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(DEFAULT_CONFIG.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            eprintln!("keyninja: created config {}", path.display());
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_rules() {
        let c = Config::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(c.action_for(&["ru.keepcoder.Telegram", "Telegram"]), Action::Switch("ru"));
        assert_eq!(c.action_for(&["Mattermost.Desktop", "Mattermost"]), Action::Switch("ru"));
        assert_eq!(c.action_for(&["com.apple.Safari", "Safari"]), Action::Switch("en"));
    }

    #[test]
    fn ignore_wins() {
        let c = Config::parse("default = \"en\"\nignore = [\"raycast\"]").unwrap();
        assert_eq!(c.action_for(&["com.raycast.macos", "Raycast"]), Action::Nothing);
    }

    #[test]
    fn first_matching_rule_wins() {
        let c = Config::parse(
            "[[rule]]\napps = [\"code\"]\nlayout = \"en\"\n[[rule]]\napps = [\"xcode\"]\nlayout = \"ru\"",
        )
        .unwrap();
        assert_eq!(c.action_for(&["Xcode"]), Action::Switch("en"));
        assert_eq!(c.action_for(&["Safari"]), Action::Nothing);
    }

    #[test]
    fn delay_is_limited() {
        assert!(Config::parse("delay_ms = 2000").is_ok());
        assert!(Config::parse("delay_ms = 2001").is_err());
    }

    #[test]
    fn existing_config_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("keyninja-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        assert_eq!(load_or_create(&path).unwrap().default.as_deref(), Some("en"));
        std::fs::write(&path, "default = \"de\"").unwrap();
        assert_eq!(load_or_create(&path).unwrap().default.as_deref(), Some("de"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
