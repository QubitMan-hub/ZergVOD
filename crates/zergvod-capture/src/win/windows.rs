use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use parking_lot::Mutex;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClassNameW, GetClientRect, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};
use windows_core::BOOL;

use crate::{CaptureError, CaptureResult, WindowInfo};

/// Known Windows 10/11 ghost, shell, and UAC/IME helper window classes to ignore.
const IGNORED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "UAC_InputIndicatorOverlayWnd",
    "Windows.UI.Core.CoreWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "ApplicationManager_DesktopShellWindow",
    "EdgeUiInputTopWndClass",
];

/// Enumerates real visible, non-cloaked, non-iconic top-level windows.
pub fn enumerate_real_windows() -> CaptureResult<Vec<WindowInfo>> {
    struct Search {
        names: HashMap<u32, String>,
        found: Vec<WindowInfo>,
    }
    let mut search = Search {
        names: process_names(),
        found: Vec::new(),
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        if let Some(info) = inspect_capturable_window(hwnd, &search.names) {
            search.found.push(info);
        }
        BOOL(1)
    }

    let ok = unsafe {
        EnumWindows(
            Some(enum_proc),
            LPARAM((&mut search as *mut Search) as isize),
        )
        .is_ok()
    };
    if !ok {
        return Err(CaptureError::InitFailed("EnumWindows failed".into()));
    }

    Ok(search.found)
}

fn inspect_capturable_window(hwnd: HWND, names: &HashMap<u32, String>) -> Option<WindowInfo> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }

        // Ignore tool-window overlays.
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return None;
        }

        // Ignore DWM-cloaked UWP/virtual-desktop/background helper windows.
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return None;
        }

        // Must have meaningful non-zero size (filters 0x0 IME/UAC helpers).
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        let width = (rect.right - rect.left).max(0) as u32;
        let height = (rect.bottom - rect.top).max(0) as u32;
        if width < 64 || height < 64 {
            return None;
        }

        // Filter known OS shell/ghost classes.
        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf) as usize;
        let class_name = String::from_utf16_lossy(&class_buf[..class_len]);
        if IGNORED_CLASSES.contains(&class_name.as_str()) {
            return None;
        }

        // Must have a non-empty title.
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return None;
        }
        let mut title_buf = vec![0u16; (title_len as usize) + 1];
        let written = GetWindowTextW(hwnd, &mut title_buf) as usize;
        let title = String::from_utf16_lossy(&title_buf[..written]);
        if title.trim().is_empty() {
            return None;
        }

        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process_name = names.get(&pid).cloned().unwrap_or_default();

        Some(WindowInfo {
            id: hwnd.0 as usize as u64,
            title,
            process_name,
            pid,
            width,
            height,
        })
    }
}

/// Program names of all processes. Taken from the system's list, so no process has to be opened.
/// Games with cheat protection do not like that.
fn process_names() -> HashMap<u32, String> {
    let mut names = HashMap::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return names;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(list, &mut entry);
        while next.is_ok() {
            let exe = &entry.szExeFile;
            let len = exe.iter().position(|&c| c == 0).unwrap_or(exe.len());
            names.insert(entry.th32ProcessID, String::from_utf16_lossy(&exe[..len]));
            next = Process32NextW(list, &mut entry);
        }
        let _ = CloseHandle(list);
    }
    names
}

/// The largest open window of a Unity game. Looks at the processes only when Unity windows appear
/// that it has not seen before, because the list of processes takes a while to read.
pub fn find_unity_window(process: &str) -> Option<WindowInfo> {
    static OF_OTHER_GAMES: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
    let mut windows: Vec<(usize, u32)> = Vec::new();
    let mut last = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, last, w!("UnityWndClass"), None) } {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        windows.push((hwnd.0 as usize, pid));
        last = Some(hwnd);
        if windows.len() >= 64 {
            break;
        }
    }
    let mut others = OF_OTHER_GAMES.lock();
    others.retain(|w| windows.contains(w));
    windows.retain(|w| !others.contains(w));
    if windows.is_empty() {
        return None;
    }
    let names = process_names();
    let is_ours = |pid: &u32| {
        names
            .get(pid)
            .is_some_and(|n| n.eq_ignore_ascii_case(process))
    };
    others.extend(windows.iter().filter(|(_, pid)| !is_ours(pid)));
    windows
        .iter()
        .filter(|(_, pid)| is_ours(pid))
        .filter_map(|&(hwnd, _)| inspect_capturable_window(HWND(hwnd as *mut c_void), &names))
        .max_by_key(|w| u64::from(w.width) * u64::from(w.height))
}

pub fn fills_screen(window: u64) -> bool {
    let hwnd = HWND(window as usize as *mut c_void);
    let mut client = RECT::default();
    let mut screen = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetClientRect(hwnd, &mut client).is_err()
            || !GetMonitorInfoW(monitor, &mut screen).as_bool()
        {
            return false;
        }
    }
    let size = |r: &RECT| (r.right - r.left, r.bottom - r.top);
    size(&client) == size(&screen.rcMonitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_named_without_opening_them() {
        let own = std::env::current_exe().expect("own path");
        let own = own.file_name().expect("name").to_string_lossy();
        let names = process_names();
        let listed = names.get(&std::process::id()).expect("own process");
        assert!(listed.eq_ignore_ascii_case(&own));
        assert!(find_unity_window("no-such-game-for-zergvod-test.exe").is_none());
    }
}
