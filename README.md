<p align="center">
  <img src="docs/brand/banner.webp" alt="ZergVOD: featherweight recorder and VOD reviewer for Albion Online." width="880">
</p>

<p align="center">
  <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe"><img src="docs/brand/download.png" alt="Download ZergVOD for Windows 10/11" height="72"></a><br>
  <sub><b>Latest: <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest">v3.0.6</a></b> &middot; Windows 10/11 (64-bit) &middot; ~570 KB single exe &middot; Steam, Native &amp; Epic</sub><br>
  <sub><a href="https://youtu.be/1OVthujn9Us"><b>Watch the 60s demo on YouTube</b></a> &middot; Dropping a &#9733; Star on the repo helps a ton!</sub>
</p>

Got tired of heavy recorders turning 50-man ZvZ claps into PowerPoints and eating my SSD alive, so I built **ZergVOD**. It sits silently in your tray at ~0.01% CPU until you hit **Alt+F9**, dumps the last 2 minutes with **Alt+F10**, and pulls your kills and deaths straight from the public Albion killboard for fast VOD review and Discord clips.

## Highlights

- **~570 KB single `.exe`:** ~4% CPU while recording 60 fps on your GPU (NVENC, Intel Quick Sync, AMD AMF). Works in Windowed, Borderless, and Exclusive Fullscreen.
- **In-RAM replay buffer:** Keeps the rolling 2-minute buffer in RAM (~120 MB) instead of hammering your SSD. **Alt+F10** saves a clip in under a second, **Alt+F8** drops a marker.
- **5 separate audio tracks + live Mixer:** Splits Mix, Albion, Discord, TeamSpeak, and Mic so you can turn down a loud shot-caller during playback, plus a caller waveform that flags loud engage spikes.
- **1-click Regear Proof & Discord clips:** Export any death as a `<10 MB` clip with character, weapon, IP, and UTC time stamped in the corner + a ready-to-paste Discord card. Or press **`C`** anywhere for an instant 30s clip.
- **Fullscreen VOD review & Multi-POV:** Smooth `Ctrl+Scroll` / pinch zoom (up to 400%), fullscreen **`D`** drawing tools (freehand pen, arrows, bomb zones, roles), `,`/`.` frame step, and **Compare** for synced side-by-side teammate POVs.
- **100% Fair Play:** Never reads memory, touches packets, injects, or draws over Albion. Uses standard Windows capture + public killboard API after the fight.

## Quick setup

1. Grab [ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe) and run it *(if Windows SmartScreen pops up, click **More info > Run anyway**)*.
2. Click **Install FFmpeg (one click)** if you don't have FFmpeg yet, enter your Albion name + server, and hit **Start**.
3. Open Albion and press **Alt+F9** to record or **Alt+F10** to clip. Open **ZergVOD** from your Desktop anytime to watch, draw, and share.

> **Headset tip:** If Albion audio sounds muffled on a Bluetooth or USB headset while recording, set **Settings > Recording > Advanced > Microphone** to your PC mic or **None**.

Need every setting, hotkey, or build steps? Check the [Field guide](docs/GUIDE.md).

## Credits & Testing

- **Creator & Dev:** **QubitMan** (Albion Online Asia Server / Discord)
- **Lead Tester & Honorable Mention:** **Evelynn89** (Albion Online Asia Server / Discord) for testing builds and hunting down real-world audio, fullscreen, zoom, and UI bugs.

<p align="center">
  Like ZergVOD? Drop a &#9733; Star above or <a href="https://github.com/QubitMan-hub/ZergVOD/issues">open an issue</a> &middot; <a href="https://github.com/sponsors/QubitMan-hub"><b>&#9829; Sponsor on GitHub</b></a>
</p>

<p align="center"><sub>MIT License (<a href="LICENSE">LICENSE</a>). Banner art and UI sounds made with <a href="https://elevenlabs.io">ElevenLabs</a> (not MIT). Not affiliated with Sandbox Interactive.</sub></p>
