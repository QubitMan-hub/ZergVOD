//! ZergVOD's place in the operating system: installing, shortcuts, starting at sign-in and the
//! folder dialog.

use std::env;
#[cfg(not(target_os = "macos"))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use std::process::Command;
#[cfg(target_os = "windows")]
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use parking_lot::Mutex;

#[cfg(target_os = "windows")]
use crate::instance::{existing_ui_window, wait_for_pid_exit};
#[cfg(target_os = "windows")]
use crate::ipc::{default_ipc_discovery_path, send_ipc_command, IpcCommand};

/// Lets the user choose a folder in the normal Windows dialog. `None` if cancelled.
pub fn pick_folder(start_in: &std::path::Path) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "windows")]
    {
        static OPEN: Mutex<()> = Mutex::new(());
        let Some(_only_one) = OPEN.try_lock() else {
            return Err("The folder dialog is already open.".to_string());
        };
        use windows::core::HSTRING;
        use windows::Win32::Foundation::ERROR_CANCELLED;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
            FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        };

        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let picked = (|| unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start_in), None)
            {
                let _ = dialog.SetFolder(&item);
            }
            match dialog.Show(existing_ui_window()) {
                Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
                other => other?,
            }
            let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = raw.to_string();
            CoTaskMemFree(Some(raw.0.cast()));
            Ok(path.ok().map(PathBuf::from))
        })()
        .map_err(|e: windows::core::Error| format!("Cannot open the folder dialog: {e}"));
        if initialized {
            unsafe { CoUninitialize() };
        }
        picked
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = start_in;
        Err("Type the folder path instead.".to_string())
    }
}

/// Whether ZergVOD starts when the user signs in. The entry itself is the setting, so an update
/// from version 4 or a second copy never changes it.
pub fn autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        win::run_value().is_some()
    }
    #[cfg(target_os = "linux")]
    {
        autostart_entry().is_some_and(|path| path.exists())
    }
    #[cfg(target_os = "macos")]
    {
        false
    }
}

/// A value in the `Run` key on Windows, a file in `~/.config/autostart` on Linux. The settings page
/// hides this on macOS.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    refuse_in_a_test()?;
    #[cfg(target_os = "windows")]
    {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        win::set_run_value(enabled.then_some(exe.as_path()))
    }
    #[cfg(target_os = "linux")]
    {
        let path = autostart_entry().ok_or("Cannot find your home folder")?;
        if enabled {
            write_desktop_entry(&path, " --background")
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = enabled;
        Ok(())
    }
}

/// Version 4 or the user may have moved the program. An entry that starts another ZergVOD stays.
pub(crate) fn repair_autostart() {
    #[cfg(target_os = "windows")]
    {
        let entry = win::run_value().unwrap_or_default();
        let program = entry.trim_start_matches('"').split('"').next();
        let is_broken = program.is_some_and(|p| !p.is_empty() && !Path::new(p).exists());
        if is_broken && set_autostart(true).is_ok() {
            tracing::info!("Repaired the autostart entry");
        }
    }
    // A newer AppImage is another file.
    #[cfg(target_os = "linux")]
    {
        if autostart_enabled() {
            let _ = set_autostart(true);
        }
        if desktop_shortcut_exists() {
            let _ = set_desktop_shortcut(true);
        }
    }
}

/// With `ZERGVOD_TEST` set, a new version can be tried next to the installed one: shortcuts, the
/// autostart entry and the installed program stay as they are.
fn refuse_in_a_test() -> Result<(), String> {
    if env::var_os("ZERGVOD_TEST").is_some() {
        return Err("This is a test version. It leaves your installed ZergVOD alone.".to_string());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn autostart_entry() -> Option<PathBuf> {
    let config = xdg_dir("XDG_CONFIG_HOME", ".config")?;
    Some(config.join("autostart").join(DESKTOP_ENTRY))
}

#[cfg(target_os = "linux")]
const DESKTOP_ENTRY: &str = "com.qubitman.ZergVOD.desktop";

/// A folder of the user, from its variable or its usual place in the home folder.
#[cfg(target_os = "linux")]
fn xdg_dir(variable: &str, usual: &str) -> Option<PathBuf> {
    let set = env::var_os(variable).map(PathBuf::from);
    set.filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(usual)))
}

#[cfg(target_os = "linux")]
fn write_desktop_entry(path: &Path, args: &str) -> Result<(), String> {
    // An AppImage runs from a temporary folder. This is the file that the user started.
    let exe = env::var_os("APPIMAGE")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::current_exe().ok())
        .ok_or("Cannot find the ZergVOD program file")?;
    let write = || {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
        std::fs::write(path, desktop_entry(&exe.to_string_lossy(), args))
    };
    write().map_err(|e: std::io::Error| format!("Cannot write {}: {e}", path.display()))
}

/// The entry of the packages, but with the place where this ZergVOD is.
#[cfg(target_os = "linux")]
fn desktop_entry(exe: &str, args: &str) -> String {
    let mut quoted = String::new();
    for c in exe.chars() {
        match c {
            '%' => quoted.push('%'),
            '\\' => quoted.push_str("\\\\\\"),
            '"' | '`' | '$' => quoted.push_str("\\\\"),
            _ => {}
        }
        quoted.push(c);
    }
    include_str!("../../../packaging/linux/com.qubitman.ZergVOD.desktop")
        .replace("Exec=ZergVOD\n", &format!("Exec=\"{quoted}\"{args}\n"))
        .replace("Exec=ZergVOD ", &format!("Exec=\"{quoted}\" "))
}

/// Whether the current OS supports a Desktop shortcut toggle inside ZergVOD.
pub fn desktop_shortcut_supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "linux"))
}

/// The shortcut on the Desktop on Windows, the entry in the app menu on Linux.
pub fn desktop_shortcut_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Shell::FOLDERID_Desktop;
        Some(win::known_folder(&FOLDERID_Desktop)?.join(win::LINK))
    }
    #[cfg(target_os = "linux")]
    {
        let data = xdg_dir("XDG_DATA_HOME", ".local/share")?;
        Some(data.join("applications").join(DESKTOP_ENTRY))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// Returns `true` if ZergVOD's Desktop shortcut currently exists.
pub fn desktop_shortcut_exists() -> bool {
    desktop_shortcut_path().is_some_and(|p| p.exists())
}

/// Creates or removes the ZergVOD Desktop shortcut cleanly with zero console popups.
pub fn set_desktop_shortcut(enabled: bool) -> Result<(), String> {
    refuse_in_a_test()?;
    let Some(lnk_path) = desktop_shortcut_path() else {
        return Err("Desktop shortcut is not supported on this platform".to_string());
    };

    if !enabled {
        if lnk_path.exists() {
            std::fs::remove_file(&lnk_path)
                .map_err(|e| format!("Failed to remove Desktop shortcut: {e}"))?;
        }
        return Ok(());
    }

    if let Some(parent) = lnk_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    #[cfg(target_os = "windows")]
    {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        // People empty their Downloads folder, so a shortcut must not point there.
        if is_in_temporary_folder(&exe) {
            install().map(drop)
        } else {
            win::create_link(&lnk_path, &exe)
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(data) = xdg_dir("XDG_DATA_HOME", ".local/share") {
            let icons = data.join("icons/hicolor/256x256/apps");
            let _ = std::fs::create_dir_all(&icons);
            let _ = std::fs::write(
                icons.join("com.qubitman.ZergVOD.png"),
                include_bytes!("../../../assets/icons/png/zergvod-256.png"),
            );
        }
        write_desktop_entry(&lnk_path, "")
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Err("Desktop shortcut is not supported on this platform".to_string())
    }
}

/// Where an installed ZergVOD lies, the same place since version 4.
#[cfg(target_os = "windows")]
pub fn installed_exe() -> PathBuf {
    let programs = env::var_os("LOCALAPPDATA").map_or_else(env::temp_dir, PathBuf::from);
    programs
        .join("Programs")
        .join("ZergVOD")
        .join("ZergVOD.exe")
}

#[cfg(target_os = "windows")]
fn is_same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Whether to offer installing: this file lies where people delete it.
pub fn suggests_install() -> bool {
    #[cfg(target_os = "windows")]
    {
        env::current_exe().is_ok_and(|exe| is_in_temporary_folder(&exe))
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
fn is_in_temporary_folder(exe: &Path) -> bool {
    use windows::Win32::UI::Shell::FOLDERID_Downloads;
    let lower = exe.to_string_lossy().to_lowercase();
    lower.contains("\\downloads\\")
        || lower.contains("\\temp\\")
        || win::known_folder(&FOLDERID_Downloads).is_some_and(|dir| exe.starts_with(dir))
}

/// Whether this is the installed ZergVOD.
#[cfg(target_os = "windows")]
pub(crate) fn is_installed() -> bool {
    env::current_exe().is_ok_and(|exe| is_same_file(&exe, &installed_exe()))
}

/// Copies this ZergVOD to its place for the user, without an administrator, and puts it on the
/// Desktop and into the Start menu. An autostart entry then starts the copy. Returns the copy.
#[cfg(target_os = "windows")]
pub fn install() -> Result<PathBuf, String> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};
    refuse_in_a_test()?;
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let target = installed_exe();
    if !is_same_file(&exe, &target) {
        let dir = target.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        if !replace_file(&exe, &target) {
            return Err(format!("Cannot write {}", target.display()));
        }
    }
    for folder in [&FOLDERID_Desktop, &FOLDERID_Programs] {
        if let Some(dir) = win::known_folder(folder) {
            win::create_link(&dir.join(win::LINK), &target)?;
        }
    }
    if win::run_value().is_some() {
        win::set_run_value(Some(&target))?;
    }
    Ok(target)
}

/// Removes the program, its shortcuts and the autostart entry. Settings and recordings stay. The
/// caller ends this process right after, because Windows deletes no running program.
#[cfg(target_os = "windows")]
pub fn uninstall() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    refuse_in_a_test()?;

    win::set_run_value(None)?;
    for folder in [&FOLDERID_Desktop, &FOLDERID_Programs] {
        if let Some(dir) = win::known_folder(folder) {
            let _ = std::fs::remove_file(dir.join(win::LINK));
        }
    }
    let installed = installed_exe();
    let dir = installed.parent().unwrap_or(Path::new("."));
    if is_installed() {
        // Waits a few seconds for this process to end. `rmdir` only takes an empty folder.
        let command = format!(
            "/c ping -n 6 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
            installed.display(),
            dir.display()
        );
        Command::new("cmd.exe")
            .raw_arg(command)
            .current_dir(env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| e.to_string())?;
    } else if installed.exists() {
        std::fs::remove_file(&installed)
            .map_err(|e| format!("Cannot delete {}: {e}", installed.display()))?;
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

/// For a `ZergVOD.exe` that was opened from Downloads while ZergVOD is installed: replaces the
/// installed one if this one was downloaded later, and starts it. `false` if this process has to go
/// on.
#[cfg(target_os = "windows")]
pub fn hand_over_to_installed() -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let installed = installed_exe();
    if !is_in_temporary_folder(&exe) || !installed.exists() || is_same_file(&exe, &installed) {
        return false;
    }
    if is_later(&exe, &installed) && !(stop_running_zergvod() && replace_file(&exe, &installed)) {
        return false;
    }
    Command::new(&installed).spawn().is_ok()
}

#[cfg(target_os = "windows")]
fn is_later(new: &Path, old: &Path) -> bool {
    let changed = |file: &Path| std::fs::metadata(file).and_then(|f| f.modified()).ok();
    changed(new) > changed(old)
}

/// `false` if ZergVOD records right now.
#[cfg(target_os = "windows")]
fn stop_running_zergvod() -> bool {
    let discovery = default_ipc_discovery_path();
    let status = send_ipc_command(&discovery, IpcCommand::Status);
    if let Some(status) = status.ok().and_then(|answer| answer.data) {
        if status["state"] == "recording" {
            return false;
        }
        let _ = send_ipc_command(&discovery, IpcCommand::Shutdown);
        let pid = status["pid"].as_u64().unwrap_or(0) as u32;
        wait_for_pid_exit(pid, Duration::from_secs(15));
    }
    true
}

/// The old file stays whole if this fails, for example on a full disk.
#[cfg(target_os = "windows")]
fn replace_file(new: &Path, old: &Path) -> bool {
    let copy = old.with_extension("exe.new");
    let mut replaced = false;
    if std::fs::copy(new, &copy).is_ok() {
        // A program that just ended, or a virus scanner, can hold the old file for a moment.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !replaced && Instant::now() < deadline {
            replaced = std::fs::rename(&copy, old).is_ok();
            if !replaced {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    if !replaced {
        let _ = std::fs::remove_file(&copy);
    }
    replaced
}

#[cfg(target_os = "windows")]
pub(crate) mod win {
    use std::path::{Path, PathBuf};

    use windows::core::{w, Interface, GUID, HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };
    use windows::Win32::UI::Shell::{
        IShellLinkW, SHGetKnownFolderPath, ShellLink, KNOWN_FOLDER_FLAG,
    };

    pub const LINK: &str = "ZergVOD.lnk";
    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const NAME: PCWSTR = w!("ZergVOD");

    pub fn known_folder(id: &GUID) -> Option<PathBuf> {
        unsafe {
            let raw = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
            let path = raw.to_string().ok().filter(|path| !path.is_empty());
            CoTaskMemFree(Some(raw.0.cast()));
            path.map(PathBuf::from)
        }
    }

    pub fn run_value() -> Option<String> {
        let mut text = [0u16; 1_024];
        let mut bytes = size_of_val(&text) as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                NAME,
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        read.ok().ok()?;
        let end = text.iter().position(|c| *c == 0)?;
        Some(String::from_utf16_lossy(&text[..end]))
    }

    /// Starts `exe` quietly at sign-in, or nothing.
    pub fn set_run_value(exe: Option<&Path>) -> Result<(), String> {
        let done = match exe {
            Some(exe) => {
                let command = HSTRING::from(format!("\"{}\" --background", exe.display()));
                let bytes = (command.len() as u32 + 1) * 2;
                let data = Some(command.as_ptr().cast());
                unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, NAME, REG_SZ.0, data, bytes) }
            }
            None => match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, NAME) } {
                ERROR_FILE_NOT_FOUND => return Ok(()),
                other => other,
            },
        };
        done.ok()
            .map_err(|e| format!("Cannot change the startup entry: {e}"))
    }

    /// Writes a shortcut that starts `exe` without arguments.
    pub fn create_link(link: &Path, exe: &Path) -> Result<(), String> {
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let write = || unsafe {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let target = HSTRING::from(exe);
            shell.SetPath(&target)?;
            shell.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(Path::new("."))))?;
            shell.SetDescription(w!("ZergVOD - Albion Online recorder and VOD reviewer"))?;
            shell.SetIconLocation(&target, 0)?;
            shell
                .cast::<IPersistFile>()?
                .Save(&HSTRING::from(link), true)
        };
        let written = write();
        if initialized {
            unsafe { CoUninitialize() };
        }
        written.map_err(|e| format!("Cannot write {}: {e}", link.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_shortcut_path_matches_platform() {
        let p = desktop_shortcut_path();
        if desktop_shortcut_supported() {
            assert!(p.is_some());
        } else {
            assert!(p.is_none());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn menu_entries_start_this_program() {
        let entry = desktop_entry("/opt/my $apps/100%/ZergVOD", " --background");
        let starts: Vec<_> = entry.lines().filter(|l| l.starts_with("Exec=")).collect();
        let exe = r#"Exec="/opt/my \\$apps/100%%/ZergVOD""#;
        assert_eq!(
            starts,
            [" --background", " --ui", " --settings"].map(|args| format!("{exe}{args}"))
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_later_download_replaces_the_installed_zergvod() {
        let dir = tempfile::tempdir().expect("tempdir");
        let [installed, download] = ["ZergVOD.exe", "download.exe"].map(|n| dir.path().join(n));
        std::fs::write(&installed, "old").expect("write");
        std::fs::write(&download, "new").expect("write");
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        let file = std::fs::File::options().write(true).open(&download);
        file.and_then(|f| f.set_modified(later)).expect("time");

        assert!(is_later(&download, &installed));
        assert!(replace_file(&download, &installed));
        assert_eq!(std::fs::read(&installed).expect("read"), b"new");
        assert!(!is_later(&download, &installed), "only once");
        assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 2);
        assert!(is_in_temporary_folder(Path::new(
            r"C:\Users\a\Downloads\ZergVOD.exe"
        )));
        assert!(!is_in_temporary_folder(Path::new(r"D:\Tools\ZergVOD.exe")));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_lnk_creation_writes_valid_shell_link() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lnk = dir.path().join("ZergVOD.lnk");
        let exe = env::current_exe().expect("current_exe");
        win::create_link(&lnk, &exe).expect("link");
        let bytes = std::fs::read(&lnk).expect("read lnk");
        assert!(bytes.len() > 76, "lnk file too small");
        // Windows Shell Link (.lnk) HeaderSize magic = 0x0000004C
        assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);
    }
}
