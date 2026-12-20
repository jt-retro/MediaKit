# MediaKit

A fast, all-in-one local media studio for Windows built with **Rust + Tauri v2** — zero cloud uploads, zero watermarks, zero subscriptions.

## Tools Included

- **Video Trim & Crop** — Frame-accurate timeline scrubbing, lossless fast trim or re-encode, interactive visual crop box with aspect ratio presets (`16:9`, `9:16`, `1:1`, `4:5`, `4:3`, `21:9`), rotate, flip, speed, and mute.
- **GIF Maker** — High-quality 2-pass palette GIFs from video (custom FPS, width, speed, reverse, boomerang, top/bottom meme captions, target MB fit) or from image sequences.
- **Discord Fit (Target Size Compressor)** — True 2-pass FFmpeg bitrate calculation to hit **Discord Free (10 MB)**, **WhatsApp (16 MB)**, **Nitro Basic (50 MB)**, **Nitro (500 MB)**, or any custom MB with crisp quality and automatic resolution scaling.
- **Audio Trimmer & Extractor** — Visual waveform trimmer for audio files or audio extracted straight from videos, with volume boost, fade in/out, and `MP3`, `WAV`, `FLAC`, `M4A`, `OGG`, `Opus` export.
- **Photo Editor** — Non-destructive live canvas editor with adjustments (brightness, contrast, saturation, warmth, blur, vignette, grayscale, sepia), visual crop/rotate/flip/resize, brush/arrow/rectangle/blur-censor/text annotations, undo/redo, and 1-click Copy to Clipboard.
- **Collage Maker** — Multi-photo drag-and-drop layouts (`2×1`, `1×2`, `1+2`, `2×2`, `2×3`, `3×3`, `Bento`) with gap, corner radius, aspect ratio, background color, and per-cell pan/zoom/swap.
- **Batch File Converter** — Convert video, audio, and images in bulk (`MP4`, `WebM`, `MKV`, `MOV`, `GIF`, `MP3`, `WAV`, `FLAC`, `M4A`, `OGG`, `Opus`, `PNG`, `JPG`, `WebP`, `BMP`, `ICO`).

## Quick Start (Windows)

1. Download **`MediaKit.exe`** from [Releases](../../releases) and double-click it.
2. On first launch, click **Download Portable FFmpeg** once (stored in `%LOCALAPPDATA%\MediaKit\bin\` — no manual install or PATH setup needed).
3. Drag and drop any file into the window to start editing.

## Building From Source

Requirements: Windows 10/11, [Rust](https://rustup.rs/), and Visual Studio C++ Build Tools.

```powershell
cd src-tauri
cargo build --release
```

## License

MIT
