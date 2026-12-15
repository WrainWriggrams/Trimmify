# Trimmify

Cut, crop and compress videos on Windows, with ffmpeg underneath. A native app written in Rust with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (the UI framework of the Zed editor): no browser engine inside.

Made for game clips (Medal clips get extra help) that end up on YouTube Shorts, TikTok, Discord or WhatsApp.

![Trimmify editing a game clip: preview, timeline and the Quick panel with "Make it for" cards](docs/editor.webp)

<table>
  <tr>
    <td><img src="docs/home.webp" alt="Start screen: drop a video, or pick one of the latest clips"></td>
    <td><img src="docs/video-settings.webp" alt="Video tab: shape, resolution, frame rate, encoder and source details"></td>
  </tr>
  <tr>
    <td align="center">Start screen with your latest clips</td>
    <td align="center">Video settings, and a saved frame</td>
  </tr>
</table>

## What it does

- **Cut:** trim the ends, cut out the middle, drop silent parts or cut at scene changes automatically. Undo and redo everything.
- **Crop and shape:** free crop or 16:9, 9:16, 1:1; or keep the whole picture over a blurred copy of itself (9:16, 4:5, 1:1, 16:9).
- **Make it for:** one click sets format, quality, size, frame rate and crop for Original, Discord (under 20 MB), WhatsApp (under 64 MB) Shorts / TikTok (9:16 cropped, or blurred edges; at most 60 fps) or TikTok as it is (below). Save your own settings as a card, or bring back the last export's.
- **Quality** (Video tab, folds): ready choices, a size limit in MB, or Custom (picture, export speed, sound, highest bit rate from a list or your own Mb/s). NVIDIA (h264/hevc/av1_nvenc) or the processor.
- **Sound:** every sound track of the video on its own, with its own volume (Medal clips show Medal's names: Game, Discord, Microphone…). Add music or a voice, place and trim it on the timeline. Sound effects and fades.
- **Look:** speed, fades, motion blur, AI upscale (Windows ML on any DirectX 12 card), effects.
- **Text:** 28 fonts (the ones your computer has), seven styles (outline, thick outline, shadow, glow, on a box, colour box, plain), animations with their own length.
- **Captions:** what is said in the video becomes texts on the picture (AI speech recognition, offline), in Turkish, English and other languages, or translated to English. Plain, or the word being said lights up in a colour (karaoke style). Change one and give all the same look; save them as an `.srt` for YouTube. The speech model is downloaded only if you ask for it (148, 488 or 574 MB), so the app itself stays small.
- **TikTok as it is:** the TikTok card keeps your resolution (1080p at most) and frame rate, and breaks the last split second of sound on purpose so TikTok shows your file instead of making its own 540p 30 fps copy (the patch compressbase.com makes, done inside the app; on/off under the card). Export reminds you to upload on TikTok web and not to edit there. Undocumented: TikTok can stop it working any time.
- **Size before export:** next to the file name, "about 12 MB", measured with your settings before you press Export.
- **More:** save a frame as png, export several videos with the same settings, seven colour themes, frame by frame stepping and J/K/L.

## Download

Get `Trimmify.zip` from [Releases](../../releases), unzip it somewhere (not inside the zip) and open `Trimmify.exe`. Windows 10/11, 64 bit.

The first time it asks to download ffmpeg and ffprobe (about 105 MB, once); they are kept for this app only. Windows may say it protected your PC because the app is not signed: "More info" > "Run anyway".

From 0.3.0 on it keeps itself up to date: a few seconds after it opens it looks for a newer release here and asks "Update now?". On "Update" it downloads it in the background and puts it in place; "Not now" asks again at the next start. The new version opens next time, or at once with "Restart for …" in the title bar (not shown while a video is open, so no cuts are lost). Versions before 0.3.0 have to be downloaded once by hand.

## Keys

Q cut, D delete, T keep/drop, C crop (again: apply), Del remove the picked text or sound piece (over a sound row Q and D act on its pieces), B (hold) compare without effects, Space play what is kept, left/right 1 s, comma/period one frame, J back (shown frame by frame) / K pause / L play, S save the frame as png, Ctrl+drag move, Ctrl+Z / Ctrl+Shift+Z undo/redo, P hide or show the panel, Enter export, Esc back.

## Build

Rust (stable) on Windows:

    cargo build --release
    target/release/trimmify.exe video.mp4

Needs `ffmpeg` and `ffprobe` (tested with 9.1): next to the exe, in `%LOCALAPPDATA%/trimmify/ffmpeg` (the app's download button puts them there, `src/setup.rs`) or on PATH. Settings live in `%APPDATA%/trimmify/settings.json`; `TRIMMIFY_CONFIG=<folder>` uses another folder, for tests. Older `fftrim-gpui` folders are still read.

    cargo test    # runs real ffmpeg exports in the temp folder

## How it works

Preview (`src/libav.rs`, `src/player.rs`): decoded inside the app with ffmpeg's libraries (`avformat-63.dll` and so on, from the same download), so playing and seeking start no process. Without them it runs ffmpeg.exe as before (`TRIMMIFY_NO_LIBRARIES=1` forces that) and the home screen offers the download. The struct offsets belong to exactly these versions: check the headers before changing `DLLS`. `ffprobe` still runs when a file is opened and ffmpeg.exe for exports.

Heavy videos (`HEAVY`, a bit over 1080p at 60) are decoded on the graphics card: CUDA, which also scales, else Direct3D 11, else the processor (`TRIMMIFY_NO_CARD=1` forces that). Light ones stay on the processor, which seeks faster there.

Names of exports: `src/naming.rs`. An existing file is never written over.

Shapes (9:16, 4:5, 1:1, 16:9) keep the whole picture over its blurred copy (`src/compose.rs`). Texts are drawn by the app with Windows fonts (`src/text.rs`): the preview and the export use the same bitmap. 28 fonts, of which the list shows the ones the computer has (`text::shown_fonts`; Stencil, Showcard Gothic and the other Office fonts only where Office put them), each named in its own letters; a font is read the first time it is used. Seven styles: outline, thick outline, shadow (soft, down and right), glow (neon: lighter middle, blurred halo in the text's colour), on a box, colour box (box in the text's colour, text in black or white), plain. The entry takes 0.2 to 2 s (`text::LENGTHS`), the exit 70 % of it, never more than a third of the text's time.

Sound tracks (`src/sound.rs`): every sound stream of the video is a track with its own switch and volume (0–200 %); only the first is on at the start, as players do. Medal clips get Medal's names ("All Audio", "Game", "Discord", "Microphone"…), read from its database (`%APPDATA%/Medal/medal-*.db`, read only). Medal's "All Audio" has the others mixed in, so it and the single programs switch each other off (`sound::turn_on`). Added sound files (button, or dropped on the open video) start with the result at their own pace, or follow the video, cut and sped up with it; every track is made of pieces (`sound::Clip`: where on the timeline, from where in its own time, how long), picked on the timeline, trimmed by their ends, cut with Q over their row, removed with D or Del; pieces of files can be dragged elsewhere, streams of the video stay in step with it. A stream left whole is read straight from the video; other pieces come in as inputs of their own (`export::placed`), with silence under them so the cuts stay in place. Track edits share Ctrl+Z with the timeline (`Editor::undo`). Every track heard, and every file, gets a row under the pictures with its own loudness (`ffmpeg::waveform` per stream). The preview mixes them in the sound card's callback, so volumes change live; switching a track on or off restarts it. The export mixes them with `amix` (`export::sound_graph`) only when the choice differs from "first track as it is", so plain exports keep their old arguments; a file placed later gets generated silence in front, because `adelay` makes ffmpeg 9.1 hang when it is the only sound and `-b:a` is set. Effects and fades apply to the whole mix.

Fades (`presets::Fade`): picture and sound each have a fade in and a fade out with their own length and place, kept as a distance from the start (in) or the end (out) of the result, so they stay put when the cuts change. Before a fade in and after a fade out the result is black and silent. Set in the panel (lengths, "at playhead") or by dragging the dots at their ends on the timeline, which shades what is faded. The export uses `fade`/`afade` with those times; the preview draws the same levels.

Motion blur (`src/motion.rs`): the natural ones compute in-between moments with ffmpeg's `fruc_vulkan` (NVIDIA optical flow; picture goes through 8 bit); other computers blend neighbouring frames.

AI upscale (`src/upscale.rs`): a first ffmpeg cuts, crops and paces, Windows ML (DirectML, any DirectX 12 card) doubles every frame, the main ffmpeg does the rest (`export::front`, `runner.rs`). Large frames go in overlapping tiles. `assets/models/convert.py` made the models from the originals. Frames pass as 8 bit RGB.

Layout: home with the latest videos (`src/shell.rs`), picture, timeline and transport (`src/editor.rs`), right panel with five tabs (`src/panel.rs`, the tracks in the Sound tab), shared controls (`src/widgets.rs`), colours, icons and tooltips (`src/theme.rs`). The film strip holds 32 thumbnails; videos over 30 s use key frames only.

Icon: `assets/icon.py` draws `assets/icon.ico` (needs numpy), `build.rs` puts it in the exe. Any other .ico with that name works too.

Colours (`theme::Palette`): Amber, Paper, Crimson, Black Ice, Emerald, Amethyst, Mono, from the palette button in the title bar; resting on one in the list tries it on, leaving brings the saved one back (`Shell::peek`), changes fade (`Theme::mix`). Older settings with only `light` map to Paper or Amber.
"Make it for" (`src/targets.rs`, folds like the Sound groups): ready picks set format, quality, size, frame rate and crop; Shorts (cropped) is also the TikTok pick: 9:16, at most 60 fps (TikTok refuses 144 fps). `targets::Saved` is the export part of the settings (no cuts, crop, speed, effects or texts): "Save as my card" keeps it in `Settings::mine`, every finished export stores it in `Settings::last_export` for "Same as last export".
Custom quality (`presets::Custom`): a picture slider (0–100 % between each encoder's worst and best cq/crf), export speed, sound bit rate and an optional highest bit rate, picked from lists; the bit rate also takes "My own" (`Editor::most_own`, typed or stepped by 5 Mb/s). The whole Quality group sits at the top of the Video tab and folds (`Settings::quality_open`).
Crop handles (`Editor::render_grips`): every corner and side of the frame is its own hit area, a little larger than the square drawn, with the arrow of the way it pulls; the inside moves the frame. GPUI on Windows has no diagonal arrows (they fall back to the plain one), so `src/cursor.rs` subclasses the window and answers WM_SETCURSOR with IDC_SIZENWSE / IDC_SIZENESW while a corner is under the mouse or held. The picked shape (Free, 16:9…) is drawn in the theme's accent.

Size estimate (`src/estimate.rs`): once the settings have stayed the same for 0.7 s, four pieces of 2.5 s spread over what is kept (results up to 12 s whole; two of 0.8 s with AI upscale) are exported with the very same arguments into the temp folder, fades left out, and their size is scaled to the whole length. Constant quality depends on the picture, so this is measured rather than computed (a 78 s Medal clip: 150 MB guessed, 143 MB made). With a size limit it never shows more than the limit; stream copy uses the source's bit rate.

Updates (`src/update.rs`): five seconds after the start the app asks GitHub's API for the latest release (`releases/latest`, which skips drafts and pre-releases). When its tag `vX.Y.Z` is newer than `CARGO_PKG_VERSION`, a bar under the title asks (`update::check`, nothing else is downloaded yet). On yes (`update::apply`) `Trimmify.zip` is downloaded to `%LOCALAPPDATA%/trimmify/update` and checked against the SHA-256 GitHub lists for the asset, unpacked, and the new `Trimmify.exe` is run with `--version`: it must answer with the tag's version, or nothing is replaced. Then the running exe is renamed to `Trimmify.exe.old` (Windows allows that), the new one takes its name, and the read-me and licences beside it are copied too; the next start deletes the `.old`. So a release needs: tag `vX.Y.Z`, the version in `Cargo.toml`, an asset named exactly `Trimmify.zip` with `Trimmify.exe` in it, and `--version` kept in `main`. Debug builds only update with `TRIMMIFY_UPDATE_URL=<url of a releases/latest answer>`, for tests.

TikTok patch (`src/tiktok.rs`): after ffmpeg finishes and before the file gets its name (`Run::spawn_then`), the last four AAC frames of the first sound track are overwritten in place with a 15-byte program config element and zeros, byte for byte what compressbase.com's "Max Quality + FPS" method writes (its second byte carries the sampling-frequency index). The PCE declares two LFE channels, a layout ffmpeg's resampler refuses, so a server converting the sound with ffmpeg fails at the very end and TikTok keeps the upload. Picture samples are untouched; players skip the last ~80 ms of sound. Only `Target::TikTok` turns `Options::tiktok_patch` on, every other target turns it off; Export shows `render_tiktok_ask` first.

Captions (`src/captions.rs`): ffmpeg's `whisper` filter (whisper.cpp, in the downloaded ffmpeg) listens to the video's own tracks that are on (mixed with `amix`; added files are left out), only between the first and last kept second, and writes an srt. The Silero voice finder (`vad_model`) keeps game noise and music from becoming words; lines whisper marks as sounds ("[music]") are dropped. whisper runs with `max_len=1`, so every word comes with its own time; `captions::group` puts them back into captions of at most 42 letters, a new one after a sentence ends or a pause over 0.7 s. "Spoken word" (`Settings::caption_mark`, plain by default) sets `Text::mark`: the word said (`Text::lit_at`, from `Text::words`) is drawn in that colour. The preview draws the caption again when the word changes; the export splits it into one text per word (`text::expand`, inside `text::filters` and `text::write`), each standing still. They become texts with `Text::caption` set, so making them again or "Remove all" only touches them. Models (`captions::MODELS`, from Hugging Face `ggerganov/whisper.cpp`, MIT; voice finder from `ggml-org/whisper-vad`, MIT) go to `%LOCALAPPDATA%/trimmify/whisper` through `setup::Setup::start_files`, each checked by its SHA-256; ffmpeg runs in that folder, so the filter's paths need no escaping. "Save .srt" times the captions like the result (`sound::out_at`). `cargo test real_whisper -- --ignored` checks a real model with a sentence spoken by Windows' own voice.

Panel scrolling (`anim::smooth_scroll`): when the content gets shorter (a group closing), GPUI pulls the view back in range; the remembered position is clamped too, or the difference read as a new step every frame and the view stuck at the bottom.

Automatic cuts (`src/auto.rs`): ffmpeg `silencedetect` (-35 dB, 0.6 s, 0.15 s of sound kept each side) drops the silent parts, `select=gt(scene,0.35)` on small frames cuts at scene changes; each is one undo step (`Timeline::drop_all`, `cut_all`).
Several videos (`Editor::browse_batch`): the files picked are exported whole, one after another, with the current settings, into the export folder; the crop comes along when their size matches.

## Credits

The idea comes from [metkm/ffmpeg-wrapper](https://github.com/metkm/ffmpeg-wrapper) (Tauri + Nuxt). None of its code or artwork is used here: this is a separate app, written from scratch.

`src/input.rs` is adapted from GPUI's `input` example (Zed Industries, Apache-2.0).
Text is drawn with `ab_glyph` (Apache-2.0).
AI models: 2xNomosUni_compact_multijpg_ldl (Philip Hofmann, CC BY 4.0) and realesr-general-x4v3 (Xintao Wang, BSD-3-Clause); see `dist/Trimmify/LISANSLAR.txt`, which goes with the build.

## License

No license: all rights reserved. You can read the code here, but not copy, change or share it without permission. The parts by others above keep their own licenses.
