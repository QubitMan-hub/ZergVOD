<p align="center">
  <img src="docs/brand/banner.webp" alt="ZergVOD: every fight on tape, every death a lesson. A featherweight recorder and VOD reviewer for Albion Online." width="880">
</p>

<p align="center">
  <a href="https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe"><img src="docs/brand/download.png" alt="Download ZergVOD for Windows 10/11" height="72"></a>
</p>

Press a key and ZergVOD records your Albion fights, lets you clip the last 2 minutes, and turns the session into a
VOD review built from the public killboard: every kill and death becomes a chapter, a clip and a short lesson.

## Your loadout

| Slot | Item | Effect |
|---|---|---|
| Main hand | **War Journal** | **Alt+F9** starts recording, **Alt+F9** again stops and saves it. Nothing records until you press it |
| Off-hand | **Replay Buffer** | **Alt+F10** saves the last 2 minutes as a clip while recording, or any time if you turn on "Always keep the last 2 minutes"; **Alt+F8** drops a marker |
| Head | **Killboard Sight** | Clips every kill and death by itself, 25 s before to 8 s after |
| Armor | **Silver Ledger** | Prices the gear you lost and destroyed with Albion Data Project prices |
| Shoes | **Battle Scribe** | Links ZvZ battle reports and your guild's deaths to the session |
| Cape | **Discord Herald** | Posts a kill card and the clip to your channel |
| Mount | **Featherweight** | 0.01% CPU while waiting, ~4–5% while recording (even in exclusive fullscreen), a single ~420 KB exe |

Up to five isolated audio tracks (mix, Albion, Discord, TeamSpeak, mic — prune unused tracks any time), any display mode including exclusive fullscreen across Steam, the native client, and Epic Games, headset-friendly Hi-Fi audio, instant-start playback, and zero-copy GPU encoding (NVIDIA, Intel, AMD) at 60 fps. Optional features are off until you turn them on.

## Code of honour

ZergVOD **only looks and analyzes**, which is what Albion's developers allow. It never reads game memory or
files, never touches network traffic, never injects or draws over the game, and never sends input. Everything
it works out is shown **after the fight**, never during it. [The details](docs/GUIDE.md#fair-play).

## Enter the zone

1. Click the **Download** button above (or [Download ZergVOD.exe](https://github.com/QubitMan-hub/ZergVOD/releases/latest/download/ZergVOD.exe)) and run it.
2. On first run, click **Install FFmpeg (one click)** if prompted (no terminal or admin prompt needed), enter your character and server, and press **Start**. ZergVOD installs itself cleanly and adds Desktop + Start Menu shortcuts automatically.
3. In Albion, press **Alt+F9** to start recording and **Alt+F9** to stop. Press **Alt+F10** while recording to save a 2-minute clip, or open ZergVOD any time to review, draw callouts, and share to Discord.

Windows may warn that the exe is unsigned: **More info > Run anyway**, or check its SHA-256 on the
[release page](https://github.com/QubitMan-hub/ZergVOD/releases).

[Field guide](docs/GUIDE.md): every setting, the review, sharing, storage, measured cost, building from source.

<p align="center"><sub>Code under the <a href="LICENSE">MIT License</a>. Banner art and sounds made with <a href="https://elevenlabs.io">ElevenLabs</a> and used under ElevenLabs' terms, not the MIT License. Not affiliated with Sandbox Interactive.</sub></p>
