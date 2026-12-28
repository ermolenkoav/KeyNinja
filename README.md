# KeyNinja

KeyNinja switches your keyboard layout automatically when you switch between applications.

By default it turns on **English** whenever you switch to any app, and **Russian** when you switch to **Telegram** or **Mattermost**. Both the rules and the layouts can be changed in a small config file.

Requires a Mac with Apple silicon and macOS 27.

## Features

- Switches to a default layout (English) whenever the active app changes.
- Per-app rules, for example Russian in Telegram and Mattermost, or any other language in any app.
- Also switches to the default layout when the Cmd+Space search opens, and restores the layout you had before when it closes.
- An ignore list for apps where the layout should be left alone (the search panel, Raycast, Alfred, …).
- Menu bar icon with **Pause / Resume**, **About** and **Quit**.
- No special permissions needed: no Accessibility or Input Monitoring access.
- One small native binary written in Rust.

## Installation

Requires [Rust](https://rustup.rs) 1.89 or newer.

```sh
git clone https://github.com/ermolenkoav/KeyNinja.git
cd KeyNinja
./scripts/bundle-macos.sh          # builds target/KeyNinja.app
cp -R target/KeyNinja.app /Applications/
open /Applications/KeyNinja.app
```

The app shows up only in the menu bar, not in the Dock.

If you downloaded a prebuilt `KeyNinja.app` from the Releases page, macOS may block it because it is not notarized. Either try to open it once and then click **Open Anyway** in *System Settings → Privacy & Security*, or run:

```sh
xattr -dr com.apple.quarantine /Applications/KeyNinja.app
```

## Usage

The command-line tool is the binary inside the app. To call it as `keyninja`, add an alias to `~/.zshrc`:

```sh
alias keyninja=/Applications/KeyNinja.app/Contents/MacOS/keyninja
```

```
keyninja [run] [-c <config>] [-v]   run (default)
keyninja list                        list available keyboard layouts
keyninja config                      print the config path (creates it if missing)
keyninja install [-c <config>]       start automatically at login
keyninja uninstall                   remove autostart
```

Options:

- `-c, --config <path>`: use a different config file (default: `~/.config/keyninja/config.toml`)
- `-v, --verbose`: log every app switch and layout change to stderr

### Start at login

Add `KeyNinja.app` under *System Settings → General → Login Items*, or run `keyninja install`. The latter installs a LaunchAgent (`~/Library/LaunchAgents/com.keyninja.agent.plist`) and logs to `~/Library/Logs/KeyNinja.log`. launchd restarts KeyNinja after a crash, but not after **Quit**.

Only one KeyNinja runs per user; a second copy exits right away with the message `already running`.

## Configuration

The config file is created on first run at `~/.config/keyninja/config.toml` (or under `$XDG_CONFIG_HOME/keyninja/`):

```toml
# Layout used for every app that does not match a rule.
default = "en"

# Delay before switching, in ms.
delay_ms = 0

# Apps where KeyNinja leaves the layout alone.
ignore = []

[[rule]]
apps = ["telegram", "mattermost"]
layout = "ru"
```

- `default`: remove it to leave the layout alone in apps without a rule.
- `delay_ms`: increase to 50–150 if an app overrides the layout itself. The maximum is 2000.
- `ignore`: for example `["com.apple.campo", "Raycast", "Alfred"]`, where `com.apple.campo` is the Cmd+Space search panel. It takes precedence over the rules.
- `[[rule]]`: add as many as you need, each with its own `apps` and `layout`.

Unknown keys are treated as errors, so a typo does not go unnoticed. Restart KeyNinja after editing the config.

### Matching apps

Each entry in `apps` and `ignore` is matched **case-insensitively as a substring** against the bundle identifier (`ru.keepcoder.Telegram`) and the app name (`Telegram`).

Rules are checked from top to bottom and the first match wins. To see the identifiers of each app you switch to, quit KeyNinja and run `keyninja -v` in a terminal.

### Specifying a layout

Run `keyninja list` to see the layouts you can use.

Use a language code (`en`, `ru`, `de`), a layout name (`ABC`, `Russian - PC`) or a full input source ID (`com.apple.keylayout.Russian`). The layout must be enabled in *System Settings → Keyboard → Input Sources*.

## Troubleshooting

- **The layout switches but then changes back.** Turn off *System Settings → Keyboard → Input Sources → "Automatically switch to a document's input source"*, or set `delay_ms` to around `100`.
- **"KeyNinja could not start".** Usually an error in the config file; the message shows the line. Fix it and open KeyNinja again. In a terminal the same error is printed to stderr.
- **A warning that a layout was not found** (in the terminal or the log). Check the value against `keyninja list`.

## How it works

KeyNinja listens for `NSWorkspaceDidActivateApplicationNotification` and switches the input source with the Text Input Sources API (`TISSelectInputSource`).

The Cmd+Space search panel does not activate an app, so KeyNinja checks the on-screen window list every 700 ms for a window of the Siri process (`com.apple.campo`), which draws it. The panel follows the same rules as an app, and the layout changes up to about 0.8 s after it opens. When the panel closes, the layout that was active before it is restored, unless you opened another app with its own rule. To leave the layout alone in the search panel, add `com.apple.campo` to `ignore`.

## Building from source

```sh
cargo build --release      # binary: target/release/keyninja
cargo test
./scripts/bundle-macos.sh  # app: target/KeyNinja.app
```

## License

MIT. See [LICENSE](LICENSE).
