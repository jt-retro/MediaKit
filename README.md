# MediaKit

A fast, compact, all-in-one local media studio for Windows built with **Rust + Tauri v2** — zero cloud uploads, zero watermarks, zero subscriptions.

<img src="Demo.gif" alt="MediaKit Demo" width="100%" />
[Demo.webm](https://github.com/user-attachments/assets/af2a126e-0cf7-41a3-bfa4-82d9c2f31c73)

## Tools Included

- **Video Trim & Crop** — 60 FPS timeline with live thumbnail filmstrip, frame stepping (`-1f`/`+1f`), lossless instant trim or GPU/CPU re-encode, visual crop box with aspect presets (`16:9`, `9:16`, `1:1`, `4:5`, `4:3`, `21:9`, Banner), rotate, flip, speed, mute, and 1-click **Grab Frame** / **Edit Frame**.
- **GIF Maker** — Create crisp GIFs from videos, edit & optimize existing `.gif` files on a scrubbable timeline, or build animations from image sequences. Includes visual crop, speed, reverse, boomerang, classic **White Top Caption Bar**, overlay text, palette/dither/color controls, loop count, and target MB auto-fit.
- **Compress** — Target exact file sizes for **Discord Free (10 MB)**, **WhatsApp (16 MB)**, **Nitro Basic (50 MB)**, **Discord Nitro (500 MB)**, or any custom MB with smart resolution scaling and hardware/CPU encoding.
- **Audio Studio** — Interactive waveform trimmer & video-to-audio extractor with **real-time Web Audio EQ & Volume preview**, Bass/Treble EQ, Pitch Shift, Speed, Normalize, Noise Reduction, Silence Trimmer, Reverse, Fade In/Out, and `MP3`, `WAV`, `FLAC`, `M4A`, `OGG`, `Opus` export.
- **Merge & Mux** — Join multiple video clips back-to-back with automatic resolution matching, or replace/mix a video's audio track.
- **Photo Editor** — Live canvas editor with cursor-anchored zoom & pan, color adjustments & sharpen, **Indexed Color** quantization & dithering, visual crop/rotate/flip/resize, **Draw** tools (brush, line, arrow, shapes, pixelate censor, magic wand background remover, eyedropper, draggable text captions), **Frame** (screenshot beautifier with rounded corners, shadow, backdrops & white top caption bar), Undo/Redo, and 1-click Copy to Clipboard.
- **Collage Maker** — Multi-photo layouts (`2 Side`, `2 Stack`, `3 Cols`, `1+2`, `2+1`, `2×2`, `2×3`, `3×3`, `Bento`) with interactive drag-to-pan, scroll-to-zoom, rotation, flip, spacing, rounded corners, and 1-click swap.
- **Batch File Converter** — Convert video, audio, and images in bulk (`MP4`, `WebM`, `MKV`, `MOV`, `GIF`, `MP3`, `WAV`, `FLAC`, `M4A`, `OGG`, `Opus`, `PNG`, `JPG`, `WebP`, `BMP`, `ICO`) with parallel image processing and optional metadata stripping.
- **Screen Record** — Multi-monitor or custom region recording (`15 / 30 / 60 fps`) with a click-through, resizable on-screen capture frame featuring **Record, Pause, Resume, and Stop** controls (hidden from the recorded MP4) and 1-click handoff to Trim, GIF, or Compress.
- **Link Downloader** — Download single clips or extract MP3/WAV audio from YouTube, X, TikTok, Reddit, Instagram, Twitch, and more, then send straight to Trim, GIF, Compress, or Audio.
- **PDF Tools** — Native **Images → PDF** (Auto/A4/Letter + margins), **Merge PDFs**, and **Split / Extract Pages** (`1-3, 5, 8-10`).

## Quick Start (Windows)

1. Download **`MediaKit.exe`** from [Releases](../../releases) and double-click it — no installer required.
2. On first launch, click **Install** when prompted if you want Video, GIF, Audio, or Screen Record features (saved cleanly under `%LOCALAPPDATA%\MediaKit\bin\`). Photo Editor, Collage Maker, Image Converter, and PDF Tools work immediately with zero downloads.
3. Drag and drop any file into the window — or press `Ctrl+V` to paste a screenshot straight into Photo Editor.

## Building From Source

Requirements: Windows 10/11, [Rust](https://rustup.rs/), and Visual Studio C++ Build Tools.

```powershell
cd src-tauri
cargo build --release
```

The standalone executable is output to `target/release/mediakit.exe`.

## License

MIT
