//! Starts ZergVOD in the tray, and opens its window.

use std::env;
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tracing::{info, warn};
use zergvod_core::{cleanup_stale_old_binary, load_or_init_config};

use crate::actions::Shell;
use crate::desktop::repair_autostart;
use crate::http::LoopbackHttpServer;
use crate::instance::{
    close_ui_window, focus_existing_ui_window, show_message, InstanceLock, DAEMON,
};
use crate::ipc::{
    default_ipc_discovery_path, generate_session_token, send_ipc_command, IpcCommand, IpcServer,
};
use crate::runtime::{DaemonRuntime, Paths};
use crate::updates;

/// Runs until the user quits. The window is a process of its own, so nothing of it is left in
/// memory while it is closed.
pub fn run_daemon_serve(open_window: bool) -> ExitCode {
    let Some(_only_one) = InstanceLock::try_acquire(DAEMON) else {
        return open_running_one(open_window);
    };
    // Left over from a ZergVOD that was updated or crashed. It is replaced by a working one below.
    let open_window = close_ui_window() || open_window;
    if let Ok(exe) = env::current_exe() {
        cleanup_stale_old_binary(&exe);
    }

    let paths = Paths::of_user();
    let cfg = match load_or_init_config(&paths.config) {
        Ok(outcome) => outcome.into_config(),
        Err(err) => {
            warn!(error = %err, "Cannot read the settings");
            Default::default()
        }
    };
    repair_autostart();
    let runtime = Arc::new(DaemonRuntime::new(cfg, paths));
    let repaired = runtime.repair_after_crash();
    if repaired > 0 {
        info!(repaired, "Repaired recordings that were cut off");
    }

    let token = generate_session_token();
    let http = match LoopbackHttpServer::start(token.clone(), Arc::clone(&runtime)) {
        Ok(http) => http,
        Err(err) => return cannot_start(&err),
    };
    let discovery = default_ipc_discovery_path();
    let bound = IpcServer::bind_with_http(discovery, Arc::clone(&runtime), http.port, Some(token));
    let server = match bound {
        Ok(server) => server,
        Err(err) => return cannot_start(&err),
    };

    let _shell = Shell::start(Arc::clone(&runtime));
    #[cfg(target_os = "windows")]
    {
        let runtime = Arc::clone(&runtime);
        crate::instance::answer_version_4(move || show_ui(&runtime, "library"));
    }
    {
        // Starting the graphics card takes a moment. The window need not wait for it.
        let runtime = Arc::clone(&runtime);
        thread::spawn(move || runtime.arm_if_enabled());
    }
    runtime.keep_house();
    updates::check_regularly(&runtime);
    if open_window {
        open_window_process("--ui");
    }
    info!(
        port = server.endpoint.port,
        http_port = http.port,
        "ZergVOD runs"
    );

    #[cfg(target_os = "macos")]
    {
        // The menu bar needs the main thread.
        let served = thread::spawn(move || {
            let served = server.run_until_shutdown();
            crate::tray::mac::NativeTray::stop_event_loop();
            served
        });
        crate::tray::mac::NativeTray::run_event_loop();
        close_ui_window();
        match served.join() {
            Ok(Ok(())) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let served = server.run_until_shutdown();
        close_ui_window();
        if let Err(err) = served {
            warn!(error = %err, "The command server stopped");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }
}

fn cannot_start(err: &std::io::Error) -> ExitCode {
    show_message("ZergVOD cannot start", &err.to_string());
    ExitCode::FAILURE
}

/// Another ZergVOD runs already, so this one only opens the window of that one.
fn open_running_one(open_window: bool) -> ExitCode {
    if !open_window {
        return ExitCode::SUCCESS;
    }
    for _ in 0..10 {
        // It may be starting right now.
        if send_ipc_command(&default_ipc_discovery_path(), IpcCommand::Status).is_ok() {
            if focus_existing_ui_window() {
                show_in_open_window(false);
            } else {
                open_window_process("--ui");
            }
            return ExitCode::SUCCESS;
        }
        thread::sleep(Duration::from_millis(500));
    }
    show_message(
        "ZergVOD is running already",
        "An older ZergVOD is still running. Quit it with a right click on its icon next to the \
         clock, then open this one again.",
    );
    ExitCode::FAILURE
}

/// Shows a page in the open window, or opens one.
pub(crate) fn show_ui(runtime: &DaemonRuntime, view: &'static str) {
    *runtime.show_view.lock() = None;
    if focus_existing_ui_window() {
        *runtime.show_view.lock() = Some(view);
    } else {
        open_window_process(if view == "settings" {
            "--settings"
        } else {
            "--ui"
        });
    }
}

/// The same from another process.
pub fn show_in_open_window(settings: bool) {
    let command = IpcCommand::ShowWindow { settings };
    if let Err(err) = send_ipc_command(&default_ipc_discovery_path(), command) {
        warn!(error = %err, "Could not reach the open window");
    }
}

fn open_window_process(argument: &str) {
    let opened = env::current_exe().and_then(|exe| Command::new(exe).arg(argument).spawn());
    if let Err(err) = opened {
        warn!(error = %err, "Could not open the window");
    }
}
