//! Command line of the agent. Hand-written on purpose: three flags do not need a library,
//! and a pure function `parse(args) -> Command` is easy to test.

use std::path::PathBuf;

pub const USAGE: &str = "\
rust-monitor - system monitoring agent

USAGE:
    rust-monitor [OPTIONS]                  run with the terminal dashboard
    rust-monitor --headless [OPTIONS]       run without a screen (for services and servers)
    rust-monitor service install --server <URL> [--ca-cert <FILE>]   (Windows, as administrator)
    rust-monitor service uninstall                                    (Windows, as administrator)

OPTIONS:
    --headless          no terminal dashboard; log lines go to the console
    --enroll-only       register this machine with the server, then exit
    --interval <SECS>   seconds between samples, 1..=3600 (default 2)
    -h, --help          show this help
    -V, --version       show the version

ENVIRONMENT:
    RUST_MONITOR_SERVER       server URL, e.g. https://monitor.example.com:8443 (unset = local only)
    RUST_MONITOR_CA_CERT      PEM file of the server certificate to trust (self-signed servers)
    RUST_MONITOR_ENROLL_KEY   the server's admin key; needed only for the first start
    RUST_MONITOR_CREDENTIALS  where to keep this machine's token
    RUST_MONITOR_INTERVAL     same as --interval";

#[derive(Debug, PartialEq, Eq)]
pub struct RunOptions {
    pub headless: bool,
    pub enroll_only: bool,
    pub interval_secs: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(RunOptions),
    Help,
    Version,
    ServiceInstall { server: String, ca_cert: Option<PathBuf> },
    ServiceUninstall,
    /// Called by the Windows service manager, never by a person.
    ServiceRun,
}

pub fn parse_interval(text: &str) -> Result<u64, String> {
    match text.trim().parse::<u64>() {
        Ok(n) if (1..=3600).contains(&n) => Ok(n),
        Ok(_) => Err("interval must be between 1 and 3600 seconds".into()),
        Err(_) => Err(format!("'{text}' is not a number of seconds")),
    }
}

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Command, String> {
    let mut args = args.into_iter().peekable();
    if args.peek().map(String::as_str) == Some("service") {
        args.next();
        return parse_service(args);
    }

    let mut opts = RunOptions { headless: false, enroll_only: false, interval_secs: None };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--headless" => opts.headless = true,
            "--enroll-only" => opts.enroll_only = true,
            "--interval" => {
                let v = args.next().ok_or("--interval needs a number of seconds")?;
                opts.interval_secs = Some(parse_interval(&v)?);
            }
            other => match other.strip_prefix("--interval=") {
                Some(v) => opts.interval_secs = Some(parse_interval(v)?),
                None => return Err(format!("unknown option '{other}'")),
            },
        }
    }
    Ok(Command::Run(opts))
}

fn parse_service<I: Iterator<Item = String>>(mut args: I) -> Result<Command, String> {
    match args.next().as_deref() {
        Some("run") => Ok(Command::ServiceRun),
        Some("uninstall") => Ok(Command::ServiceUninstall),
        Some("install") => {
            let (mut server, mut ca_cert) = (None, None);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--server" => server = Some(args.next().ok_or("--server needs a URL")?),
                    "--ca-cert" => ca_cert = Some(PathBuf::from(args.next().ok_or("--ca-cert needs a file")?)),
                    other => return Err(format!("unknown option '{other}'")),
                }
            }
            Ok(Command::ServiceInstall { server: server.ok_or("service install needs --server <URL>")?, ca_cert })
        }
        _ => Err("use: service install | service uninstall".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    fn run(headless: bool, enroll_only: bool, interval: Option<u64>) -> Command {
        Command::Run(RunOptions { headless, enroll_only, interval_secs: interval })
    }

    #[test]
    fn defaults_and_flags() {
        assert_eq!(p(&[]), Ok(run(false, false, None)));
        assert_eq!(p(&["--headless"]), Ok(run(true, false, None)));
        assert_eq!(p(&["--headless", "--enroll-only"]), Ok(run(true, true, None)));
        assert_eq!(p(&["--interval", "5"]), Ok(run(false, false, Some(5))));
        assert_eq!(p(&["--interval=7", "--headless"]), Ok(run(true, false, Some(7))));
        assert_eq!(p(&["-h"]), Ok(Command::Help));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
    }

    #[test]
    fn bad_input_is_an_error_with_a_reason() {
        assert!(p(&["--nope"]).unwrap_err().contains("unknown option"));
        assert!(p(&["--interval"]).unwrap_err().contains("needs"));
        assert!(p(&["--interval", "abc"]).unwrap_err().contains("not a number"));
        assert!(p(&["--interval", "0"]).unwrap_err().contains("between"));
        assert!(p(&["--interval", "3601"]).unwrap_err().contains("between"));
        assert!(p(&["--interval", "-5"]).is_err());
    }

    #[test]
    fn service_commands() {
        assert_eq!(p(&["service", "run"]), Ok(Command::ServiceRun));
        assert_eq!(p(&["service", "uninstall"]), Ok(Command::ServiceUninstall));
        assert_eq!(
            p(&["service", "install", "--server", "https://x:1", "--ca-cert", "c.pem"]),
            Ok(Command::ServiceInstall { server: "https://x:1".into(), ca_cert: Some("c.pem".into()) })
        );
        assert!(p(&["service", "install"]).unwrap_err().contains("--server"));
        assert!(p(&["service"]).is_err());
        assert!(p(&["service", "explode"]).is_err());
    }
}
