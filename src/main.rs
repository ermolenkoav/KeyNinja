mod agent;
mod config;
mod macos;
mod switcher;

#[cfg(not(target_os = "macos"))]
compile_error!("KeyNinja supports only macOS");

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
KeyNinja switches the keyboard layout when the active application changes.

Usage:
  keyninja [run] [-c <config>] [-v]   run (default)
  keyninja list                        list available keyboard layouts
  keyninja config                      print the config path (creates it if missing)
  keyninja install [-c <config>]       start automatically at login
  keyninja uninstall                   remove autostart

Options:
  -c, --config <path>   config file (default: ~/.config/keyninja/config.toml)
  -v, --verbose         log every app switch and layout change
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut cmd = String::from("run");
    let mut config_path: Option<PathBuf> = None;
    let mut verbose = false;
    let mut cmd_set = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-v" | "--verbose" => verbose = true,
            "-c" | "--config" => match args.next() {
                Some(p) => config_path = Some(PathBuf::from(p)),
                None => return fail("-c requires a path"),
            },
            c if !cmd_set && !c.starts_with('-') => {
                cmd = c.to_string();
                cmd_set = true;
            }
            other => return fail(&format!("unknown argument '{other}'\n\n{USAGE}")),
        }
    }
    let config_path = config_path.unwrap_or_else(config::default_path);
    let config_path = std::path::absolute(&config_path).unwrap_or(config_path);

    let result = match cmd.as_str() {
        "run" => config::load_or_create(&config_path).and_then(|config| {
            if verbose {
                eprintln!("keyninja: config {}", config_path.display());
            }
            macos::run(config, config_path.clone(), verbose)
        }),
        "list" => macos::list(),
        "config" => config::load_or_create(&config_path).map(|_| println!("{}", config_path.display())),
        "install" => agent::install(&config_path),
        "uninstall" => agent::uninstall(),
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // Started from Finder or at login: stderr is invisible, and a non-zero exit
        // would make launchd restart us forever.
        Err(e) if cmd == "run" && agent::started_by_launchd() => {
            eprintln!("keyninja: {e}");
            macos::show_error(&e);
            ExitCode::SUCCESS
        }
        Err(e) => fail(&e),
    }
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("keyninja: {msg}");
    ExitCode::FAILURE
}
