//! The small pill that shows the recording time and answers hotkeys. It is a window of its own: it
//! never touches the game, takes no clicks or focus, and Windows keeps it out of captures.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudDot {
    Red,
    Green,
    Gold,
    Amber,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudMode {
    Hidden,
    Recording {
        elapsed_secs: u64,
    },
    /// A short message. Afterwards the pill shows what it showed before.
    Flash {
        text: String,
        dot: HudDot,
        ms: u32,
    },
}

/// `4:05`, and from an hour on `1:04:05`.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3_600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(target_os = "windows")]
pub mod win {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, OnceLock};
    use std::thread::{self, JoinHandle};

    use parking_lot::Mutex;
    use tracing::warn;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse,
        EndPaint, FillRect, GetDC, GetMonitorInfoW, GetTextExtentPoint32W, InvalidateRect,
        MonitorFromWindow, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor,
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_END_ELLIPSIS,
        DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_SEMIBOLD, HFONT,
        MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID,
        TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
        GetMessageW, IsWindowVisible, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
        SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
        TranslateMessage, HWND_TOPMOST, LWA_ALPHA, MSG, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
        WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_POPUP,
    };

    use zergvod_core::HudPosition;

    use super::{HudDot, HudMode};

    const WM_HUD_UPDATE: u32 = WM_APP + 10;
    const TIMER_TOAST_DISMISS: usize = 1;

    // 0x00BBGGRR
    const BACKGROUND: COLORREF = COLORREF(0x0018_1210);
    const TEXT: COLORREF = COLORREF(0x00F8_F4F2);
    /// Of 255: how much of the game shows through.
    const OPACITY: u8 = 212;

    /// The size on a 100% display. Wider when a message needs more room.
    const MIN_PILL_WIDTH: i32 = 64;
    const PILL_HEIGHT: i32 = 24;
    const MAX_PILL_WIDTH: i32 = 560;
    const EDGE_GAP: i32 = 12;
    const TOP_GAP: i32 = 8;
    const DOT: i32 = 7;
    const DOT_LEFT: i32 = 9;
    const TEXT_LEFT: i32 = 22;
    const TEXT_RIGHT_PAD: i32 = 10;

    /// Design pixels to screen pixels at the display's scale.
    fn px(design: i32, dpi: u32) -> i32 {
        design * dpi as i32 / 96
    }

    pub(super) fn pill_width(text_width: i32, dpi: u32) -> i32 {
        (px(TEXT_LEFT + TEXT_RIGHT_PAD, dpi) + text_width)
            .clamp(px(MIN_PILL_WIDTH, dpi), px(MAX_PILL_WIDTH, dpi))
    }

    fn pill_font(dpi: u32) -> HFONT {
        let font_face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        unsafe {
            CreateFontW(
                px(-12, dpi),
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(font_face.as_ptr()),
            )
        }
    }

    fn colour(dot: HudDot) -> COLORREF {
        COLORREF(match dot {
            HudDot::Red => 0x0048_48EE,
            HudDot::Green => 0x0076_CC3E,
            HudDot::Gold => 0x004E_B8E8,
            HudDot::Amber => 0x0024_9EF2,
        })
    }

    /// The dot colour, a third of it over the background.
    fn border(dot: COLORREF) -> COLORREF {
        let mix = |shift: u32| {
            let part = |c: COLORREF| (c.0 >> shift) & 0xFF;
            ((part(dot) + 2 * part(BACKGROUND)) / 3) << shift
        };
        COLORREF(mix(0) | mix(8) | mix(16))
    }

    fn dot_and_label(mode: HudMode) -> (COLORREF, String) {
        match mode {
            HudMode::Hidden => (colour(HudDot::Red), String::new()),
            HudMode::Recording { elapsed_secs } => {
                (colour(HudDot::Red), super::clock(elapsed_secs))
            }
            HudMode::Flash { text, dot, .. } => (colour(dot), text),
        }
    }

    /// Sizes the pill for its text and puts it where the user wants it. It appears on the display
    /// the user works on, and stays there while it is visible.
    fn place_pill(hwnd: HWND, label: &str) {
        unsafe {
            let near = if IsWindowVisible(hwnd).as_bool() {
                hwnd
            } else {
                GetForegroundWindow()
            };
            let display = MonitorFromWindow(near, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(display, &mut info);
            let area = info.rcMonitor;
            let (mut dpi, mut dpi_y) = (96, 96);
            let _ = GetDpiForMonitor(display, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let dpi = dpi.max(96);

            let mut size = SIZE::default();
            let hdc = GetDC(Some(hwnd));
            let font = pill_font(dpi);
            let old_font = SelectObject(hdc, font.into());
            let wide: Vec<u16> = label.encode_utf16().collect();
            let _ = GetTextExtentPoint32W(hdc, &wide, &mut size);
            SelectObject(hdc, old_font);
            let _ = DeleteObject(font.into());
            ReleaseDC(Some(hwnd), hdc);

            let (width, height) = (pill_width(size.cx, dpi), px(PILL_HEIGHT, dpi));
            let gap = px(EDGE_GAP, dpi);
            let position = hud_state().lock().position;
            let left = match position {
                HudPosition::TopCenter => (area.left + area.right - width) / 2,
                HudPosition::TopLeft | HudPosition::BottomLeft => area.left + gap,
                HudPosition::TopRight | HudPosition::BottomRight => area.right - gap - width,
            };
            let top = match position {
                HudPosition::BottomLeft | HudPosition::BottomRight => area.bottom - gap - height,
                _ => area.top + px(TOP_GAP, dpi),
            };
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE,
            );
        }
    }

    struct HudShared {
        current: HudMode,
        restore_after_toast: HudMode,
        position: HudPosition,
    }

    static HUD_STATE: OnceLock<Mutex<HudShared>> = OnceLock::new();
    fn hud_state() -> &'static Mutex<HudShared> {
        HUD_STATE.get_or_init(|| {
            Mutex::new(HudShared {
                current: HudMode::Hidden,
                restore_after_toast: HudMode::Hidden,
                position: HudPosition::default(),
            })
        })
    }

    pub struct FloatingHud {
        hwnd: Arc<Mutex<isize>>,
        excluded: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl FloatingHud {
        pub fn start() -> Self {
            let hwnd = Arc::new(Mutex::new(0isize));
            let excluded = Arc::new(AtomicBool::new(false));
            let hwnd_c = Arc::clone(&hwnd);
            let exc_c = Arc::clone(&excluded);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);

            let worker = thread::Builder::new()
                .name("zergvod-hud".into())
                .spawn(move || hud_thread_main(hwnd_c, exc_c, ready_tx))
                .ok();

            // Wait until HWND exists so an immediate `set_mode()` never drops due to hwnd == 0.
            let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(2));

            Self {
                hwnd,
                excluded,
                worker,
            }
        }

        pub fn set_mode(&self, mode: HudMode) {
            let should_post = {
                let mut st = hud_state().lock();
                if matches!(mode, HudMode::Flash { .. }) {
                    if !matches!(st.current, HudMode::Flash { .. }) {
                        st.restore_after_toast = st.current.clone();
                    }
                    st.current = mode;
                    true
                } else if matches!(st.current, HudMode::Flash { .. }) {
                    // A message stays for its time. This mode comes after it.
                    st.restore_after_toast = mode;
                    false
                } else {
                    st.restore_after_toast = mode.clone();
                    st.current = mode;
                    true
                }
            };
            if !should_post {
                return;
            }
            let raw = *self.hwnd.lock();
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut core::ffi::c_void)),
                        WM_HUD_UPDATE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }

        pub fn set_position(&self, position: HudPosition) {
            hud_state().lock().position = position;
        }

        pub fn is_excluded_from_capture(&self) -> bool {
            self.excluded.load(Ordering::SeqCst)
        }

        pub fn stop(&mut self) {
            let raw = *self.hwnd.lock();
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut core::ffi::c_void)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
        }
    }

    impl Drop for FloatingHud {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn hud_thread_main(
        hwnd_slot: Arc<Mutex<isize>>,
        excluded: Arc<AtomicBool>,
        ready_tx: mpsc::SyncSender<()>,
    ) {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name: Vec<u16> = "ZergVODFloatingHudPill\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(hud_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(class_name.as_ptr()),
                WS_POPUP,
                0,
                0,
                MIN_PILL_WIDTH,
                PILL_HEIGHT,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                warn!("Failed to create capture-excluded floating HUD window");
                let _ = ready_tx.send(());
                return;
            };

            // Exclude HUD pill from all screen captures immediately.
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() {
                excluded.store(true, Ordering::SeqCst);
            } else {
                warn!("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed for HUD");
            }

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), OPACITY, LWA_ALPHA);
            let pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&pref).cast(),
                std::mem::size_of_val(&pref) as u32,
            );

            *hwnd_slot.lock() = hwnd.0 as usize as isize;
            let _ = ready_tx.send(());
            let _ = PostMessageW(Some(hwnd), WM_HUD_UPDATE, WPARAM(0), LPARAM(0));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = DestroyWindow(hwnd);
            *hwnd_slot.lock() = 0;
        }
    }

    unsafe extern "system" fn hud_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HUD_UPDATE => {
                let mode = hud_state().lock().current.clone();
                let (_, label) = dot_and_label(mode.clone());
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_TOAST_DISMISS);
                    if matches!(mode, HudMode::Hidden) {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    } else {
                        if let HudMode::Flash { ms, .. } = mode {
                            let _ = SetTimer(Some(hwnd), TIMER_TOAST_DISMISS, ms, None);
                        }
                        place_pill(hwnd, &label);
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let _ = InvalidateRect(Some(hwnd), None, true);
                    }
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_TOAST_DISMISS {
                    let restore = {
                        let mut st = hud_state().lock();
                        if matches!(st.current, HudMode::Flash { .. }) {
                            st.current = st.restore_after_toast.clone();
                        }
                        st.current.clone()
                    };
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TOAST_DISMISS);
                        if matches!(restore, HudMode::Hidden) {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        } else {
                            place_pill(hwnd, &dot_and_label(restore).1);
                            let _ = InvalidateRect(Some(hwnd), None, true);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_PAINT => {
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    let mut rc = RECT::default();
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);

                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let (dot_color, label) = dot_and_label(hud_state().lock().current.clone());

                    let bg = CreateSolidBrush(BACKGROUND);
                    FillRect(hdc, &rc, bg);
                    let pen = CreatePen(PS_SOLID, 1, border(dot_color));
                    let old_pen = SelectObject(hdc, pen.into());
                    let old_brush = SelectObject(hdc, bg.into());
                    let corner = px(14, dpi);
                    let _ = RoundRect(hdc, 0, 0, rc.right, rc.bottom, corner, corner);
                    SelectObject(hdc, old_pen);
                    SelectObject(hdc, old_brush);
                    let _ = DeleteObject(pen.into());
                    let _ = DeleteObject(bg.into());

                    let dot_brush = CreateSolidBrush(dot_color);
                    let dot_pen = CreatePen(PS_SOLID, 1, dot_color);
                    let op = SelectObject(hdc, dot_pen.into());
                    let ob = SelectObject(hdc, dot_brush.into());
                    let (left, dot) = (px(DOT_LEFT, dpi), px(DOT, dpi));
                    let top = (rc.bottom - dot) / 2;
                    let _ = Ellipse(hdc, left, top, left + dot, top + dot);
                    SelectObject(hdc, op);
                    SelectObject(hdc, ob);
                    let _ = DeleteObject(dot_pen.into());
                    let _ = DeleteObject(dot_brush.into());

                    let font = pill_font(dpi);
                    let old_font = SelectObject(hdc, font.into());
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, TEXT);
                    let mut text_rc = RECT {
                        left: px(TEXT_LEFT, dpi),
                        top: 0,
                        right: rc.right - px(6, dpi),
                        bottom: rc.bottom,
                    };
                    let mut wide: Vec<u16> = label.encode_utf16().collect();
                    let text_len = wide.len();
                    if text_len > 0 {
                        // DrawTextW may read the zero behind the text.
                        wide.push(0);
                        let _ = DrawTextW(
                            hdc,
                            &mut wide[..text_len],
                            &mut text_rc,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                        );
                    }
                    SelectObject(hdc, old_font);
                    let _ = DeleteObject(font.into());

                    let _ = EndPaint(hwnd, &ps);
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
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(target_os = "macos")]
pub mod mac {
    use std::ffi::{c_char, CString};
    use std::ptr;

    use super::HudMode;

    extern "C" {
        fn zergvod_mac_hud_update(mode: u32, elapsed_secs: u64, message_utf8: *const c_char);
        fn zergvod_mac_hud_is_excluded() -> bool;
    }

    /// An `NSWindow` that macOS keeps out of captures. Always in the top right corner.
    pub struct FloatingHud;

    impl FloatingHud {
        pub fn start() -> Self {
            Self
        }

        pub fn set_mode(&self, mode: HudMode) {
            match mode {
                HudMode::Hidden => unsafe { zergvod_mac_hud_update(0, 0, ptr::null()) },
                HudMode::Recording { elapsed_secs } => unsafe {
                    zergvod_mac_hud_update(2, elapsed_secs, ptr::null())
                },
                HudMode::Flash { text, .. } => {
                    let c = CString::new(text).unwrap_or_default();
                    unsafe { zergvod_mac_hud_update(3, 0, c.as_ptr()) };
                }
            }
        }

        pub fn set_position(&self, _: zergvod_core::HudPosition) {}

        pub fn is_excluded_from_capture(&self) -> bool {
            unsafe { zergvod_mac_hud_is_excluded() }
        }
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    use super::HudMode;
    use crate::tray::linux::send_notification;

    /// Linux has no pill: a window there would end up in the recording. Messages are normal
    /// notifications of the desktop.
    pub struct FloatingHud;

    impl FloatingHud {
        pub fn start() -> Self {
            Self
        }

        pub fn set_mode(&self, mode: HudMode) {
            if let HudMode::Flash { text, ms, .. } = mode {
                send_notification(text, ms);
            }
        }

        pub fn set_position(&self, _: zergvod_core::HudPosition) {}

        pub fn is_excluded_from_capture(&self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_shows_hours_only_when_needed() {
        assert_eq!(super::clock(0), "00:00");
        assert_eq!(super::clock(605), "10:05");
        assert_eq!(super::clock(3_845), "1:04:05");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn pill_grows_with_its_text_and_the_display_scale() {
        use super::win::pill_width;
        assert_eq!(pill_width(20, 96), 64);
        assert_eq!(pill_width(200, 96), 232);
        assert_eq!(pill_width(5_000, 96), 560);
        assert_eq!(pill_width(200, 192), 264);
    }
}
