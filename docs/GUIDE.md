# ZergVOD field guide

Everything in detail. The short version is in the [README](../README.md).

## Setup

1. [Download ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe) and run it. It is one file of about 5 MB.
2. Windows may say **"Windows protected your PC"**. That is SmartScreen warning about a program it does not know yet. Click **More info**, then **Run anyway**. To check the file first, compare `Get-FileHash ZergVOD.exe` with `SHA256SUMS.txt` on the [release page](https://github.com/QubitMan-hub/ZergVOD/releases).
3. Answer the first questions: your character name and server (the name can stay empty), and whether to start with Windows. From your Downloads folder it also offers to install itself with a Desktop icon, so you can delete the download. Press **Start**.
4. Open Albion and play.

It runs on 64-bit Windows 10 and 11. If your PC is missing WebView2 (shows the window) or the Media Feature Pack (only missing on Windows N, records video), ZergVOD offers to install it. Tracks of their own for Albion, Discord and TeamSpeak need Windows 11 or a newer Windows 10.

macOS and Linux builds are on the release page as previews.

## Coming from version 4

Press **Update now** in the app. Your settings, hotkeys, recordings, stars, titles, notes, drawings and reviews stay. Your old settings file is left where it is, and a session that version 4 left interrupted is recovered.

What went away:

- **FFmpeg.** Windows and your graphics card do the work now. Nothing to install.
- **Shrink old sessions**, the **light theme** and **audio delay fine-tuning**.
- **The review web page.** The review is now under the video, with **Copy for Discord** and **Make a highlights video**.

## Using it

| Default hotkey | What it does |
|---|---|
| **Alt+F9** | Start a session; press again to stop and save |
| **Alt+F10** | Save the last 2 minutes as a clip |
| **Alt+F8** | Add a marker |

- **Always ready for a clip** is on: while Albion is open, the last 2 minutes are kept in memory and nothing is written to disk. **Alt+F10** works any time. Turn it off and clips only work while a session records.
- A small **sign on the screen** and short sounds tell you it worked. Move or turn off the sign under **Settings > Hotkeys**.
- **Tray icon:** plain means waiting, a green dot means ready for a clip, a red dot means recording. Right-click for every action, double-click for your recordings.
- **Window:** your sessions and clips on the left, newest first, with search. The video is in the middle, the review below it. Closing the window does not stop recording.
- If Albion is in exclusive fullscreen and the window picture comes out black, ZergVOD records the screen instead and blacks out other windows when you alt-tab.
- Files go to `Videos\ZergVOD`: `Sessions`, `Clips`, `Shared` and `Callouts`.

| Key in the window | What it does |
|---|---|
| **Space** / **K** | Play or pause |
| **,** / **.** | One frame back or forward |
| **J** / **L** or arrows | 5 seconds back or forward |
| **[** / **]** | Slower or faster |
| **M** / **0** / **F** | Mute / reset zoom / fullscreen |
| **D** / **S** / **Y** | Draw / Share / YouTube |
| **C** / **B** | 30 s clip / marker |
| **/** / **F2** | Search / rename |

Hold **Ctrl** and scroll to zoom up to 400%. **Sound** lets you mute or turn down single tracks. **...** > **Compare with another recording** plays a teammate's video in step with yours.

## Sharing

- **30 s clip** (**C**): 20 s before to 10 s after where you are, under 10 MB, on your clipboard. Press **Ctrl+V** in Discord.
- **Share** (**S**): drag the two handles on the timeline, or set start and end with **I** and **O**. Then pick **Clip**, **9:16**, **GIF** (up to 15 s), **Trim** (a new clip with every sound track and no quality lost) or **YouTube**.
- Sizes are **Under 10 MB**, **Under 50 MB** or **Full quality**. The sound you hear is the sound that goes into the clip.
- **YouTube** gets the file ready, opens YouTube Studio, marks the file in its folder and copies a description with chapters. You drag the file in yourself. ZergVOD uploads nothing to YouTube.
- **Regear Proof** (on a death): a short clip under 10 MB with your name, weapon, item power and UTC time on it, plus the request text to copy.

## Drawing

Press **D** to pause and draw on the video. Tools are on keys **1** to **7**: pen, arrow (move, engage, kite), route, zone (danger, bomb, stack, hold), role, call (ready-made or your own words) and eraser. Colors are Ally, Enemy, Call and White. **Ctrl+Z** undoes, **Ctrl+Y** redoes, **Esc** finishes.

Drawings are saved with the recording and listed under **Moments** with your markers. They show on the video as it plays. **Copy** puts the picture on your clipboard, **Clip** makes a clip that stops on the drawing for 3 s.

## Review

With your character name set, a review is built after each session and shown under the video: kills, deaths, fame, takeaways, and every fight with both builds and a short verdict. Click a fight to jump to 3 s before it. The killboard can be some minutes late and only lists your last fights, so use **Review again** if something is missing.

- **Copy for Discord** copies the summary, fights, drawings and markers as text.
- **Make a highlights video** puts the fights of a session into one new clip.
- The timeline shows your fights, markers, drawings, loud moments and who was talking.
- If an `.srt` file with the same name lies next to a video, the review shows what was said around each fight. ZergVOD does not write these files; use a speech-to-text tool such as [whisper.cpp](https://github.com/ggml-org/whisper.cpp).

## Albion features

All are under **Settings > Albion**. Most need your character name. Only **Review** is on at the start.

| Setting | What it does |
|---|---|
| **Review** | Your kills and deaths with builds and a verdict |
| **Silver** | What the gear in each fight was worth, from the [Albion Online Data Project](https://www.albion-online-data.com/), prices cached for 6 hours |
| **ZvZ battles** | Kills and deaths of your guild |
| **Stats** | What keeps killing you, over all sessions |
| **Clip every kill and death** | 25 s before to 8 s after (you can change both). Needs **Always ready for a clip**, and keeps the last 10 minutes on disk, because the killboard is late |
| **What you play** | Hellgates, Corrupted dungeons, Mists or Crystal arenas set the clip length; all but Mists also record a session by themselves |
| **Post to a channel** | Posts kills, deaths or both to your Discord webhook, with the clip when there is one |

**Record every session** (under **Settings > Recording**) starts a session when Albion opens and ends it when Albion closes.

## Fair play

Sandbox Interactive's position on third-party tools, as quoted by the [Albion Online Data Project](https://www.albion-online-data.com/) from the developers (MadDave, 2017) and community team (SirisLi, 2025): "As long as you just look and analyze we are ok with it." ZergVOD only looks. It **never**:

- reads or changes the game's memory or files
- reads or touches the game's network traffic
- injects anything into the game or draws inside it
- sends keys or clicks, or automates anything in the game
- gives you in-game alerts about fights or enemies

It records with Windows' own screen capture and sound capture, and reads the public killboard after the fact. The sign on the screen is a window of its own: it takes no clicks, is kept out of the video and can be turned off. If another program already owns one of your hotkeys, ZergVOD also watches the keyboard for that key, without blocking or changing anything.

## Storage

- **Use up to** (Settings > Recording): **Automatic** is 10% of the free space, at least 20 GB, or pick 20 GB to 1000 GB. When it is full, the oldest sessions go first, then shared files, then clips.
- **Remove sessions after** 7, **14** (default), 30 or 90 days, or never.
- Removed files go to the **Recycle Bin**. **Starred** recordings are never removed automatically.
- **Recordings from before you updated to version 5** are never removed automatically either, and they do not count towards the limit. Delete them yourself when you no longer need them.
- A session does not start, and stops and saves, when less than 5 GB is free.
- The replay lives in memory only and has a fixed size. Settings shows it under **Clip length**.
- Sessions are crash-safe. After a crash, ZergVOD repairs the file in place the next time it starts.

## Quality

The picture is recorded with constant quality on Intel, AMD and NVIDIA cards whose driver supports it: fights get more data (up to twice the bitrate for a while), calm scenes less, and the size stays predictable. **HEVC** gives the same quality with about a third less data. **H.264** (default) plays everywhere, **AV1** makes the smallest files on cards that can record it. If you pick a fixed **Mbps** under **Quality**, or record AV1, constant quality is not used.

Measured with VMAF, Netflix's quality score, where 95 and up looks like the game itself to most people. Quality **High**, 1920x1080 at 60 fps, Intel Iris Xe, scenes from real Albion recordings:

| Scene | VMAF | Data |
|---|---|---|
| 6 s of a big fight, **H.264** | 94.0 | 34 Mbps |
| The same fight, **HEVC** | 94.0 | 22 Mbps |
| 18 s of a calm scene, **H.264** | 96.0 | 13 Mbps |

## Measured cost

On a 4-core i5-1135G7 laptop with Intel Iris Xe and 16 GB of memory, 1920x1080 at 60 fps, with four sound tracks. CPU is of the whole processor.

| State | CPU | Memory |
|---|---|---|
| Waiting for Albion | 0.00% | 2.5 MB |
| Replay on, calm screen | 3 to 4% | about 220 MB, 17 MB of it video |
| Replay on, nonstop movement | 2.6 to 3.7% | about 600 MB, 385 MB of it the last 2 minutes |

The memory grows until the 2 minutes are full, then stays there. A shorter **Clip length** needs less: 30 seconds stay below 350 MB. Saving 10 seconds takes 0.1 s, all 2 minutes about 1 s.

## Settings

| Page | What is there |
|---|---|
| **Recording** | Record (Albion Online, a screen, a window or part of the screen), Always ready for a clip, Clip length (30 s to 5 min), Record every session, Quality, Frame rate (30, 60, 120), Format (H.264, HEVC, AV1), HDR (on HDR screens), Folder, Use up to, Remove sessions after |
| **Sound** | Tracks of their own (Albion, Discord, TeamSpeak, Microphone), Leave one app out, Playback device, Game and voices, Microphone, Volume, Remove background noise, Mute it while you do not talk, Fix a microphone on one side only |
| **Hotkeys** | Save a clip, Start or stop a session, Add a marker, Sounds, Sign on the screen |
| **Albion** | Name, Server (Americas, Europe, Asia) and the [features](#albion-features) |
| **App** | Check for updates, Tell me about new versions, Start with Windows, Icon on the Desktop, Copy diagnostics, Uninstall (installed copy; recordings stay) |

The first track of a recording is always the full mix of everything you hear plus your mic. Albion, Discord and Microphone also get their own track by default.

Settings are in `%APPDATA%\ZergVOD`; the log, caches and other data in `%LOCALAPPDATA%\ZergVOD`.

## Command line

```text
ZergVOD [--background]                    Start in the tray, and open the window unless --background
ZergVOD --ui | --settings                 Open the window
ZergVOD status                            Show what the running ZergVOD does
ZergVOD record <start|stop|toggle> [out]  Record a session
ZergVOD clip [--secs N] [--out file.mp4]  Save a clip of the last seconds
ZergVOD mark [label]                      Add a marker
ZergVOD export <file.mp4> [--preset discord10|discord50|vertical|gif]
ZergVOD repair <file.mp4>                 Close a recording that was cut off
ZergVOD update [--check|--apply]          Look for a new version, or install it
ZergVOD probe                             List displays, windows, sound devices and encoders
ZergVOD selftest [--live] [--secs N]      Check the core, or a live recording
ZergVOD shutdown                          End the running ZergVOD
```

## How it works

```text
Albion window -> Windows capture -> graphics card encoder --+-> replay in memory --> clip (MP4)
Sound: everything, Albion, Discord, TeamSpeak, mic -> AAC --+-> session file ------> MP4, repairable
Public killboard (after the fight) ----------------------------> review under the video
```

Everything is Rust and uses what Windows already has: there is no FFmpeg. Saving a clip writes what is already encoded, so nothing is encoded twice. The window is a local page shown with WebView2; its server only answers this PC, and only with a secret token.

## Updates and release signing

ZergVOD looks for a new version shortly after it starts and then every hour (turn off with **Tell me about new versions**), or when you press **Check now**. **Update now** downloads it, checks it and restarts. It refuses while a session is recording. A new version is installed only if:

- `SHA256SUMS.txt` has a valid signature from the release key (RSA-3072, SHA-256) and names that version
- the download matches its SHA-256 in that file
- it is newer than the one you run

The public half of the key is built into the app (`crates/zergvod-core/src/signature.rs`), the same key since 1.7.0. The private half is the `ZERGVOD_SIGNING_KEY` secret used by [release.yml](../.github/workflows/release.yml), plus the owner's own backup. The workflow runs on `v*` tags that are on `main`, runs the tests, and checks the new signatures with the built app before publishing. A release is published as a prerelease first, and offered to everyone only when it is marked as the latest.

**Changing the key:**

1. Make a new key pair (RSA, 3072 bits) and keep the private half offline.
2. Put the new public key in `MODULUS` in `signature.rs`, and release that version signed with the **old** key, so installed copies accept it. The workflow checks signatures with the new build, so for this one release check them with the previous `ZergVOD.exe` instead.
3. Replace the `ZERGVOD_SIGNING_KEY` secret with the new private key.
4. If the old key leaked, do not hand over with it. Release with the new key and ask everyone to download the new version by hand.

## Building and testing

Install Rust, then:

```powershell
cargo build --release          # target\release\ZergVOD.exe
cargo test --workspace
target\release\ZergVOD.exe selftest --live | Out-Host
```

## Privacy

No accounts, telemetry or analytics. Recordings, notes and drawings stay on your PC. ZergVOD goes online only for: update checks at GitHub, the Albion killboard, item pictures and Albion Online Data Project prices for the features you use, your own Discord webhook, and Microsoft's WebView2 installer if your PC lacks it. Killboard requests carry your character name, and requests say they come from ZergVOD. **Copy diagnostics** removes your Windows user name before you paste it anywhere.
