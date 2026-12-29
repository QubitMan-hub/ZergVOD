//! Commands for a terminal.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use zergvod_core::{
    check_github_release, download_verify_and_apply_update, repair_fmp4_in_place,
    DEFAULT_GITHUB_REPO,
};
use zergvod_export::{load_or_probe_sidecar, share, ExportJob, ShareFormat, ShareRequest};

use crate::instance::wait_for_pid_exit;
use crate::ipc::{default_ipc_discovery_path, send_ipc_command, IpcCommand};
use crate::selftest::{run_probe, run_selftest_core, run_selftest_live};

/// Executes first-class ZergVOD CLI subcommands (`probe`, `status`, `record`, `clip`, `mark`,
/// `export`, `repair`, `selftest`, `update`, `shutdown`, `--version`, `help`).
pub fn run_cli_command(args: &[String]) -> ExitCode {
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "probe" => run_probe(),
        "status" => run_ipc(IpcCommand::Status),
        "record" => {
            let sub = args.get(1).map(String::as_str).unwrap_or("toggle");
            match sub {
                "start" => {
                    let out_path = args.get(2).map(PathBuf::from);
                    run_ipc(IpcCommand::RecordStart { out_path })
                }
                "stop" => run_ipc(IpcCommand::RecordStop),
                "toggle" => {
                    let out_path = args.get(2).map(PathBuf::from);
                    run_ipc(IpcCommand::RecordToggle { out_path })
                }
                other => {
                    eprintln!("Unknown record action: {other} (expected start|stop|toggle)");
                    ExitCode::FAILURE
                }
            }
        }
        "clip" => {
            let mut duration_secs = None;
            let mut out_path = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--secs" if i + 1 < args.len() => {
                        duration_secs = args[i + 1].parse::<u32>().ok();
                        i += 2;
                    }
                    "--out" if i + 1 < args.len() => {
                        out_path = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            run_ipc(IpcCommand::SaveClip {
                duration_secs,
                out_path,
            })
        }
        "mark" => {
            let label = if args.len() > 1 {
                Some(args[1..].join(" "))
            } else {
                None
            };
            run_ipc(IpcCommand::Mark { label })
        }
        "export" => cmd_export(&args[1..]),
        "repair" => cmd_repair(&args[1..]),
        "selftest" => {
            if args.iter().any(|a| a == "--live") {
                run_selftest_live(&args[1..])
            } else {
                run_selftest_core()
            }
        }
        "update" => cmd_update(&args[1..]),
        "shutdown" => run_ipc(IpcCommand::Shutdown),
        "--verify-signature" => cmd_verify_signature(&args[1..]),
        "--version" | "-V" | "version" => {
            println!("ZergVOD {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "--help" | "-h" | "help" => {
            print_cli_help();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown command: {other}. Run `ZergVOD help` for usage.");
            ExitCode::FAILURE
        }
    }
}

fn print_cli_help() {
    println!(
        "ZergVOD {} - Albion Online recorder and VOD reviewer

Usage:
  ZergVOD [--background]                    Start in the tray, and open the window unless --background
  ZergVOD --ui | --settings                 Open the window
  ZergVOD status                            Show what the running ZergVOD does
  ZergVOD record <start|stop|toggle> [out]  Record a session
  ZergVOD clip [--secs N] [--out file.mp4]  Save a clip of the last seconds
  ZergVOD mark [label]                      Add a marker
  ZergVOD export <file.mp4> [--preset discord10|discord50|vertical|gif]
  ZergVOD repair <file.mp4>                 Close a recording that was cut off
  ZergVOD update [--check|--apply]          Look for a new version, or install it
  ZergVOD probe                             List displays, windows, sound devices and encoders
  ZergVOD selftest [--live] [--secs N]      Check the core, or a live recording
  ZergVOD shutdown                          End the running ZergVOD",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_ipc(command: IpcCommand) -> ExitCode {
    let disc = default_ipc_discovery_path();
    match send_ipc_command(&disc, command) {
        Ok(resp) => {
            if let Ok(pretty) = serde_json::to_string_pretty(&resp) {
                println!("{pretty}");
            }
            if resp.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

pub fn cmd_repair(args: &[String]) -> ExitCode {
    let Some(path_str) = args.first() else {
        eprintln!("Usage: ZergVOD repair <file.mp4>");
        return ExitCode::FAILURE;
    };
    let path = PathBuf::from(path_str);
    match repair_fmp4_in_place(&path) {
        Ok(rep) => {
            println!(
                "OK {}: modified={}, fragments={}, truncated_bytes={}, duration_ms={}",
                path.display(),
                rep.was_modified,
                rep.valid_fragments,
                rep.truncated_bytes,
                rep.duration_ms
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Repair failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_json(value: &impl serde::Serialize) {
    if let Ok(text) = serde_json::to_string_pretty(value) {
        println!("{text}");
    }
}

fn cmd_update(args: &[String]) -> ExitCode {
    const VERSION: &str = env!("CARGO_PKG_VERSION");
    if !args.iter().any(|a| a == "--apply") {
        return match check_github_release(DEFAULT_GITHUB_REPO, VERSION) {
            Ok(report) => {
                print_json(&report);
                ExitCode::SUCCESS
            }
            Err(err) => fail(format!("Update check failed: {err}")),
        };
    }
    let exe = match env::current_exe() {
        Ok(exe) => exe,
        Err(err) => return fail(format!("Cannot find this program: {err}")),
    };
    // A ZergVOD that runs already holds the hotkeys and the old file, so it has to end first.
    let discovery = default_ipc_discovery_path();
    let running = send_ipc_command(&discovery, IpcCommand::Status);
    if let Some(status) = running.ok().and_then(|answer| answer.data) {
        if send_ipc_command(&discovery, IpcCommand::Shutdown).is_ok_and(|answer| answer.ok) {
            let pid = status["pid"].as_u64().unwrap_or(0) as u32;
            wait_for_pid_exit(pid, Duration::from_secs(320));
        }
    }
    // The new ZergVOD deletes the old file. Windows allows that once this process is gone.
    let pid = std::process::id().to_string();
    let args = ["--wait-pid", pid.as_str()];
    match download_verify_and_apply_update(DEFAULT_GITHUB_REPO, VERSION, &exe, &args) {
        Ok(report) => {
            print_json(&report);
            ExitCode::SUCCESS
        }
        Err(err) => fail(format!("Update failed: {err}")),
    }
}

/// For the release build: whether a file has the signature that installed ZergVODs ask for.
fn cmd_verify_signature(args: &[String]) -> ExitCode {
    let [file, signature] = args else {
        return fail("Usage: ZergVOD --verify-signature <file> <file.sig>");
    };
    match zergvod_core::signature::verify_file_with(file.as_ref(), signature.as_ref()) {
        Ok(true) => {
            println!("OK {file}");
            ExitCode::SUCCESS
        }
        Ok(false) => fail(format!("{file} is not signed with ZergVOD's key")),
        Err(err) => fail(format!("Cannot read the files: {err}")),
    }
}

fn cmd_export(args: &[String]) -> ExitCode {
    let (limit_mb, format) = match (args.get(1).map(String::as_str), args.get(2)) {
        (None, _) => (10.0, ShareFormat::Video),
        (Some("--preset"), Some(name)) => match name.as_str() {
            "discord10" => (10.0, ShareFormat::Video),
            "discord50" => (50.0, ShareFormat::Video),
            "vertical" => (0.0, ShareFormat::Vertical),
            "gif" => (0.0, ShareFormat::Gif),
            other => return fail(format!("Unknown preset: {other}")),
        },
        _ => return fail(EXPORT_USAGE),
    };
    let Some(input) = args.first().map(PathBuf::from) else {
        return fail(EXPORT_USAGE);
    };
    let made = load_or_probe_sidecar(&input).and_then(|clip| {
        let request = ShareRequest {
            out_dir: input.parent().map(PathBuf::from).unwrap_or_default(),
            end: clip.duration_ms as f64 / 1_000.0,
            input,
            limit_mb,
            format,
            ..ShareRequest::default()
        };
        share(&request, &ExportJob::default())
    });
    match made {
        Ok(made) => {
            let mb = made.bytes as f64 / (1024.0 * 1024.0);
            println!("{} ({mb:.1} MB)", made.path.display());
            ExitCode::SUCCESS
        }
        Err(err) => fail(format!("Export failed: {err}")),
    }
}

const EXPORT_USAGE: &str =
    "Usage: ZergVOD export <file.mp4> [--preset discord10|discord50|vertical|gif]";

fn fail(text: impl std::fmt::Display) -> ExitCode {
    eprintln!("{text}");
    ExitCode::FAILURE
}
