//! ZergVOD's mark for the tray: two crossed swords and a lens. The centre of the lens shows the
//! state.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayVisualState {
    #[default]
    Idle,
    Armed,
    Recording,
}

/// The picture for a state on a dark or light taskbar, in the size that fits `pixels` best.
#[cfg(not(target_os = "linux"))]
pub fn tray_png_bytes(state: TrayVisualState, light_taskbar: bool, pixels: i32) -> &'static [u8] {
    macro_rules! sizes {
        ($name:literal) => {
            [
                include_bytes!(concat!(
                    "../../../assets/icons/png/zergvod-tray-",
                    $name,
                    "-16.png"
                )),
                include_bytes!(concat!(
                    "../../../assets/icons/png/zergvod-tray-",
                    $name,
                    "-20.png"
                )),
                include_bytes!(concat!(
                    "../../../assets/icons/png/zergvod-tray-",
                    $name,
                    "-24.png"
                )),
                include_bytes!(concat!(
                    "../../../assets/icons/png/zergvod-tray-",
                    $name,
                    "-32.png"
                )),
            ]
        };
    }
    let pictures: [&[u8]; 4] = match (state, light_taskbar) {
        (TrayVisualState::Idle, false) => sizes!("idle"),
        (TrayVisualState::Armed, false) => sizes!("armed"),
        (TrayVisualState::Recording, false) => sizes!("rec"),
        (TrayVisualState::Idle, true) => sizes!("idle-light"),
        (TrayVisualState::Armed, true) => sizes!("armed-light"),
        (TrayVisualState::Recording, true) => sizes!("rec-light"),
    };
    pictures[match pixels {
        ..=16 => 0,
        17..=20 => 1,
        21..=24 => 2,
        _ => 3,
    }]
}

/// 32 x 32 pixels as alpha, red, green, blue, the form the Linux trays take.
#[cfg(target_os = "linux")]
pub fn tray_argb_bytes(state: TrayVisualState) -> &'static [u8] {
    match state {
        TrayVisualState::Idle => {
            include_bytes!("../../../assets/icons/png/zergvod-tray-idle-32.argb")
        }
        TrayVisualState::Armed => {
            include_bytes!("../../../assets/icons/png/zergvod-tray-armed-32.argb")
        }
        TrayVisualState::Recording => {
            include_bytes!("../../../assets/icons/png/zergvod-tray-rec-32.argb")
        }
    }
}

#[cfg(target_os = "windows")]
pub mod win {
    use std::ffi::c_void;

    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, HICON, LR_DEFAULTCOLOR, SM_CXSMICON,
    };

    use super::{tray_png_bytes, TrayVisualState};

    fn user_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
        let mut data = 0u32;
        let mut len = size_of::<u32>() as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some((&mut data as *mut u32).cast::<c_void>()),
                Some(&mut len),
            )
        };
        read.is_ok().then_some(data)
    }

    fn is_windows_light_taskbar() -> bool {
        let key = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        user_dword(key, w!("SystemUsesLightTheme")).is_some_and(|v| v != 0)
    }

    /// The accent colour of the user as `#rrggbb`.
    pub fn accent() -> String {
        let key = w!("SOFTWARE\\Microsoft\\Windows\\DWM");
        let abgr = user_dword(key, w!("AccentColor")).unwrap_or(0xFFC0_6700);
        let [r, g, b, _] = abgr.to_le_bytes();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn create_tray_hicon(state: TrayVisualState) -> Option<HICON> {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let png = tray_png_bytes(state, is_windows_light_taskbar(), size);
        unsafe {
            CreateIconFromResourceEx(png, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).ok()
        }
    }
}
