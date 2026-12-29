#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! ZergVOD in one file. Without arguments it starts in the tray and opens its window. `help` lists
//! the rest.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tracing_subscriber::filter::LevelFilter;
use zergvod_daemon::cli::run_cli_command;
use zergvod_daemon::instance::wait_for_pid_exit;
use zergvod_daemon::runner::run_daemon_serve;
use zergvod_ui_shell::{assemble_embedded_html, assert_ui_invariants, run_ui_window};

/// A ZergVOD that is being updated may still be saving a long recording.
const OLD_VERSION_TIMEOUT: Duration = Duration::from_secs(320);

fn main() -> ExitCode {
    enable_per_monitor_v2_dpi();
    let mut args: Vec<String> = env::args().skip(1).collect();
    let after_update = wait_for_old_version(&mut args);
    match args.first().map(String::as_str) {
        None => {
            init_logging();
            #[cfg(target_os = "windows")]
            if !zergvod_ui_shell::setup::run(after_update) {
                return ExitCode::SUCCESS;
            }
            #[cfg(not(target_os = "windows"))]
            let _ = after_update;
            run_daemon_serve(true)
        }
        Some("--background" | "serve") => {
            init_logging();
            run_daemon_serve(false)
        }
        Some("--ui") => run_ui_window("library"),
        Some("--settings") => run_ui_window("settings"),
        // For the build server.
        Some("--smoke") => {
            attach_parent_console();
            let html = assemble_embedded_html("http://127.0.0.1:0", "smoke", "library");
            assert_ui_invariants(&html);
            println!("PASS the window's page is complete ({} bytes)", html.len());
            ExitCode::SUCCESS
        }
        Some(_) => {
            attach_parent_console();
            init_logging();
            run_cli_command(&args)
        }
    }
}

/// An update starts the new version with the number of the old process: `--wait-pid` since version
/// 5, `--after-update` from version 4. The old one holds the hotkeys and its file until it ends.
fn wait_for_old_version(args: &mut Vec<String>) -> bool {
    let is_wait = |arg: &String| arg == "--wait-pid" || arg == "--after-update";
    let Some(at) = args.iter().position(is_wait) else {
        return false;
    };
    let pid = args.get(at + 1).and_then(|pid| pid.parse().ok());
    if let Some(pid) = pid {
        wait_for_pid_exit(pid, OLD_VERSION_TIMEOUT);
    }
    args.drain(at..(at + 2).min(args.len()));
    true
}

struct TeeLogWriter {
    file: Option<Arc<Mutex<File>>>,
}

impl Write for TeeLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Some(f) = &self.file {
            if let Ok(mut guard) = f.lock() {
                let _ = guard.write_all(buf);
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(f) = &self.file {
            if let Ok(mut guard) = f.lock() {
                let _ = guard.flush();
            }
        }
        Ok(())
    }
}

fn open_rotating_log_file() -> Option<Arc<Mutex<File>>> {
    let log_dir: PathBuf = {
        #[cfg(target_os = "windows")]
        {
            env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(env::temp_dir)
                .join("ZergVOD")
        }
        #[cfg(target_os = "macos")]
        {
            env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(env::temp_dir)
                .join("Library")
                .join("Logs")
                .join("ZergVOD")
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
                })
                .unwrap_or_else(env::temp_dir)
                .join("zergvod")
        }
    };
    fs::create_dir_all(&log_dir).ok()?;
    let log_path = log_dir.join("zergvod.log");
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() > MAX_LOG_BYTES {
            let rotated = log_dir.join("zergvod.log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&log_path, &rotated);
        }
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()?;
    Some(Arc::new(Mutex::new(file)))
}

fn init_logging() {
    // RUST_LOG=debug shows more.
    let level = env::var("RUST_LOG").ok().and_then(|v| v.parse().ok());
    let log_file = open_rotating_log_file();
    let _ = tracing_subscriber::fmt()
        .with_max_level(level.unwrap_or(LevelFilter::INFO))
        .with_target(false)
        .with_ansi(false)
        .compact()
        .with_writer(move || TeeLogWriter {
            file: log_file.clone(),
        })
        .try_init();
}

/// Ensures the daemon and CLI process run PerMonitorV2 DPI-aware on Windows 10/11
/// so multi-monitor 125-200% scaling never virtualizes monitor bounds or HUD placement.
fn enable_per_monitor_v2_dpi() {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
            fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        }
        unsafe {
            let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
            let hmod = GetModuleHandleW(user32.as_ptr());
            if !hmod.is_null() {
                let proc_ptr =
                    GetProcAddress(hmod, c"SetProcessDpiAwarenessContext".as_ptr().cast());
                if !proc_ptr.is_null() {
                    type SetDpiFn = unsafe extern "system" fn(*mut c_void) -> i32;
                    let func: SetDpiFn = std::mem::transmute(proc_ptr);
                    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (DPI_AWARENESS_CONTEXT)-4
                    let _ = func((-4isize) as *mut c_void);
                }
            }
        }
    }
}

/// On Windows release builds (`windows_subsystem = "windows"`), attaches to the parent terminal
/// console when invoked with CLI arguments so stdout/stderr print cleanly in PowerShell/CMD
/// while double-clicking `ZergVOD.exe` produces zero black console flash.
fn attach_parent_console() {
    #[cfg(all(target_os = "windows", not(debug_assertions)))]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_from_version_4_or_5_is_recognised() {
        let parse = |line: &str| {
            let mut args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            (wait_for_old_version(&mut args), args)
        };
        // No process has the number 0.
        assert_eq!(parse("--after-update 0"), (true, vec![]));
        assert_eq!(parse("--after-update"), (true, vec![]));
        assert_eq!(
            parse("--wait-pid 0 --background"),
            (true, vec!["--background".to_string()])
        );
        assert_eq!(parse("status"), (false, vec!["status".to_string()]));
    }
}
