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

   Or skip this step: GankCam's settings window has an **Install FFmpeg** button, and a **Locate...** link if you already have FFmpeg somewhere else.
2. **Get GankCam.exe.** Either use the exe a friend sent you, or build it yourself (no SDK needed: it uses the C# compiler built into Windows):

   ```powershell
   git clone https://github.com/QubitMan-hub/GankCam; cd GankCam; .\build.ps1
   ```

   The exe is created at `bin\GankCam.exe`. Put it in any folder you like, such as `C:\Games\GankCam\`.
3. **Run it.** The settings window opens the first time. Enter your **character name** and **server** (only needed for VOD reviews), check the hotkeys, then click **Save**. That's it. The window follows your Windows light/dark theme and accent colour.

Requires Windows 10 version 2004 or later, or Windows 11 (needed for per-app audio capture).

## Using it

| Default hotkey | What it does |
|---|---|
| **Alt+F10** | Save the last 2 minutes as a clip (you hear a short sound) |
| **Alt+F9** | Start/stop recording the whole session |
| **Alt+F8** | Drop a marker, which becomes a chapter in the video |

- **Tray icon:** grey means waiting for Albion, green means buffering, red means recording a session. Right-click it for every action. Double-click it (or click a "Clip saved" notification) to open **Recordings**.
- **Output** goes to `Videos\GankCam\Clips` and `Videos\GankCam\Sessions`.
- **Settings** in the tray menu changes everything else (see [Settings](#settings)). To set a hotkey, click its box and press the keys you want. Video is always recorded at the game window's native resolution.

### Recordings window

All your clips and sessions in one place, newest first, grouped by day. Pick one to play it, with its analysis right underneath:

- **Audio tracks:** switch between Mix, Albion, Discord, TeamSpeak and Mic while watching. The first switch copies that track out once (about a second, no re-encode), and the copy is cached.
- **Review under the video:** score, takeaways and every fight. Click a fight to jump to 3 s before it. The fight you are watching is highlighted as it plays.
- **Markers** from Alt+F8 are listed and clickable.
- **Show in folder** and **Delete**. Delete moves the video, its review and its drawings to the Recycle Bin.

The window opens in Microsoft Edge's app mode, which ships with Windows, so GankCam itself stays a 100 KB exe with no browser engine bundled. It is served by a tiny server inside GankCam that only answers this machine, and only with a secret that changes every run. While the window is open it uses about 250 MB and close to 0% CPU. All of that is freed when you close it, and recording is not affected either way.

### Sharing to Discord

Press **Share** (or **S**) under any video. Pick the part with **Start**/**End** (I and O set them to where the video is), or use **This fight** or **Around here**. Choose which audio to keep (Albion, Discord, TeamSpeak, Mic) and a size: **Discord 10 MB**, **Nitro Basic 50 MB** or **Nitro 500 MB**. GankCam then:

- re-encodes only that part on your GPU encoder, picking resolution and bitrate so it stays under the limit (it checks the result and redoes it once if it's over)
- freezes for 3 s on each callout you drew in that part, with the drawing on screen, so people can read it
- copies the finished file, so you press **Ctrl+V** in Discord to attach it

A 30 s part with two drawings took about 10 s on the test laptop and came out at 2.6 MB, 720p30. Shared files are kept in `Videos\GankCam\Shared`. Nothing is uploaded anywhere by GankCam.

### Drawing on the video (for callers)

Press **Draw** (or **D**) to pause and draw on the frame, so you can explain a fight to your guild:

| Tool (key) | What it is for |
|---|---|
| Pen (1) | Freehand: circle a player, underline a mistake |
| Arrow (2) | **Move**, **Engage** (thick, double head) or **Kite** (dashed) |
| Route (3) | The path a player or the group should take |
| Zone (4) | **Danger** (enemy AoE), **Bomb** (where to drop burst), **Stack**, **Hold** |
| Role (5) | Tank, Healer, DPS, Support, Caller, Focus target. A white ring marks your side, a red ring theirs |
| Call (6) | Engage, Bomb, Focus, Swap, Peel, Dive, Kite, Reset, Disengage, Stack, Spread, Purge, Cleanse, Hold CDs, Gank, Mount, or your own text |
| Eraser (7) | Click or drag across a drawing to remove it |

Colours are Ally (blue), Enemy (red), Call (yellow) and White. Every role and call shows its Albion meaning as you pick it, which helps newer players learn the terms. Undo is Ctrl+Z, redo Ctrl+Y, and Esc or D finishes.

Drawings are saved with the video at that moment (`<video>.draw.json`). They show up in a **Callouts** list, and playback stops on each one, like a coach pausing the tape. **Copy** puts the frame with your drawing on the clipboard, ready to paste into Discord. **Save** writes a full-resolution PNG to `Videos\GankCam\Callouts`.

### VOD review

After you stop a session, GankCam builds a review automatically if your character name is set. You can also press **Build review** under any session in Recordings. The killboard sometimes lags a few minutes, so running it again later can pick up fights it missed.

The review is written to `Sessions\<session>_review\` and contains:

- `review.html`: a page that follows your light/dark theme and works on a phone. It has a session summary (kills/deaths, kill fame vs fame given, best kill, a nemesis who keeps killing you) and **takeaways**, such as "3 of 3 deaths were 2v1s (2 with an enemy healer): when a second player joins, reset or drag them back to your group". It is laid out as a timeline, one entry per fight:
  - a thumbnail, both players' weapons with item icons, and the item-power gap
  - fight size (1v1, small-scale, group or ZvZ) and where it happened, your share of the damage, the top damage dealer, and enemy healers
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

Use `0:a:2` for Discord, `0:a:3` for TeamSpeak or `0:a:4` for your mic. Save the `.srt` next to the session MP4 with the same name, then press **Rebuild review** under that session in Recordings. The review will show what was said in the 20 seconds before each fight.

## Measured cost

Measured on an i5-1135G7 laptop with Intel Iris Xe and 16 GB RAM, capturing a 1568×848 window animating at about 60 fps with all 5 audio tracks, using Quick Sync in zero-copy mode at the High preset. CPU percentages are of the whole CPU (8 threads).

| State | GankCam.exe | ffmpeg.exe |
|---|---|---|
| Waiting for Albion (idle) | 0.3% CPU, 46 MB | not running |
| Buffering / recording | 1.5% CPU, 48 MB | 5.6% CPU, 183 MB avg (188 MB peak) |
| Saving a 2-minute clip | | 1–3 s of stream copy, no re-encode |
| Recordings window open | 0.8% CPU, 39 MB | Edge app window: ~250 MB, ~0% CPU idle, all freed on close |

For comparison, the first version of the pipeline (download frames to the CPU, then QSV) used about 9% CPU and 214 MB. Switching the AAC encoder to `-aac_coder fast` saved another ~3% CPU at the same bitrate. Disk use for the 2-minute ring is a few hundred MB at most, stored in `%TEMP%\GankCam-buffer`.

## Settings

Everything is set in the app: right-click the tray icon and choose **Settings**. There are no files to edit.

| Setting | Options |
|---|---|
| Quality | Balanced (smaller files), **High**, Ultra (large files) |
| Frame rate | 30 or **60 fps** |
| Encoder | **Automatic**, NVIDIA NVENC, Intel Quick Sync, AMD AMF, Windows Media Foundation, or CPU (x264) |
| Clip length | 30 s to 5 minutes (**2 minutes**) |
| Include mic in the mix | Whether track 1 contains your mic |
| Hotkeys | Save clip, start or stop session, add marker; plus a sound on clip and marker |
| Session review | Character name and server (Americas, Europe, Asia) |
| General | Where recordings are saved; start with Windows |
| FFmpeg | Shows whether it was found, with **Install FFmpeg** and **Locate...** if it wasn't |

The exe folder holds nothing but `GankCam.exe`, so sharing it means sending that one file. Settings are stored in `%APPDATA%\GankCam`, and the log, encoder cache, thumbnails and the Recordings window's browser profile in `%LOCALAPPDATA%\GankCam`. The app looks for FFmpeg next to the exe first, then on PATH, then in the winget install folder.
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

The second command is a headless end-to-end test. It records the given window for 60 s with a session and a marker, saves a clip, writes CPU/RAM numbers to `%LOCALAPPDATA%\GankCam\test.txt`, and logs to `%LOCALAPPDATA%\GankCam\GankCam.log`. To build the review for a session file directly, run `bin\GankCam.exe --analyze <session.json>`. `--settings` opens the settings window on launch.

The source is C# 5 for .NET Framework 4.x, compiled by the `csc.exe` that ships with Windows: no SDK, no NuGet, no runtime to install.
