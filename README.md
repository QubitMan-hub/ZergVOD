<p align="center">
  <img src="docs/brand/banner.webp" alt="ZergVOD: featherweight recorder and VOD reviewer for Albion Online." width="880">
</p>

<p align="center">
  <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe"><img src="docs/brand/download.png" alt="Download ZergVOD for Windows 10/11" height="72"></a><br>
  <sub><b>Latest: <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest">v3.0.6</a></b> &middot; Windows 10/11 (64-bit) &middot; ~570 KB single exe &middot; Steam, Native &amp; Epic Games</sub><br>
  <sub><a href="https://youtu.be/1OVthujn9Us"><b>Watch the 60s demo on YouTube</b></a> &middot; If it saves your regears, dropping a &#9733; Star on the repo helps a ton!</sub>
</p>

Got tired of heavy recorders turning 50-man ZvZ claps into PowerPoints and eating my SSD alive, so I built **ZergVOD**. It sits silently in your tray at ~0.01% CPU until you press **Alt+F9**, clips the last 2 minutes with **Alt+F10**, and pulls your kills and deaths straight from the public Albion killboard so you can review fights and drop regear clips into Discord in seconds.

## What it does

- **Actually lightweight:** ~570 KB single portable `.exe`. Sits in your tray at `0.01%` CPU with no window needed, and uses ~4% CPU while recording at 60 fps on your GPU (NVENC, Intel Quick Sync, AMD AMF). Works in Windowed, Borderless, and Exclusive Fullscreen on Steam, Native, and Epic.
- **In-RAM replay buffer (zero SSD wear):** Keeps the rolling 2-minute replay in RAM (~120 MB) instead of hammering your drive all day. Hit **Alt+F10** to dump a clip in under a second, or **Alt+F8** to drop a marker.
- **5 separate audio tracks:** Splits Mix, Albion, Discord, TeamSpeak, and Mic. Open the live **Mixer** during review to turn your screaming shot-caller down to 20% while keeping Albion audio clean. Also includes a caller waveform on the timeline that pins loud engage calls automatically.
- **1-click Regear Proof & Discord clips:** Click **Regear Proof** on any death in the killboard to export a `<10 MB` clip (no Nitro needed) with your character, weapon, IP, and UTC time stamped in the corner + a ready-to-paste Discord regear card. Or press **`C`** anywhere for an instant 30s Discord clip.
- **Built-in VOD review & Multi-POV:** Smooth `Ctrl+Scroll` / trackpad pinch zoom & pan (up to 400% into a choke), fullscreen `D` drawing tools (freehand pen, bomb zones, engage arrows, roles) that stay visible as the play unfolds, 1-click breakdown clips, `,`/`.` frame stepping, `0.25x` to `2x` speed, and **Compare** to play a teammate's POV side-by-side synced to the millisecond.
- **Optional extras (off until you want them):** Silver cost per fight (Albion Data Project), ZvZ battle reports, weak-spot stats, Discord webhooks, and an idle AV1/HEVC session archiver that pauses the second Albion opens.

## Is it allowed? (100% Fair Play)

Yes. ZergVOD never reads game memory, never touches network packets, never injects into Albion, and never draws over the game. It only uses standard Windows capture plus the public Albion killboard API after the fight. All the code is right here in `src/` if you want to check it yourself. ([Details](docs/GUIDE.md#fair-play))

## Quick setup

1. Hit the **Download** button above (or grab [ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe)) and run it.
   *Windows SmartScreen might pop up since it's a small indie exe. Click **More info > Run anyway**, or verify the SHA-256 on the [release page](https://github.com/QubitMan-hub/ZergVOD/releases).*
2. On first run, click **Install FFmpeg (one click)** if you don't have FFmpeg yet (no terminal needed), type your Albion character name + server, and hit **Start**. It sets up Desktop and Start Menu shortcuts for you.
3. Open Albion and press **Alt+F9** to start/stop recording, or **Alt+F10** to save the last 2 minutes. Open **ZergVOD** from your Desktop anytime to watch, draw callouts, and clip for Discord.

> **Headset tip:** Using a Bluetooth or USB headset (AirPods, Plantronics, etc.) and Albion sounds muffled while recording? Go to **Settings > Recording > Advanced > Microphone** and pick your PC mic or **None (off)** so Windows keeps your headset in Hi-Fi mode.

## Credits & Testing

Huge shoutout to the people helping test and polish ZergVOD in real Albion sessions:

- **Creator & Dev:** **QubitMan** (Asia Server, Albion Online / Discord)
- **Lead Tester & Honorable Mention:** **Evelynn89** (Asia Server, Albion Online / Discord) for testing every build and catching real-world audio, fullscreen, trackpad zoom, and UI bugs.

Found a bug or have an idea? Open an [Issue](https://github.com/QubitMan-hub/ZergVOD/issues) or say hi to **QubitMan** or **Evelynn89** on Albion Asia Server or Discord.

## Code Signing Policy

Free code signing is provided by [SignPath.io](https://signpath.io/), using a certificate by [SignPath Foundation](https://signpath.org/).

- **Build & release:** Release binaries (`ZergVOD.exe`) are built strictly from tagged commits on `main` via GitHub Actions (`.github/workflows/release.yml`), verified by automated tests, and published directly to GitHub Releases with SHA-256 checksums and updater signatures (`ZergVOD.exe.sig`).
- **Team roles:** Committers, Reviewers, and Approvers: [@QubitMan-hub](https://github.com/QubitMan-hub).
- **Privacy:** Zero telemetry, analytics, or tracking. All recordings, notes, and drawings stay on your PC. The only optional network calls are public Albion killboard / Albion Data Project lookups, GitHub update checks, and Discord webhooks you set up yourself.

Need every setting or want to build from source? Check the [Field guide](docs/GUIDE.md).

<p align="center">
  Like ZergVOD? Drop a &#9733; Star above or <a href="https://github.com/sponsors/QubitMan-hub"><b>&#9829; Sponsor on GitHub</b></a> to support dev.
</p>

<p align="center"><sub>MIT License (<a href="LICENSE">LICENSE</a>). Banner art and UI sounds made with <a href="https://elevenlabs.io">ElevenLabs</a> (under ElevenLabs' terms, not MIT). Not affiliated with Sandbox Interactive.</sub></p>
