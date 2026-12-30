//! The recordings on disk: what the window lists and changes, and what has to go when space runs out.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;
use tracing::{info, warn};
use zergvod_core::legacy::{add_v4_details, V4Stores};
use zergvod_core::signature::decode_base64;
use zergvod_core::{
    atomic_write_bytes, recording_journal_path, sidecar_path_for_clip, update_sidecar, ClipKind,
    ClipSidecar, CoreError, Sha256, StorageConfig,
};
use zergvod_export::{extract_audio_track, load_or_probe_sidecar, ExportJob};

use crate::saving::free_disk_bytes;

/// Folders below the recordings folder that count toward the storage limit.
const COUNTED: [&str; 4] = ["Sessions", "Clips", "Shared", "Callouts"];
/// In this order files go when space runs out.
const CLEARED: [&str; 3] = ["Sessions", "Shared", "Clips"];
const GB: u64 = 1_000_000_000;
const MAX_THUMBS: usize = 2_000;
const MAX_TRACKS: usize = 20;

/// One line of the list in the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub kind: ClipKind,
    pub name: String,
    pub title: String,
    pub note: String,
    /// More words to find it by: opponents and weapons.
    pub tags: String,
    pub start_unix_ms: i64,
    pub dur: f64,
    pub size: u64,
    pub mt: u64,
    pub width: u32,
    pub height: u32,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub job: Option<String>,
    pub star: bool,
    pub thumb: bool,
}

/// Size and time of a video and time of its sidecar. A row is made again when they change.
type FileVersion = (u64, Option<SystemTime>, Option<SystemTime>);

/// The last result of `Library::used_bytes`.
struct Used {
    root: PathBuf,
    at: Instant,
    bytes: (u64, u64),
}

pub struct Library {
    data_dir: PathBuf,
    rows: Mutex<HashMap<PathBuf, (FileVersion, Row)>>,
    v4: OnceLock<V4Stores>,
    /// Rises with every change that the files themselves do not show.
    changes: AtomicU64,
    used: Mutex<Option<Used>>,
    /// Only one thread copies audio tracks out of a video at a time.
    copying_track: Mutex<()>,
}

impl Library {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            rows: Mutex::default(),
            v4: OnceLock::new(),
            changes: AtomicU64::new(0),
            used: Mutex::new(None),
            copying_track: Mutex::new(()),
        }
    }

    /// The window loads the list again.
    pub fn changed(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
        *self.used.lock() = None;
    }

    /// What ZergVOD knows about a video. For one from version 4 or another program this reads the
    /// file and what version 4 left next to it, once.
    pub fn sidecar(&self, video: &Path) -> Result<ClipSidecar, String> {
        let path = sidecar_path_for_clip(video);
        let mut damaged = false;
        match ClipSidecar::load(&path) {
            Ok(sidecar) => return Ok(sidecar),
            Err(CoreError::Io(err)) if err.kind() == ErrorKind::NotFound => {}
            // Held by another program for a moment. Writing a new one would lose the star.
            Err(CoreError::Io(err)) => return Err(err.to_string()),
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Damaged sidecar, kept aside");
                damaged = true;
                fs::rename(&path, path.with_extension("json.bad")).map_err(|e| e.to_string())?;
            }
        }
        let mut sidecar = load_or_probe_sidecar(video).map_err(|e| e.to_string())?;
        // It may have been starred.
        sidecar.starred = damaged;
        let v4 = self.v4.get_or_init(|| V4Stores::load(&self.data_dir));
        add_v4_details(video, &mut sidecar, v4);
        // A read-only folder can still be watched.
        if let Err(err) = sidecar.save_atomic(&path) {
            warn!(path = %path.display(), error = %err, "Cannot write the sidecar");
        }
        Ok(sidecar)
    }

    pub fn change(
        &self,
        video: &Path,
        change: impl FnOnce(&mut ClipSidecar),
    ) -> Result<ClipSidecar, String> {
        self.sidecar(video)?;
        let changed = update_sidecar(video, change).map_err(|e| format!("Cannot save this: {e}"));
        self.changed();
        changed
    }

    /// Everything the window lists, newest first.
    pub fn rows(&self, root: &Path) -> Vec<Row> {
        let videos = videos(root);
        let mut known = std::mem::take(&mut *self.rows.lock());
        let mut fresh = HashMap::with_capacity(videos.len());
        for (video, meta) in videos {
            let sidecar_time = fs::metadata(sidecar_path_for_clip(&video))
                .and_then(|m| m.modified())
                .ok();
            let version = (meta.len(), meta.modified().ok(), sidecar_time);
            let entry = match known.remove(&video) {
                Some((v, row)) if v == version && sidecar_time.is_some() => (version, row),
                _ => match self.row(root, &video, &meta) {
                    Some(row) => (version, row),
                    None => continue,
                },
            };
            fresh.insert(video, entry);
        }
        let mut rows: Vec<Row> = fresh.values().map(|(_, row)| row.clone()).collect();
        *self.rows.lock() = fresh;
        for row in &mut rows {
            row.thumb = path_of(root, &row.id)
                .and_then(|video| self.thumb_path(&video, None))
                .is_some_and(|thumb| thumb.exists());
        }
        rows.sort_by(|a, b| (b.start_unix_ms, &b.name).cmp(&(a.start_unix_ms, &a.name)));
        rows
    }

    fn row(&self, root: &Path, video: &Path, meta: &fs::Metadata) -> Option<Row> {
        let sidecar = match self.sidecar(video) {
            Ok(sidecar) => sidecar,
            Err(err) => {
                // Another program may hold the file right now, or it is no video.
                info!(path = %video.display(), error = %err, "Not listed");
                return None;
            }
        };
        let review = sidecar.review.as_ref();
        let mut seen = HashSet::new();
        let tags: Vec<&str> = review
            .iter()
            .flat_map(|r| &r.fights)
            .flat_map(|f| [&f.who, &f.me.weapon, &f.them.weapon])
            .filter(|word| !word.is_empty() && seen.insert(word.to_lowercase()))
            .map(String::as_str)
            .take(20)
            .collect();
        Some(Row {
            id: id_of(root, video)?,
            kind: sidecar.kind,
            name: video.file_stem()?.to_string_lossy().into_owned(),
            tags: tags.join(" "),
            start_unix_ms: sidecar.start_unix_ms,
            dur: sidecar.duration_ms as f64 / 1_000.0,
            size: meta.len(),
            mt: unix_ms(meta.modified().ok()),
            width: sidecar.width,
            height: sidecar.height,
            kills: review.map(|r| r.kills),
            deaths: review.map(|r| r.deaths),
            job: None,
            star: sidecar.starred,
            thumb: false,
            title: sidecar.title,
            note: sidecar.note,
        })
    }

    /// Changes whenever the list has to be loaded again.
    pub fn version(&self, root: &Path) -> String {
        let (mut count, mut mix) = (0u64, 0u64);
        for folder in ["Sessions", "Clips"] {
            for entry in fs::read_dir(root.join(folder))
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(meta) = entry.metadata() else { continue };
                let name = entry.file_name().to_string_lossy().into_owned();
                if meta.is_file() && !name.ends_with(".tmp") && !name.ends_with(".recording.json") {
                    // The file being recorded grows all the time.
                    let is_open = recording_journal_path(&entry.path()).exists();
                    count += 1;
                    if !is_open {
                        mix ^= meta.len().wrapping_add(unix_ms(meta.modified().ok()));
                    }
                }
            }
        }
        let changes = self.changes.load(Ordering::Relaxed);
        format!("{changes}.{count}.{mix:x}")
    }

    /// Moves a video and everything that belongs to it to the Recycle Bin.
    pub fn remove(&self, video: &Path) -> Result<(), String> {
        let thumb = self.thumb_path(video, None);
        recycle(video)?;
        let stem = video.file_stem().unwrap_or_default().to_string_lossy();
        // The last four are from version 4.
        for ending in [
            ".zergvod.json",
            "_review",
            ".session.json",
            ".draw.json",
            ".battles.json",
        ] {
            let path = video.with_file_name(format!("{stem}{ending}"));
            if path.exists() {
                if let Err(err) = recycle(&path) {
                    warn!(path = %path.display(), error = %err, "Left behind");
                }
            }
        }
        if let Some(thumb) = thumb {
            let _ = fs::remove_file(thumb);
        }
        self.rows.lock().remove(video);
        self.changed();
        Ok(())
    }

    /// Bytes in all folders of ours, and bytes of recordings from before version 5, which do not
    /// count towards the limit. Counted again after half a minute or a change.
    pub fn used_bytes(&self, cfg: &StorageConfig, root: &Path) -> (u64, u64) {
        const KEEP: Duration = Duration::from_secs(30);
        if let Some(last) = &*self.used.lock() {
            if last.root == root && last.at.elapsed() < KEEP {
                return last.bytes;
            }
        }
        let all: u64 = COUNTED.iter().map(|dir| bytes_in(&root.join(dir))).sum();
        let videos = CLEARED.iter().flat_map(|dir| media_in(&root.join(dir)));
        let before = videos
            .filter(|(_, meta)| is_from_before(meta, cfg.keep_before_unix_ms))
            .map(|(path, meta)| {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                meta.len() + bytes_in(&path.with_file_name(format!("{stem}_review")))
            })
            .sum();
        let bytes = (all.saturating_sub(before), before);
        *self.used.lock() = Some(Used {
            root: root.to_path_buf(),
            at: Instant::now(),
            bytes,
        });
        bytes
    }

    /// Moves old sessions to the Recycle Bin, then the oldest files until the limit holds. Starred
    /// ones, `keep` and what is from before version 5 always stay, and the latter takes no room
    /// from new recordings.
    pub fn enforce_limits(&self, cfg: &StorageConfig, root: &Path, keep: Option<&Path>) -> usize {
        clear_v4_leftovers(&root.join("Sessions"));
        let mut files: Vec<(usize, SystemTime, PathBuf, u64)> = Vec::new();
        for (order, folder) in CLEARED.iter().enumerate() {
            for (path, meta) in media_in(&root.join(folder)) {
                if is_from_before(&meta, cfg.keep_before_unix_ms) {
                    continue;
                }
                let time = meta.modified().unwrap_or(UNIX_EPOCH);
                files.push((order, time, path, meta.len()));
            }
        }
        files.sort();
        let limit = limit_bytes(cfg, root);
        let (mut used, _) = self.used_bytes(cfg, root);
        let max_age = Duration::from_secs(u64::from(cfg.session_keep_days) * 86_400);
        let now = SystemTime::now();
        let mut removed = 0;
        for (order, time, path, size) in files {
            let expired = order == 0
                && cfg.session_keep_days > 0
                && now.duration_since(time).is_ok_and(|age| age > max_age);
            if (!expired && used <= limit) || keep == Some(path.as_path()) {
                continue;
            }
            // One that cannot be read may be starred.
            let may_go = folder_name(&path) == "Shared"
                || self.sidecar(&path).is_ok_and(|sidecar| !sidecar.starred);
            if !may_go {
                continue;
            }
            match self.remove(&path) {
                Ok(()) => {
                    info!(path = %path.display(), expired, "Moved to the Recycle Bin to free space");
                    used = used.saturating_sub(size);
                    removed += 1;
                }
                Err(err) => warn!(path = %path.display(), error = %err, "Cannot free space"),
            }
        }
        removed
    }

    /// Where the small picture of a video belongs, or of the moment `at` seconds.
    pub fn thumb_path(&self, video: &Path, at: Option<f64>) -> Option<PathBuf> {
        let at = at.map_or_else(String::new, |t| format!("_{:.0}", t.max(0.0) * 10.0));
        let name = format!("{}{at}.jpg", cache_key(video)?);
        Some(self.data_dir.join("cache").join("thumbs").join(name))
    }

    pub fn save_thumb(&self, video: &Path, at: Option<f64>, jpeg: &[u8]) -> Result<(), String> {
        if !jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Err("This is not a JPEG picture".to_string());
        }
        let path = self.thumb_path(video, at).ok_or("This recording is gone")?;
        let dir = path.parent().unwrap_or(&self.data_dir);
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        keep_newest(dir, MAX_THUMBS);
        atomic_write_bytes(&path, jpeg).map_err(|e| e.to_string())
    }

    /// One audio track as a file that the window can play next to the picture.
    pub fn audio_track(&self, video: &Path, index: usize) -> Result<PathBuf, String> {
        let _one = self.copying_track.lock();
        let key = cache_key(video).ok_or("This recording is gone")?;
        let dir = self.data_dir.join("cache").join("tracks");
        let path = dir.join(format!("{key}_a{index}.m4a"));
        if !path.exists() {
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            keep_newest(&dir, MAX_TRACKS - 1);
            extract_audio_track(video, index, &path, &ExportJob::default())
                .map_err(|e| e.to_string())?;
        }
        Ok(path)
    }
}

/// A change gives a file a new time, and so does copying it to another drive, but not both.
fn is_from_before(meta: &fs::Metadata, unix_ms_limit: i64) -> bool {
    let times = [meta.modified().ok(), meta.created().ok()];
    let oldest = times.into_iter().flatten().min();
    unix_ms_limit > 0 && oldest.is_none_or(|time| (unix_ms(Some(time)) as i64) < unix_ms_limit)
}

/// The limit the user set, or a tenth of the free space, at least 20 GB.
pub fn limit_bytes(cfg: &StorageConfig, root: &Path) -> u64 {
    if cfg.limit_gb > 0 {
        return u64::from(cfg.limit_gb) * GB;
    }
    let free = free_disk_bytes(root).unwrap_or(0);
    (free / 10 / GB).max(20) * GB
}

/// Finished videos in the two folders the window shows.
fn videos(root: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let mut found = media_in(&root.join("Sessions"));
    found.extend(media_in(&root.join("Clips")));
    found.retain(|(path, _)| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
    });
    found
}

/// Videos and GIFs in `dir`, without those that are still being written.
fn media_in(dir: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let is_media = |path: &Path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_lowercase();
        (name.ends_with(".mp4") || name.ends_with(".gif"))
            && !name.ends_with(".tmp.mp4")
            && !recording_journal_path(path).exists()
    };
    entries
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .filter(|(path, meta)| meta.is_file() && is_media(path))
        .collect()
}

fn bytes_in(dir: &Path) -> u64 {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .map(|(path, meta)| {
            if meta.is_dir() {
                bytes_in(&path)
            } else {
                meta.len()
            }
        })
        .sum()
}

/// Version 4 kept the original next to a recording while it made that smaller.
fn clear_v4_leftovers(sessions: &Path) {
    const OLD: Duration = Duration::from_secs(600);
    for entry in fs::read_dir(sessions).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_backup = path.to_string_lossy().ends_with(".mp4.bak");
        let changed = entry.metadata().and_then(|meta| meta.modified());
        let is_old = changed.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > OLD));
        if !is_backup || !is_old {
            continue;
        }
        let video = path.with_extension("");
        if video.exists() {
            let _ = recycle(&path);
        } else if let Err(err) = fs::rename(&path, &video) {
            // It broke off in between, so this is the only copy.
            warn!(path = %path.display(), error = %err, "Cannot bring this recording back");
        }
    }
}

fn folder_name(file: &Path) -> String {
    let folder = file.parent().and_then(Path::file_name).unwrap_or_default();
    folder.to_string_lossy().into_owned()
}

/// Deletes the oldest files in a cache folder of ours until `count` are left.
fn keep_newest(dir: &Path, count: usize) {
    let mut files: Vec<(SystemTime, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() > count {
        files.sort();
        for (_, path) in &files[..files.len() - count] {
            let _ = fs::remove_file(path);
        }
    }
}

/// Names cached files of one state of one video.
fn cache_key(video: &Path) -> Option<String> {
    let meta = fs::metadata(video).ok()?;
    let mut hash = Sha256::new();
    // The same for both kinds of slashes.
    let path: PathBuf = video.components().collect();
    hash.update(path.to_string_lossy().to_lowercase().as_bytes());
    hash.update(&meta.len().to_le_bytes());
    hash.update(&unix_ms(meta.modified().ok()).to_le_bytes());
    let mut hex = hash.finalize_hex();
    hex.truncate(16);
    Some(hex)
}

fn unix_ms(time: Option<SystemTime>) -> u64 {
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// The name of a file for the window: its path below the recordings folder, as base64url.
pub fn id_of(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    Some(encode_base64url(parts?.join("/").as_bytes()))
}

/// The file behind an id. `None` for everything outside the recordings folder.
pub fn path_of(root: &Path, id: &str) -> Option<PathBuf> {
    let text = String::from_utf8(decode_base64(id)?).ok()?;
    let mut path = root.to_path_buf();
    for part in text.split('/') {
        let is_name = !part.is_empty()
            && part != "."
            && part != ".."
            && !part.contains(['\\', ':'])
            && !part.chars().any(char::is_control);
        if !is_name {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

fn encode_base64url(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 3);
    for chunk in data.chunks(3) {
        let bits = chunk
            .iter()
            .enumerate()
            .fold(0u32, |bits, (i, &b)| bits | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(LETTERS[(bits >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// Moves a file or folder to the Recycle Bin or trash. Nothing is ever deleted for good.
pub(crate) fn recycle(path: &Path) -> Result<(), String> {
    // The player in the window may need a moment to let go of the file.
    for wait_ms in [0, 100, 150, 200, 300] {
        thread::sleep(Duration::from_millis(wait_ms));
        if move_to_trash(path) && !path.exists() {
            return Ok(());
        }
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Err(format!(
        "Could not move {name} to the Recycle Bin. Another program may be using it."
    ))
}

#[cfg(target_os = "windows")]
fn move_to_trash(path: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    // A list of paths, ended by a second zero.
    let list: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain([0, 0])
        .collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0) as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

#[cfg(target_os = "macos")]
fn move_to_trash(path: &Path) -> bool {
    let Some(home) = std::env::var_os("HOME") else {
        return false;
    };
    let trash = PathBuf::from(home).join(".Trash");
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let free = (0..100)
        .map(|n| match n {
            0 => trash.join(&*name),
            n => trash.join(format!("{n} {name}")),
        })
        .find(|target| !target.exists());
    free.is_some_and(|target| fs::rename(path, target).is_ok())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn move_to_trash(path: &Path) -> bool {
    std::process::Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zergvod_core::{Fight, Fighter, Review};

    fn video(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        fs::write(&path, vec![0u8; 1_000]).expect("video");
        let kind = if name.starts_with("Sessions") {
            ClipKind::Session
        } else {
            ClipKind::Clip
        };
        let mut sidecar = ClipSidecar::new(
            path.file_name().expect("name").to_string_lossy(),
            1_000_000,
            10_000,
            1_920,
            1_080,
            60,
            1,
            zergvod_core::VideoCodec::H264,
            zergvod_core::CaptureModeKind::Window,
            None,
        );
        sidecar.kind = kind;
        sidecar
            .save_atomic(&sidecar_path_for_clip(&path))
            .expect("sidecar");
        path
    }

    #[test]
    fn ids_name_files_below_the_folder_only() {
        let root = Path::new("/rec");
        let file = root.join("Clips").join("Kämpfe 1.mp4");
        let id = id_of(root, &file).expect("id");
        assert!(id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)));
        assert_eq!(path_of(root, &id), Some(file));
        assert_eq!(id_of(root, Path::new("/other/a.mp4")), None);
        for bad in [
            "../a.mp4",
            "Clips/../../a",
            "/etc/passwd",
            "Clips//a",
            "a:b",
            "..\\a",
            "C:/a",
            "a\0b",
            "",
        ] {
            assert_eq!(
                path_of(root, &encode_base64url(bad.as_bytes())),
                None,
                "{bad}"
            );
        }
        assert_eq!(path_of(root, "%%%"), None);
        assert_eq!(encode_base64url(b"a"), "YQ");
    }

    #[test]
    fn rows_follow_every_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("rec");
        let library = Library::new(dir.path().join("data"));
        let session = video(&root, "Sessions/a.mp4");
        video(&root, "Clips/b.mp4");
        // Being recorded, half written, and not a video.
        let running = video(&root, "Sessions/c.mp4");
        fs::write(recording_journal_path(&running), "{}").expect("journal");
        fs::write(root.join("Clips/d.tmp.mp4"), "x").expect("file");
        fs::write(root.join("Clips/e.txt"), "x").expect("file");
        let names = |rows: &[Row]| rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&library.rows(&root)), ["b", "a"]);
        let before = library.version(&root);
        assert_eq!(library.version(&root), before);

        library
            .change(&session, |s| {
                s.title = "Hellgate".into();
                s.starred = true;
                s.review = Some(Review {
                    kills: 2,
                    fights: vec![Fight {
                        who: "Bob".into(),
                        them: Fighter {
                            weapon: "T8 Claymore".into(),
                            ..Fighter::default()
                        },
                        ..Fight::default()
                    }],
                    ..Review::default()
                });
            })
            .expect("change");
        assert_ne!(library.version(&root), before);
        let rows = library.rows(&root);
        let row = rows.iter().find(|r| r.name == "a").expect("session");
        assert_eq!((row.title.as_str(), row.star), ("Hellgate", true));
        assert_eq!((row.kills, row.deaths), (Some(2), Some(0)));
        assert_eq!(row.tags, "Bob T8 Claymore");
        assert_eq!(row.kind, ClipKind::Session);
        assert_eq!(path_of(&root, &row.id), Some(session.clone()));

        assert!(!row.thumb);
        library
            .save_thumb(&session, None, &[0xFF, 0xD8, 0xFF, 0])
            .expect("thumb");
        library
            .save_thumb(&session, None, b"<html>")
            .expect_err("no picture");
        assert!(library.rows(&root).iter().any(|r| r.name == "a" && r.thumb));
        assert_ne!(
            library.thumb_path(&session, None),
            library.thumb_path(&session, Some(1.25))
        );
        let cfg = StorageConfig::default();
        assert_eq!(library.used_bytes(&cfg, &root), (bytes_in(&root), 0));
    }

    #[test]
    fn a_locked_or_damaged_sidecar_never_loses_a_star() {
        let dir = tempfile::tempdir().expect("tempdir");
        let clip = dir.path().join("a.mp4");
        fs::write(&clip, "x").expect("video");
        let path = sidecar_path_for_clip(&clip);
        let library = Library::new(dir.path().join("data"));

        // A folder in its place cannot be read either, like a locked file.
        fs::create_dir(&path).expect("folder");
        library.sidecar(&clip).expect_err("locked");
        assert!(path.is_dir());
        fs::remove_dir(&path).expect("folder");

        fs::write(&path, "{\"starred\": tr").expect("damaged");
        // The video is no video, so nothing new can be written, but the old text is still there.
        library.sidecar(&clip).expect_err("no video");
        let aside = fs::read_to_string(path.with_extension("json.bad")).expect("aside");
        assert_eq!(aside, "{\"starred\": tr");
    }

    #[test]
    fn limits_come_from_the_settings_or_the_free_space() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cfg = StorageConfig {
            limit_gb: 7,
            ..StorageConfig::default()
        };
        assert_eq!(limit_bytes(&cfg, dir.path()), 7 * GB);
        cfg.limit_gb = 0;
        assert!(limit_bytes(&cfg, dir.path()) >= 20 * GB);
    }

    #[test]
    fn recordings_from_before_version_5_always_stay() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = Library::new(dir.path().join("data"));
        let age = |path: &Path, days: u64| {
            let file = fs::File::options().write(true).open(path).expect("open");
            let time = SystemTime::now() - Duration::from_secs(days * 86_400);
            file.set_modified(time).expect("time");
        };
        let old = [
            video(dir.path(), "Sessions/old.mp4"),
            video(dir.path(), "Clips/old.mp4"),
            video(dir.path(), "Shared/old.mp4"),
        ];
        for path in &old {
            age(path, 90);
        }
        // Version 4 stopped while it replaced this one.
        let backup = dir.path().join("Sessions/cut.mp4.bak");
        fs::write(&backup, "the only copy").expect("backup");
        age(&backup, 90);

        let updated = SystemTime::now() - Duration::from_secs(60 * 86_400);
        let cfg = StorageConfig {
            keep_before_unix_ms: unix_ms(Some(updated)) as i64,
            ..StorageConfig::default()
        };
        assert_eq!(cfg.session_keep_days, 14);
        assert_eq!(library.enforce_limits(&cfg, dir.path(), None), 0);
        assert!(old.iter().all(|path| path.exists()));
        let back = fs::read_to_string(dir.path().join("Sessions/cut.mp4")).expect("back");
        assert_eq!((back.as_str(), backup.exists()), ("the only copy", false));

        // Only the new one counts.
        video(dir.path(), "Clips/new.mp4");
        library.changed();
        let (counted, before) = library.used_bytes(&cfg, dir.path());
        assert_eq!(before, 3_013);
        assert!((1_000..3_000).contains(&counted), "{counted}");
    }

    #[test]
    fn nothing_is_removed_below_the_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = Library::new(dir.path().join("data"));
        let old = video(dir.path(), "Clips/old.mp4");
        let session = video(dir.path(), "Sessions/star.mp4");
        library
            .change(&session, |s| s.starred = true)
            .expect("star");
        let long_ago = SystemTime::now() - Duration::from_secs(90 * 86_400);
        for path in [&old, &session] {
            let file = fs::File::options().write(true).open(path).expect("open");
            file.set_modified(long_ago).expect("time");
        }
        // Clips have no age limit, and the session is starred.
        let cfg = StorageConfig::default();
        assert_eq!(library.enforce_limits(&cfg, dir.path(), None), 0);
        assert!(old.exists() && session.exists());
    }
}
