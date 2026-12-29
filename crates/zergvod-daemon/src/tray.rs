//! The icon next to the clock, its menu, and the notifications that belong to it. Nothing here runs
//! until the user or the recorder does something.

use zergvod_core::HotkeyConfig;

use crate::icons::TrayVisualState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    SaveReplay,
    ToggleRecord,
    DropBookmark,
    OpenLibrary,
    OpenSettings,
    /// By its position in `zergvod_albion::activity::PRESETS`.
    ChooseActivity(usize),
    ToggleReplay,
    CheckUpdates,
    /// A notification was clicked.
    OpenNews,
    Quit,
}

/// What the icon and its menu show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayStatus {
    pub visual: TrayVisualState,
    pub tooltip: String,
    /// The first line of the menu.
    pub status: String,
    /// A clip can be saved now.
    pub captures: bool,
    pub replay_on: bool,
    /// The menu text for that.
    pub replay_label: String,
    /// The chosen preset, while presets are on.
    pub activity: Option<usize>,
    pub hotkeys: HotkeyConfig,
}

#[cfg(target_os = "windows")]
pub mod win {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, OnceLock};
    use std::thread::{self, JoinHandle};

    use parking_lot::Mutex;
    use tracing::warn;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIIF_NOSOUND,
        NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
        DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, PostMessageW, PostQuitMessage,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem,
        TrackPopupMenu, TranslateMessage, HICON, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
        MF_STRING, MF_UNCHECKED, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP,
        WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    use zergvod_albion::activity::PRESETS;

    use super::{TrayAction, TrayStatus};
    use crate::icons::win::create_tray_hicon;
    use crate::icons::TrayVisualState;

    const WM_TRAY_EVENT: u32 = WM_APP + 1;
    const WM_TRAY_UPDATE_STATE: u32 = WM_APP + 2;
    const WM_TRAY_NEWS: u32 = WM_APP + 3;
    static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

    const IDM_STATUS: usize = 1000;
    /// Menu numbers count up from here in the order of this list.
    const IDM_FIRST: usize = 1001;
    const ACTIONS: [TrayAction; 8] = [
        TrayAction::OpenLibrary,
        TrayAction::SaveReplay,
        TrayAction::ToggleRecord,
        TrayAction::DropBookmark,
        TrayAction::ToggleReplay,
        TrayAction::OpenSettings,
        TrayAction::CheckUpdates,
        TrayAction::Quit,
    ];
    const IDM_ACTIVITY: usize = 1100;

    fn action_of(command: usize) -> Option<TrayAction> {
        if (IDM_ACTIVITY..IDM_ACTIVITY + PRESETS.len()).contains(&command) {
            return Some(TrayAction::ChooseActivity(command - IDM_ACTIVITY));
        }
        ACTIONS.get(command.checked_sub(IDM_FIRST)?).copied()
    }

    type TrayCallback = Arc<dyn Fn(TrayAction) + Send + Sync>;

    #[derive(Default)]
    struct TrayShared {
        status: TrayStatus,
        callback: Option<TrayCallback>,
        /// The icon that is shown, and the state it stands for.
        current_icon: Option<(isize, TrayVisualState)>,
        /// Text and whether it is a problem.
        news: VecDeque<(String, bool)>,
    }

    static TRAY_SHARED: OnceLock<Mutex<TrayShared>> = OnceLock::new();
    fn shared() -> &'static Mutex<TrayShared> {
        TRAY_SHARED.get_or_init(Mutex::default)
    }

    pub struct NativeTray {
        hwnd: Arc<Mutex<isize>>,
        stop_flag: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl NativeTray {
        pub fn start(
            status: TrayStatus,
            callback: impl Fn(TrayAction) + Send + Sync + 'static,
        ) -> Self {
            {
                let mut s = shared().lock();
                s.status = status;
                s.callback = Some(Arc::new(callback));
            }
            let hwnd = Arc::new(Mutex::new(0isize));
            let stop_flag = Arc::new(AtomicBool::new(false));
            let hwnd_c = Arc::clone(&hwnd);
            let stop_c = Arc::clone(&stop_flag);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);

            let worker = thread::Builder::new()
                .name("zergvod-tray".into())
                .spawn(move || tray_thread_main(hwnd_c, stop_c, ready_tx))
                .ok();

            let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(2));

            Self {
                hwnd,
                stop_flag,
                worker,
            }
        }

        pub fn set_status(&self, status: TrayStatus) {
            let mut s = shared().lock();
            if s.status != status {
                s.status = status;
                drop(s);
                self.post(WM_TRAY_UPDATE_STATE);
            }
        }

        /// Shows a Windows notification.
        pub fn notify(&self, text: String, is_error: bool) {
            shared().lock().news.push_back((text, is_error));
            self.post(WM_TRAY_NEWS);
        }

        fn post(&self, message: u32) {
            let raw = *self.hwnd.lock();
            if raw != 0 {
                let hwnd = HWND(raw as *mut core::ffi::c_void);
                unsafe {
                    let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
                }
            }
        }

        pub fn stop(&mut self) {
            self.stop_flag.store(true, Ordering::SeqCst);
            self.post(WM_CLOSE);
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }

    impl Drop for NativeTray {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn tray_thread_main(
        hwnd_slot: Arc<Mutex<isize>>,
        stop: Arc<AtomicBool>,
        ready_tx: mpsc::SyncSender<()>,
    ) {
        unsafe {
            let tb_msg_name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
            let tb_msg = RegisterWindowMessageW(PCWSTR(tb_msg_name.as_ptr()));
            WM_TASKBAR_CREATED.store(tb_msg, Ordering::Release);

            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name: Vec<u16> = "ZergVODTrayMessageWindow\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                Default::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                warn!("Failed to create native tray message window");
                let _ = ready_tx.send(());
                return;
            };

            *hwnd_slot.lock() = hwnd.0 as usize as isize;
            update_shell_icon(hwnd, true);
            let _ = ready_tx.send(());

            let mut msg = MSG::default();
            while !stop.load(Ordering::Relaxed) && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if let Some((prev_icon, _)) = shared().lock().current_icon.take() {
                let _ = DestroyIcon(HICON(prev_icon as *mut core::ffi::c_void));
            }
            let _ = DestroyWindow(hwnd);
            *hwnd_slot.lock() = 0;
        }
    }

    fn update_shell_icon(hwnd: HWND, add: bool) {
        let TrayStatus {
            visual: state,
            tooltip,
            ..
        } = shared().lock().status.clone();
        let shown = shared().lock().current_icon.map(|(_, shown)| shown);
        let icon = if add || shown != Some(state) {
            create_tray_hicon(state)
        } else {
            None
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE
                | NIF_TIP
                | if icon.is_some() {
                    NIF_ICON
                } else {
                    Default::default()
                },
            uCallbackMessage: WM_TRAY_EVENT,
            hIcon: icon.unwrap_or_default(),
            ..Default::default()
        };

        let wide: Vec<u16> = tooltip.encode_utf16().take(127).collect();
        nid.szTip[..wide.len()].copy_from_slice(&wide);

        unsafe {
            let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid);
            if let Some(ic) = icon {
                let mut s = shared().lock();
                let new = (ic.0 as usize as isize, state);
                if let Some((old, _)) = s.current_icon.replace(new) {
                    let _ = DestroyIcon(HICON(old as *mut core::ffi::c_void));
                }
            }
        }
    }

    fn show_news(hwnd: HWND) {
        let Some((text, is_error)) = shared().lock().news.pop_front() else {
            return;
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            // The sounds of ZergVOD are enough.
            dwInfoFlags: NIIF_NOSOUND | if is_error { NIIF_WARNING } else { NIIF_NONE },
            ..Default::default()
        };
        let title: Vec<u16> = "ZergVOD".encode_utf16().collect();
        nid.szInfoTitle[..title.len()].copy_from_slice(&title);
        let text: Vec<u16> = text.encode_utf16().take(255).collect();
        nid.szInfo[..text.len()].copy_from_slice(&text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_UPDATE_STATE => {
                update_shell_icon(hwnd, false);
                LRESULT(0)
            }
            WM_TRAY_NEWS => {
                show_news(hwnd);
                LRESULT(0)
            }
            WM_TRAY_EVENT => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                if ev == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                } else if ev == WM_LBUTTONDBLCLK {
                    dispatch_action(TrayAction::OpenLibrary);
                } else if ev == NIN_BALLOONUSERCLICK {
                    dispatch_action(TrayAction::OpenNews);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                if let Some(action) = action_of(wparam.0 & 0xFFFF) {
                    dispatch_action(action);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            other => {
                let tb = WM_TASKBAR_CREATED.load(Ordering::Acquire);
                if tb != 0 && other == tb {
                    update_shell_icon(hwnd, true);
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }

    fn dispatch_action(action: TrayAction) {
        let cb = shared().lock().callback.clone();
        if let Some(cb) = cb {
            // Run tray actions off the Win32 message loop so Save Replay / Stop Recording never
            // freeze the tray menu or Windows taskbar message pump.
            let _ = thread::Builder::new()
                .name("zergvod-tray-action".into())
                .spawn(move || cb(action));
        }
    }

    fn show_context_menu(hwnd: HWND) {
        let st = shared().lock().status.clone();
        let with_key = |label: &str, key: &str| {
            if key.is_empty() {
                label.to_string()
            } else {
                format!("{label}\t{key}")
            }
        };
        let when = |possible: bool| if possible { MF_STRING } else { MF_GRAYED };
        let is_recording = st.visual == TrayVisualState::Recording;
        let session = if is_recording {
            "Stop session recording"
        } else {
            "Record session"
        };
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let add = |action: TrayAction, flags, label: &str| {
                let place = ACTIONS
                    .iter()
                    .position(|a| *a == action)
                    .unwrap_or_default();
                append_item(menu, flags, IDM_FIRST + place, label);
            };
            let line = || {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            };
            append_item(menu, MF_GRAYED, IDM_STATUS, &st.status);
            add(TrayAction::OpenLibrary, MF_STRING, "Recordings");
            let recordings = IDM_FIRST as u32;
            let _ = SetMenuDefaultItem(menu, recordings, 0);
            line();
            add(
                TrayAction::SaveReplay,
                when(st.captures),
                &with_key("Save clip", &st.hotkeys.save_replay),
            );
            add(
                TrayAction::ToggleRecord,
                MF_STRING,
                &with_key(session, &st.hotkeys.toggle_record),
            );
            add(
                TrayAction::DropBookmark,
                when(st.captures),
                &with_key("Add marker", &st.hotkeys.add_bookmark),
            );
            if let (Some(chosen), Ok(list)) = (st.activity, CreatePopupMenu()) {
                for (i, preset) in PRESETS.iter().enumerate() {
                    let checked = if i == chosen {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                    append_item(list, MF_STRING | checked, IDM_ACTIVITY + i, preset.name);
                }
                let _ = AppendMenuW(menu, MF_POPUP, list.0 as usize, w!("Activity"));
            }
            line();
            let checked = if st.replay_on {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            add(
                TrayAction::ToggleReplay,
                MF_STRING | checked,
                &st.replay_label,
            );
            add(TrayAction::OpenSettings, MF_STRING, "Settings...");
            add(TrayAction::CheckUpdates, MF_STRING, "Check for updates");
            line();
            add(TrayAction::Quit, MF_STRING, "Exit");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            // Required by Win32 so clicking outside dismisses the context menu reliably.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    fn append_item(
        menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
        flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
        id: usize,
        label: &str,
    ) {
        let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
        }
    }
}

#[cfg(target_os = "macos")]
pub mod mac {
    use std::ffi::{c_char, CString};
    use std::sync::{Arc, OnceLock};

    use parking_lot::Mutex;

    use super::{TrayAction, TrayStatus};
    use crate::icons::{tray_png_bytes, TrayVisualState};

    type MacTrayCallback = extern "C" fn(action_id: u32);

    extern "C" {
        fn zergvod_mac_ui_init(
            icon_png: *const u8,
            icon_len: usize,
            initial_status_utf8: *const c_char,
            initially_recording: bool,
            is_template_icon: bool,
            cb: MacTrayCallback,
        );
        fn zergvod_mac_tray_update(
            icon_png: *const u8,
            icon_len: usize,
            status_utf8: *const c_char,
            is_recording: bool,
            is_template_icon: bool,
        );
        pub(crate) fn zergvod_mac_run_event_loop();
        pub(crate) fn zergvod_mac_stop_event_loop();
    }

    type TrayHandler = Arc<dyn Fn(TrayAction) + Send + Sync>;

    static MAC_TRAY_CB: OnceLock<Mutex<Option<TrayHandler>>> = OnceLock::new();

    fn mac_cb_slot() -> &'static Mutex<Option<TrayHandler>> {
        MAC_TRAY_CB.get_or_init(|| Mutex::new(None))
    }

    extern "C" fn on_mac_tray_action(action_id: u32) {
        let action = match action_id {
            1 => TrayAction::SaveReplay,
            2 => TrayAction::ToggleRecord,
            3 => TrayAction::DropBookmark,
            4 => TrayAction::OpenLibrary,
            5 => TrayAction::OpenSettings,
            6 => TrayAction::Quit,
            _ => return,
        };
        let cb = mac_cb_slot().lock().clone();
        if let Some(cb) = cb {
            std::thread::spawn(move || cb(action));
        }
    }

    /// The menu bar icon. Its menu has the basic actions only.
    pub struct NativeTray;

    impl NativeTray {
        pub fn start(
            status: TrayStatus,
            callback: impl Fn(TrayAction) + Send + Sync + 'static,
        ) -> Self {
            *mac_cb_slot().lock() = Some(Arc::new(callback));
            let png = tray_png_bytes(status.visual, false, 32);
            let status_c = CString::new(status.status)
                .unwrap_or_else(|_| CString::new("ZergVOD").unwrap_or_default());
            unsafe {
                zergvod_mac_ui_init(
                    png.as_ptr(),
                    png.len(),
                    status_c.as_ptr(),
                    status.visual == TrayVisualState::Recording,
                    status.visual == TrayVisualState::Idle,
                    on_mac_tray_action,
                );
            }
            Self
        }

        /// The pill shows the same text, and nothing else here can.
        pub fn notify(&self, _text: String, _is_error: bool) {}

        pub fn set_status(&self, status: TrayStatus) {
            let visual = status.visual;
            let png = tray_png_bytes(visual, false, 32);
            let status_c = CString::new(status.status)
                .unwrap_or_else(|_| CString::new("ZergVOD").unwrap_or_default());
            unsafe {
                zergvod_mac_tray_update(
                    png.as_ptr(),
                    png.len(),
                    status_c.as_ptr(),
                    visual == TrayVisualState::Recording,
                    visual == TrayVisualState::Idle,
                );
            }
        }

        pub fn run_event_loop() {
            unsafe { zergvod_mac_run_event_loop() };
        }

        pub fn stop_event_loop() {
            unsafe { zergvod_mac_stop_event_loop() };
        }
    }

    impl Drop for NativeTray {
        fn drop(&mut self) {
            *mac_cb_slot().lock() = None;
        }
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};

    use parking_lot::{Condvar, Mutex};
    use tracing::{info, warn};
    use zbus::blocking::connection::Builder;
    use zbus::blocking::{Connection, Proxy};
    use zbus::interface;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{OwnedValue, Value};

    use zergvod_albion::activity::PRESETS;

    use super::{TrayAction, TrayStatus};
    use crate::icons::{tray_argb_bytes, TrayVisualState};

    const MENU_STATUS: i32 = 1;
    /// Menu numbers count up from here in the order of this list.
    const MENU_FIRST: i32 = 2;
    const ACTIONS: [TrayAction; 8] = [
        TrayAction::OpenLibrary,
        TrayAction::SaveReplay,
        TrayAction::ToggleRecord,
        TrayAction::DropBookmark,
        TrayAction::ToggleReplay,
        TrayAction::OpenSettings,
        TrayAction::CheckUpdates,
        TrayAction::Quit,
    ];
    const MENU_ACTIVITY: i32 = 100;
    /// Lines count up from here.
    const MENU_LINE: i32 = 200;

    fn action_of(id: i32) -> Option<TrayAction> {
        if let Ok(preset @ 0..100) = usize::try_from(id - MENU_ACTIVITY) {
            return (preset < PRESETS.len()).then_some(TrayAction::ChooseActivity(preset));
        }
        ACTIONS.get(usize::try_from(id - MENU_FIRST).ok()?).copied()
    }

    type TrayCallback = Arc<dyn Fn(TrayAction) + Send + Sync>;
    type SniPixmap = (i32, i32, Vec<u8>);
    type SniToolTip = (String, Vec<SniPixmap>, String, String);

    struct LinuxTrayState {
        status: TrayStatus,
        revision: u32,
        dirty: bool,
        callback: TrayCallback,
    }

    struct ZergVODStatusNotifierItem {
        state: Arc<Mutex<LinuxTrayState>>,
    }

    #[interface(name = "org.kde.StatusNotifierItem")]
    impl ZergVODStatusNotifierItem {
        #[zbus(property)]
        fn category(&self) -> &'static str {
            "ApplicationStatus"
        }

        #[zbus(property)]
        fn id(&self) -> &'static str {
            "com.qubitman.ZergVOD"
        }

        #[zbus(property)]
        fn title(&self) -> &'static str {
            "ZergVOD"
        }

        #[zbus(property)]
        fn status(&self) -> &'static str {
            "Active"
        }

        #[zbus(property)]
        fn window_id(&self) -> i32 {
            0
        }

        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn menu(&self) -> zbus::zvariant::ObjectPath<'static> {
            zbus::zvariant::ObjectPath::from_static_str_unchecked("/MenuBar")
        }

        #[zbus(property)]
        fn icon_name(&self) -> &'static str {
            ""
        }

        #[zbus(property)]
        fn icon_pixmap(&self) -> Vec<SniPixmap> {
            let visual = self.state.lock().status.visual;
            vec![(32, 32, tray_argb_bytes(visual).to_vec())]
        }

        #[zbus(property)]
        fn tool_tip(&self) -> SniToolTip {
            let st = self.state.lock();
            (
                String::new(),
                Vec::new(),
                "ZergVOD".to_string(),
                st.status.tooltip.clone(),
            )
        }

        fn activate(&self, _x: i32, _y: i32) {
            let cb = Arc::clone(&self.state.lock().callback);
            thread::spawn(move || cb(TrayAction::OpenLibrary));
        }

        fn secondary_activate(&self, _x: i32, _y: i32) {
            let cb = Arc::clone(&self.state.lock().callback);
            thread::spawn(move || cb(TrayAction::SaveReplay));
        }

        #[zbus(signal)]
        async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

        #[zbus(signal)]
        async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    }

    type DbusMenuItem = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

    struct ZergVODDbusMenu {
        state: Arc<Mutex<LinuxTrayState>>,
    }

    fn menu_props(pairs: &[(&str, Value<'_>)]) -> HashMap<String, OwnedValue> {
        let mut map = HashMap::new();
        for (k, v) in pairs {
            if let Ok(ov) = OwnedValue::try_from(v.try_clone().unwrap_or_else(|_| Value::from("")))
            {
                map.insert((*k).to_string(), ov);
            }
        }
        map
    }

    fn child_value(
        id: i32,
        props: HashMap<String, OwnedValue>,
        children: Vec<OwnedValue>,
    ) -> OwnedValue {
        let tup: DbusMenuItem = (id, props, children);
        OwnedValue::try_from(Value::from(tup)).unwrap_or_else(|_| OwnedValue::from(0i32))
    }

    #[interface(name = "com.canonical.dbusmenu")]
    impl ZergVODDbusMenu {
        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }

        #[zbus(property)]
        fn status(&self) -> &'static str {
            "normal"
        }

        fn get_layout(
            &self,
            _parent_id: i32,
            _recursion_depth: i32,
            _property_names: Vec<String>,
        ) -> (u32, DbusMenuItem) {
            let (rev, st) = {
                let state = self.state.lock();
                (state.revision, state.status.clone())
            };
            let item = |action: TrayAction, label: &str, enabled: bool| {
                let place = ACTIONS
                    .iter()
                    .position(|a| *a == action)
                    .unwrap_or_default();
                let props = [
                    ("label", Value::from(label)),
                    ("enabled", Value::from(enabled)),
                ];
                child_value(MENU_FIRST + place as i32, menu_props(&props), Vec::new())
            };
            let line = |number: i32| {
                let props = [("type", Value::from("separator"))];
                child_value(MENU_LINE + number, menu_props(&props), Vec::new())
            };
            let checked = |label: &str, on: bool| {
                menu_props(&[
                    ("label", Value::from(label)),
                    ("toggle-type", Value::from("checkmark")),
                    ("toggle-state", Value::from(i32::from(on))),
                ])
            };
            let session = if st.visual == TrayVisualState::Recording {
                "Stop session recording"
            } else {
                "Record session"
            };
            let status = [
                ("label", Value::from(st.status.as_str())),
                ("enabled", Value::from(false)),
            ];
            let mut children = vec![
                child_value(MENU_STATUS, menu_props(&status), Vec::new()),
                item(TrayAction::OpenLibrary, "Recordings", true),
                line(1),
                item(TrayAction::SaveReplay, "Save clip", st.captures),
                item(TrayAction::ToggleRecord, session, true),
                item(TrayAction::DropBookmark, "Add marker", st.captures),
            ];
            if let Some(chosen) = st.activity {
                let presets = PRESETS.iter().enumerate().map(|(i, preset)| {
                    let props = checked(preset.name, i == chosen);
                    child_value(MENU_ACTIVITY + i as i32, props, Vec::new())
                });
                let props = [
                    ("label", Value::from("Activity")),
                    ("children-display", Value::from("submenu")),
                ];
                children.push(child_value(
                    MENU_LINE + 9,
                    menu_props(&props),
                    presets.collect(),
                ));
            }
            let replay = ACTIONS
                .iter()
                .position(|a| *a == TrayAction::ToggleReplay)
                .unwrap_or_default();
            children.extend([
                line(2),
                child_value(
                    MENU_FIRST + replay as i32,
                    checked(&st.replay_label, st.replay_on),
                    Vec::new(),
                ),
                item(TrayAction::OpenSettings, "Settings...", true),
                item(TrayAction::CheckUpdates, "Check for updates", true),
                line(3),
                item(TrayAction::Quit, "Exit", true),
            ]);

            let root: DbusMenuItem = (
                0,
                menu_props(&[("children-display", Value::from("submenu"))]),
                children,
            );
            (rev, root)
        }

        fn event(&self, id: i32, event_id: &str, _data: OwnedValue, _timestamp: u32) {
            if event_id != "clicked" {
                return;
            }
            if let Some(a) = action_of(id) {
                let cb = Arc::clone(&self.state.lock().callback);
                thread::spawn(move || cb(a));
            }
        }

        fn about_to_show(&self, _id: i32) -> bool {
            false
        }

        #[zbus(signal)]
        async fn layout_updated(
            emitter: &SignalEmitter<'_>,
            revision: u32,
            parent: i32,
        ) -> zbus::Result<()>;
    }

    /// Zero-GTK Linux system tray implemented directly over D-Bus (`org.kde.StatusNotifierItem`
    /// + `com.canonical.dbusmenu`).
    pub struct NativeTray {
        state: Arc<Mutex<LinuxTrayState>>,
        notify: Arc<Condvar>,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl NativeTray {
        pub fn start(
            status: TrayStatus,
            callback: impl Fn(TrayAction) + Send + Sync + 'static,
        ) -> Self {
            let state = Arc::new(Mutex::new(LinuxTrayState {
                status,
                revision: 1,
                dirty: false,
                callback: Arc::new(callback),
            }));
            let notify = Arc::new(Condvar::new());
            let stop = Arc::new(AtomicBool::new(false));
            let st_c = Arc::clone(&state);
            let notify_c = Arc::clone(&notify);
            let stop_c = Arc::clone(&stop);

            let worker = thread::Builder::new()
                .name("zergvod-linux-sni-tray".into())
                .spawn(move || run_sni_tray(st_c, notify_c, stop_c))
                .ok();

            Self {
                state,
                notify,
                stop,
                worker,
            }
        }

        pub fn set_status(&self, status: TrayStatus) {
            let mut st = self.state.lock();
            if st.status != status {
                st.status = status;
                st.revision = st.revision.wrapping_add(1);
                st.dirty = true;
                drop(st);
                self.notify.notify_all();
            }
        }

        pub fn notify(&self, text: String, _is_error: bool) {
            send_notification(text, 5_000);
        }
    }

    /// A notification of the desktop that is not kept in its list.
    pub fn send_notification(text: String, ms: u32) {
        thread::spawn(move || {
            let Ok(conn) = Connection::session() else {
                return;
            };
            let Ok(proxy) = Proxy::new(
                &conn,
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
            ) else {
                return;
            };
            let hints = HashMap::from([("transient", Value::from(true))]);
            let _: Result<u32, _> = proxy.call(
                "Notify",
                &(
                    "ZergVOD",
                    0u32,
                    "com.qubitman.ZergVOD",
                    "ZergVOD",
                    text,
                    Vec::<&str>::new(),
                    hints,
                    ms as i32,
                ),
            );
        });
    }

    impl Drop for NativeTray {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.notify.notify_all();
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }

    fn run_sni_tray(
        state: Arc<Mutex<LinuxTrayState>>,
        notify: Arc<Condvar>,
        stop: Arc<AtomicBool>,
    ) {
        let service_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn: Connection = match Builder::session()
            .and_then(|b| b.name(service_name.as_str()))
            .and_then(|b| {
                b.serve_at(
                    "/StatusNotifierItem",
                    ZergVODStatusNotifierItem {
                        state: Arc::clone(&state),
                    },
                )
            })
            .and_then(|b| {
                b.serve_at(
                    "/MenuBar",
                    ZergVODDbusMenu {
                        state: Arc::clone(&state),
                    },
                )
            })
            .and_then(|b| b.build())
        {
            Ok(c) => c,
            Err(err) => {
                warn!(error = %err, "Linux D-Bus StatusNotifierItem session unavailable");
                return;
            }
        };

        if let Ok(watcher) = Proxy::new(
            &conn,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        ) {
            let res: Result<(), _> =
                watcher.call("RegisterStatusNotifierItem", &(service_name.as_str(),));
            match res {
                Ok(()) => {
                    info!(service = %service_name, "Registered zero-GTK Linux StatusNotifierItem tray")
                }
                Err(err) => {
                    warn!(error = %err, "StatusNotifierWatcher registration returned error")
                }
            }
        }

        // Pure event-driven Condvar wait -> 0 wakeups/sec and 0.000% CPU while idle.
        loop {
            let rev_opt = {
                let mut st = state.lock();
                while !st.dirty && !stop.load(Ordering::Acquire) {
                    notify.wait(&mut st);
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                st.dirty = false;
                Some(st.revision)
            };
            if let Some(rev) = rev_opt {
                if let Ok(iface) = conn
                    .object_server()
                    .interface::<_, ZergVODStatusNotifierItem>("/StatusNotifierItem")
                {
                    let emitter = iface.signal_emitter();
                    let _ = zbus::block_on(ZergVODStatusNotifierItem::new_icon(emitter));
                    let _ = zbus::block_on(ZergVODStatusNotifierItem::new_tool_tip(emitter));
                }
                if let Ok(menu_iface) = conn
                    .object_server()
                    .interface::<_, ZergVODDbusMenu>("/MenuBar")
                {
                    let emitter = menu_iface.signal_emitter();
                    let _ = zbus::block_on(ZergVODDbusMenu::layout_updated(emitter, rev, 0));
                }
            }
        }
    }
}
