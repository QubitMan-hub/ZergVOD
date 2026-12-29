//! One ZergVOD per user: the daemon, and one window that belongs to it.

use std::path::PathBuf;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

/// Version 4 holds the same name, so the two never fight for the hotkeys.
pub const DAEMON: &str = "ZergVOD.SingleInstance";
pub const WINDOW: &str = "ZergVOD.Window";

/// Shows a message of ours in a normal dialog.
pub fn show_message(title: &str, message: &str) {
    eprintln!("{title}: {message}");
    #[cfg(target_os = "windows")]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(message),
                &HSTRING::from(title),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

/// Waits until a process is gone, for example the old ZergVOD after an update. That one may still
/// have to write a long recording.
pub fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                WaitForSingleObject(process, timeout.as_millis() as u32);
                let _ = CloseHandle(process);
            }
        }
    }
    #[cfg(unix)]
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Held while this process is the only one of its kind.
pub struct InstanceLock {
    #[cfg(target_os = "windows")]
    mutex: windows::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    _file: std::fs::File,
}

impl InstanceLock {
    /// `None` if another process holds it.
    pub fn try_acquire(name: &str) -> Option<Self> {
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::core::HSTRING;
            use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
            use windows::Win32::System::Threading::CreateMutexW;

            let mutex = CreateMutexW(None, false, &HSTRING::from(name)).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(mutex);
                return None;
            }
            Some(Self { mutex })
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;

            let dir = zergvod_core::default_local_data_dir();
            let _ = std::fs::create_dir_all(&dir);
            let file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(dir.join(format!("{name}.lock")))
                .ok()?;
            let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            (locked == 0).then_some(Self { _file: file })
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.mutex);
        }
    }
}

/// A ZergVOD 4 that is opened while this one runs only sets an event and ends. This answers it.
#[cfg(target_os = "windows")]
pub fn answer_version_4(show: impl Fn() + Send + 'static) {
    use windows::core::w;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

    std::thread::spawn(move || unsafe {
        let Ok(event) = CreateEventW(None, false, false, w!("ZergVOD.Show")) else {
            return;
        };
        while WaitForSingleObject(event, INFINITE).0 == 0 {
            show();
        }
    });
}

fn ui_hwnd_file_path() -> PathBuf {
    zergvod_core::default_local_data_dir().join("ui.hwnd")
}

/// Records the active ZergVOD UI window handle and PID so `focus_existing_ui_window()` focuses
/// our exact window rather than any unrelated window titled "ZergVOD".
pub fn register_ui_window_hwnd(hwnd: usize) {
    let dir = zergvod_core::default_local_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let payload = format!("{}:{hwnd}", std::process::id());
    let _ = std::fs::write(ui_hwnd_file_path(), payload);
}

pub fn clear_ui_window_hwnd() {
    let _ = std::fs::remove_file(ui_hwnd_file_path());
}

/// The open ZergVOD window, if there is one.
#[cfg(target_os = "windows")]
pub(crate) fn existing_ui_window() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    let raw = std::fs::read_to_string(ui_hwnd_file_path()).ok()?;
    let (pid, hwnd) = raw.trim().split_once(':')?;
    let (pid, hwnd) = (pid.parse::<u32>().ok()?, hwnd.parse::<usize>().ok()?);
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    let mut actual_pid = 0u32;
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return None;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut actual_pid));
    }
    (actual_pid == pid).then_some(hwnd)
}

/// Returns `true` if a ZergVOD window is open, and brings it to the front. On macOS and Linux only the
/// window can do that itself, once it reads `show_view`.
pub fn focus_existing_ui_window() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
        };
        if let Some(hwnd) = existing_ui_window() {
            unsafe {
                // Only for a minimized window: it would shrink a maximized one.
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            return true;
        }
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        InstanceLock::try_acquire(WINDOW).is_none()
    }
}

/// Closes the open ZergVOD window and returns `true` if there was one. A window only works with the
/// daemon that opened it: after an update or a restart, every button in it would fail.
pub(crate) fn close_ui_window() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
        };
        if let Some(hwnd) = existing_ui_window() {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            // Only one window process may run, so the next one has to wait for this one.
            wait_for_pid_exit(pid, Duration::from_secs(15));
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::InstanceLock;

    #[test]
    fn only_one_can_hold_a_name() {
        let name = format!("ZergVOD.Test.{}", std::process::id());
        let first = InstanceLock::try_acquire(&name).expect("free");
        assert!(InstanceLock::try_acquire(&name).is_none());
        drop(first);
        assert!(InstanceLock::try_acquire(&name).is_some());
    }
}
