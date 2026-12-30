//! The clipboard, the file manager and the browser.

use std::path::Path;
use std::process::Command;

use crate::{ExportError, ExportResult};

/// Normalizes Windows verbatim paths (`\\?\C:\...` and `\\?\UNC\server\share\...`) for
/// Shell/Explorer invocation without mangling UNC network shares.
#[cfg(target_os = "windows")]
pub fn normalize_windows_shell_path(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(local) = raw.strip_prefix(r"\\?\") {
        local.to_string()
    } else {
        raw.to_string()
    }
}

/// Reveals a file in the native OS file manager (`explorer /select,`, `open -R`, `xdg-open`).
pub fn reveal_in_file_manager(path: &Path) -> ExportResult<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let clean = normalize_windows_shell_path(&path.to_string_lossy());
        // Pass `/select,"<path>"` via `raw_arg` so paths with spaces (e.g. OneDrive folders)
        // highlight the exact clip in Explorer instead of opening Documents.
        let mut cmd = Command::new("explorer.exe");
        cmd.raw_arg(format!("/select,\"{clean}\""));
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
    Ok(())
}

/// Opens a web page in the browser of the user.
pub fn open_url(url: &str) -> ExportResult<()> {
    if !url.starts_with("https://") {
        return Err(ExportError::Failed("Not a web address".into()));
    }
    open(std::ffi::OsStr::new(url));
    Ok(())
}

/// Opens a file with the program that the user chose for its kind.
pub fn open_file(path: &Path) -> ExportResult<()> {
    if !path.is_file() {
        return Err(ExportError::Failed("This file is gone".into()));
    }
    open(path.as_os_str());
    Ok(())
}

fn open(target: &std::ffi::OsStr) {
    #[cfg(target_os = "windows")]
    {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let target = HSTRING::from(target);
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(target).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
}

/// Copies a file path to the OS clipboard as a native file drop (`CF_HDROP` on Windows)
/// with a valid Win32 clipboard owner window and retry loop for transient clipboard locks.
pub fn copy_file_to_clipboard(path: &Path) -> ExportResult<()> {
    #[cfg(target_os = "windows")]
    {
        win_clipboard::copy_file_hdrop(path)
    }
    #[cfg(target_os = "macos")]
    {
        mac_clipboard::copy_file_url(path)
    }
    #[cfg(target_os = "linux")]
    {
        linux_clipboard::copy_file_uri(path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err(ExportError::Failed(
            "file clipboard copy is not supported on this OS".into(),
        ))
    }
}

/// Copies UTF-8 text (e.g. YouTube `0:00` chapters) to the OS clipboard with retry loop.
pub fn copy_text_to_clipboard(text: &str) -> ExportResult<()> {
    #[cfg(target_os = "windows")]
    {
        win_clipboard::copy_unicode_text(text)
    }
    #[cfg(target_os = "macos")]
    {
        mac_clipboard::copy_utf8_text(text)
    }
    #[cfg(target_os = "linux")]
    {
        linux_clipboard::copy_utf8_text(text)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = text;
        Err(ExportError::Failed(
            "text clipboard copy is not supported on this OS".into(),
        ))
    }
}

#[cfg(target_os = "macos")]
mod mac_clipboard {
    use std::ffi::{c_char, CString};
    use std::path::Path;

    use crate::{ExportError, ExportResult};

    extern "C" {
        fn zergvod_mac_copy_file_to_pasteboard(path_utf8: *const c_char) -> bool;
        fn zergvod_mac_copy_text_to_pasteboard(text_utf8: *const c_char) -> bool;
    }

    pub fn copy_file_url(path: &Path) -> ExportResult<()> {
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let c_path = CString::new(abs.to_string_lossy().as_bytes())
            .map_err(|_| ExportError::Failed("clip path contains NUL byte".into()))?;
        let ok = unsafe { zergvod_mac_copy_file_to_pasteboard(c_path.as_ptr()) };
        if ok {
            Ok(())
        } else {
            Err(ExportError::Failed(
                "NSPasteboard writeObjects(fileURL) failed".into(),
            ))
        }
    }

    pub fn copy_utf8_text(text: &str) -> ExportResult<()> {
        let c_text = CString::new(text.as_bytes())
            .map_err(|_| ExportError::Failed("clipboard text contains NUL byte".into()))?;
        let ok = unsafe { zergvod_mac_copy_text_to_pasteboard(c_text.as_ptr()) };
        if ok {
            Ok(())
        } else {
            Err(ExportError::Failed("NSPasteboard setString failed".into()))
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_clipboard {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use crate::{ExportError, ExportResult};

    fn percent_encode_file_uri(path: &Path) -> String {
        let raw = path.to_string_lossy();
        let mut out = String::from("file://");
        for b in raw.as_bytes() {
            match *b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                    out.push(*b as char);
                }
                byte => {
                    use std::fmt::Write as _;
                    let _ = write!(&mut out, "%{byte:02X}");
                }
            }
        }
        out.push_str("\r\n");
        out
    }

    fn pipe_to_cmd(program: &str, args: &[&str], payload: &[u8]) -> Result<(), String> {
        // Redirect BOTH stdout and stderr to null: wl-copy and xclip fork a background clipboard
        // owner that inherits open pipes, so `wait_with_output()` would hang indefinitely!
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{program} not available: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(payload)
                .map_err(|e| format!("{program} stdin write failed: {e}"))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("{program} wait failed: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{program} exited with {status}"))
        }
    }

    pub fn copy_file_uri(path: &Path) -> ExportResult<()> {
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let uri_list = percent_encode_file_uri(&abs);
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();

        if is_wayland
            && pipe_to_cmd("wl-copy", &["-t", "text/uri-list"], uri_list.as_bytes()).is_ok()
        {
            return Ok(());
        }
        if pipe_to_cmd(
            "xclip",
            &["-selection", "clipboard", "-t", "text/uri-list", "-i"],
            uri_list.as_bytes(),
        )
        .is_ok()
        {
            return Ok(());
        }
        if !is_wayland
            && pipe_to_cmd("wl-copy", &["-t", "text/uri-list"], uri_list.as_bytes()).is_ok()
        {
            return Ok(());
        }

        Err(ExportError::Failed(
            "Could not copy clip file to clipboard (install wl-clipboard on Wayland or xclip on X11)."
                .into(),
        ))
    }

    pub fn copy_utf8_text(text: &str) -> ExportResult<()> {
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        if is_wayland && pipe_to_cmd("wl-copy", &[], text.as_bytes()).is_ok() {
            return Ok(());
        }
        if pipe_to_cmd("xclip", &["-selection", "clipboard", "-i"], text.as_bytes()).is_ok() {
            return Ok(());
        }
        if pipe_to_cmd("xsel", &["--clipboard", "--input"], text.as_bytes()).is_ok() {
            return Ok(());
        }
        if !is_wayland && pipe_to_cmd("wl-copy", &[], text.as_bytes()).is_ok() {
            return Ok(());
        }
        Err(ExportError::Failed(
            "Could not copy text to clipboard (install wl-clipboard on Wayland or xclip/xsel on X11)."
                .into(),
        ))
    }
}

#[cfg(target_os = "windows")]
mod win_clipboard {
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, CLIPBOARD_FORMAT};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

    use crate::{ExportError, ExportResult};

    fn with_open_clipboard<F: FnOnce() -> ExportResult<()>>(f: F) -> ExportResult<()> {
        // Per Win32 docs, `EmptyClipboard()` requires a valid non-null owner HWND passed to `OpenClipboard`.
        let class_name: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let owner: Option<HWND> = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .ok()
        };

        let mut last_res = Err(ExportError::Failed(
            "failed to open OS clipboard after 5 retries".into(),
        ));
        for attempt in 0..5u32 {
            if unsafe { OpenClipboard(owner).is_ok() } {
                let _ = unsafe { EmptyClipboard() };
                last_res = f();
                let _ = unsafe { CloseClipboard() };
                break;
            }
            thread::sleep(Duration::from_millis(40 * u64::from(attempt + 1)));
        }

        if let Some(hwnd) = owner {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        last_res
    }

    fn put(format: CLIPBOARD_FORMAT, bytes: &[u8]) -> ExportResult<()> {
        with_open_clipboard(|| unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())
                .map_err(|e| ExportError::Failed(format!("GlobalAlloc: {e}")))?;
            let ptr = GlobalLock(mem).cast::<u8>();
            let mut done = Err(ExportError::Failed("GlobalLock returned null".into()));
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                let _ = GlobalUnlock(mem);
                done = SetClipboardData(u32::from(format.0), Some(HANDLE(mem.0)))
                    .map(|_| ())
                    .map_err(|e| ExportError::Failed(format!("SetClipboardData: {e}")));
            }
            if done.is_err() {
                // Only a successful call hands the memory over to Windows.
                let _ = GlobalFree(Some(mem));
            }
            done
        })
    }

    pub fn copy_file_hdrop(path: &Path) -> ExportResult<()> {
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let path_str = super::normalize_windows_shell_path(&abs.to_string_lossy());
        // DROPFILES: offset of the list, x, y, non-client area, wide characters.
        let header = [20u32, 0, 0, 0, 1];
        let mut bytes: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
        // One path with its end, then the end of the list.
        let list = path_str.encode_utf16().chain([0, 0]);
        bytes.extend(list.flat_map(u16::to_le_bytes));
        put(CF_HDROP, &bytes)
    }

    pub fn copy_unicode_text(text: &str) -> ExportResult<()> {
        let wide = text.encode_utf16().chain([0]);
        put(
            CF_UNICODETEXT,
            &wide.flat_map(u16::to_le_bytes).collect::<Vec<u8>>(),
        )
    }
}
