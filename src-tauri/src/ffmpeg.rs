use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::win_native::CREATE_NO_WINDOW;

const FFMPEG_ZIP_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

#[derive(Debug, Clone, Serialize)]
pub struct FfmpegStatus {
    pub ready: bool,
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
    pub source: String,
    pub gpu_encoder: String, // "h264_nvenc", "h264_amf", "h264_qsv", or ""
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaInfo {
    pub path: String,
    pub filename: String,
    pub size: u64,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub has_video: bool,
    pub has_audio: bool,
    pub bitrate: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportResult {
    pub ok: bool,
    pub output_path: String,
    pub filename: String,
    pub size: u64,
    pub original_size: u64,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrimCropReq {
    pub input_path: String,
    pub start: f64,
    pub end: f64,
    pub fast_copy: bool,
    pub crop_x: Option<u32>,
    pub crop_y: Option<u32>,
    pub crop_w: Option<u32>,
    pub crop_h: Option<u32>,
    pub rotate: i32, // 0, 90, 180, 270
    pub flip_h: bool,
    pub flip_v: bool,
    pub mute: bool,
    pub speed: f64,
    pub crf: u32,
    pub output_ext: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoToGifReq {
    pub input_path: String,
    pub start: f64,
    pub end: f64,
    pub fps: u32,
    pub width: u32, // 0 = original
    pub speed: f64,
    pub reverse: bool,
    pub boomerang: bool,
    pub top_text: String,
    pub bottom_text: String,
    pub crop_x: Option<u32>,
    pub crop_y: Option<u32>,
    pub crop_w: Option<u32>,
    pub crop_h: Option<u32>,
    pub max_mb: f64, // 0 = no cap
    #[serde(default = "default_gif_colors")]
    pub max_colors: u32, // 16..256
    #[serde(default = "default_gif_dither")]
    pub dither: String, // bayer, floyd_steinberg, none
    #[serde(default = "default_gif_stats")]
    pub stats_mode: String, // diff, full, single
    #[serde(default)]
    pub loop_count: i32, // 0 = forever, 1..N
}

fn default_gif_colors() -> u32 { 256 }
fn default_gif_dither() -> String { "bayer".to_string() }
fn default_gif_stats() -> String { "diff".to_string() }

#[derive(Debug, Clone, Deserialize)]
pub struct ImagesToGifReq {
    pub image_paths: Vec<String>,
    pub delay_ms: u32,
    pub width: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DiscordFitReq {
    pub input_path: String,
    pub start: f64,
    pub end: f64,
    pub target_mb: f64,
    pub mute: bool,
    pub max_height: u32, // 0 = auto
    pub fps: u32,        // 0 = keep original
}

#[derive(Debug, Clone, Deserialize)]
pub struct AudioTrimReq {
    pub input_path: String,
    pub start: f64,
    pub end: f64,
    pub format: String, // mp3, wav, flac, m4a, ogg, opus
    pub bitrate_kbps: u32,
    pub volume_db: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub speed: f64,
    #[serde(default)]
    pub normalize: bool,
    #[serde(default)]
    pub denoise: bool,
    #[serde(default)]
    pub trim_silence: bool,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default)]
    pub bass_db: f64,
    #[serde(default)]
    pub treble_db: f64,
    #[serde(default)]
    pub pitch_semitones: f64,
    #[serde(default)]
    pub channels: u32, // 0 = keep, 1 = mono, 2 = stereo
    #[serde(default)]
    pub sample_rate: u32, // 0 = keep, 44100, 48000
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConvertFileReq {
    pub input_path: String,
    pub target_format: String,
    pub quality: String, // high, balanced, small
    pub max_height: u32, // 0 = keep
    #[serde(default)]
    pub strip_metadata: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergeVideosReq {
    pub video_paths: Vec<String>,
    pub output_ext: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MuxAudioReq {
    pub video_path: String,
    pub audio_path: String,
    pub mix_original: bool,
    pub audio_volume: f64, // 0.0..2.0
    pub shortest: bool,
}

pub fn detect_gpu_encoder(ffmpeg_path: &str) -> String {
    if ffmpeg_path.is_empty() {
        return String::new();
    }
    for enc in ["h264_nvenc", "h264_amf", "h264_qsv"] {
        let ok = std::process::Command::new(ffmpeg_path)
            .args([
                "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.05",
                "-c:v", enc, "-frames:v", "1", "-f", "null", "NUL",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return enc.to_string();
        }
    }
    String::new()
}

fn push_h264_encoder(args: &mut Vec<String>, gpu_enc: &str, crf: u32) {
    match gpu_enc {
        "h264_nvenc" => {
            args.extend([
                "-c:v".into(), "h264_nvenc".into(),
                "-preset".into(), "p4".into(),
                "-rc".into(), "vbr".into(),
                "-cq".into(), crf.to_string(),
                "-b:v".into(), "0".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        "h264_amf" => {
            args.extend([
                "-c:v".into(), "h264_amf".into(),
                "-quality".into(), "balanced".into(),
                "-rc".into(), "cqp".into(),
                "-qp_i".into(), crf.to_string(),
                "-qp_p".into(), crf.to_string(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        "h264_qsv" => {
            args.extend([
                "-c:v".into(), "h264_qsv".into(),
                "-preset".into(), "faster".into(),
                "-global_quality".into(), crf.to_string(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        _ => {
            args.extend([
                "-c:v".into(), "libx264".into(),
                "-preset".into(), "veryfast".into(),
                "-crf".into(), crf.to_string(),
                "-threads".into(), "0".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
    }
}

pub fn locate_ffmpeg(bin_dir: &Path) -> FfmpegStatus {
    let local_ff = bin_dir.join("ffmpeg.exe");
    let local_fp = bin_dir.join("ffprobe.exe");
    if local_ff.is_file() && local_fp.is_file() {
        return FfmpegStatus {
            ready: true,
            ffmpeg_path: local_ff.to_string_lossy().to_string(),
            ffprobe_path: local_fp.to_string_lossy().to_string(),
            source: "portable".to_string(),
            gpu_encoder: String::new(),
        };
    }

    // Check system PATH
    let sys_ff = std::process::Command::new("where")
        .arg("ffmpeg.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| if o.status.success() { String::from_utf8(o.stdout).ok() } else { None })
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .filter(|s| !s.is_empty());

    let sys_fp = std::process::Command::new("where")
        .arg("ffprobe.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| if o.status.success() { String::from_utf8(o.stdout).ok() } else { None })
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .filter(|s| !s.is_empty());

    if let (Some(ff), Some(fp)) = (sys_ff, sys_fp) {
        return FfmpegStatus {
            ready: true,
            ffmpeg_path: ff,
            ffprobe_path: fp,
            source: "system".to_string(),
            gpu_encoder: String::new(),
        };
    }

    FfmpegStatus {
        ready: false,
        ffmpeg_path: String::new(),
        ffprobe_path: String::new(),
        source: "missing".to_string(),
        gpu_encoder: String::new(),
    }
}

pub async fn download_portable_ffmpeg<F>(bin_dir: &Path, mut on_progress: F) -> Result<FfmpegStatus, String>
where
    F: FnMut(u32, String),
{
    fs::create_dir_all(bin_dir).map_err(|e| e.to_string())?;
    let zip_path = bin_dir.join("ffmpeg_download.zip");
    let extract_dir = bin_dir.join("_extract_tmp");
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&extract_dir);

    on_progress(2, "Connecting to FFmpeg release server...".to_string());

    // Use Windows built-in PowerShell with streaming HttpClient / WebClient progress
    let ps_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$url = '{url}'
$out = '{zip}'
$req = [System.Net.HttpWebRequest]::Create($url)
$req.AllowAutoRedirect = $true
$req.UserAgent = 'MediaKit/1.0'
$resp = $req.GetResponse()
$total = $resp.ContentLength
$inStream = $resp.GetResponseStream()
$outStream = [System.IO.File]::Create($out)
$buf = New-Object byte[] 131072
$readTotal = 0L
$lastPct = -1
while (($n = $inStream.Read($buf, 0, $buf.Length)) -gt 0) {{
    $outStream.Write($buf, 0, $n)
    $readTotal += $n
    if ($total -gt 0) {{
        $pct = [int](($readTotal * 85) / $total)
        if ($pct -ne $lastPct) {{
            $mb = [math]::Round($readTotal / 1MB, 1)
            $totMb = [math]::Round($total / 1MB, 1)
            Write-Output "PCT:$pct|Downloading FFmpeg ($mb / $totMb MB)..."
            $lastPct = $pct
        }}
    }}
}}
$outStream.Close()
$inStream.Close()
$resp.Close()
Write-Output "PCT:88|Extracting ffmpeg.exe and ffprobe.exe..."
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($out)
foreach ($entry in $zip.Entries) {{
    if ($entry.Name -eq 'ffmpeg.exe' -or $entry.Name -eq 'ffprobe.exe') {{
        $dest = Join-Path '{bin}' $entry.Name
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
    }}
}}
$zip.Dispose()
Remove-Item -Force $out -ErrorAction SilentlyContinue
Write-Output "PCT:100|FFmpeg ready!"
"#,
        url = FFMPEG_ZIP_URL,
        zip = zip_path.to_string_lossy().replace('\'', "''"),
        bin = bin_dir.to_string_lossy().replace('\'', "''"),
    );

    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start downloader: {e}"))?;

    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if let Some(rest) = line.strip_prefix("PCT:") {
                if let Some((pct_s, msg)) = rest.split_once('|') {
                    if let Ok(pct) = pct_s.trim().parse::<u32>() {
                        on_progress(pct.min(100), msg.to_string());
                    }
                }
            }
        }
    }

    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&zip_path);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Download failed — check your internet connection".to_string()
        } else {
            err
        });
    }

    let st = locate_ffmpeg(bin_dir);
    if st.ready {
        Ok(st)
    } else {
        Err("Extraction finished but ffmpeg.exe was not found".to_string())
    }
}

pub fn unique_output_path(out_dir: &Path, stem: &str, suffix: &str, ext: &str) -> PathBuf {
    let _ = fs::create_dir_all(out_dir);
    let clean_stem: String = stem
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let clean_stem = if clean_stem.trim().is_empty() {
        "MediaKit".to_string()
    } else {
        clean_stem.trim().to_string()
    };
    let clean_ext = ext.trim_start_matches('.').to_lowercase();
    let base = if suffix.is_empty() {
        format!("{clean_stem}.{clean_ext}")
    } else {
        format!("{clean_stem}_{suffix}.{clean_ext}")
    };
    let mut candidate = out_dir.join(&base);
    let mut idx = 1u32;
    while candidate.exists() {
        let alt = if suffix.is_empty() {
            format!("{clean_stem} ({idx}).{clean_ext}")
        } else {
            format!("{clean_stem}_{suffix} ({idx}).{clean_ext}")
        };
        candidate = out_dir.join(alt);
        idx += 1;
    }
    candidate
}

pub async fn probe_media(bin_dir: &Path, path: &str) -> Result<MediaInfo, String> {
    let p = Path::new(path);
    if !p.is_file() {
        return Err("File does not exist".to_string());
    }
    let filename = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);

    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        // Fallback for images without FFmpeg
        if let Ok((w, h)) = image::image_dimensions(p) {
            return Ok(MediaInfo {
                path: path.to_string(),
                filename,
                size,
                duration: 0.0,
                width: w,
                height: h,
                fps: 0.0,
                video_codec: "image".to_string(),
                audio_codec: String::new(),
                has_video: true,
                has_audio: false,
                bitrate: 0,
            });
        }
        return Err("FFmpeg not installed yet".to_string());
    }

    let out = Command::new(&st.ffprobe_path)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            path,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .await
        .map_err(|e| format!("ffprobe failed: {e}"))?;

    if !out.status.success() {
        return Err("Could not read media metadata".to_string());
    }

    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let format = v.get("format");
    let duration = format
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let bitrate = format
        .and_then(|f| f.get("bit_rate"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 0.0f64;
    let mut video_codec = String::new();
    let mut audio_codec = String::new();
    let mut has_video = false;
    let mut has_audio = false;

    if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            let ctype = s.get("codec_type").and_then(|x| x.as_str()).unwrap_or("");
            if ctype == "video" && !has_video {
                has_video = true;
                width = s.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                height = s.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                video_codec = s
                    .get("codec_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(fr) = s.get("avg_frame_rate").and_then(|x| x.as_str()) {
                    if let Some((a, b)) = fr.split_once('/') {
                        let na = a.parse::<f64>().unwrap_or(0.0);
                        let nb = b.parse::<f64>().unwrap_or(1.0);
                        if nb > 0.0 {
                            fps = (na / nb * 100.0).round() / 100.0;
                        }
                    }
                }
            } else if ctype == "audio" && !has_audio {
                has_audio = true;
                audio_codec = s
                    .get("codec_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
    }

    Ok(MediaInfo {
        path: path.to_string(),
        filename,
        size,
        duration,
        width,
        height,
        fps,
        video_codec,
        audio_codec,
        has_video,
        has_audio,
        bitrate,
    })
}

pub async fn run_ffmpeg_progress<F>(
    ffmpeg_path: &str,
    args: &[String],
    expected_duration: f64,
    pct_offset: u32,
    pct_span: u32,
    label: &str,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u32, String),
{
    let mut full_args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
    ];
    full_args.extend(args.iter().cloned());

    let mut child = Command::new(ffmpeg_path)
        .args(&full_args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch FFmpeg: {e}"))?;

    on_progress(pct_offset, label.to_string());

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(us_str) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = us_str.trim().parse::<f64>() {
                    if expected_duration > 0.05 {
                        let frac = (us / 1_000_000.0 / expected_duration).clamp(0.0, 1.0);
                        let pct = pct_offset + (frac * pct_span as f64).round() as u32;
                        on_progress(pct.min(99), label.to_string());
                    }
                }
            }
        }
    }

    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "FFmpeg processing failed".to_string()
        } else {
            err
        });
    }
    Ok(())
}

fn atempo_chain(speed: f64) -> String {
    let mut s = speed.clamp(0.25, 4.0);
    let mut filters = Vec::new();
    while s > 2.0 {
        filters.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        filters.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    filters.push(format!("atempo={s:.3}"));
    filters.join(",")
}

fn escape_drawtext(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%")
}

pub async fn trim_crop_video<F>(
    bin_dir: &Path,
    out_dir: &Path,
    gpu_enc: &str,
    req: TrimCropReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    let in_path = Path::new(&req.input_path);
    let orig_size = fs::metadata(in_path).map(|m| m.len()).unwrap_or(0);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let ext = if req.output_ext.is_empty() {
        "mp4".to_string()
    } else {
        req.output_ext.to_lowercase()
    };

    let has_crop = req.crop_w.unwrap_or(0) > 8 && req.crop_h.unwrap_or(0) > 8;
    let speed = if req.speed <= 0.0 { 1.0 } else { req.speed.clamp(0.25, 4.0) };
    let needs_reencode = !req.fast_copy
        || has_crop
        || req.rotate != 0
        || req.flip_h
        || req.flip_v
        || (speed - 1.0).abs() > 0.01
        || ext == "webm";

    let dur = (req.end - req.start).max(0.1) / speed;
    let out_path = unique_output_path(out_dir, stem, "trimmed", &ext);
    let mut args: Vec<String> = Vec::new();

    if req.start > 0.01 {
        args.extend(["-ss".into(), format!("{:.3}", req.start)]);
    }
    args.extend(["-i".into(), req.input_path.clone()]);
    if req.end > req.start + 0.05 {
        args.extend(["-t".into(), format!("{:.3}", req.end - req.start)]);
    }

    if !needs_reencode {
        args.extend(["-c:v".into(), "copy".into()]);
        if req.mute {
            args.push("-an".into());
        } else {
            args.extend(["-c:a".into(), "copy".into()]);
        }
        if ext == "mp4" || ext == "mov" {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }
    } else {
        let mut vf: Vec<String> = Vec::new();
        if has_crop {
            let cw = (req.crop_w.unwrap() / 2) * 2;
            let ch = (req.crop_h.unwrap() / 2) * 2;
            let cx = req.crop_x.unwrap_or(0);
            let cy = req.crop_y.unwrap_or(0);
            vf.push(format!("crop={cw}:{ch}:{cx}:{cy}"));
        }
        match req.rotate {
            90 => vf.push("transpose=1".into()),
            180 => vf.push("transpose=1,transpose=1".into()),
            270 => vf.push("transpose=2".into()),
            _ => {}
        }
        if req.flip_h {
            vf.push("hflip".into());
        }
        if req.flip_v {
            vf.push("vflip".into());
        }
        if (speed - 1.0).abs() > 0.01 {
            vf.push(format!("setpts=PTS/{speed:.3}"));
        }
        // Ensure even dimensions for libx264
        vf.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        args.extend(["-vf".into(), vf.join(",")]);

        let crf = req.crf.clamp(14, 34);
        if ext == "webm" {
            args.extend(["-c:v".into(), "libvpx-vp9".into(), "-crf".into(), crf.to_string(), "-b:v".into(), "0".into(), "-deadline".into(), "realtime".into(), "-cpu-used".into(), "4".into()]);
        } else {
            push_h264_encoder(&mut args, gpu_enc, crf);
        }

        if req.mute {
            args.push("-an".into());
        } else {
            if (speed - 1.0).abs() > 0.01 {
                args.extend(["-af".into(), atempo_chain(speed)]);
            }
            if ext == "webm" {
                args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), "128k".into()]);
            } else {
                args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
            }
        }
        if ext == "mp4" || ext == "mov" {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }
    }
    args.push(out_path.to_string_lossy().to_string());

    run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 5, 92, "Exporting video...", &mut on_progress).await?;
    on_progress(100, "Done!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: orig_size,
        message: if !needs_reencode { "Lossless trim complete" } else { "Export complete" }.to_string(),
    })
}

pub async fn video_to_gif<F>(
    bin_dir: &Path,
    out_dir: &Path,
    req: VideoToGifReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    let in_path = Path::new(&req.input_path);
    let orig_size = fs::metadata(in_path).map(|m| m.len()).unwrap_or(0);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let out_path = unique_output_path(out_dir, stem, "gif", "gif");

    let speed = if req.speed <= 0.0 { 1.0 } else { req.speed.clamp(0.25, 4.0) };
    let base_dur = (req.end - req.start).max(0.2) / speed;
    let expected_dur = if req.boomerang { base_dur * 2.0 } else { base_dur };

    let mut cur_fps = req.fps.clamp(5, 30);
    let mut cur_width = req.width;

    let font_path = if Path::new("C:/Windows/Fonts/impact.ttf").is_file() {
        "C\\:/Windows/Fonts/impact.ttf"
    } else {
        "C\\:/Windows/Fonts/arialbd.ttf"
    };

    for attempt in 0..3 {
        let mut chain: Vec<String> = Vec::new();
        if req.crop_w.unwrap_or(0) > 8 && req.crop_h.unwrap_or(0) > 8 {
            chain.push(format!(
                "crop={}:{}:{}:{}",
                req.crop_w.unwrap(),
                req.crop_h.unwrap(),
                req.crop_x.unwrap_or(0),
                req.crop_y.unwrap_or(0)
            ));
        }
        if (speed - 1.0).abs() > 0.01 {
            chain.push(format!("setpts=PTS/{speed:.3}"));
        }
        chain.push(format!("fps={cur_fps}"));
        if cur_width > 0 {
            chain.push(format!("scale={cur_width}:-1:flags=lanczos"));
        }
        if !req.top_text.trim().is_empty() {
            let txt = escape_drawtext(req.top_text.trim());
            chain.push(format!(
                "drawtext=fontfile='{font_path}':text='{txt}':fontcolor=white:bordercolor=black:borderw=3:fontsize=h/10:x=(w-text_w)/2:y=h*0.04"
            ));
        }
        if !req.bottom_text.trim().is_empty() {
            let txt = escape_drawtext(req.bottom_text.trim());
            chain.push(format!(
                "drawtext=fontfile='{font_path}':text='{txt}':fontcolor=white:bordercolor=black:borderw=3:fontsize=h/10:x=(w-text_w)/2:y=h-text_h-h*0.05"
            ));
        }

        let base_vf = chain.join(",");
        let max_colors = req.max_colors.clamp(16, 256);
        let stats_mode = match req.stats_mode.as_str() {
            "full" => "full",
            "single" => "single",
            _ => "diff",
        };
        let dither_opt = match req.dither.as_str() {
            "floyd_steinberg" => "dither=floyd_steinberg",
            "none" => "dither=none",
            _ => "dither=bayer:bayer_scale=3",
        };
        let pal_gen = format!("palettegen=max_colors={max_colors}:stats_mode={stats_mode}");
        let pal_use = if stats_mode == "single" {
            format!("paletteuse=new=1:{dither_opt}")
        } else {
            format!("paletteuse={dither_opt}")
        };

        let complex = if req.boomerang {
            format!(
                "[0:v]{base_vf},split[fwd][rev0];[rev0]reverse[rev];[fwd][rev]concat=n=2:v=1:a=0,split[s0][s1];[s0]{pal_gen}[p];[s1][p]{pal_use}"
            )
        } else if req.reverse {
            format!(
                "[0:v]{base_vf},reverse,split[s0][s1];[s0]{pal_gen}[p];[s1][p]{pal_use}"
            )
        } else {
            format!(
                "[0:v]{base_vf},split[s0][s1];[s0]{pal_gen}[p];[s1][p]{pal_use}"
            )
        };

        let mut args: Vec<String> = Vec::new();
        if req.start > 0.01 {
            args.extend(["-ss".into(), format!("{:.3}", req.start)]);
        }
        if req.end > req.start + 0.05 {
            args.extend(["-t".into(), format!("{:.3}", req.end - req.start)]);
        }
        let loop_val = req.loop_count.max(0).to_string();
        args.extend([
            "-i".into(),
            req.input_path.clone(),
            "-filter_complex".into(),
            complex,
            "-loop".into(),
            loop_val,
            out_path.to_string_lossy().to_string(),
        ]);

        let lbl = if attempt == 0 {
            "Building palette & encoding GIF...".to_string()
        } else {
            format!("Fitting under {:.1} MB (retry {}, {}px @ {}fps)...", req.max_mb, attempt, cur_width, cur_fps)
        };
        run_ffmpeg_progress(&st.ffmpeg_path, &args, expected_dur, 5, 90, &lbl, &mut on_progress).await?;

        let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
        if req.max_mb <= 0.0 || (out_size as f64) <= req.max_mb * 1024.0 * 1024.0 * 0.98 || attempt == 2 {
            on_progress(100, "GIF ready!".to_string());
            return Ok(ExportResult {
                ok: true,
                filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
                output_path: out_path.to_string_lossy().to_string(),
                size: out_size,
                original_size: orig_size,
                message: format!("GIF created ({cur_fps} fps)"),
            });
        }
        // Shrink width & FPS proportionally to hit target size
        cur_width = if cur_width == 0 { 480 } else { ((cur_width as f64) * 0.78).max(240.0) as u32 };
        cur_fps = ((cur_fps as f64) * 0.80).max(8.0) as u32;
    }

    Err("Failed to create GIF".to_string())
}

pub async fn images_to_gif<F>(
    bin_dir: &Path,
    out_dir: &Path,
    req: ImagesToGifReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    if req.image_paths.is_empty() {
        return Err("Add at least 2 images".to_string());
    }
    let width = req.width.clamp(160, 1280);
    let delay_sec = (req.delay_ms.max(40) as f64) / 1000.0;
    let list_path = std::env::temp_dir().join(format!("mediakit_concat_{}.txt", chrono::Local::now().timestamp_millis()));
    let mut txt = String::new();
    for p in &req.image_paths {
        let escaped = p.replace('\\', "/").replace('\'', "'\\''");
        txt.push_str(&format!("file '{escaped}'\nduration {delay_sec:.3}\n"));
    }
    if let Some(last) = req.image_paths.last() {
        let escaped = last.replace('\\', "/").replace('\'', "'\\''");
        txt.push_str(&format!("file '{escaped}'\n"));
    }
    fs::write(&list_path, &txt).map_err(|e| e.to_string())?;

    let out_path = unique_output_path(out_dir, "Animation", "gif", "gif");
    let vf = format!(
        "scale={width}:{width}:force_original_aspect_ratio=decrease,pad={width}:{width}:(ow-iw)/2:(oh-ih)/2:color=#1e1f22,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3"
    );
    let args = vec![
        "-f".into(), "concat".into(),
        "-safe".into(), "0".into(),
        "-i".into(), list_path.to_string_lossy().to_string(),
        "-filter_complex".into(), vf,
        "-loop".into(), "0".into(),
        out_path.to_string_lossy().to_string(),
    ];

    let total_dur = delay_sec * (req.image_paths.len() as f64);
    let res = run_ffmpeg_progress(&st.ffmpeg_path, &args, total_dur, 10, 85, "Building GIF from images...", &mut on_progress).await;
    let _ = fs::remove_file(&list_path);
    res?;
    on_progress(100, "GIF ready!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: 0,
        message: format!("Created GIF from {} images", req.image_paths.len()),
    })
}

pub async fn compress_to_target_size<F>(
    bin_dir: &Path,
    out_dir: &Path,
    gpu_enc: &str,
    req: DiscordFitReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    let info = probe_media(bin_dir, &req.input_path).await?;
    let start = req.start.max(0.0);
    let end = if req.end > start + 0.1 { req.end } else { info.duration };
    let dur = (end - start).max(0.5);

    // Target 93% of cap to account for MP4 muxing overhead so Discord NEVER rejects it
    let safe_bytes = req.target_mb.max(0.5) * 1024.0 * 1024.0 * 0.93;
    let total_kbps = (safe_bytes * 8.0) / dur / 1000.0;

    let audio_kbps: f64 = if req.mute || !info.has_audio {
        0.0
    } else if total_kbps < 260.0 {
        48.0
    } else if total_kbps < 650.0 {
        64.0
    } else if total_kbps < 1800.0 {
        96.0
    } else {
        128.0
    };

    let video_kbps = (total_kbps - audio_kbps).max(80.0);

    // Smart auto-resolution so tight bitrates look sharp instead of blocky
    let target_h = if req.max_height > 0 {
        req.max_height
    } else if video_kbps < 350.0 {
        360
    } else if video_kbps < 850.0 {
        480
    } else if video_kbps < 2200.0 {
        720
    } else {
        1080
    };

    let mut vf_parts: Vec<String> = Vec::new();
    if info.height > target_h && target_h > 0 {
        vf_parts.push(format!("scale=-2:{target_h}"));
    } else {
        vf_parts.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
    }
    if req.fps > 0 {
        vf_parts.push(format!("fps={}", req.fps.clamp(15, 60)));
    }
    let vf = vf_parts.join(",");

    let in_path = Path::new(&req.input_path);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let tag = format!("{}MB", req.target_mb.round() as u32);
    let out_path = unique_output_path(out_dir, stem, &tag, "mp4");
    let passlog = std::env::temp_dir().join(format!("mediakit_2pass_{}", chrono::Local::now().timestamp_millis()));
    let passlog_s = passlog.to_string_lossy().to_string();

    let mut trim_args: Vec<String> = Vec::new();
    if start > 0.01 {
        trim_args.extend(["-ss".into(), format!("{start:.3}")]);
    }
    trim_args.extend(["-i".into(), req.input_path.clone()]);
    if end < info.duration - 0.05 && end > start + 0.1 {
        trim_args.extend(["-t".into(), format!("{dur:.3}")]);
    }

    let v_br = format!("{}k", video_kbps.round() as u32);
    let v_max = format!("{}k", (video_kbps * 1.15).round() as u32);
    let v_buf = format!("{}k", (video_kbps * 1.8).round() as u32);

    if gpu_enc == "h264_nvenc" {
        // NVIDIA NVENC supports hardware 2-pass VBR in a single ultra-fast GPU pass!
        let mut nv = trim_args;
        nv.extend([
            "-vf".into(), vf,
            "-c:v".into(), "h264_nvenc".into(),
            "-preset".into(), "p4".into(),
            "-multipass".into(), "fullres".into(),
            "-rc".into(), "vbr".into(),
            "-b:v".into(), v_br,
            "-maxrate".into(), v_max,
            "-bufsize".into(), v_buf,
            "-pix_fmt".into(), "yuv420p".into(),
        ]);
        if audio_kbps <= 0.0 {
            nv.push("-an".into());
        } else {
            nv.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", audio_kbps as u32)]);
        }
        nv.extend(["-movflags".into(), "+faststart".into(), out_path.to_string_lossy().to_string()]);
        run_ffmpeg_progress(&st.ffmpeg_path, &nv, dur, 5, 92, "Compressing on GPU...", &mut on_progress).await?;
    } else {
        // Pass 1 (CPU)
        let mut pass1 = trim_args.clone();
        pass1.extend([
            "-vf".into(), vf.clone(),
            "-c:v".into(), "libx264".into(),
            "-preset".into(), "fast".into(),
            "-b:v".into(), v_br.clone(),
            "-maxrate".into(), v_max.clone(),
            "-bufsize".into(), v_buf.clone(),
            "-threads".into(), "0".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-pass".into(), "1".into(),
            "-passlogfile".into(), passlog_s.clone(),
            "-an".into(),
            "-f".into(), "mp4".into(),
            "NUL".into(),
        ]);
        run_ffmpeg_progress(&st.ffmpeg_path, &pass1, dur, 2, 46, "Pass 1/2 — Analyzing video...", &mut on_progress).await?;

        // Pass 2 (CPU)
        let mut pass2 = trim_args;
        pass2.extend([
            "-vf".into(), vf,
            "-c:v".into(), "libx264".into(),
            "-preset".into(), "fast".into(),
            "-b:v".into(), v_br,
            "-maxrate".into(), v_max,
            "-bufsize".into(), v_buf,
            "-threads".into(), "0".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-pass".into(), "2".into(),
            "-passlogfile".into(), passlog_s.clone(),
        ]);
        if audio_kbps <= 0.0 {
            pass2.push("-an".into());
        } else {
            pass2.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{}k", audio_kbps as u32)]);
        }
        pass2.extend(["-movflags".into(), "+faststart".into(), out_path.to_string_lossy().to_string()]);

        let res = run_ffmpeg_progress(&st.ffmpeg_path, &pass2, dur, 50, 48, "Pass 2/2 — Encoding target size...", &mut on_progress).await;
        let _ = fs::remove_file(format!("{passlog_s}-0.log"));
        let _ = fs::remove_file(format!("{passlog_s}-0.log.mbtree"));
        res?;
    }

    on_progress(100, "Ready for Discord!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: info.size,
        message: format!("Compressed to {:.2} MB", out_size as f64 / 1_048_576.0),
    })
}

pub async fn trim_extract_audio<F>(
    bin_dir: &Path,
    out_dir: &Path,
    req: AudioTrimReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    let in_path = Path::new(&req.input_path);
    let orig_size = fs::metadata(in_path).map(|m| m.len()).unwrap_or(0);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("audio");
    let fmt = req.format.to_lowercase();
    let ext = match fmt.as_str() {
        "mp3" | "wav" | "flac" | "m4a" | "ogg" | "opus" => fmt.as_str(),
        _ => "mp3",
    };
    let out_path = unique_output_path(out_dir, stem, "audio", ext);

    let speed = if req.speed <= 0.0 { 1.0 } else { req.speed.clamp(0.5, 2.0) };
    let dur = (req.end - req.start).max(0.2) / speed;

    let mut args: Vec<String> = Vec::new();
    if req.start > 0.01 {
        args.extend(["-ss".into(), format!("{:.3}", req.start)]);
    }
    args.extend(["-i".into(), req.input_path.clone()]);
    if req.end > req.start + 0.05 {
        args.extend(["-t".into(), format!("{:.3}", req.end - req.start)]);
    }
    args.push("-vn".into());

    let mut af: Vec<String> = Vec::new();
    if req.denoise {
        af.push("afftdn=nf=-25".to_string());
    }
    if req.trim_silence {
        af.push("silenceremove=start_periods=1:start_silence=0.1:start_threshold=-45dB,areverse,silenceremove=start_periods=1:start_silence=0.1:start_threshold=-45dB,areverse".to_string());
    }
    if req.bass_db.abs() > 0.2 {
        af.push(format!("bass=g={:.1}", req.bass_db.clamp(-12.0, 12.0)));
    }
    if req.treble_db.abs() > 0.2 {
        af.push(format!("treble=g={:.1}", req.treble_db.clamp(-12.0, 12.0)));
    }
    if req.pitch_semitones.abs() > 0.1 {
        let factor = 2.0f64.powf(req.pitch_semitones.clamp(-12.0, 12.0) / 12.0);
        let base_sr = if req.sample_rate > 0 { req.sample_rate } else { 48000 };
        let shifted = ((base_sr as f64) * factor).round() as u32;
        af.push(format!("asetrate={shifted},aresample={base_sr},{}", atempo_chain(1.0 / factor)));
    }
    if req.volume_db.abs() > 0.1 {
        af.push(format!("volume={:.1}dB", req.volume_db));
    }
    if (speed - 1.0).abs() > 0.01 {
        af.push(atempo_chain(speed));
    }
    if req.reverse {
        af.push("areverse".to_string());
    }
    if req.normalize {
        af.push("loudnorm=I=-16:TP=-1.5:LRA=11".to_string());
    }
    if req.fade_in > 0.05 {
        af.push(format!("afade=t=in:st=0:d={:.2}", req.fade_in));
    }
    if req.fade_out > 0.05 && dur > req.fade_out {
        af.push(format!("afade=t=out:st={:.2}:d={:.2}", (dur - req.fade_out).max(0.0), req.fade_out));
    }
    if !af.is_empty() {
        args.extend(["-af".into(), af.join(",")]);
    }
    if req.channels == 1 || req.channels == 2 {
        args.extend(["-ac".into(), req.channels.to_string()]);
    }
    if req.sample_rate == 44100 || req.sample_rate == 48000 {
        args.extend(["-ar".into(), req.sample_rate.to_string()]);
    }

    let br = format!("{}k", req.bitrate_kbps.clamp(64, 320));
    match ext {
        "mp3" => args.extend(["-c:a".into(), "libmp3lame".into(), "-b:a".into(), br]),
        "wav" => args.extend(["-c:a".into(), "pcm_s16le".into()]),
        "flac" => args.extend(["-c:a".into(), "flac".into()]),
        "m4a" => args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), br]),
        "ogg" => args.extend(["-c:a".into(), "libvorbis".into(), "-b:a".into(), br]),
        "opus" => args.extend(["-c:a".into(), "libopus".into(), "-b:a".into(), br]),
        _ => {}
    }
    args.push(out_path.to_string_lossy().to_string());

    run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 10, 88, "Exporting audio...", &mut on_progress).await?;
    on_progress(100, "Audio exported!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: orig_size,
        message: format!("Exported .{}", ext),
    })
}

pub async fn convert_file<F>(
    bin_dir: &Path,
    out_dir: &Path,
    gpu_enc: &str,
    req: ConvertFileReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let in_path = Path::new(&req.input_path);
    if !in_path.is_file() {
        return Err("Input file not found".to_string());
    }
    let orig_size = fs::metadata(in_path).map(|m| m.len()).unwrap_or(0);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("converted");
    let fmt = req.target_format.to_lowercase();

    // Native Rust fast image conversion (works even without FFmpeg!)
    if matches!(fmt.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "ico") {
        let out_ext = if fmt == "jpeg" { "jpg" } else { fmt.as_str() };
        let out_path = unique_output_path(out_dir, stem, "conv", out_ext);
        let src_p = in_path.to_path_buf();
        let dst_p = out_path.clone();
        let max_h = req.max_height;
        let q_mode = req.quality.clone();
        let fmt_c = out_ext.to_string();

        on_progress(30, format!("Converting {stem} to .{out_ext}..."));
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let mut img = image::open(&src_p).map_err(|e| format!("Not a supported image: {e}"))?;
            if max_h > 0 && img.height() > max_h {
                let new_w = ((img.width() as f64) * (max_h as f64 / img.height() as f64)).round() as u32;
                img = img.resize(new_w.max(1), max_h, image::imageops::FilterType::Lanczos3);
            }
            match fmt_c.as_str() {
                "jpg" => {
                    let q: u8 = match q_mode.as_str() { "high" => 95, "small" => 72, _ => 86 };
                    let mut f = fs::File::create(&dst_p).map_err(|e| e.to_string())?;
                    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, q);
                    enc.encode_image(&img.to_rgb8()).map_err(|e| e.to_string())?;
                }
                "ico" => {
                    let sq = img.resize(256, 256, image::imageops::FilterType::Lanczos3);
                    sq.save_with_format(&dst_p, image::ImageFormat::Ico).map_err(|e| e.to_string())?;
                }
                "png" => img.save_with_format(&dst_p, image::ImageFormat::Png).map_err(|e| e.to_string())?,
                "webp" => img.save_with_format(&dst_p, image::ImageFormat::WebP).map_err(|e| e.to_string())?,
                "bmp" => img.save_with_format(&dst_p, image::ImageFormat::Bmp).map_err(|e| e.to_string())?,
                _ => return Err("Unsupported image format".to_string()),
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())??;

        on_progress(100, "Converted!".to_string());
        let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
        return Ok(ExportResult {
            ok: true,
            filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
            output_path: out_path.to_string_lossy().to_string(),
            size: out_size,
            original_size: orig_size,
            message: format!("Converted to .{out_ext}"),
        });
    }

    // Audio / Video conversion via FFmpeg
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("FFmpeg is not downloaded yet".to_string());
    }
    let info = probe_media(bin_dir, &req.input_path).await.ok();
    let dur = info.as_ref().map(|i| i.duration).unwrap_or(0.0);

    if fmt == "gif" {
        return video_to_gif(
            bin_dir,
            out_dir,
            VideoToGifReq {
                input_path: req.input_path,
                start: 0.0,
                end: dur.max(1.0),
                fps: 15,
                width: if req.max_height > 0 { req.max_height } else { 480 },
                speed: 1.0,
                reverse: false,
                boomerang: false,
                top_text: String::new(),
                bottom_text: String::new(),
                crop_x: None,
                crop_y: None,
                crop_w: None,
                crop_h: None,
                max_mb: 0.0,
                max_colors: 256,
                dither: "bayer".to_string(),
                stats_mode: "diff".to_string(),
                loop_count: 0,
            },
            on_progress,
        )
        .await;
    }

    if matches!(fmt.as_str(), "mp3" | "wav" | "flac" | "m4a" | "ogg" | "opus") {
        let br = match req.quality.as_str() { "high" => 320, "small" => 128, _ => 192 };
        return trim_extract_audio(
            bin_dir,
            out_dir,
            AudioTrimReq {
                input_path: req.input_path,
                start: 0.0,
                end: dur,
                format: fmt,
                bitrate_kbps: br,
                volume_db: 0.0,
                fade_in: 0.0,
                fade_out: 0.0,
                speed: 1.0,
                normalize: false,
                denoise: false,
                trim_silence: false,
                reverse: false,
                bass_db: 0.0,
                treble_db: 0.0,
                pitch_semitones: 0.0,
                channels: 0,
                sample_rate: 0,
            },
            on_progress,
        )
        .await;
    }

    let out_ext = match fmt.as_str() {
        "mp4" | "mkv" | "mov" | "webm" | "avi" => fmt.as_str(),
        _ => "mp4",
    };
    let out_path = unique_output_path(out_dir, stem, "conv", out_ext);
    let crf: u32 = match req.quality.as_str() { "high" => 18, "small" => 28, _ => 23 };

    let mut args = vec!["-i".into(), req.input_path.clone()];
    if req.strip_metadata {
        args.extend(["-map_metadata".into(), "-1".into()]);
    }
    if req.max_height > 0 {
        args.extend(["-vf".into(), format!("scale=-2:'min(ih,{})'", req.max_height)]);
    } else {
        args.extend(["-vf".into(), "scale=trunc(iw/2)*2:trunc(ih/2)*2".into()]);
    }
    if out_ext == "webm" {
        args.extend([
            "-c:v".into(), "libvpx-vp9".into(), "-crf".into(), crf.to_string(), "-b:v".into(), "0".into(),
            "-deadline".into(), "realtime".into(), "-cpu-used".into(), "4".into(),
            "-c:a".into(), "libopus".into(), "-b:a".into(), "128k".into(),
        ]);
    } else {
        push_h264_encoder(&mut args, gpu_enc, crf);
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
        if out_ext == "mp4" || out_ext == "mov" {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }
    }
    args.push(out_path.to_string_lossy().to_string());

    run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 5, 92, &format!("Converting to .{out_ext}..."), &mut on_progress).await?;
    on_progress(100, "Converted!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: orig_size,
        message: format!("Converted to .{out_ext}"),
    })
}

pub async fn merge_videos<F>(
    bin_dir: &Path,
    out_dir: &Path,
    gpu_enc: &str,
    req: MergeVideosReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
    }
    if req.video_paths.len() < 2 {
        return Err("Add at least 2 videos to merge".to_string());
    }

    let first_info = probe_media(bin_dir, &req.video_paths[0]).await?;
    let tw = if first_info.width > 0 { (first_info.width / 2) * 2 } else { 1280 };
    let th = if first_info.height > 0 { (first_info.height / 2) * 2 } else { 720 };
    let mut total_dur = 0.0f64;
    let mut orig_total = 0u64;
    let mut has_any_audio = false;
    let mut infos = Vec::new();
    for p in &req.video_paths {
        let inf = probe_media(bin_dir, p).await?;
        total_dur += inf.duration;
        orig_total += inf.size;
        if inf.has_audio { has_any_audio = true; }
        infos.push(inf);
    }

    let ext = match req.output_ext.to_lowercase().as_str() {
        "mp4" | "mkv" | "mov" => req.output_ext.to_lowercase(),
        _ => "mp4".to_string(),
    };
    let out_path = unique_output_path(out_dir, "Merged", "", &ext);

    let mut args: Vec<String> = Vec::new();
    for p in &req.video_paths {
        args.extend(["-i".into(), p.clone()]);
    }

    let mut fc = String::new();
    let mut concat_in = String::new();
    for (i, inf) in infos.iter().enumerate() {
        fc.push_str(&format!(
            "[{i}:v]scale={tw}:{th}:force_original_aspect_ratio=decrease,pad={tw}:{th}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30[v{i}];"
        ));
        if has_any_audio {
            if inf.has_audio {
                fc.push_str(&format!("[{i}:a]aresample=48000,aformat=channel_layouts=stereo[a{i}];"));
            } else {
                fc.push_str(&format!("anullsrc=r=48000:cl=stereo:d={:.3}[a{i}];", inf.duration.max(0.1)));
            }
            concat_in.push_str(&format!("[v{i}][a{i}]"));
        } else {
            concat_in.push_str(&format!("[v{i}]"));
        }
    }
    let n = infos.len();
    if has_any_audio {
        fc.push_str(&format!("{concat_in}concat=n={n}:v=1:a=1[outv][outa]"));
    } else {
        fc.push_str(&format!("{concat_in}concat=n={n}:v=1:a=0[outv]"));
    }

    args.extend(["-filter_complex".into(), fc, "-map".into(), "[outv]".into()]);
    if has_any_audio {
        args.extend(["-map".into(), "[outa]".into()]);
    }
    push_h264_encoder(&mut args, gpu_enc, 21);
    if has_any_audio {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "160k".into()]);
    }
    if ext == "mp4" || ext == "mov" {
        args.extend(["-movflags".into(), "+faststart".into()]);
    }
    args.push(out_path.to_string_lossy().to_string());

    run_ffmpeg_progress(&st.ffmpeg_path, &args, total_dur.max(1.0), 5, 92, "Merging clips...", &mut on_progress).await?;
    on_progress(100, "Merged!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: orig_total,
        message: format!("Merged {n} clips"),
    })
}

pub async fn mux_video_audio<F>(
    bin_dir: &Path,
    out_dir: &Path,
    req: MuxAudioReq,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
    }
    let vinfo = probe_media(bin_dir, &req.video_path).await?;
    let stem = Path::new(&req.video_path).file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let out_path = unique_output_path(out_dir, stem, "muxed", "mp4");
    let vol = req.audio_volume.clamp(0.1, 2.5);

    let mut args = vec![
        "-i".into(), req.video_path.clone(),
        "-i".into(), req.audio_path.clone(),
    ];

    if req.mix_original && vinfo.has_audio {
        let fc = format!("[1:a]volume={vol:.2}[a1];[0:a][a1]amix=inputs=2:duration=first:dropout_transition=2[aout]");
        args.extend([
            "-filter_complex".into(), fc,
            "-map".into(), "0:v:0".into(),
            "-map".into(), "[aout]".into(),
            "-c:v".into(), "copy".into(),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
        ]);
    } else {
        args.extend([
            "-map".into(), "0:v:0".into(),
            "-map".into(), "1:a:0".into(),
            "-c:v".into(), "copy".into(),
            "-af".into(), format!("volume={vol:.2}"),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
        ]);
    }
    if req.shortest {
        args.push("-shortest".into());
    }
    args.extend(["-movflags".into(), "+faststart".into(), out_path.to_string_lossy().to_string()]);

    run_ffmpeg_progress(&st.ffmpeg_path, &args, vinfo.duration.max(1.0), 10, 88, "Combining video & audio...", &mut on_progress).await?;
    on_progress(100, "Done!".to_string());
    let out_size = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: vinfo.size,
        message: if req.mix_original { "Audio mixed" } else { "Audio replaced" }.to_string(),
    })
}
