<p align="center">
  <img src="docs/brand/banner.webp" alt="ZergVOD: featherweight recorder and VOD reviewer for Albion Online." width="880">
</p>

<p align="center">
  <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe"><img src="docs/brand/download.png" alt="Download ZergVOD for Windows 10/11" height="72"></a><br>
  <sub><b>Latest: <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest">v5.0.0</a></b> &middot; Windows 10/11 (64-bit) &middot; ~5 MB single exe &middot; Steam, Native &amp; Epic &middot; <a href="https://github.com/QubitMan-hub/ZergVOD/releases">macOS &amp; Linux previews</a></sub><br>
  <sub><a href="https://youtu.be/1OVthujn9Us"><b>Watch the 60s demo on YouTube</b></a> (recorded with version 4) &middot; Dropping a &#9733; Star on the repo helps a ton!</sub>
</p>

Got tired of heavy recorders turning 50-man ZvZ claps into PowerPoints and eating my SSD alive, so I built **ZergVOD**. It sits silently in your tray at 0% CPU until Albion opens, dumps the last 2 minutes with **Alt+F10**, records whole sessions with **Alt+F9**, and pulls your kills and deaths straight from the public Albion killboard for fast VOD review and Discord clips.

**New in version 5:** rebuilt from the ground up in Rust. No FFmpeg to install, less than half the CPU, and one calm dark window. Coming from version 4? Press **Update now** in the app. Your settings, recordings, stars and notes stay.

## Highlights

- **One small `.exe`, nothing to install:** Your graphics card does the recording (NVENC, Intel Quick Sync, AMD AMF), and the picture never leaves it. Works in Windowed, Fullscreen Window and exclusive Fullscreen.
- **Replay buffer in RAM:** The last 2 minutes stay in memory, with 0 bytes written to your SSD. **Alt+F10** saves them in a blink, **Alt+F8** drops a marker.
- **Every voice on its own track:** Albion, Discord, TeamSpeak and your mic next to the full mix. Turn down a loud shot-caller while you watch, or leave a voice out of the clip you share. Loud engage calls show up on the timeline.
- **Your fights, found for you:** Every kill and death with both builds, item power, silver value, fight size and a short verdict. Jump to any of them with one click.
- **Share in seconds:** **Regear Proof** makes a stamped clip of a death under 10 MB. **`C`** copies a 30 s clip for Discord. **Share** trims without quality loss and makes 9:16 clips, GIFs and YouTube uploads with `0:00` chapters from your fights.
- **Made for callers:** Draw arrows, bomb zones and roles on the video, zoom in up to 400%, step frame by frame, and watch a teammate's recording in sync next to yours.
- **100% Fair Play:** Never reads memory, touches packets, injects, or draws over Albion. Uses standard Windows capture and the public killboard after the fight.

## Quick setup

1. Grab [ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe) and run it *(if Windows SmartScreen pops up, click **More info > Run anyway**)*.
2. Enter your Albion name and server, and hit **Start**.
3. Open Albion. **Alt+F10** saves the last 2 minutes, **Alt+F9** starts and stops a session. Open **ZergVOD** from your Desktop or the tray to watch, draw and share.

> **Headset tip:** If Albion sounds muffled on a Bluetooth headset while recording, set **Settings > Sound > Microphone** to your PC mic or **Off**.

Need every setting, hotkey, or build steps? Check the [Field guide](docs/GUIDE.md).

## Measured footprint

On a 4-core i5-1135G7 laptop with Intel Iris Xe graphics, Windows 11, 1920x1080 at 60 fps. CPU is of the whole processor.

| | ZergVOD 5 |
| :--- | :--- |
| **Waiting in the tray** | `0.00%` CPU, `2.5 MB` RAM |
| **Replay on, all sound tracks** | `3 to 4%` CPU, about `220 MB` RAM plus the clip itself (up to `600 MB` in nonstop action) |
| **SSD writes with replay on** | `0 bytes` |
| **Saving a clip** | `0.1 s` for the last 10 seconds, about `1 s` for all 2 minutes |
| **30 s clip under 10 MB for Discord** | about `7 s` |
| **Window closed** | `0 MB`, the page only exists while it is open |

## Credits & Testing

- **Creator & Dev:** **QubitMan** (Albion Online Asia Server / Discord)
- **Lead Tester & Honorable Mention:** **Evelynn89** (Albion Online Asia Server / Discord)
- **Guild Outreach & Honorable Mention:** **LonoLaba** (brought ZergVOD to most of the major guilds in Asia)
- **Video Creator & Honorable Mention:** **Arysaa** ([ZergVOD video on TikTok](https://vt.tiktok.com/ZSGuovUNY/))

<p align="center">
  Like ZergVOD? Drop a &#9733; Star above or <a href="https://github.com/QubitMan-hub/ZergVOD/issues">open an issue</a> &middot; <a href="https://github.com/sponsors/QubitMan-hub"><b>&#9829; Sponsor on GitHub</b></a>
</p>

<p align="center"><sub>MIT License (<a href="LICENSE">LICENSE</a>). Banner art and UI sounds made with <a href="https://elevenlabs.io">ElevenLabs</a> (not MIT). Not affiliated with Sandbox Interactive.</sub></p>
