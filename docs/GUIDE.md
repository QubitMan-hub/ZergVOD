# ZergVOD field guide

Everything in detail. The short version is in the [README](../README.md).

## Setup (for friends)

1. **Get ZergVOD.exe.** [Download it here](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe): the link always gives the newest version (or click the big Download button in the README). You can also build it yourself with no SDK needed (it uses the C# compiler built into Windows):

   ```powershell
   git clone https://github.com/QubitMan-hub/ZergVOD; cd ZergVOD; .\build.ps1
   ```

2. **Run it.** The first time, it asks your **character name**, **server**, and how much disk it may use (a suggestion is filled in).
   - **FFmpeg:** If FFmpeg isn't installed yet, click **Install FFmpeg (one click)** right in the welcome window. ZergVOD downloads the official FFmpeg essentials build automatically into `%LOCALAPPDATA%\ZergVOD\ffmpeg\bin` with live progress and no admin prompt (or run `winget install Gyan.FFmpeg` / click **Locate...** if you already have FFmpeg 8.1+).
   - **Desktop shortcut:** When run from `Downloads`, ZergVOD offers to install itself into `%LOCALAPPDATA%\Programs\ZergVOD` and add Desktop + Start Menu shortcuts so you can delete the downloaded file safely. Uncheck it (or put `ZergVOD.exe` in your own folder) to stay 100% portable.
3. Click **Start** to finish setup. Everything else has a sensible default, and the optional features are off until you turn them on. The window follows your Windows light/dark theme and accent colour.

Windows may say **"Windows protected your PC"** the first time. That's SmartScreen: it warns about any exe that isn't code-signed and hasn't been downloaded by many people yet. Signing costs money every year, which a free hobby tool doesn't have. Click **More info**, then **Run anyway**. If you'd rather check first, compare `Get-FileHash ZergVOD.exe` with the SHA-256 on the [release page](https://github.com/QubitMan-hub/ZergVOD/releases), or build it yourself from this source.

Requires Windows 10 version 2004 or later, or Windows 11 (needed for per-app audio capture).

## Using it

| Default hotkey | What it does |
|---|---|
| **Alt+F9** | Start recording; press again to stop and save. Nothing records until you press it |
| **Alt+F10** | While recording, save the last 2 minutes as a clip (you hear a short sound) |
| **Alt+F8** | Drop a marker, which becomes a chapter in the video |

- **Fullscreen** works. Albion's **Fullscreen Window** mode and exclusive **Fullscreen** mode both run zero-copy on the GPU. In exclusive **Fullscreen**, ZergVOD switches to recording the monitor and swaps to a GPU-resident black frame within ~50 ms whenever Albion loses focus, keeping CPU usage just as low as Windowed Fullscreen (see [Measured cost](#measured-cost)). It can be turned off under Settings > Recording > Advanced.
- **Tray icon:** grey means ready (press Alt+F9 to record), red means recording. If you turn on **Always keep the last 2 minutes while Albion is open** in Settings, green means it is keeping them: Alt+F10 then saves a clip at any time, without a session, at the cost of about 5% CPU the whole time Albion is open. Right-click it for every action. Double-click it (or click a "Clip saved" notification) to open **Recordings**.
- **Output** goes to `Videos\ZergVOD\Clips` and `Videos\ZergVOD\Sessions`.
- **Settings** in the tray menu changes everything else (see [Settings](#settings)). To set a hotkey, click its box and press the keys you want. Video is always recorded at the game window's native resolution.

### Recordings window

All your clips and sessions in one place, newest first, grouped by day. Pick one to play it, with its analysis right underneath:

- **Audio tracks & live Mixer:** switch instantly between Mix, Albion, Discord, TeamSpeak and Mic while watching (audio-only `.m4a` extraction, cached per track), or click **Mixer** to mute and balance every track live (0 to 150%).
- **Interactive timeline bar:** colour-coded ticks under the video for every kill (green), death (red), loud engage call spike (orange), callout (gold), and marker (blue). Click anywhere to seek, or drag the trim handles directly when **Share** is open.
- **Fullscreen VOD player (`F`):** click the fullscreen icon in the top-right of the video (or press `F`) for a minimal player with full drawing tools, hover scrub timestamps, smooth `Ctrl+Scroll` / trackpad pinch zoom (up to 400%), and `0.25x` to `2x` playback speed.
- **Search, custom titles & notes:** filter the sidebar by title, date, note, opponent, or weapon (`/` focuses search), rename any recording inline, and jot fight notes right under the video.
- **Review under the video:** score, takeaways and every fight. Click a fight to jump to 3 s before it, or click **Regear Proof** on any death for a stamped `<10 MB` Discord clip + regear card.
- **Markers** from Alt+F8 are listed and clickable.
- **Minimal actions:** **Share**, **Draw**, **★ Keep**, and **…** (30s clip, Compare second POV, Copy Discord summary, Show in folder, Delete). Right-click any video in the sidebar to **Favourite** (star protects it from auto-cleanup, filterable with the **★** tab), **Show in folder**, or **Delete** (moves the video, its review, and its drawings to the Recycle Bin).
- **Storage meter** at the top: how much ZergVOD uses against its limit.

The window opens in Microsoft Edge's app mode, which ships with Windows, so ZergVOD itself stays a small exe with no browser engine bundled. It is served by a tiny server inside ZergVOD that only answers this machine, and only with a secret that changes every run. While the window is open it uses about 250 MB and close to 0% CPU. All of that is freed when you close it, and recording is not affected either way.

### Sharing to Discord

Press **Share** (or **S**) under any video. Drag the handles on the visual trim strip (or hover **Around here**, **Whole video**, or **This fight** to preview the exact range before clicking). Choose which audio to keep (Albion, Discord, TeamSpeak, Mic) and a size: **Discord 10 MB**, **Nitro Basic 50 MB**, **Nitro 500 MB**, or **Original · full quality** (instant lossless stream copy when no callout freezes are needed). ZergVOD then:

- stream-copies instantly when the clip already fits the target size, or re-encodes only that part on your GPU encoder (full GPU decode/scale/encode when available), picking resolution and bitrate so it stays under the limit (it checks the result and redoes it once if it's over)
- freezes for 3 s on each callout you drew in that part, with the drawing on screen, so people can read it
- saves with a readable filename (using the active fight or custom title) and copies the finished file, so you press **Ctrl+V** in Discord to attach it

A 30 s part with two drawings took about 10 s on the test laptop and came out at 2.6 MB, 720p30. Shared files are kept in `Videos\ZergVOD\Shared`. Nothing is uploaded anywhere by ZergVOD.

### Drawing on the video (for callers)

Press **Draw** (or **D**) in windowed or fullscreen mode to pause and draw directly on the video. It opens on **Freehand Pen** (Thin / Medium / Thick) so you can sketch freely right away, with Albion tactical tools right next to it:

| Tool (key) | What it is for |
|---|---|
| Pen (1) | Freehand (Thin / Medium / Thick): sketch freely, circle a player, underline a mistake |
| Arrow (2) | **Move**, **Engage** (thick, double head) or **Kite** (dashed) |
| Route (3) | The path a player or the group should take |
| Zone (4) | **Danger** (enemy AoE), **Bomb** (where to drop burst), **Stack**, **Hold** |
| Role (5) | Tank, Healer, DPS, Support, Caller, Focus target. A white ring marks your side, a red ring theirs |
| Call (6) | Engage, Bomb, Focus, Swap, Peel, Dive, Kite, Reset, Disengage, Stack, Spread, Purge, Cleanse, Hold CDs, Gank, Mount, or your own text |
| Eraser (7) | Click or drag across a drawing to remove it |

Colours are Ally (blue), Enemy (red), Call (yellow) and White. Undo is `Ctrl+Z`, redo `Ctrl+Y`, `H` hides/shows the floating toolbar in fullscreen, and `Esc` or `D` finishes.

Drawings are saved with the video at that moment (`<video>.draw.json`). They show up in a **Callouts** list, stay visible for 3.5 seconds as the fight plays out (then fade smoothly), and **Copy** / **Save** export full-resolution PNGs for Discord.

### VOD review

After you stop a session, ZergVOD builds a review automatically if your character name is set. You can also press **Build review** under any session in Recordings. The killboard sometimes lags a few minutes, so running it again later can pick up fights it missed.

The review is written to `Sessions\<session>_review\` and contains:

- `review.html`: a page that follows your light/dark theme and works on a phone. It has a session summary (kills/deaths, kill fame vs fame given, best kill, a nemesis who keeps killing you) and **takeaways**, such as "3 of 3 deaths were 2v1s (2 with an enemy healer): when a second player joins, reset or drag them back to your group". It is laid out as a timeline, one entry per fight:
  - a thumbnail, both players' weapons with item icons, and the item-power gap
  - fight size (1v1, small-scale, group or ZvZ) and where it happened, your share of the damage, the top damage dealer, and enemy healers
  - a verdict, for example "You carried this one: 52% of the damage in a 2-player fight", "Outnumbered 4v1 with enemy healing - disengage earlier or fight near your group", or "Died 35 s after your kill - possible over-stay / greed"
- one clip per kill or death (25 s before to 8 s after) and `highlights.mp4` with all of them back to back
- `review.md`: the same review in Markdown, ready to paste into Discord
- chapters for every kill, death and marker, written into the session MP4 itself

The killboard API only returns a player's last 10 kills and 10 deaths. While ZergVOD is recording it checks every 4 minutes (every minute if automatic clips, stats or the webhook are on) and remembers each event, so long sessions are still fully covered. Session review can be turned off in Settings.

## Albion features

All optional, all in **Settings > Albion features**. Session review and the drawing tools are on by default; everything else is off until you turn it on, and a feature that's off costs nothing (no polling, no extra files, no extra CPU). They only use Albion's public data, after the fact. See [Fair play](#fair-play).

| Feature | What it does | Cost when on |
|---|---|---|
| **Session review** (on) | Kills and deaths become chapters, clips and a breakdown (above) | One killboard check every 4 min while recording |
| **Drawing tools** (on) | Draw calls, zones and roles on the video (above) | Nothing until you press Draw |
| **Automatic kill and death clips** | Saves a clip of every kill and death, 25 s before to 8 s after, without pressing anything | Killboard check every minute while recording; the clip buffer grows to 10 minutes (about 0.75 GB in `%TEMP%`) so a clip is still there when the killboard catches up |
| **Silver cost** | Prices the gear in each fight with [Albion Data Project](https://www.albion-online-data.com/) market prices: "Gear lost: 933k silver", plus a session total | A handful of price lookups per review, cached for 6 hours |
| **Weak-spot stats** | Keeps your fights across sessions and shows what keeps killing you: by enemy weapon, by your build, by fight size, repeat killers. **Stats** in Recordings | A small `stats.json` |
| **ZvZ battles** | Links official battle reports to the session: guild kills and guildmate deaths, listed under the video | A few lookups after each session |
| **Comms timing** | Shows when Discord, TeamSpeak and you were talking, as a strip under the video next to the fights. Voice levels only: no words, nothing is transcribed or sent anywhere | Under 0.1% CPU |
| **Activity presets** | Pick Hellgate, Corrupted, Mists or Arena from the tray menu: sets the clip length, and Hellgates, Corrupted and Arenas start and stop a session by themselves | Nothing |
| **Discord webhook** | Posts a kill or death card with the clip (shrunk to 10 MB) to a channel you choose | One post per event |

### Comms transcripts (optional, offline)

ZergVOD doesn't bundle speech-to-text, which keeps it light. If you want comms quotes next to each fight in the review, transcribe a track yourself with [whisper.cpp](https://github.com/ggml-org/whisper.cpp). It runs offline and on demand:

```powershell
ffmpeg -i Albion_2026-12-12_20-07-21.mp4 -map 0:a:2 -ac 1 -ar 16000 discord.wav
```

```powershell
whisper-cli -m ggml-base.en.bin -f discord.wav -osrt -of Albion_2026-12-12_20-07-21
```

Use `0:a:2` for Discord, `0:a:3` for TeamSpeak or `0:a:4` for your mic. Save the `.srt` next to the session MP4 with the same name, then press **Rebuild review** under that session in Recordings. The review will show what was said in the 20 seconds before each fight.

## Fair play

ZergVOD is built to break none of Albion's rules. Sandbox Interactive's position on third-party tools, as quoted by the [Albion Online Data Project](https://www.albion-online-data.com/) from their developers (MadDave, 2017) and community team (SirisLi, 2025), is: "As long as you just look and analyze we are ok with it." Anything that modifies, manipulates or interferes is not. ZergVOD stays well inside that. It **never**:

- reads or changes the game's memory or files (not even `Player.log`)
- sniffs or touches network traffic
- injects anything into the game or draws an overlay on it
- sends keys or clicks, or automates anything in the game
- gives you a live advantage: there are no in-game alerts, and everything it works out (fights, prices, stats) is shown only in Recordings, after the fact

What it does use: the window picture through Windows Graphics Capture (the Snipping Tool's API), per-app audio through Windows, the official public killboard API at `gameinfo.albiononline.com`, and Albion Data Project prices. Requests are slow (one a second at most), cached, and carry an honest User-Agent naming ZergVOD and this repo, with nothing about you in it.

**Left out on purpose:** reading the zone name or the death screen from the video with OCR. The killboard already gives the same facts without ZergVOD looking at the game picture by itself, and it couldn't be tested properly without real footage.

## Storage

ZergVOD cleans up after itself, the way Medal and Steam do:

- **A storage limit** (Settings > Storage). The default is 10% of the drive's free space, and at least 20 GB. When it's full, the oldest sessions go first, then old shared files, then old clips.
- **Sessions are removed after 14 days** (or 7, 30, 90 or never).
- **Kept videos** (the star in Recordings) are never removed automatically.
- Everything removed goes to the **Recycle Bin**, never straight to deletion.
- **Low disk:** a session stops on its own, with a notification, if the drive gets below 5 GB free, and won't start below it.
- **No double space:** finishing a session doesn't need twice its size free. Each 10 s part is deleted as soon as it's in the final MP4.
- **Crash-safe:** if ZergVOD or the PC crashes mid-session, the parts are still on disk and the session is rebuilt the next time ZergVOD starts.
- **Shrink old sessions** (Advanced, off by default): re-encodes sessions older than a week to HEVC while the PC is idle and plugged in. The original goes to the Recycle Bin only after the new file checks out.

## Quality and file sizes

Recordings use constant quality: the encoder spends bits where the picture needs them, so a quiet scene costs less than a big fight. **Format** in Settings picks the codec. **Automatic** uses AV1 when the graphics card can record it (NVIDIA RTX 40 and newer, AMD RX 7000 and newer, Intel Arc). Otherwise it uses HEVC if Windows can play it (the HEVC Video Extensions are installed), and H.264 if not. Per hour at High that's about 4.4 GB for H.264 and 2.7 GB for HEVC, audio included. **Share** always makes H.264, so clips play in Discord everywhere.

Measured with VMAF (Netflix's quality score: 95 and up looks the same as the original to most people) on a 20 s, 60 fps, 1568×848 game-like test clip with a panning, detailed background, moving objects and a HUD, encoded with the same Quick Sync settings ZergVOD uses:

| Format, quality | Bitrate | Video per hour | VMAF |
|---|---|---|---|
| H.264, High (ZergVOD default here) | 10.1 Mbps | 4.2 GB | 95.4 |
| H.264, one step lower | 7.8 Mbps | 3.3 GB | 94.8 |
| HEVC, High | 5.9 Mbps | 2.5 GB | 95.9 |
| HEVC, one step lower | 4.2 Mbps | 1.8 GB | 95.0 |

AV1 couldn't be measured: the test laptop's Iris Xe can't encode it. Audio adds about 0.24 GB per hour: the mix at 160 kbps stereo, Albion at 128 kbps, and Discord, TeamSpeak and mic at 80 kbps mono each. Real Albion footage, mostly a slowly moving camera over the map, should come out smaller than this test clip. At the H.264 High numbers, the default 20 GB limit holds about 4.5 hours of sessions; in HEVC about 7.5.

How this compares with other recorders: Steam's game recording uses H.264 or HEVC and caps H.264 at 1920×1200 ([Steam FAQ](https://help.steampowered.com/faqs/view/23B7-49AD-4A28-9590)). AMD's Adrenalin records AV1, HEVC or H.264, with an instant replay buffer of up to 20 minutes ([AMD](https://www.amd.com/en/resources/support-articles/faqs/dh-023.html)). Medal keeps clips under a storage limit and removes the oldest first ([Medal: managing storage](https://support.medal.tv/support/solutions/articles/48001275457-managing-pc-storage-in-medal), [quality guide](https://support.medal.tv/support/solutions/articles/48001159618-video-quality-settings-guide)). ZergVOD does the same things, sized for Albion.

## Measured cost

Measured on an i5-1135G7 laptop with Intel Iris Xe and 16 GB RAM, capturing a 1568×848 window animating at about 60 fps with all 5 audio tracks, using Quick Sync in zero-copy mode at the High preset. CPU percentages are of the whole CPU (8 threads). Each figure is a 60 s run; the laptop had other apps open, so the numbers vary by about ±0.3%.

| State | ZergVOD.exe | ffmpeg.exe |
|---|---|---|
| Waiting for Albion (idle) | 0.01% CPU, 4 MB working set (27 MB private) | not running |
| Recording, default settings | 1.2–1.5% CPU, 42 MB | 6.2–6.7% CPU, ~190 MB |
| Recording, every feature on | 1.2% CPU, 42 MB | 6.4% CPU, ~191 MB |
| Saving a 2-minute clip | | under 1 s of stream copy, no re-encode |
| Recording, Albion in exclusive fullscreen | 0.6–1.0% CPU, ~40 MB | 3.8–5.0% CPU, ~202 MB (1920×1080 60 fps, all 5 audio tracks). Uses a zero-copy GPU `streamselect` mask so frames stay in VRAM; falls back to CPU masking only on drivers that reject it |
| Recordings window open | 0.8% CPU, 39 MB | Edge app window: ~250 MB, ~0% CPU idle, all freed on close |

The previous version, measured the same way on the same day, used 6.2–6.5% CPU and 202–211 MB for ffmpeg, so the new features cost nothing measurable. The first version of the pipeline (download frames to the CPU, then QSV) used about 9% CPU and 214 MB. The clip buffer is stored in `%TEMP%\ZergVOD-buffer` and is a few hundred MB at most (about 0.75 GB with automatic clips on).

## Settings

Everything is set in the app: right-click the tray icon and choose **Settings**. There are no files to edit. Rarely needed options are under **Advanced** on each page.

| Page | Settings |
|---|---|
| Recording | Quality (Balanced, **High**, Ultra), frame rate (**Automatic**: 60 fps on a graphics-card encoder, 30 fps if only the CPU can encode; or fixed 30/60), clip length (30 s to 5 min, **2 min**), format (**Automatic**, H.264, HEVC, AV1), mic in the mix, start with Windows. Advanced: encoder (**Automatic**, NVENC, Quick Sync, AMF, Media Foundation, x264), output & mic device pickers (including **None** to keep USB/Bluetooth headsets in Hi-Fi mode), mic boost (+0 to +12 dB) & game/system mix balance, isolated track toggles (Albion, Discord, TeamSpeak, Mic), live audio check, exclusive fullscreen screen mode, audio sync fine-tune |
| Hotkeys | Save clip, start or stop session, add marker; sound on clip and marker |
| Albion features | Character name, server (Americas, Europe, Asia), the [features](#albion-features) above, webhook URL and what to post |
| Storage | Save folder, storage limit, delete sessions after. Advanced: stop a session below N GB free, shrink old sessions, clean **Uninstall ZergVOD...** (removes app, shortcuts & startup entry while preserving your videos) |

The bottom of the window shows whether FFmpeg was found, with **Install FFmpeg** and **Locate...** if it wasn't.

The exe folder holds nothing but `ZergVOD.exe`, so sharing it means sending that one file. Settings are stored in `%APPDATA%\ZergVOD`, and the log, encoder cache, price cache, stats, thumbnails and the Recordings window's browser profile in `%LOCALAPPDATA%\ZergVOD`. The app looks for FFmpeg next to the exe first, then on PATH, then in the winget install folder.
### Starting it from another script

ZergVOD can be started by anything that launches an exe. A Rainmeter or PowerShell "gaming mode" script can start it with `Start-Process 'C:\path\to\ZergVOD.exe'`, and only one copy ever runs. **Start ZergVOD with Windows** in Settings does the same at sign-in.

## How it works

```
Albion window --gfxcapture (WGC, GPU)--> h264_qsv / nvenc / amf --+
WASAPI system loopback + mic ------------------------------------+-> ffmpeg -> 10 s MPEG-TS segments (ring)
WASAPI process loopback: Albion / Discord / TeamSpeak -----------+      |
          (48 kHz s16 PCM over 5 named pipes, paced by a clock)         |
                                                                        +-> clip:    join last N s, -c copy -> MP4
                                                                        +-> session: keep segments, -c copy -> MP4 + chapters
```

- **Per-app audio** uses `ActivateAudioInterfaceAsync` with `AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS` and the whole process tree included. FFmpeg can't do this itself, so ZergVOD captures it and streams PCM to ffmpeg through named pipes. A clock-driven pump inserts silence while an app is quiet or closed, so all five tracks stay aligned with the video. When Discord or TeamSpeak restarts, the track reconnects on its own.
- **The clip buffer** is ffmpeg's `segment` muxer with `-segment_wrap`, writing MPEG-TS that can be read while it's being written, plus a CSV index. Segments keep one running clock, so saving a clip just joins the last few files byte for byte and copies them into an MP4. Nothing is re-encoded.
- **Session recording** moves each finished segment out of the ring into a parts folder. When the session ends, the parts are streamed into one fragmented MP4 (readable even if it's cut off) and each part is deleted once it's in. There's no second encode.
- **Audio sync** comes from the capture clocks: every audio packet and video frame carries the time Windows captured it, so nothing is shown or played and recording starts instantly. Settings > Recording > Advanced has an optional **Fine-tune audio sync** that plays a short soft tone once and saves the exact delay of your output device. The recorder runs at normal priority so busy fights never starve it of frames.
- **Audio, video and markers** share a recording start time. Audio starts with sample zero on all five tracks. After the first second of graphics startup, the first live frame is placed on that timeline, and later frames keep their original intervals.
- **Play however you like.** ZergVOD adapts instead of asking you to change anything:
  - **Any display mode:** Windowed, Fullscreen Window or exclusive Fullscreen (see below).
  - **Resizing:** a smaller window is scaled into the recording with nothing lost. A clearly bigger one restarts the recorder at the new size, but never during a session, since a restart empties the clip buffer.
  - **Very wide or large screens** (5120×1440 and up): recorded scaled to fit 4096 pixels, because hardware H.264 stops there. Everything up to 4K is recorded at full size.
  - **Switching headset, speakers or mic mid-game:** the Mix and Mic tracks follow the new default device within 2 seconds. The Albion, Discord and TeamSpeak tracks follow the app, whatever device it plays on.
  - **Alt-tab and minimize:** audio is held in memory for up to 90 s, so the tracks stay in step with the video when Albion comes back.
- **Exclusive fullscreen** can hand window capture a black picture. If ZergVOD sees two 10 s stretches of pure black while Albion fills its monitor, it switches to recording that monitor, and checks the foreground window five times a second. A few frames of another window can appear before the black mask takes effect. For window-only capture, turn off the screen fallback in Settings > Recording > Advanced. If Albion goes back to windowed, so does ZergVOD. Other recorders such as Medal and OBS's Game Capture load code into the game to grab its frames; Albion's rules rule that out, so ZergVOD records the screen instead. Monitor capture can also include notifications drawn over the game.
- **The recorder never restarts in a loop:** restarts back off (5, 10, 20 s) and stop after 3 in 10 minutes, with one notification.
- ffmpeg runs inside a Windows job object, so it never outlives ZergVOD.

## Updates and release signing

ZergVOD checks GitHub's public releases list 3 seconds after startup, whenever you open Recordings (5-minute cooldown), every hour in the background, or immediately when you click **Updates** in Recordings or **Check for updates** in the tray menu (turn auto-checks off with **Tell me when a new version is out** in Settings). When there is a newer version, Recordings shows **Update now**. The updater installs a file only if all of these hold:

- its SHA-256 matches `ZergVOD.exe.sha256` from the release
- `ZergVOD.exe.sig` is a valid RSA-3072 signature (PKCS#1 v1.5, SHA-256) of the exe, made with the
  release key whose public half is pinned in `src/Updater.cs` (`Signature.PinnedKey`)
- it is a newer version than the one running

A checksum alone only proves the file arrived intact. The signature proves it came from the release key,
which is not stored with the release files: it lives only in the `ZERGVOD_SIGNING_KEY` Actions secret
(used only by `.github/workflows/release.yml`) and in the owner's offline backup. The workflow releases
only `v*` tags whose commit is on `main`, refuses to publish if the self-tests fail, and checks the new
signature against the pinned key before publishing. A repository ruleset lets only the owner create `v*` tags.

**Rotating the key** (if it may have leaked, or to replace it):

1. Make a new key pair (RSA, 3072 bits or more) and keep the private key offline.
2. Put the new public key in `Signature.PinnedKey` and release that version **signed with the old key**,
   so existing installs accept it.
3. Replace the `ZERGVOD_SIGNING_KEY` secret with the new private key. Releases after this are signed with it.
4. If the old key leaked, skip step 2: friends download the new version by hand once, because a leaked key
   must not be trusted for the hand-over.

## Building and testing

```powershell
.\build.ps1
```

```powershell
bin\ZergVOD.exe --test 60 "(?i)SomeWindow.exe" SomeWindow.exe
```

The second command is a headless end-to-end test. It records the given window for 60 s with a session and a marker, saves a clip, writes CPU/RAM numbers to `%LOCALAPPDATA%\ZergVOD\test.txt`, and logs to `%LOCALAPPDATA%\ZergVOD\ZergVOD.log`. To build the review for a session file directly, run `bin\ZergVOD.exe --analyze <session.json>`. Two more checks: `--test-fallback <seconds> <window exe> <game exe> <outDir>` runs the restart handling with a simulated black picture (`ZERGVOD_FAKE_BLACK=1`) or a forced restart loop (`ZERGVOD_STRESS_RESTART=1`). `--test-replay <window exe> <outDir> [player] [server]` replays real recent killboard events from the public API through automatic clips, silver pricing and battle linking. `--settings [page]` opens the settings window on launch (0 Recording, 1 Hotkeys, 2 Albion features, 3 Storage).

**Releases** are built by GitHub Actions ([release.yml](.github/workflows/release.yml)) on a clean Windows machine whenever a `v*` tag is pushed, and published with the exe's SHA-256 and RSA-3072 signature.

The source is C# 5 for .NET Framework 4.x, compiled by the `csc.exe` that ships with Windows: no SDK, no NuGet, no runtime to install.

## Privacy & Release Policy

- **Privacy:** Zero telemetry, analytics, or tracking. All recordings, notes, and drawings stay on your PC. The only optional network calls are public Albion killboard / Albion Data Project lookups, GitHub update checks, and Discord webhooks you configure yourself.
- **Maintainer:** [@QubitMan-hub](https://github.com/QubitMan-hub).
