//! The server behind the window: loopback only, and only for who knows the token.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Serialize;
use tracing::warn;

use crate::ipc::constant_time_eq;
use crate::routes::{Reply, Request, Routes};
use crate::runtime::DaemonRuntime;

const MAX_HEADER_LINES: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// For pictures of drawings, as large as the video.
const MAX_PICTURE_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_CONCURRENT_WORKERS: usize = 32;
/// Cap open-ended `Range: bytes=start-` media responses to 4 MiB so large recordings
/// never pin worker threads or hit TCP write timeouts while WebView2 pauses/buffers.
const MAX_OPEN_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

const UI_INDEX_HTML: &str = include_str!("../../../ui/index.html");
const UI_CSS: &str = include_str!("../../../ui/app.css");
/// One script. `app.js` is last, because it starts the page.
const UI_JS: &str = concat!(
    include_str!("../../../ui/base.js"),
    include_str!("../../../ui/player.js"),
    include_str!("../../../ui/draw.js"),
    include_str!("../../../ui/share.js"),
    include_str!("../../../ui/settings.js"),
    include_str!("../../../ui/app.js"),
);

/// The whole page in one piece, with the address of this server and the token for it.
pub fn assemble_embedded_html(base_url: &str, token: &str, initial_view: &str) -> String {
    let bootstrap = format!(
        "window.__ZERGVOD_API__ = {};",
        serde_json::json!({
            "baseUrl": base_url,
            "token": token,
            "initialView": initial_view,
        })
    );
    UI_INDEX_HTML
        .replace("/*__ZERGVOD_CSS__*/", UI_CSS)
        .replace("/*__ZERGVOD_BOOTSTRAP__*/", &bootstrap)
        .replace("/*__ZERGVOD_JS__*/", UI_JS)
}

/// Pure-Rust loopback-only (`127.0.0.1:0`) authenticated HTTP/1.1 + Range API server
/// powering the on-demand native UI with zero external web frameworks and 0.000% CPU when idle.
pub struct LoopbackHttpServer {
    pub port: u16,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl LoopbackHttpServer {
    pub fn start(token: String, runtime: Arc<DaemonRuntime>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop_flag);
        let active_workers = Arc::new(AtomicUsize::new(0));
        let state = Arc::new(HttpState {
            port,
            token,
            routes: Arc::new(Routes::new(runtime)),
        });

        // True event-driven blocking accept() -> 0 wakeups/sec and 0.000% CPU while idle.
        let worker = thread::Builder::new()
            .name("zergvod-http".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_c.load(Ordering::Acquire) {
                        break;
                    }
                    match incoming {
                        Ok(mut stream) => {
                            let cur = active_workers.fetch_add(1, Ordering::AcqRel);
                            if cur >= MAX_CONCURRENT_WORKERS {
                                active_workers.fetch_sub(1, Ordering::AcqRel);
                                let _ = write_json_response(
                                    &mut stream,
                                    503,
                                    None,
                                    &serde_json::json!({ "error": "server busy" }),
                                );
                                continue;
                            }
                            let st = Arc::clone(&state);
                            let aw = Arc::clone(&active_workers);
                            thread::spawn(move || {
                                let _ = handle_http_client(stream, &st);
                                aw.fetch_sub(1, Ordering::AcqRel);
                            });
                        }
                        Err(e) => {
                            if stop_c.load(Ordering::Acquire) {
                                break;
                            }
                            warn!(error = %e, "HTTP accept error");
                            thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            })?;

        Ok(Self {
            port,
            stop_flag,
            worker: Some(worker),
        })
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(100),
        );
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LoopbackHttpServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct HttpState {
    port: u16,
    token: String,
    routes: Arc<Routes>,
}

pub(crate) fn allowed_cors_origin(origin: Option<&str>) -> Option<&str> {
    let orig = origin?.trim();
    if orig == "null" {
        return Some(orig);
    }
    let (scheme, authority) = if let Some(rest) = orig.strip_prefix("http://") {
        ("http", rest)
    } else {
        let rest = orig.strip_prefix("https://")?;
        ("https", rest)
    };
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
        || authority.contains('@')
        || authority.chars().any(char::is_whitespace)
    {
        return None;
    }
    let (host, port_opt) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port) = port_opt {
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return None;
        }
    }
    let allowed = match scheme {
        "http" => matches!(host, "127.0.0.1" | "localhost" | "wry.localhost"),
        "https" => matches!(host, "wry.localhost" | "tauri.localhost"),
        _ => false,
    };
    if allowed {
        Some(orig)
    } else {
        None
    }
}

fn handle_http_client(mut stream: TcpStream, state: &HttpState) -> std::io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if read_capped_line(&mut reader, &mut req_line, 4096)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_json_response(
            &mut stream,
            400,
            None,
            &serde_json::json!({ "error": "bad request" }),
        );
    }
    let method = parts[0];
    let (path, query) = parts[1].split_once('?').unwrap_or((parts[1], ""));
    let query = parse_query(query);

    let mut content_length: usize = 0;
    let mut auth_header = String::new();
    let mut range_header: Option<String> = None;
    let mut origin_header: Option<String> = None;
    let mut header_bytes = req_line.len();

    for line_idx in 0..=MAX_HEADER_LINES {
        if line_idx == MAX_HEADER_LINES {
            return write_json_response(
                &mut stream,
                431,
                None,
                &serde_json::json!({ "error": "too many headers" }),
            );
        }
        let mut line = String::new();
        let n = read_capped_line(&mut reader, &mut line, 4096)?;
        header_bytes += n;
        if header_bytes > MAX_HEADER_BYTES {
            return write_json_response(
                &mut stream,
                431,
                None,
                &serde_json::json!({ "error": "headers too large" }),
            );
        }
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "content-length" => {
                    let parsed = val.parse::<usize>().unwrap_or(0);
                    let max = if matches!(path, "/api/share" | "/api/snapshot") {
                        MAX_PICTURE_BODY_BYTES
                    } else {
                        MAX_BODY_BYTES
                    };
                    if parsed > max {
                        return write_json_response(
                            &mut stream,
                            413,
                            None,
                            &serde_json::json!({ "error": "payload too large" }),
                        );
                    }
                    content_length = parsed;
                }
                "authorization" => auth_header = val.to_string(),
                "x-zergvod-token" => auth_header = format!("Bearer {val}"),
                "range" => range_header = Some(val.to_string()),
                "origin" => origin_header = Some(val.to_string()),
                _ => {}
            }
        }
    }

    let cors = allowed_cors_origin(origin_header.as_deref());
    if method == "OPTIONS" {
        return write_cors_preflight(&mut stream, cors);
    }

    // Authenticate via Bearer header OR `?token=...` (needed for `<video src="...">` media tags).
    let bearer_token = auth_header.strip_prefix("Bearer ").map(str::trim);
    let query_token = query.get("token").map(String::as_str);
    let provided = bearer_token.or(query_token).unwrap_or("");
    if !constant_time_eq(provided.as_bytes(), state.token.as_bytes()) {
        return write_json_response(
            &mut stream,
            401,
            cors,
            &serde_json::json!({ "error": "unauthorized" }),
        );
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    if matches!(path, "/" | "/index.html") {
        let view = match query.get("view").map(String::as_str) {
            Some("settings") => "settings",
            _ => "library",
        };
        let base_url = format!("http://127.0.0.1:{}", state.port);
        let html = assemble_embedded_html(&base_url, &state.token, view);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            html.len()
        );
        stream.write_all(header.as_bytes())?;
        stream.write_all(html.as_bytes())?;
        return stream.flush();
    }
    let request = Request {
        method,
        path,
        query,
        body,
    };
    match state.routes.answer(&request) {
        Ok(Reply::Json(value)) => write_json_response(&mut stream, 200, cors, &value),
        Ok(Reply::File(file)) => serve_media_range(
            &mut stream,
            &file,
            range_header.as_deref(),
            method == "HEAD",
            cors,
        ),
        Err(err) => write_json_response(
            &mut stream,
            err.status,
            cors,
            &serde_json::json!({ "error": err.text }),
        ),
    }
}

fn read_capped_line<R: BufRead>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    let mut buf = Vec::with_capacity(128);
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = (pos + 1).min(max_bytes.saturating_sub(total));
            buf.extend_from_slice(&available[..take]);
            reader.consume(pos + 1);
            total += take;
            break;
        }
        let take = available.len().min(max_bytes.saturating_sub(total));
        buf.extend_from_slice(&available[..take]);
        let avail_len = available.len();
        reader.consume(avail_len);
        total += take;
        if total >= max_bytes {
            break;
        }
    }
    *out = String::from_utf8_lossy(&buf).into_owned();
    Ok(total)
}

fn cors_header_line(cors: Option<&str>) -> String {
    match cors {
        Some(origin) => format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"),
        None => String::new(),
    }
}

fn serve_media_range(
    stream: &mut TcpStream,
    path: &Path,
    range_header: Option<&str>,
    head_only: bool,
    cors: Option<&str>,
) -> std::io::Result<()> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => {
            return write_json_response(
                stream,
                404,
                cors,
                &serde_json::json!({ "error": "not found" }),
            );
        }
    };
    let total_len = file.metadata()?.len();
    let content_type = match path.extension().and_then(|e| e.to_str()) {
        Some("gif") => "image/gif",
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("m4a") => "audio/mp4",
        _ => "video/mp4",
    };
    let cors_hdr = cors_header_line(cors);

    if let Some(rh) = range_header.and_then(|r| r.strip_prefix("bytes=")) {
        let first_spec = rh.split(',').next().unwrap_or("").trim();
        if let Some((start_s, end_s)) = first_spec.split_once('-') {
            let start_s = start_s.trim();
            let end_s = end_s.trim();
            let parsed_range: Option<(u64, u64)> = if total_len == 0 {
                None
            } else if start_s.is_empty() {
                // Suffix byte range: `bytes=-N` -> last N bytes.
                end_s.parse::<u64>().ok().and_then(|suffix| {
                    if suffix == 0 {
                        None
                    } else {
                        let start = total_len.saturating_sub(suffix);
                        Some((start, total_len - 1))
                    }
                })
            } else if end_s.is_empty() {
                start_s.parse::<u64>().ok().and_then(|start| {
                    if start < total_len {
                        let max_end = start
                            .saturating_add(MAX_OPEN_RANGE_CHUNK_BYTES.saturating_sub(1))
                            .min(total_len - 1);
                        Some((start, max_end))
                    } else {
                        None
                    }
                })
            } else {
                match (start_s.parse::<u64>(), end_s.parse::<u64>()) {
                    (Ok(start), Ok(end)) if start <= end && start < total_len => {
                        Some((start, end.min(total_len - 1)))
                    }
                    _ => None,
                }
            };

            if let Some((start, end)) = parsed_range {
                let chunk_len = (end - start) + 1;
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total_len}\r\nContent-Length: {chunk_len}\r\n{cors_hdr}Connection: close\r\n\r\n"
                );
                stream.write_all(header.as_bytes())?;
                if !head_only {
                    file.seek(SeekFrom::Start(start))?;
                    copy_exact_bytes(&mut file, stream, chunk_len)?;
                }
                stream.flush()?;
                return Ok(());
            } else {
                let header = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total_len}\r\nContent-Length: 0\r\n{cors_hdr}Connection: close\r\n\r\n"
                );
                stream.write_all(header.as_bytes())?;
                stream.flush()?;
                return Ok(());
            }
        }
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {total_len}\r\n{cors_hdr}Connection: close\r\n\r\n"
    );
    stream.write_all(header.as_bytes())?;
    if !head_only {
        copy_exact_bytes(&mut file, stream, total_len)?;
    }
    stream.flush()?;
    Ok(())
}

fn copy_exact_bytes<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    mut remaining: u64,
) -> std::io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let take = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..take])?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

fn write_cors_preflight(stream: &mut TcpStream, cors: Option<&str>) -> std::io::Result<()> {
    let cors_hdr = cors_header_line(cors);
    let resp = format!(
        "HTTP/1.1 204 No Content\r\n{cors_hdr}Access-Control-Allow-Methods: GET, HEAD, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Authorization, Content-Type, X-ZergVOD-Token, Range\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn write_json_response<T: Serialize>(
    stream: &mut TcpStream,
    status: u16,
    cors: Option<&str>,
    body: &T,
) -> std::io::Result<()> {
    let json = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let cors_hdr = cors_header_line(cors);
    let hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cors_hdr}Connection: close\r\n\r\n",
        json.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(&json)?;
    stream.flush()
}

pub(crate) fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_string(), percent_decode(value)))
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Paths;
    use tempfile::tempdir;

    fn http_get(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect http");
        s.write_all(req.as_bytes()).expect("write req");
        let mut resp = Vec::new();
        let _ = s.read_to_end(&mut resp);
        String::from_utf8_lossy(&resp).into_owned()
    }

    #[test]
    fn only_the_window_gets_answers_and_media_comes_in_parts() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("Clips")).expect("folder");
        let video = dir.path().join("Clips").join("demo.mp4");
        std::fs::write(&video, [7u8; 40]).expect("write");
        let id = crate::library::id_of(dir.path(), &video).expect("id");
        let cfg = zergvod_core::AppConfig {
            instant_replay_enabled: false,
            ..Default::default()
        };
        let runtime = Arc::new(DaemonRuntime::new(cfg, Paths::below(dir.path())));
        let server = LoopbackHttpServer::start("secret-tok".into(), runtime).expect("start");
        let ask = |line: &str, headers: &str| {
            let request = format!("{line} HTTP/1.1\r\nHost: 127.0.0.1\r\n{headers}\r\n");
            http_get(server.port, &request)
        };

        let stranger = ask("GET /api/list", "Origin: https://evil.example\r\n");
        assert!(stranger.starts_with("HTTP/1.1 401"));
        assert!(!stranger.contains("Access-Control-Allow-Origin"));
        assert!(ask("GET /", "").starts_with("HTTP/1.1 401"));
        let known = ask(
            "GET /api/list",
            "Origin: http://127.0.0.1\r\nAuthorization: Bearer secret-tok\r\n",
        );
        assert!(known.starts_with("HTTP/1.1 200"));
        assert!(known.contains("Access-Control-Allow-Origin: http://127.0.0.1"));

        let media = |method: &str, range: &str| {
            ask(&format!("{method} /media?id={id}&token=secret-tok"), range)
        };
        let first = media("GET", "Range: bytes=0-15\r\n");
        assert!(first.starts_with("HTTP/1.1 206 Partial Content"));
        assert!(first.contains("Content-Length: 16"));
        let last = media("GET", "Range: bytes=-8\r\n");
        assert!(last.contains("Content-Range: bytes 32-39/40"));
        let beyond = media("GET", "Range: bytes=999-1000\r\n");
        assert!(beyond.starts_with("HTTP/1.1 416 Range Not Satisfiable"));
        assert!(media("HEAD", "").starts_with("HTTP/1.1 200 OK"));

        let page = ask("GET /?token=secret-tok&view=settings", "");
        assert!(page.starts_with("HTTP/1.1 200 OK"));
        assert!(page.contains("text/html; charset=utf-8"));
        assert!(page.contains(&format!("http://127.0.0.1:{}", server.port)));
        let huge = ask(
            "POST /api/meta?token=secret-tok",
            "Content-Length: 99999999\r\n",
        );
        assert!(huge.starts_with("HTTP/1.1 413"));
    }

    #[test]
    fn cors_origin_parser_rejects_prefix_spoofing_and_accepts_strict_loopback() {
        assert_eq!(allowed_cors_origin(Some("null")), Some("null"));
        assert_eq!(
            allowed_cors_origin(Some("http://127.0.0.1")),
            Some("http://127.0.0.1")
        );
        assert_eq!(
            allowed_cors_origin(Some("http://127.0.0.1:45678")),
            Some("http://127.0.0.1:45678")
        );
        assert_eq!(
            allowed_cors_origin(Some("http://localhost:3000")),
            Some("http://localhost:3000")
        );
        assert_eq!(
            allowed_cors_origin(Some("https://wry.localhost")),
            Some("https://wry.localhost")
        );
        assert_eq!(
            allowed_cors_origin(Some("https://tauri.localhost")),
            Some("https://tauri.localhost")
        );

        // Must strictly reject prefix bypass / userinfo / path / evil subdomains!
        assert_eq!(allowed_cors_origin(Some("http://localhost.evil.com")), None);
        assert_eq!(
            allowed_cors_origin(Some("http://127.0.0.1.attacker.com")),
            None
        );
        assert_eq!(
            allowed_cors_origin(Some("http://127.0.0.1.attacker.com:8080")),
            None
        );
        assert_eq!(
            allowed_cors_origin(Some("http://localhost:80@evil.com")),
            None
        );
        assert_eq!(allowed_cors_origin(Some("http://localhost/evil")), None);
        assert_eq!(allowed_cors_origin(Some("https://127.0.0.1")), None);
        assert_eq!(allowed_cors_origin(Some("http://127.0.0.1:99999")), None);
    }
}
