# Trimmify

**Cut a game clip, pick where it goes (Discord, WhatsApp, TikTok, Shorts) and export. One click sets the size, quality and shape.**

A native Windows app in Rust and [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the UI framework of the Zed editor. There is no browser engine inside; heavy clips (1440p, 144 fps) are decoded on the graphics card.

[![Latest release](https://img.shields.io/github/v/release/WrainWriggrams/Trimmify?label=release)](https://github.com/WrainWriggrams/Trimmify/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/WrainWriggrams/Trimmify/total)](https://github.com/WrainWriggrams/Trimmify/releases)
![Windows 10/11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)
![Rust](https://img.shields.io/badge/Rust-GPUI-orange)

### [⬇ Download Trimmify.zip](https://github.com/WrainWriggrams/Trimmify/releases/latest/download/Trimmify.zip)

Unzip, open `Trimmify.exe`. Free, no account, no watermark, updates itself.

![Trimmify: cutting a clip, picking the Discord card and exporting](docs/demo.gif)

## Why Trimmify

- **Under Discord's limit on the first try.** The Discord and WhatsApp cards fit the file under the size limit, and the app measures the real size before you press Export ("about 12 MB").
- **TikTok without the 540p copy.** The TikTok card keeps 1080p and your frame rate, and stops TikTok from re-compressing the upload ([how](#tiktok-as-it-is)).
- **Made for Medal clips.** Every sound track on its own (Game, Discord, Microphone…), with Medal's names.
- **Captions offline.** Speech to subtitles on your own PC, karaoke style if you like; nothing is uploaded.

<table>
  <tr>
    <td><img src="docs/editor.webp" alt="Editor: preview, timeline and the Quick panel with Make it for cards"></td>
    <td><img src="docs/home.webp" alt="Start screen: drop a video, or pick one of the latest clips"></td>
  </tr>
  <tr>
    <td align="center">Editor with the "Make it for" cards</td>
    <td align="center">Start screen with your latest clips</td>
  </tr>
</table>

## What it does

- **Cut:** trim the ends, cut out the middle, drop silent parts or cut at scene changes automatically. Undo and redo everything.
- **Crop and shape:** free crop or 16:9, 9:16, 1:1; or keep the whole picture over a blurred copy of itself (9:16, 4:5, 1:1, 16:9).
- **Make it for:** one click sets format, quality, size, frame rate and crop for Original, Discord (under 20 MB), WhatsApp (under 64 MB), Shorts / TikTok (9:16 cropped, or blurred edges; at most 60 fps) or TikTok as it is (below). Save your own settings as a card, or bring back the last export's.
- **Quality** (Video tab, folds): ready choices, a size limit in MB, or Custom (picture, export speed, sound, highest bit rate from a list or your own Mb/s). NVIDIA (h264/hevc/av1_nvenc) or the processor.
- **Sound:** every sound track of the video on its own, with its own volume (Medal clips show Medal's names: Game, Discord, Microphone…). Add music or a voice, place and trim it on the timeline. Sound effects and fades.
- **Look:** speed, fades, motion blur, AI upscale (Windows ML on any DirectX 12 card), effects.
- **Text:** 28 fonts (the ones your computer has), seven styles (outline, thick outline, shadow, glow, on a box, colour box, plain), animations with their own length.
- **Captions:** what is said in the video becomes texts on the picture (AI speech recognition, offline), in Turkish, English and other languages, or translated to English. Plain, or the word being said lights up in a colour (karaoke style). Change one and give all the same look; save them as an `.srt` for YouTube. The speech model is downloaded only if you ask for it (148, 488 or 574 MB), so the app itself stays small.
- <a id="tiktok-as-it-is"></a>**TikTok as it is:** the TikTok card keeps your resolution (1080p at most) and frame rate, and breaks the last split second of sound on purpose so TikTok shows your file instead of making its own 540p 30 fps copy (the patch compressbase.com makes, done inside the app; on/off under the card). Export reminds you to upload on TikTok web and not to edit there. Undocumented: TikTok can stop it working any time.
- **Size before export:** next to the file name, "about 12 MB", measured with your settings before you press Export.
- **More:** save a frame as png, export several videos with the same settings, seven colour themes, frame by frame stepping and J/K/L.

## Download

Get `Trimmify.zip` from [Releases](https://github.com/WrainWriggrams/Trimmify/releases/latest), unzip it somewhere (not inside the zip) and open `Trimmify.exe`. Windows 10/11, 64 bit.

The first time it asks to download ffmpeg and ffprobe (about 105 MB, once); they are kept for this app only. Windows may say it protected your PC because the app is not signed: "More info" > "Run anyway".

From 0.3.0 on it keeps itself up to date: a few seconds after it opens it looks for a newer release here and asks "Update now?". On "Update" it downloads it in the background and puts it in place; "Not now" asks again at the next start. The new version opens next time, or at once with "Restart for …" in the title bar (not shown while a video is open, so no cuts are lost). Versions before 0.3.0 have to be downloaded once by hand.

Found a bug or want a feature? [Open an issue](https://github.com/WrainWriggrams/Trimmify/issues/new/choose).

## Keys

Q cut, D delete, T keep/drop, C crop (again: apply), Del remove the picked text or sound piece (over a sound row Q and D act on its pieces), B (hold) compare without effects, Space play what is kept, left/right 1 s, comma/period one frame, J back (shown frame by frame) / K pause / L play, S save the frame as png, Ctrl+drag move, Ctrl+Z / Ctrl+Shift+Z undo/redo, P hide or show the panel, Enter export, Esc back.

## Build

Rust (stable) on Windows: `cargo build --release`. Requirements, tests and how every part works (in-app decoding with ffmpeg's libraries, the size estimate, the TikTok patch, captions, self-update) are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Credits

The idea comes from [metkm/ffmpeg-wrapper](https://github.com/metkm/ffmpeg-wrapper) (Tauri + Nuxt). None of its code or artwork is used here: this is a separate app, written from scratch.

`src/input.rs` is adapted from GPUI's `input` example (Zed Industries, Apache-2.0).
Text is drawn with `ab_glyph` (Apache-2.0).
AI models: 2xNomosUni_compact_multijpg_ldl (Philip Hofmann, CC BY 4.0) and realesr-general-x4v3 (Xintao Wang, BSD-3-Clause); see `dist/Trimmify/LISANSLAR.txt`, which goes with the build.

## License

No license: all rights reserved. You can read the code here, but not copy, change or share it without permission. The parts by others above keep their own licenses.
