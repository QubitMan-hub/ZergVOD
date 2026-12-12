# GankCam

A tiny, Medal-style recorder for **Albion Online**. It sits in the tray, starts buffering when Albion opens, and saves the last 2 minutes when you press a key. It can also record whole sessions and turn them into a VOD review: every kill and death from the killboard becomes a chapter, a highlight clip and a short coach-style breakdown.

- **Light.** One small exe (under 100 KB) that drives `ffmpeg.exe`. The game is captured on the GPU with no CPU copy, and the clip buffer lives on disk, not in RAM. See [Measured cost](#measured-cost).
- **Safe with BattlEye.** Capture uses Windows Graphics Capture (`gfxcapture`), the same API as the Snipping Tool. Nothing is injected into the game.
- **Separate audio tracks** in every clip, so you can mute comms or boost the game when editing:

  | Track | Contents |
  |---|---|
  | 1 | Everything you hear + your mic |
  | 2 | Albion only |
  | 3 | Discord only (any `Discord*.exe`, including PTB/Canary) |
  | 4 | TeamSpeak only (`ts3client_win64.exe` / `TeamSpeak.exe`) |
  | 5 | Your mic only |

- **Works on any GPU.** It picks the encoder automatically: NVIDIA NVENC, Intel Quick Sync, AMD AMF, Media Foundation, or x264 as a last resort. Each one is tested on your PC first.

## Setup (for friends)

1. **Get FFmpeg** once. Open PowerShell and run:

   ```powershell
   winget install Gyan.FFmpeg
   ```

   Or click **Install FFmpeg** in GankCam's settings window. You can also drop `ffmpeg.exe` and `ffprobe.exe` next to `GankCam.exe`.
2. **Get GankCam.exe.** Either use the exe a friend sent you, or build it yourself (no SDK needed: it uses the C# compiler built into Windows):

   ```powershell
   git clone https://github.com/QubitMan-hub/GankCam; cd GankCam; .\build.ps1
   ```

   The exe is created at `bin\GankCam.exe`. Put it in any folder you like, such as `C:\Games\GankCam\`.
3. **Run it.** The settings window opens the first time. Enter your **character name** and **server** (only needed for VOD reviews), check the hotkeys, then click **Save**. That's it.

Requires Windows 10 version 2004 or later, or Windows 11 (needed for per-app audio capture).

## Using it

| Default hotkey | What it does |
|---|---|
| **Alt+F10** | Save the last 2 minutes as a clip (you hear a short sound) |
| **Alt+F9** | Start/stop recording the whole session |
| **Alt+F8** | Drop a marker, which becomes a chapter in the video |

- **Tray icon:** grey means waiting for Albion, green means buffering, red means recording a session. Right-click it for every action. Double-click it to open your recordings.
- **Output** goes to `Videos\GankCam\Clips` and `Videos\GankCam\Sessions`.
- **Hotkeys, quality, frame rate, clip length** and the save folder can be changed in **Settings** from the tray menu. To set a hotkey, click its box and press the keys you want.
- **Quality presets:** Balanced (smaller files), **High** (default), Ultra (big files). Video is always recorded at the game window's native resolution.

### VOD review

After you stop a session, GankCam builds a review automatically if your character name is set. You can also run **Review last session** from the tray at any time. The killboard sometimes lags a few minutes, so running it again later can pick up fights it missed.

The review is written to `Sessions\<session>_review\` and contains:

- `review.html`: a session summary (kills/deaths, kill fame vs fame given, best kill, a nemesis who keeps killing you) and **takeaways**, such as "2 of 3 deaths were to 3+ players: scouting / pathing is the biggest lever". Each fight gets its own card:
  - a thumbnail, both players' weapons with item icons, and the item-power gap
  - fight size (1v1, small-scale, group or ZvZ), your share of the damage, the top damage dealer, and enemy healers
  - a verdict, for example "You carried this one: 52% of the damage in a 2-player fight", "Outnumbered 4v1 with enemy healing - disengage earlier or fight near your group", or "Died 35 s after your kill - possible over-stay / greed"
- one clip per kill or death (25 s before to 8 s after) and `highlights.mp4` with all of them back to back
- `review.md`: the same review in Markdown, ready to paste into Discord
- chapters for every kill, death and marker, written into the session MP4 itself

The killboard API only returns a player's last 10 kills and 10 deaths. While GankCam is recording it polls every 4 minutes and remembers each event, so long sessions are still fully covered.

### Comms transcripts (optional, offline)

GankCam doesn't bundle speech-to-text, which keeps it light. If you want comms quotes next to each fight in the review, transcribe a track yourself with [whisper.cpp](https://github.com/ggml-org/whisper.cpp). It runs offline and on demand:

```powershell
ffmpeg -i Albion_2026-12-12_20-07-21.mp4 -map 0:a:2 -ac 1 -ar 16000 discord.wav
```

```powershell
whisper-cli -m ggml-base.en.bin -f discord.wav -osrt -of Albion_2026-12-12_20-07-21
```

Use `0:a:2` for Discord, `0:a:3` for TeamSpeak or `0:a:4` for your mic. Save the `.srt` next to the session MP4 with the same name, then click **Review last session** again. The review will show what was said in the 20 seconds before each fight.

## Measured cost

Measured on an i5-1135G7 laptop with Intel Iris Xe and 16 GB RAM, capturing a 1568×848 window animating at about 60 fps with all 5 audio tracks, using Quick Sync in zero-copy mode at the High preset. CPU percentages are of the whole CPU (8 threads).

| State | GankCam.exe | ffmpeg.exe |
|---|---|---|
| Waiting for Albion (idle) | 0.3% CPU, 46 MB | not running |
| Buffering / recording | 1.5% CPU, 48 MB | 5.6% CPU, 183 MB avg (188 MB peak) |
| Saving a 2-minute clip | | 1–3 s of stream copy, no re-encode |

For comparison, the first version of the pipeline (download frames to the CPU, then QSV) used about 9% CPU and 214 MB. Switching the AAC encoder to `-aac_coder fast` saved another ~3% CPU at the same bitrate. Disk use for the 2-minute ring is a few hundred MB at most, stored in `%TEMP%\GankCam-buffer`.

## Config

Everything is saved to `GankCam.json` next to the exe. The settings window covers the common options. A few extra ones can only be changed in the file:

| Key | Default | Meaning |
|---|---|---|
| `FfmpegPath` | `""` | Path to `ffmpeg.exe` or its folder. Empty means auto-detect: next to the exe, then PATH, then winget. |
| `Encoder` | `auto` | Force `nvenc`, `qsv`, `amf`, `mf` or `x264`. To re-detect after a GPU change, delete `GankCam.encoder.txt`. |
| `Quality` | `20` | Constant-quality level: lower is better and bigger. Presets: 25 / 20 / 16. |
| `AudioBitrateKbps` | `160` | AAC bitrate per track. |
| `SegmentSeconds` | `10` | Size of each piece of the disk ring. |
| `GameExe` | `Albion-Online.exe` | The process that turns the buffer on and off, and feeds track 2. |
| `CaptureWindowExe` | `""` | A regex for the window to capture. Empty means the game exe. |
| `DiscordExe` / `TeamSpeakExe` | see file | Process name patterns for tracks 3 and 4. Use `;` to separate several. |
| `AutoArm` | `true` | Start and stop the buffer with the game. |
| `AnalyzeAfterSession` | `true` | Build the review when a session stops. |
| `HighlightPreSeconds` / `HighlightPostSeconds` | `25` / `8` | How much of each fight goes into its highlight clip. |
| `BufferDir` | `""` | Where the disk ring lives. Empty means `%TEMP%\GankCam-buffer`. |

### Starting it from another script

GankCam can be started by anything that launches an exe. A Rainmeter or PowerShell "gaming mode" script can start it with `Start-Process 'C:\path\to\GankCam.exe'`, and only one copy ever runs. **Start GankCam with Windows** in Settings does the same at sign-in.

## How it works

```
Albion window --gfxcapture (WGC, GPU)--> h264_qsv / nvenc / amf --+
WASAPI system loopback + mic ------------------------------------+-> ffmpeg -> 10 s MPEG-TS segments (ring)
WASAPI process loopback: Albion / Discord / TeamSpeak -----------+      |
          (48 kHz s16 PCM over 5 named pipes, paced by a clock)         |
                                                                        +-> clip:    concat last N s, -c copy -> MP4
                                                                        +-> session: keep segments,  -c copy -> MP4 + chapters
```

- **Per-app audio** uses `ActivateAudioInterfaceAsync` with `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS` and the whole process tree included. FFmpeg can't do this itself, so GankCam captures it and streams PCM to ffmpeg through named pipes. A clock-driven pump inserts silence while an app is quiet or closed, so all five tracks stay aligned with the video. When Discord or TeamSpeak restarts, the track reconnects on its own.
- **The clip buffer** is ffmpeg's `segment` muxer with `-segment_wrap`, writing MPEG-TS that can be read while it's being written, plus a CSV index. Saving a clip copies the last few segments and joins them with the concat demuxer. Nothing is re-encoded.
- **Session recording** copies each finished segment out of the ring and joins them at the end. There's no second encode.
- ffmpeg runs inside a Windows job object, so it never outlives GankCam.

## Building and testing

```powershell
.\build.ps1
```

```powershell
bin\GankCam.exe --test 60 "(?i)SomeWindow.exe" SomeWindow.exe
```

The second command is a headless end-to-end test. It records the given window for 60 s with a session and a marker, saves a clip, writes CPU/RAM numbers to `bin\GankCam.test.txt`, and logs to `bin\GankCam.log`. To build the review for a session file directly, run `bin\GankCam.exe --analyze <session.json>`.

The source is C# 5 for .NET Framework 4.x, compiled by the `csc.exe` that ships with Windows: no SDK, no NuGet, no runtime to install.
