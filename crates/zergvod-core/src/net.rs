//! A small HTTPS client that runs the system `curl`, as the updater does. Addresses, headers and
//! bodies never appear on the command line: a webhook address is a password. The address goes to
//! curl on standard input, a body through a private file that is removed again.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USER_AGENT: &str = concat!("ZergVOD/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// No message holds the address.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("only https addresses are allowed")]
    NotHttps,
    #[error("the answer is larger than {0} bytes")]
    TooLarge(u64),
    #[error("{0}")]
    Curl(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub timeout: Duration,
    pub max_bytes: u64,
}

/// A file sent as `files[0]` of a multipart body.
#[derive(Debug, Clone, Copy)]
pub struct Attachment<'a> {
    pub path: &'a Path,
    pub file_name: &'a str,
    pub content_type: &'a str,
}

pub fn https_get(url: &str, limits: Limits) -> Result<HttpResponse, NetError> {
    run(url, limits, None)
}

/// `multipart/form-data` with a `payload_json` part and at most one file, the form Discord takes.
pub fn https_post_multipart(
    url: &str,
    payload_json: &str,
    file: Option<Attachment<'_>>,
    limits: Limits,
) -> Result<HttpResponse, NetError> {
    let boundary = format!("zergvod{}", unique());
    let bytes = multipart(&boundary, payload_json, file)?;
    let body = TempBody::create(&bytes)?;
    let content_type = format!("multipart/form-data; boundary={boundary}");
    run(url, limits, Some((&content_type, &body)))
}

fn multipart(
    boundary: &str,
    payload_json: &str,
    file: Option<Attachment<'_>>,
) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
         Content-Type: application/json\r\n\r\n{payload_json}\r\n"
    )?;
    if let Some(file) = file {
        let name = file.file_name.replace(['"', '\r', '\n'], "");
        write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; \
             filename=\"{name}\"\r\nContent-Type: {}\r\n\r\n",
            file.content_type
        )?;
        fs::File::open(file.path)?.read_to_end(&mut body)?;
        body.extend_from_slice(b"\r\n");
    }
    write!(body, "--{boundary}--\r\n")?;
    Ok(body)
}

/// A value no other request of this or another process uses.
fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos:x}-{next}", std::process::id())
}

/// A request body in a file only this user can read, gone when dropped.
struct TempBody {
    path: PathBuf,
}

impl TempBody {
    fn create(bytes: &[u8]) -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("zergvod-body-{}", unique()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let body = Self { path };
        file.write_all(bytes)?;
        Ok(body)
    }

    fn file_name(&self) -> OsString {
        self.path.file_name().unwrap_or_default().to_os_string()
    }
}

impl Drop for TempBody {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.path) {
            tracing::warn!("could not remove a request body: {e}");
        }
    }
}

fn curl_binary() -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let system = PathBuf::from(root).join("System32").join("curl.exe");
        if system.exists() {
            return system;
        }
    }
    PathBuf::from("curl")
}

/// A value inside quotes in a curl config file.
fn quoted(value: &str) -> String {
    let safe: String = value.chars().filter(|c| !c.is_control()).collect();
    format!("\"{}\"", safe.replace('\\', "\\\\").replace('"', "\\\""))
}

fn config_text(url: &str, limits: Limits, body: Option<(&str, &TempBody)>) -> String {
    let mut lines = vec![
        format!("url = {}", quoted(url)),
        format!(
            "user-agent = {}\nmax-time = {}\nmax-filesize = {}",
            quoted(USER_AGENT),
            limits.timeout.as_secs().max(1),
            limits.max_bytes
        ),
        "write-out = \"\\n%{http_code}\"".to_string(),
    ];
    match body {
        Some((content_type, body)) => {
            lines.push(format!(
                "header = {}",
                quoted(&format!("Content-Type: {content_type}"))
            ));
            // Only the name: curl runs inside the temporary folder, because Windows curl cannot
            // open a path with letters outside the ANSI code page.
            let name = body.file_name();
            lines.push(format!(
                "data-binary = {}",
                quoted(&format!("@{}", name.to_string_lossy()))
            ));
        }
        None => lines.push("location\ncompressed".to_string()),
    }
    lines.join("\n") + "\n"
}

fn run(
    url: &str,
    limits: Limits,
    body: Option<(&str, &TempBody)>,
) -> Result<HttpResponse, NetError> {
    if !url.starts_with("https://") {
        return Err(NetError::NotHttps);
    }
    let mut command = Command::new(curl_binary());
    // `-q` comes first, so that a `.curlrc` of the user changes nothing.
    command.args(["-q", "--proto", "=https", "--proto-redir", "=https"]);
    command.args(["--tlsv1.2", "-sS", "--config", "-"]);
    command.current_dir(std::env::temp_dir());
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    let config = config_text(url, limits, body);
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(config.as_bytes()));

    // Room for the status line behind the body.
    let mut out = Vec::new();
    let read = child.stdout.take().map_or(Ok(0), |stdout| {
        stdout.take(limits.max_bytes + 5).read_to_end(&mut out)
    });
    if out.len() as u64 > limits.max_bytes + 4 {
        // Already gone if this fails.
        let _ = child.kill();
        let _ = child.wait();
        return Err(NetError::TooLarge(limits.max_bytes));
    }
    let done = child.wait_with_output()?;
    written?;
    read?;
    match done.status.code() {
        Some(0) => parse_output(out).ok_or_else(|| NetError::Curl("curl gave no status".into())),
        Some(63) => Err(NetError::TooLarge(limits.max_bytes)),
        _ => {
            let text = String::from_utf8_lossy(&done.stderr).replace(url, "<address>");
            Err(NetError::Curl(text.trim().to_string()))
        }
    }
}

/// Splits the body from the status code that `write-out` puts behind it.
fn parse_output(mut out: Vec<u8>) -> Option<HttpResponse> {
    let split = out.iter().rposition(|&b| b == b'\n')?;
    let status = std::str::from_utf8(&out[split + 1..]).ok()?.parse().ok()?;
    out.truncate(split);
    Some(HttpResponse { status, body: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        timeout: Duration::from_secs(5),
        max_bytes: 1024,
    };

    #[test]
    fn refuses_plain_http_before_running_anything() {
        for url in ["http://example.com", "file:///etc/passwd", "example.com"] {
            assert!(matches!(https_get(url, LIMITS), Err(NetError::NotHttps)));
        }
    }

    #[test]
    fn address_and_body_name_are_quoted_in_the_config() {
        let body = TempBody::create(b"{}").expect("temp file");
        let text = config_text(
            "https://example.com/a\"b\\c\n",
            LIMITS,
            Some(("application/json", &body)),
        );
        assert!(text.starts_with("url = \"https://example.com/a\\\"b\\\\c\"\n"));
        assert!(text.contains("data-binary = \"@zergvod-body-"));
        assert!(text.contains("header = \"Content-Type: application/json\""));
        assert!(!text.contains("location"), "a post follows no redirects");
        let path = body.path.clone();
        assert!(path.exists());
        drop(body);
        assert!(!path.exists());
    }

    #[test]
    fn multipart_is_what_version_4_sent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let clip = dir.path().join("clip.mp4");
        fs::write(&clip, b"FAKE").expect("clip");
        let file = Attachment {
            path: &clip,
            file_name: "clip.mp4",
            content_type: "video/mp4",
        };
        let body = multipart("B", "{\"a\":1}", Some(file)).expect("body");
        assert_eq!(
            String::from_utf8_lossy(&body),
            "--B\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
             Content-Type: application/json\r\n\r\n{\"a\":1}\r\n--B\r\n\
             Content-Disposition: form-data; name=\"files[0]\"; filename=\"clip.mp4\"\r\n\
             Content-Type: video/mp4\r\n\r\nFAKE\r\n--B--\r\n"
        );
    }

    #[test]
    fn reads_status_and_body() {
        let response = parse_output(b"line\nmore\n404".to_vec()).expect("status");
        assert_eq!(
            (response.status, &response.body[..]),
            (404, &b"line\nmore"[..])
        );
        assert_eq!(parse_output(b"nothing".to_vec()), None);
    }

    /// Nothing listens on the port, so curl reads the config and the body and fails to connect.
    #[test]
    fn a_failed_post_says_nothing_about_the_address() {
        let url = "https://127.0.0.1:1/api/webhooks/1/secret-token";
        let error = https_post_multipart(url, "{}", None, LIMITS).expect_err("no server");
        let text = error.to_string();
        assert!(matches!(error, NetError::Curl(_)), "{text}");
        assert!(text.contains("(7)"), "could not connect: {text}");
        assert!(!text.contains("secret-token"), "{text}");
    }
}
