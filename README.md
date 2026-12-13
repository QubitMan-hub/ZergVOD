<p align="center">
  <img src="docs/brand/banner.webp" alt="ZergVOD: every fight on tape, every death a lesson. A featherweight recorder and VOD reviewer for Albion Online." width="880">
</p>

<p align="center">
  <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe"><img src="docs/brand/download.png" alt="Download ZergVOD for Windows 10/11" height="72"></a><br>
  <sub><b>Latest: <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest">v3.0.0</a></b> &middot; Windows 10/11 (64-bit) &middot; ~528 KB single exe &middot; Steam, Native &amp; Epic Games</sub>
</p>

Press a key and ZergVOD records your Albion fights, lets you clip the last 2 minutes, and turns the session into a
VOD review built from the public killboard: every kill and death becomes a chapter, a clip, and a short lesson.

## Your loadout

| Slot | Item | Effect |
|---|---|---|
| Main hand | **War Journal** | Runs silently in your tray at `0.01%` CPU — open Albion and press **Alt+F9** to start/stop with zero window needed, `<5 ms` chimes, and a whisper-light customizable `● 00:42` pill |
| Off-hand | **RAM Replay Buffer** | Holds the rolling 2-minute replay ring **in RAM** (`0 bytes/sec` SSD wear) — **Alt+F10** dumps a clip in ~380 ms; **Alt+F8** drops a marker |
| Head | **Killboard Sight** | Clips every kill and death by itself, 25 s before to 8 s after |
| Armor | **Silver Ledger** | Prices the gear you lost and destroyed with Albion Data Project prices |
| Shoes | **Battle Scribe** | Links ZvZ battle reports and your guild's deaths to the session |
| Cape | **Discord & Regear Herald** | 1-click **Regear Proof** on any death (stamped `<10 MB` clip + Discord card), `C` instant 30s clip, `S` GPU Share, or **Copy summary** |
| Mount | **Featherweight** | 0.01% CPU while waiting, ~4–5% while recording (even in exclusive fullscreen), a single ~528 KB exe |

- **Zero-copy 60 fps GPU capture + In-RAM replay ring:** NVIDIA NVENC, Intel Quick Sync, and AMD AMF in Windowed, Borderless, and **Exclusive Fullscreen** across Steam, Native, and Epic Games — with zero SSD wear during background buffering, `0.25 s` first-frame startup, and optional idle-time AV1/HEVC session archiver (auto-pauses the instant Albion opens).
- **Up to 5 isolated audio tracks + Caller Waveform:** Mix, Albion, Discord, TeamSpeak, and Mic with recording gain balance, Bluetooth/USB headset Hi-Fi protection, instant pre-warmed **Mixer** sliders, and a lazy **shot-caller waveform** that auto-pins loud engage calls right on the timeline.
- **Pro VOD Reviewer & Multi-POV Sync:** Lagless HTTP/1.1 Keep-Alive local player with `0 ms` video switching, **GPU Zoom & Pan (`Ctrl+Scroll`, `1×–4×`)** locked to the drawing canvas (`D`), **1-click Breakdown Clip** & **Regear Proof** packets, millisecond-synced **Compare POV** side-by-side playback (library or teammate `.mp4`), speed pills (`0.25×–2×`), frame-step (`,`/`.`), right-click Favourite/Delete, and sidebar search (`/`).

## Code of honour

ZergVOD **only looks and analyzes**, which is what Albion's developers allow. It never reads game memory or
files, never touches network traffic, never injects or draws over the game, and never sends input. Everything
it works out is shown **after the fight**, never during it. [The details](docs/GUIDE.md#fair-play).

## Enter the zone

1. Click the **Download** button above (or [Download ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe)) and run it.
   *Windows SmartScreen may warn that the exe is unsigned — click **More info > Run anyway**, or verify its SHA-256 on the [release page](https://github.com/QubitMan-hub/ZergVOD/releases).*
2. On first run, click **Install FFmpeg (one click)** if prompted (no terminal or admin prompt needed), enter your character name and server, and press **Start**. ZergVOD installs itself cleanly and adds **Desktop + Start Menu shortcuts** automatically.
3. In Albion, press **Alt+F9** to start recording and **Alt+F9** again to stop. Press **Alt+F10** while recording to save the last 2 minutes, or open **ZergVOD** from your Desktop any time to review, draw callouts, and share clips to Discord.

> **Headset tip:** Using a USB or Bluetooth headset (Plantronics, AirPods, etc.)? If Albion audio sounds different while recording, open **Settings > Recording > Advanced > Microphone** and pick your PC mic or **None (off - keeps headset Hi-Fi)**.

## Code Signing Policy

Free code signing is provided by [SignPath.io](https://signpath.io/), using a certificate by [SignPath Foundation](https://signpath.org/).

- **Build & release:** Release binaries (`ZergVOD.exe`) are built strictly from tagged commits on `main` via GitHub Actions (`.github/workflows/release.yml`), verified by automated self-tests, and published directly to GitHub Releases with SHA-256 checksums and updater signatures (`ZergVOD.exe.sig`).
- **Team roles:** Committers, Reviewers, and Approvers — [@QubitMan-hub](https://github.com/QubitMan-hub).
- **Privacy:** ZergVOD collects zero telemetry, analytics, or personal data. All recordings, notes, and drawings stay strictly on your PC. The only optional outbound network calls are public Albion Online Killboard / Albion Data Project lookups, GitHub release update checks, and user-configured Discord webhooks.

[Field guide](docs/GUIDE.md): every setting, the review, sharing, storage, measured cost, building from source.

<p align="center">
  Enjoying ZergVOD? <a href="https://github.com/sponsors/QubitMan-hub"><b>&#9829; Sponsor on GitHub</b></a> to support development.
</p>

<p align="center"><sub>Code under the <a href="LICENSE">MIT License</a>. Banner art and sounds made with <a href="https://elevenlabs.io">ElevenLabs</a> and used under ElevenLabs' terms, not the MIT License. Not affiliated with Sandbox Interactive.</sub></p>
