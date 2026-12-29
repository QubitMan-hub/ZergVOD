//! Encodes with the FFmpeg of the system. Windows does this work itself (`win_transcode`).

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::share::{
    frame_step, gif_size, Encode, Frame, Gif, GifPlan, LevelMeter, SizePlan, TempFile, FREEZE_SECS,
};
use crate::{ExportError, ExportJob, ExportResult};

const TONEMAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                       tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,";

/// Encodes a part to H.264 and AAC.
pub(crate) fn encode_video(encode: &Encode, plan: &SizePlan, job: &ExportJob) -> ExportResult<()> {
    let length = encode.seconds + FREEZE_SECS * encode.freezes.len() as f64;
    let pictures = Pictures::write(encode)?;
    let run = |tonemap: &str| {
        let mut cmd = ffmpeg();
        cmd.args(["-ss", &encode.start.to_string()])
            .args(["-t", &encode.seconds.to_string()])
            .arg("-i")
            .arg(encode.input);
        for picture in &pictures.0 {
            cmd.arg("-i").arg(&picture.0);
        }
        let rate = plan.video_kbps;
        let (_, fps) = frame_step(encode.info.fps, plan.fps);
        cmd.arg("-filter_complex")
            .arg(filter_graph(encode, plan, fps, tonemap))
            .args(["-map", "[video]"]);
        if !encode.tracks.is_empty() {
            cmd.args(["-map", "[sound]", "-c:a", "aac", "-ac", "2"])
                .args(["-b:a", &format!("{}k", plan.audio_kbps)]);
        }
        cmd.args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-profile:v",
            "high",
        ])
        .args(["-b:v", &format!("{rate}k")])
        .args(["-maxrate", &format!("{}k", rate * 5 / 4)])
        .args(["-bufsize", &format!("{}k", rate * 2)])
        .args(["-g", &(fps * 2).to_string()])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
        .args(["-color_trc", "bt709", "-color_range", "tv"])
        .args(["-f", "mp4"]);
        run_ffmpeg(cmd, encode, length, job)
    };
    if !encode.info.is_hdr {
        return run("");
    }
    match run(TONEMAP) {
        // Some builds of FFmpeg come without the filter for this.
        Err(ExportError::Failed(_)) => run(""),
        done => done,
    }
}

/// The stamp and the drawings as files, because FFmpeg reads them from there.
struct Pictures(Vec<TempFile>);

impl Pictures {
    fn write(encode: &Encode) -> ExportResult<Self> {
        let drawings = encode.freezes.iter().map(|(_, png)| *png);
        let mut files = Vec::new();
        for png in drawings.chain(encode.stamp) {
            let mut path = encode.output.as_os_str().to_os_string();
            path.push(format!(".{}.png.mp4.tmp", files.len()));
            let file = TempFile(PathBuf::from(path));
            std::fs::write(&file.0, png)
                .map_err(|e| ExportError::Failed(format!("Cannot save a drawing: {e}")))?;
            files.push(file);
        }
        Ok(Self(files))
    }
}

/// Inputs: 0 is the clip, then come the drawings, then the stamp.
fn filter_graph(encode: &Encode, plan: &SizePlan, fps: u32, tonemap: &str) -> String {
    let info = encode.info;
    let frame = Frame::new((info.width, info.height), plan.height, encode.vertical);
    let size = format!(
        "crop={}:ih:{}:0,scale={}:{}:flags=bicubic",
        frame.crop_w, frame.crop_x, frame.width, frame.height
    );
    let shots = encode.freezes.len();
    let mut graph = format!("[0:v]fps={fps},{size},{tonemap}format=yuv420p,setsar=1");
    let mut sound = sound_mix(encode.tracks);
    if shots == 0 {
        graph.push_str("[joined];");
        if !sound.is_empty() {
            graph.push_str(&format!("{sound}[sound];"));
        }
    } else {
        let labels = |name: &str, count: usize| -> String {
            (0..count).map(|i| format!("[{name}{i}]")).collect()
        };
        let has_sound = !sound.is_empty();
        graph.push_str(&format!(
            ",split={}{}{};",
            2 * shots + 1,
            labels("play", shots + 1),
            labels("stop", shots)
        ));
        if has_sound {
            let count = shots + 1;
            sound.push_str(&format!(",asplit={count}{};", labels("heard", count)));
            graph.push_str(&sound);
        }
        let mut order = String::new();
        let mut from = 0.0;
        for i in 0..=shots {
            let to = encode.freezes.get(i).map_or(encode.seconds, |f| f.0);
            let picture_end = to.max(from + 1.0 / f64::from(fps));
            graph.push_str(&format!(
                "[play{i}]trim=start={from}:end={picture_end},setpts=PTS-STARTPTS[v{i}];"
            ));
            order.push_str(&format!("[v{i}]"));
            if has_sound {
                let sound_end = to.max(from + 0.02);
                graph.push_str(&format!(
                    "[heard{i}]atrim=start={from}:end={sound_end},asetpts=PTS-STARTPTS[a{i}];"
                ));
                order.push_str(&format!("[a{i}]"));
            }
            if i == shots {
                break;
            }
            let more = FREEZE_SECS * f64::from(fps) - 1.0;
            graph.push_str(&format!(
                "[stop{i}]trim=start={to},trim=end_frame=1,setpts=PTS-STARTPTS,\
                 loop=loop={more}:size=1:start=0,setpts=N/{fps}/TB[still{i}];\
                 [{input}:v]{size},format=rgba[drawing{i}];\
                 [still{i}][drawing{i}]overlay=format=auto,format=yuv420p,setsar=1[f{i}];",
                input = i + 1
            ));
            order.push_str(&format!("[f{i}]"));
            if has_sound {
                graph.push_str(&format!(
                    "anullsrc=channel_layout=stereo:sample_rate=48000,\
                     atrim=duration={FREEZE_SECS}[quiet{i}];"
                ));
                order.push_str(&format!("[quiet{i}]"));
            }
            from = to;
        }
        let ends = if has_sound {
            "[joined][sound]"
        } else {
            "[joined]"
        };
        graph.push_str(&format!(
            "{order}concat=n={}:v=1:a={}{ends};",
            2 * shots + 1,
            u8::from(has_sound)
        ));
    }
    if encode.stamp.is_some() {
        graph.push_str(&format!(
            "[{}:v]{size},format=rgba[stamp];[joined][stamp]overlay=format=auto,format=yuv420p[video]",
            shots + 1
        ));
    } else {
        graph.push_str("[joined]null[video]");
    }
    graph
}

/// All `tracks` as one stereo stream at 48 kHz, without a name for it. Empty without tracks.
fn sound_mix(tracks: &[usize]) -> String {
    if tracks.is_empty() {
        return String::new();
    }
    let inputs: String = tracks.iter().map(|t| format!("[0:a:{t}]")).collect();
    format!(
        "{inputs}amix=inputs={}:normalize=0:duration=longest,aresample=48000,\
         aformat=sample_fmts=fltp:channel_layouts=stereo",
        tracks.len()
    )
}

/// Mixes the tracks of a file into one AAC track.
pub(crate) fn mix_sound(encode: &Encode, kbps: u32, job: &ExportJob) -> ExportResult<()> {
    let mut cmd = ffmpeg();
    cmd.arg("-i")
        .arg(encode.input)
        .arg("-filter_complex")
        .arg(format!("{}[sound]", sound_mix(encode.tracks)))
        .args(["-map", "[sound]", "-c:a", "aac", "-f", "mp4"])
        .args(["-b:a", &format!("{kbps}k")]);
    run_ffmpeg(cmd, encode, encode.seconds, job)
}

pub(crate) fn encode_gif(encode: &Encode, plan: GifPlan, job: &ExportJob) -> ExportResult<Gif> {
    let (width, height) = gif_size(encode.info.width, encode.info.height, plan.width);
    let tonemap = if encode.info.is_hdr { TONEMAP } else { "" };
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &encode.start.to_string()])
        .args(["-t", &encode.seconds.to_string()])
        .arg("-i")
        .arg(encode.input)
        .arg("-filter_complex")
        .arg(format!(
            "[0:v]fps=12.5,{tonemap}scale={width}:{height}:flags=lanczos,\
             split[a][b];[a]palettegen[p];[b][p]paletteuse"
        ))
        .args(["-loop", "0", "-f", "gif"]);
    run_ffmpeg(cmd, encode, encode.seconds, job)?;
    let bytes = std::fs::metadata(encode.output).map_or(0, |m| m.len());
    Ok(Gif {
        width,
        height,
        bytes,
    })
}

/// Loudness of one audio track, a value for every 100 ms.
pub(crate) fn sound_levels(
    input: &std::path::Path,
    track: usize,
    duration_ms: u64,
    job: &ExportJob,
) -> ExportResult<Vec<f32>> {
    let mut cmd = ffmpeg();
    cmd.arg("-i")
        .arg(input)
        .args(["-map", &format!("0:a:{track}")])
        .args(["-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"]);
    let mut child = start(cmd.stdout(Stdio::piped()).stderr(Stdio::null()))?;
    let mut meter = LevelMeter::new(800);
    let mut buffer = vec![0u8; 16_000];
    let result = loop {
        if let Err(cancelled) = job.check_cancelled() {
            break Err(cancelled);
        }
        let Some(pipe) = child.stdout.as_mut() else {
            break Ok(());
        };
        // Whole samples, so read until the buffer is full or the sound ends.
        let mut filled = 0;
        while let Ok(n @ 1..) = pipe.read(&mut buffer[filled..]) {
            filled += n;
        }
        meter.add(&buffer[..filled]);
        job.set_progress(meter.levels.len() as f64 * 100.0, duration_ms as f64);
        if filled < buffer.len() {
            break Ok(());
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result.map(|()| meter.levels)
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-y", "-loglevel", "error", "-nostats"]);
    cmd
}

fn start(cmd: &mut Command) -> ExportResult<std::process::Child> {
    cmd.stdin(Stdio::null()).spawn().map_err(|_| {
        ExportError::Failed(
            "This export needs FFmpeg. Install it and try again. Trims work without it.".into(),
        )
    })
}

/// Runs FFmpeg into the output of `encode`, and stops it when the user cancels.
fn run_ffmpeg(mut cmd: Command, encode: &Encode, length: f64, job: &ExportJob) -> ExportResult<()> {
    job.check_cancelled()?;
    cmd.args(["-progress", "pipe:1"]).arg(encode.output);
    let mut child = start(cmd.stdout(Stdio::piped()).stderr(Stdio::piped()))?;
    let (progress, errors) = (child.stdout.take(), child.stderr.take());
    let status = std::thread::scope(|scope| {
        scope.spawn(move || {
            use std::io::BufRead;
            let lines = progress
                .into_iter()
                .flat_map(|p| std::io::BufReader::new(p).lines());
            for line in lines.map_while(Result::ok) {
                let done = line
                    .strip_prefix("out_time_us=")
                    .and_then(|us| us.parse().ok());
                if let Some(us) = done {
                    let us: f64 = us;
                    job.set_progress(us / 1e6, length);
                }
            }
        });
        // A damaged clip gives many error lines. FFmpeg would wait for ever if nobody read them.
        let errors = scope.spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = errors {
                let _ = pipe.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        });
        let status = loop {
            if job.check_cancelled().is_err() {
                let _ = child.kill();
                let _ = child.wait();
                break Err(ExportError::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => break Err(ExportError::Failed(format!("FFmpeg: {e}"))),
            }
        };
        let errors = errors.join().unwrap_or_default();
        match status? {
            status if status.success() => Ok(()),
            _ => {
                let last = errors.lines().rev().find(|l| !l.trim().is_empty());
                let last = last.unwrap_or("unknown error");
                Err(ExportError::Failed(format!("FFmpeg failed: {last}")))
            }
        }
    });
    if status.is_err() {
        let _ = std::fs::remove_file(encode.output);
    }
    status
}
