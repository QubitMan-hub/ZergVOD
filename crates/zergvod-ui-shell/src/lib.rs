//! ZergVOD's window: the browser part of the operating system (`tao` + `wry`) with the page that the
//! running ZergVOD serves. A process of its own, so a closed window takes no memory.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::time::Duration;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Fullscreen, Icon, Theme, WindowBuilder};
use wry::{WebContext, WebViewBuilder};
use zergvod_core::default_local_data_dir;
pub use zergvod_daemon::http::assemble_embedded_html;
use zergvod_daemon::instance::{
    clear_ui_window_hwnd, focus_existing_ui_window, register_ui_window_hwnd, show_message,
    InstanceLock, WINDOW,
};
use zergvod_daemon::ipc::{default_ipc_discovery_path, DaemonEndpointInfo};
use zergvod_daemon::runner::{run_daemon_serve, show_in_open_window};

#[cfg(target_os = "windows")]
pub mod setup;

/// Opens the window, or shows the open one. Starts ZergVOD if it does not run yet.
pub fn run_ui_window(initial_view: &str) -> ExitCode {
    let mut only_one = InstanceLock::try_acquire(WINDOW);
    if only_one.is_none() {
        let _ = focus_existing_ui_window();
        show_in_open_window(initial_view == "settings");
        return ExitCode::SUCCESS;
    }
    let Some((http_port, token)) = discover_running_daemon_http() else {
        // It opens a window once it is ready.
        only_one.take();
        return run_daemon_serve(true);
    };

    let app_url = format!("http://127.0.0.1:{http_port}/?token={token}&view={initial_view}");

    // Carries what the page asks of its window.
    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let page = event_loop.create_proxy();
    let wb = WindowBuilder::new()
        .with_title("ZergVOD")
        .with_inner_size(LogicalSize::new(1180.0, 760.0))
        .with_min_inner_size(LogicalSize::new(780.0, 520.0))
        .with_window_icon(window_icon())
        .with_theme(Some(Theme::Dark))
        // Shown once the page is there, so nothing flashes.
        .with_visible(false);

    let window = match wb.build(&event_loop) {
        Ok(w) => w,
        Err(err) => {
            show_message("ZergVOD cannot open its window", &err.to_string());
            return ExitCode::FAILURE;
        }
    };

    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowExtWindows;
        register_ui_window_hwnd(window.hwnd() as usize);
        paint_title_bar(window.hwnd());
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = register_ui_window_hwnd;
    }

    // Without this, WebView2 puts its folder next to the program.
    let webview_data_dir = default_local_data_dir().join("WebView2");
    let _ = fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));

    let builder = WebViewBuilder::with_web_context(&mut web_context)
        .with_background_color((0x16, 0x16, 0x16, 255))
        .with_devtools(cfg!(debug_assertions))
        .with_drag_drop_handler(|_| true) // A dropped file must not replace the page.
        .with_ipc_handler(move |message| {
            let _ = page.send_event(message.into_body());
        })
        .with_url(&app_url);
    #[cfg(not(target_os = "linux"))]
    let webview_res = builder.build(&window);
    // A plain window handle only works on X11, the GTK container also works on Wayland.
    #[cfg(target_os = "linux")]
    let webview_res = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(container) => builder.build_gtk(container),
            None => builder.build(&window),
        }
    };

    let webview = match webview_res {
        Ok(wv) => wv,
        Err(err) => {
            let help = if cfg!(target_os = "windows") {
                "ZergVOD needs WebView2 from Microsoft. Open ZergVOD.exe again to install it."
            } else {
                "ZergVOD needs WebKit (package libwebkit2gtk-4.1). Install it and start ZergVOD again."
            };
            show_message(
                "ZergVOD cannot open its window",
                &format!("{err}\n\n{help}"),
            );
            return ExitCode::FAILURE;
        }
    };

    window.set_visible(true);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::UserEvent(message) = &event {
            if message == "focus" {
                window.set_focus();
            } else if !cfg!(target_os = "macos") {
                // On its own, a WebView only fills its window. macOS does this part itself.
                let on = message == "fullscreen";
                window.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::Resized(_),
            ..
        } = &event
        {
            // On its own, the page of a minimized window goes on as if it were on screen.
            if cfg!(target_os = "windows") {
                let _ = webview.set_visible(!window.is_minimized());
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
        // The event loop ends the process itself, so nothing after this would run.
        if let Event::LoopDestroyed = event {
            clear_ui_window_hwnd();
            only_one.take();
        }
    });
}

/// The server of the running ZergVOD. It gets a second to answer, because a virus scanner can hold it
/// up at the start.
pub fn discover_running_daemon_http() -> Option<(u16, String)> {
    let raw = fs::read_to_string(default_ipc_discovery_path()).ok()?;
    let info: DaemonEndpointInfo = serde_json::from_str(&raw).ok()?;
    if info.http_port == 0 || info.token.is_empty() {
        return None;
    }
    let backoffs_ms = [0u64, 150, 350, 500];
    for delay_ms in backoffs_ms {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        if probe_http_health(info.http_port, &info.token) {
            return Some((info.http_port, info.token));
        }
    }
    None
}

fn probe_http_health(port: u16, token: &str) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(350)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(450)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(350)));
    let req = format!(
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 32];
    match stream.read(&mut buf) {
        Ok(n) if n > 0 => std::str::from_utf8(&buf[..n])
            .map(|s| s.starts_with("HTTP/1.1 200"))
            .unwrap_or(false),
        _ => false,
    }
}

/// The title bar in the colour of the page. Windows 10 cannot do that and keeps its own dark one.
#[cfg(target_os = "windows")]
fn paint_title_bar(hwnd: isize) {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR};
    let color = COLORREF(0x001D_1D1D);
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as *mut _),
            DWMWA_CAPTION_COLOR,
            (&raw const color).cast(),
            size_of::<COLORREF>() as u32,
        )
    };
}

/// ZergVOD's mark, for the title bar and the taskbar.
fn window_icon() -> Option<Icon> {
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::IconExtWindows;
        // The icon of `ZergVOD.exe`, in the size that fits.
        Icon::from_resource(1, None).ok()
    }
    #[cfg(target_os = "linux")]
    {
        use zergvod_daemon::icons::{tray_argb_bytes, TrayVisualState};
        let argb = tray_argb_bytes(TrayVisualState::Idle);
        let rgba = argb.as_chunks::<4>().0.iter();
        let rgba = rgba.flat_map(|&[a, r, g, b]| [r, g, b, a]).collect();
        Icon::from_rgba(rgba, 32, 32).ok()
    }
    #[cfg(target_os = "macos")]
    {
        None
    }
}

/// What the page has to be: complete, on its own, and written the way ZergVOD writes.
pub fn assert_ui_invariants(html: &str) {
    assert!(
        !html.contains("/*__ZERGVOD_"),
        "A part of the page is missing"
    );
    for color in ["#161616", "#1d1d1d", "#4cc2ff", "#57cd80", "#ff7070"] {
        assert!(html.contains(color), "The page lost its colour {color}");
    }
    /// Pictures of items, and pages that open in the browser.
    const LINKS: [&str; 4] = [
        "https://render.albiononline.com/v1/item/",
        "https://albiononline.com/killboard/battles/",
        "https://github.com/QubitMan-hub/ZergVOD",
        "https://discord.com/api/webhooks/...",
    ];
    for (at, _) in html.match_indices("https://") {
        let known = LINKS.iter().any(|link| html[at..].starts_with(link));
        let link: String = html[at..].chars().take(60).collect();
        assert!(known, "The page must not need {link}");
    }
    for forbidden in ['\u{2013}', '\u{2014}', '←', '→', '★', '▾', '▸'] {
        assert!(!html.contains(forbidden), "No {forbidden} in the page");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_complete_and_needs_nothing_from_outside() {
        let html = assemble_embedded_html("http://127.0.0.1:45678", "tok", "library");
        assert_ui_invariants(&html);
        for needed in [
            "::selection",
            ":focus-visible",
            "prefers-reduced-motion",
            "tabular-nums",
            r#""token":"tok""#,
        ] {
            assert!(html.contains(needed), "{needed} is missing");
        }
    }
}
