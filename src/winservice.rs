//! Windows service support for the agent (compiled on Windows only).
//!
//!   install   (administrator): registers this machine with the server, saves its settings
//!             in C:\ProgramData\rust-monitor\agent, creates the service and starts it.
//!   uninstall (administrator): stops and removes the service.
//!   run       (called by Windows): the service itself.
//!
//! The service runs as `LocalService`, a low-privilege account, not as SYSTEM.

use std::{
    error::Error,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::sync::Notify;
use windows_service::{
    define_windows_service,
    service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

use crate::{
    agent_config::{AgentSettings, FileConfig, machine_dir},
    headless,
    logger::Logger,
    monitor, reporter,
    system_info::SystemInfo,
};

pub const NAME: &str = "RustMonitorAgent";
const DISPLAY_NAME: &str = "Rust Monitor Agent";
const SERVICE_TYPE: ServiceType = ServiceType::OWN_PROCESS;
const LOG_MAX_BYTES: u64 = 1_000_000;

/// Well-known account ids (SIDs). Using ids instead of names works on every Windows language.
const SID_SYSTEM: &str = "*S-1-5-18";
const SID_ADMINISTRATORS: &str = "*S-1-5-32-544";
const SID_LOCAL_SERVICE: &str = "*S-1-5-19";

// ------------------------------------------------------------------ run (called by Windows)

pub fn run_dispatcher() -> windows_service::Result<()> {
    // Blocks until the service has stopped.
    service_dispatcher::start(NAME, ffi_service_main)
}

// Generates the low-level entry point that Windows calls, and forwards to `service_main`.
define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = run_service() {
        // There is no console in a service: leave a trace in the log file.
        if let Ok(mut log) = Logger::file(machine_dir().join("agent.log"), LOG_MAX_BYTES) {
            log.log(&format!("service failed: {e}"));
        }
    }
}

fn status(state: ServiceState, accept: ServiceControlAccept, exit: ServiceExitCode, hint: Duration) -> ServiceStatus {
    ServiceStatus {
        service_type: SERVICE_TYPE,
        current_state: state,
        controls_accepted: accept,
        exit_code: exit,
        checkpoint: 0,
        wait_hint: hint,
        process_id: None,
    }
}

fn run_service() -> Result<(), Box<dyn Error>> {
    // Windows tells us to stop from another thread: `Notify` carries that signal into async code.
    let stop = Arc::new(Notify::new());
    let stop_for_handler = stop.clone();

    let handle = service_control_handler::register(NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            stop_for_handler.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;

    let none = ServiceControlAccept::empty();
    handle.set_service_status(status(ServiceState::StartPending, none, ServiceExitCode::Win32(0), Duration::from_secs(15)))?;

    let dir = machine_dir();
    let result = (|| -> Result<(), Box<dyn Error>> {
        let mut log = Logger::file(dir.join("agent.log"), LOG_MAX_BYTES)?;
        let settings: AgentSettings = FileConfig::load(&dir)?.into_settings(&dir)?;
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;

        runtime.block_on(async {
            let info = SystemInfo::collect();
            let reporter = match settings.reporter_options(&info.hostname) {
                Some(options) => Some(reporter::connect(options).await?),
                None => None,
            };
            let rx = monitor::spawn(settings.interval)?;

            let accept = ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN;
            handle.set_service_status(status(ServiceState::Running, accept, ServiceExitCode::Win32(0), Duration::default()))?;

            headless::run(&info, rx, reporter, &mut log, async { stop.notified().await }).await;
            Ok(())
        })
    })();

    let exit = if result.is_ok() { ServiceExitCode::Win32(0) } else { ServiceExitCode::ServiceSpecific(1) };
    handle.set_service_status(status(ServiceState::Stopped, none, exit, Duration::default()))?;
    result
}

// ------------------------------------------------------------------ install / uninstall

pub fn install(server: String, ca_cert: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    let dir = machine_dir();
    let credentials = dir.join("credentials.json");
    let enroll_key = crate::config::env_nonempty("RUST_MONITOR_ENROLL_KEY");
    if enroll_key.is_none() && !credentials.exists() {
        return Err("set RUST_MONITOR_ENROLL_KEY to the server's admin key, then run install again".into());
    }

    // 1. Create the folder and lock it down BEFORE any secret is written into it.
    std::fs::create_dir_all(&dir)?;
    lock_down(&dir)?;

    // 2. Keep our own copy of the server certificate: the service must not depend on a user's files.
    let ca_in_service_dir = match &ca_cert {
        Some(src) => {
            let target = dir.join("ca.pem");
            std::fs::copy(src, &target).map_err(|e| format!("cannot copy {}: {e}", src.display()))?;
            Some(target)
        }
        None => None,
    };

    // 3. Register this machine now (needs the admin key). The service itself never sees that key.
    let hostname = SystemInfo::collect().hostname;
    let options = reporter::Options {
        server_url: server.clone(),
        ca_cert: ca_in_service_dir.clone(),
        enroll_key,
        credentials_path: credentials,
        hostname,
    };
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(reporter::connect(options))?;
    println!("registered with {server}");

    FileConfig { server_url: server, ca_cert: ca_in_service_dir, interval_secs: None }.save(&dir)?;

    // 4. Create and start the service.
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .map_err(|e| format!("cannot open the service manager (run as administrator): {e}"))?;
    let info = ServiceInfo {
        name: OsString::from(NAME),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: SERVICE_TYPE,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: std::env::current_exe()?,
        launch_arguments: vec![OsString::from("service"), OsString::from("run")],
        dependencies: vec![],
        account_name: Some(OsString::from("NT AUTHORITY\\LocalService")),
        account_password: None,
    };
    let service = manager
        .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
        .map_err(|e| format!("cannot create the service (already installed?): {e}"))?;
    service.set_description("Sends CPU, memory, disk and network metrics of this machine to the Rust Monitor server.")?;
    service.start::<&str>(&[])?;

    println!("service '{NAME}' installed and started. Log: {}", dir.join("agent.log").display());
    println!("Files: {}   (readable by administrators only)", dir.display());
    Ok(())
}

pub fn uninstall() -> Result<(), Box<dyn Error>> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("cannot open the service manager (run as administrator): {e}"))?;
    let service = manager
        .open_service(NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)
        .map_err(|e| format!("service '{NAME}' not found: {e}"))?;

    service.delete()?; // marked for deletion; removed once stopped and closed
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
    }
    drop(service);

    // Windows gives no "wait until deleted" call, so check a few times.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if manager.open_service(NAME, ServiceAccess::QUERY_STATUS).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let dir = machine_dir();
    println!("service '{NAME}' removed.");
    println!("Its files were kept: {}", dir.display());
    println!("To forget this machine completely: delete that folder and revoke the agent on the server.");
    Ok(())
}

/// Only SYSTEM, Administrators and LocalService may use the folder.
/// `/inheritance:r` removes the permissions copied from ProgramData (which let every user read).
fn lock_down(dir: &Path) -> Result<(), Box<dyn Error>> {
    let output = Command::new("icacls")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("{SID_SYSTEM}:(OI)(CI)F"))
        .arg(format!("{SID_ADMINISTRATORS}:(OI)(CI)F"))
        .arg(format!("{SID_LOCAL_SERVICE}:(OI)(CI)M"))
        .output()?;
    if !output.status.success() {
        // Refuse to continue: we must never put a token into a folder everyone can read.
        return Err(format!("could not restrict access to {}: {}", dir.display(), String::from_utf8_lossy(&output.stdout)).into());
    }
    Ok(())
}
