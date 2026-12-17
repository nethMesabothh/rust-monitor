//! Command line of `rust-monitor-server`. A pure function, so it can be tested.

#[derive(Debug, PartialEq, Eq)]
pub enum ServerCommand {
    /// The secure server for many machines (HTTPS).
    Normal,
    /// Personal mode. `background` = start a hidden copy and return. `quiet` = no browser, no banner.
    Local { background: bool, quiet: bool },
    Stop,
    Restart,
    Open,
    InstallAutostart,
    RemoveAutostart,
    Settings,
    NotifyTest,
    Help,
    Version,
}

pub const USAGE: &str = "\
rust-monitor-server

SECURE SERVER (many machines, HTTPS)
    rust-monitor-server

PERSONAL MODE (this PC only, plain HTTP on localhost)
    rust-monitor-server --local         run here, open the browser, show alerts as pop-ups
    rust-monitor-server --local --background
                                        start a hidden copy and return
    rust-monitor-server --open          open the dashboard of the running copy
    rust-monitor-server --stop          stop the hidden copy
    rust-monitor-server --restart       stop and start it again (after editing settings)
    rust-monitor-server --install-autostart
                                        start hidden at every login (and start it now)
    rust-monitor-server --remove-autostart
    rust-monitor-server --settings      create and show the settings file (alert limits)
    rust-monitor-server --notify-test   show a test pop-up

    rust-monitor-server --version       show the version";

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<ServerCommand, String> {
    let args: Vec<String> = args.into_iter().collect();
    let has = |f: &str| args.iter().any(|a| a == f);

    let single = |cmd: ServerCommand, flag: &str| {
        if args.len() == 1 { Ok(cmd) } else { Err(format!("{flag} cannot be combined with other options")) }
    };

    match args.first().map(String::as_str) {
        None => Ok(ServerCommand::Normal),
        Some("-h" | "--help") => Ok(ServerCommand::Help),
        Some("-V" | "--version") => single(ServerCommand::Version, "--version"),
        Some("--stop") => single(ServerCommand::Stop, "--stop"),
        Some("--restart") => single(ServerCommand::Restart, "--restart"),
        Some("--open") => single(ServerCommand::Open, "--open"),
        Some("--install-autostart") => single(ServerCommand::InstallAutostart, "--install-autostart"),
        Some("--remove-autostart") => single(ServerCommand::RemoveAutostart, "--remove-autostart"),
        Some("--settings") => single(ServerCommand::Settings, "--settings"),
        Some("--notify-test") => single(ServerCommand::NotifyTest, "--notify-test"),
        Some("--local") => {
            if let Some(bad) = args.iter().find(|a| !["--local", "--background", "--quiet"].contains(&a.as_str())) {
                return Err(format!("unknown option '{bad}' for --local"));
            }
            if has("--background") && has("--quiet") {
                return Err("--background and --quiet cannot be combined".into());
            }
            Ok(ServerCommand::Local { background: has("--background"), quiet: has("--quiet") })
        }
        Some(other) => Err(format!("unknown option '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<ServerCommand, String> {
        parse(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn every_command() {
        assert_eq!(p(&[]), Ok(ServerCommand::Normal));
        assert_eq!(p(&["--local"]), Ok(ServerCommand::Local { background: false, quiet: false }));
        assert_eq!(p(&["--local", "--background"]), Ok(ServerCommand::Local { background: true, quiet: false }));
        assert_eq!(p(&["--local", "--quiet"]), Ok(ServerCommand::Local { background: false, quiet: true }));
        assert_eq!(p(&["--stop"]), Ok(ServerCommand::Stop));
        assert_eq!(p(&["--restart"]), Ok(ServerCommand::Restart));
        assert_eq!(p(&["--open"]), Ok(ServerCommand::Open));
        assert_eq!(p(&["--install-autostart"]), Ok(ServerCommand::InstallAutostart));
        assert_eq!(p(&["--remove-autostart"]), Ok(ServerCommand::RemoveAutostart));
        assert_eq!(p(&["--settings"]), Ok(ServerCommand::Settings));
        assert_eq!(p(&["--notify-test"]), Ok(ServerCommand::NotifyTest));
        assert_eq!(p(&["-h"]), Ok(ServerCommand::Help));
        assert_eq!(p(&["--version"]), Ok(ServerCommand::Version));
        assert_eq!(p(&["-V"]), Ok(ServerCommand::Version));
        assert!(p(&["--version", "--stop"]).is_err());
    }

    #[test]
    fn mistakes_are_errors() {
        assert!(p(&["--nope"]).unwrap_err().contains("unknown"));
        assert!(p(&["--background"]).is_err(), "--background alone makes no sense");
        assert!(p(&["--local", "--stop"]).unwrap_err().contains("unknown option"));
        assert!(p(&["--stop", "--local"]).unwrap_err().contains("cannot be combined"));
        assert!(p(&["--local", "--background", "--quiet"]).is_err());
    }
}
