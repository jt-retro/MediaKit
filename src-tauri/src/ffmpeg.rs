use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::win_native::CREATE_NO_WINDOW;

const FFMPEG_ZIP_URL: &str =
    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
const YTDLP_EXE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";

#[derive(Default)]
struct ActiveJobInner {
    pid: Option<u32>,
    cancelled: bool,
}

#[derive(Clone, Default)]
pub struct ActiveJobTracker {
    inner: Arc<Mutex<ActiveJobInner>>,
}

impl ActiveJobTracker {
    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap();
        g.pid = None;
        g.cancelled = false;
    }

    pub fn set_pid(&self, pid: Option<u32>) {
        let mut g = self.inner.lock().unwrap();
        g.pid = pid;
    }

    pub fn clear_pid(&self) {
        let mut g = self.inner.lock().unwrap();
        g.pid = None;
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.lock().unwrap().cancelled
    }

    pub fn cancel(&self) -> bool {
        let pid = {
            let mut g = self.inner.lock().unwrap();
            g.cancelled = true;
            g.pid.take()
        };
        if let Some(p) = pid {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &p.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct YtdlpStatus {
    pub ready: bool,
    pub ytdlp_path: String,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct YtdlpDownloadReq {
    pub url: String,
    pub preset: String, // "best_mp4", "1080p", "720p", "mp3", "wav"
}

#[derive(Debug, Clone, Deserialize)]
pub struct ScreenRecordReq {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

struct ActiveSegment {
    child: tokio::process::Child,
    stdin: Option<tokio::process::ChildStdin>,
    path: PathBuf,
}

pub struct ActiveRecorder {
    ffmpeg_path: String,
    gpu_enc: String,
    req: ScreenRecordReq,
    temp_dir: PathBuf,
    final_output_path: PathBuf,
    segments: Vec<PathBuf>,
    current: Option<ActiveSegment>,
    accumulated_secs: f64,
    segment_started_at: Option<Instant>,
    pub paused: bool,
}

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
    #[serde(default)]
    pub white_bar_text: String,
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u32, String),
{
    if tracker.is_cancelled() {
        return Err("Cancelled".to_string());
    }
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

    tracker.set_pid(child.id());
    on_progress(pct_offset, label.to_string());

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tracker.is_cancelled() {
                break;
            }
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
    tracker.clear_pid();
    if tracker.is_cancelled() {
        return Err("Cancelled".to_string());
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Processing failed".to_string()
        } else {
            err
        });
    }
    Ok(())
}

pub async fn generate_filmstrip(bin_dir: &Path, input_path: &str) -> Result<String, String> {
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine not ready".to_string());
    }
    let info = probe_media(bin_dir, input_path).await?;
    if !info.has_video || info.duration <= 0.05 {
        return Err("No timeline video".to_string());
    }

    let count: usize = 12;
    let is_gif = Path::new(input_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false);

    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];

    if info.duration <= 15.0 || is_gif {
        let rate = (count as f64) / info.duration.max(0.2);
        args.extend([
            "-i".into(),
            input_path.to_string(),
            "-vf".into(),
            format!(
                "fps={rate:.4},scale=144:80:force_original_aspect_ratio=increase,crop=144:80,tile={count}x1"
            ),
            "-frames:v".into(),
            "1".into(),
            "-q:v".into(),
            "6".into(),
            "-f".into(),
            "image2pipe".into(),
            "-vcodec".into(),
            "mjpeg".into(),
            "pipe:1".into(),
        ]);
    } else {
        for i in 0..count {
            let t = info.duration * ((i as f64) + 0.5) / (count as f64);
            args.extend([
                "-ss".into(),
                format!("{t:.3}"),
                "-noaccurate_seek".into(),
                "-i".into(),
                input_path.to_string(),
            ]);
        }
        let mut fc = String::new();
        let mut inputs = String::new();
        for i in 0..count {
            fc.push_str(&format!(
                "[{i}:v]scale=144:80:force_original_aspect_ratio=increase,crop=144:80,setsar=1[v{i}];"
            ));
            inputs.push_str(&format!("[v{i}]"));
        }
        fc.push_str(&format!("{inputs}hstack=inputs={count}[out]"));
        args.extend([
            "-filter_complex".into(),
            fc,
            "-map".into(),
            "[out]".into(),
            "-frames:v".into(),
            "1".into(),
            "-q:v".into(),
            "6".into(),
            "-f".into(),
            "image2pipe".into(),
            "-vcodec".into(),
            "mjpeg".into(),
            "pipe:1".into(),
        ]);
    }

    let out = Command::new(&st.ffmpeg_path)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !out.status.success() || out.stdout.is_empty() {
        return Err("Filmstrip generation failed".to_string());
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&out.stdout);
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

fn wrap_caption_lines(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if cur.is_empty() {
                cur.push_str(word);
            } else if cur.chars().count() + 1 + word.chars().count() <= max_chars {
                cur.push(' ');
                cur.push_str(word);
            } else {
                lines.push(cur);
                cur = word.to_string();
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.len() > 5 {
        lines.truncate(5);
    }
    lines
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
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

    if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 5, 92, "Exporting video...", tracker, &mut on_progress).await {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
    }
    let in_path = Path::new(&req.input_path);
    let orig_size = fs::metadata(in_path).map(|m| m.len()).unwrap_or(0);
    let stem = in_path.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let out_path = unique_output_path(out_dir, stem, "gif", "gif");

    let is_gif_input = in_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false);
    let probe = probe_media(bin_dir, &req.input_path).await.ok();
    let src_width = probe.as_ref().map(|i| i.width).unwrap_or(480);
    let src_dur = probe.as_ref().map(|i| i.duration).unwrap_or(0.0);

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
    let bar_font_path = if Path::new("C:/Windows/Fonts/arialbd.ttf").is_file() {
        "C\\:/Windows/Fonts/arialbd.ttf"
    } else if Path::new("C:/Windows/Fonts/segoeuib.ttf").is_file() {
        "C\\:/Windows/Fonts/segoeuib.ttf"
    } else {
        font_path
    };

    for attempt in 0..3 {
        if tracker.is_cancelled() {
            let _ = fs::remove_file(&out_path);
            return Err("Cancelled".to_string());
        }
        let mut chain: Vec<String> = Vec::new();
        if is_gif_input && (req.start > 0.02 || (src_dur > 0.1 && req.end < src_dur - 0.05 && req.end > req.start + 0.05)) {
            if req.end > req.start + 0.05 {
                chain.push(format!("trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS", req.start.max(0.0), req.end));
            } else {
                chain.push(format!("trim=start={:.3},setpts=PTS-STARTPTS", req.start.max(0.0)));
            }
        }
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
        if !req.white_bar_text.trim().is_empty() {
            let eff_w = if cur_width > 0 {
                cur_width
            } else if req.crop_w.unwrap_or(0) > 8 {
                req.crop_w.unwrap()
            } else {
                src_width.max(320)
            };
            let fs = ((eff_w as f64) * 0.058).clamp(16.0, 54.0).round() as u32;
            let max_chars = ((eff_w as f64 * 0.88) / (fs as f64 * 0.56)).clamp(14.0, 44.0) as usize;
            let lines = wrap_caption_lines(req.white_bar_text.trim(), max_chars);
            if !lines.is_empty() {
                let line_h = ((fs as f64) * 1.28).round() as u32;
                let pad_y = ((fs as f64) * 0.55).round() as u32;
                let bar_h = (((lines.len() as u32) * line_h + pad_y * 2 + 1) / 2) * 2;
                chain.push(format!("pad=iw:ih+{bar_h}:0:{bar_h}:color=white"));
                for (idx, line) in lines.iter().enumerate() {
                    let esc = escape_drawtext(line);
                    let y = pad_y + (idx as u32) * line_h + (line_h.saturating_sub(fs)) / 2;
                    chain.push(format!(
                        "drawtext=fontfile='{bar_font_path}':text='{esc}':fontcolor=black:fontsize={fs}:x=(w-text_w)/2:y={y}"
                    ));
                }
            }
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
        if !is_gif_input {
            if req.start > 0.01 {
                args.extend(["-ss".into(), format!("{:.3}", req.start)]);
            }
            if req.end > req.start + 0.05 {
                args.extend(["-t".into(), format!("{:.3}", req.end - req.start)]);
            }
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
            "Encoding GIF...".to_string()
        } else {
            format!("Fitting under {:.1} MB (retry {}, {}px @ {}fps)...", req.max_mb, attempt, cur_width, cur_fps)
        };
        if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, expected_dur, 5, 90, &lbl, tracker, &mut on_progress).await {
            let _ = fs::remove_file(&out_path);
            return Err(e);
        }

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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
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
    let res = run_ffmpeg_progress(&st.ffmpeg_path, &args, total_dur, 10, 85, "Building GIF from images...", tracker, &mut on_progress).await;
    let _ = fs::remove_file(&list_path);
    if let Err(e) = res {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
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
        if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &nv, dur, 5, 92, "Compressing on GPU...", tracker, &mut on_progress).await {
            let _ = fs::remove_file(&out_path);
            return Err(e);
        }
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
        if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &pass1, dur, 2, 46, "Analyzing video...", tracker, &mut on_progress).await {
            let _ = fs::remove_file(format!("{passlog_s}-0.log"));
            let _ = fs::remove_file(format!("{passlog_s}-0.log.mbtree"));
            return Err(e);
        }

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

        let res = run_ffmpeg_progress(&st.ffmpeg_path, &pass2, dur, 50, 48, "Encoding target size...", tracker, &mut on_progress).await;
        let _ = fs::remove_file(format!("{passlog_s}-0.log"));
        let _ = fs::remove_file(format!("{passlog_s}-0.log.mbtree"));
        if let Err(e) = res {
            let _ = fs::remove_file(&out_path);
            return Err(e);
        }
    }

    on_progress(100, "Compression complete!".to_string());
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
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

    if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 10, 88, "Exporting audio...", tracker, &mut on_progress).await {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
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
                white_bar_text: String::new(),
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
            tracker,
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
            tracker,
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

    if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, dur, 5, 92, &format!("Converting to .{out_ext}..."), tracker, &mut on_progress).await {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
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

    if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, total_dur.max(1.0), 5, 92, "Merging clips...", tracker, &mut on_progress).await {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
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

    if let Err(e) = run_ffmpeg_progress(&st.ffmpeg_path, &args, vinfo.duration.max(1.0), 10, 88, "Combining video & audio...", tracker, &mut on_progress).await {
        let _ = fs::remove_file(&out_path);
        return Err(e);
    }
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

pub async fn prepare_gif_preview(bin_dir: &Path, input_path: &str) -> Result<String, String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
    }
    let p = Path::new(input_path);
    if !p.is_file() {
        return Err("File not found".to_string());
    }
    let meta = fs::metadata(p).map_err(|e| e.to_string())?;
    let mut h = DefaultHasher::new();
    input_path.hash(&mut h);
    meta.len().hash(&mut h);
    if let Ok(mod_t) = meta.modified() {
        if let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH) {
            dur.as_secs().hash(&mut h);
        }
    }
    let hash = h.finish();
    let out_path = std::env::temp_dir().join(format!("mediakit_gifprev_{hash:x}.mp4"));
    if out_path.is_file() && fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0) > 1024 {
        return Ok(out_path.to_string_lossy().to_string());
    }

    let tmp_path = std::env::temp_dir().join(format!("mediakit_gifprev_{hash:x}_tmp.mp4"));
    let _ = fs::remove_file(&tmp_path);

    let args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        input_path.to_string(),
        "-vf".into(),
        "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "ultrafast".into(),
        "-crf".into(),
        "22".into(),
        "-threads".into(),
        "0".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        tmp_path.to_string_lossy().to_string(),
    ];

    let out = Command::new(&st.ffmpeg_path)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed preparing preview: {e}"))?;

    if !out.status.success() || !tmp_path.is_file() {
        let _ = fs::remove_file(&tmp_path);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Could not build GIF preview".to_string()
        } else {
            err
        });
    }
    let _ = fs::rename(&tmp_path, &out_path);
    Ok(out_path.to_string_lossy().to_string())
}

async fn spawn_record_segment(
    ffmpeg_path: &str,
    gpu_enc: &str,
    req: &ScreenRecordReq,
    seg_path: &Path,
) -> Result<ActiveSegment, String> {
    let w = (req.width.max(64) / 2) * 2;
    let h = (req.height.max(64) / 2) * 2;
    let fps = req.fps.clamp(5, 60);

    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "gdigrab".into(),
        "-framerate".into(),
        fps.to_string(),
        "-draw_mouse".into(),
        "1".into(),
        "-offset_x".into(),
        req.x.to_string(),
        "-offset_y".into(),
        req.y.to_string(),
        "-video_size".into(),
        format!("{w}x{h}"),
        "-i".into(),
        "desktop".into(),
        "-vf".into(),
        "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
    ];

    match gpu_enc {
        "h264_nvenc" => {
            args.extend([
                "-c:v".into(), "h264_nvenc".into(),
                "-preset".into(), "p1".into(),
                "-rc".into(), "vbr".into(),
                "-cq".into(), "23".into(),
                "-b:v".into(), "0".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        "h264_amf" => {
            args.extend([
                "-c:v".into(), "h264_amf".into(),
                "-quality".into(), "speed".into(),
                "-rc".into(), "cqp".into(),
                "-qp_i".into(), "23".into(),
                "-qp_p".into(), "23".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        "h264_qsv" => {
            args.extend([
                "-c:v".into(), "h264_qsv".into(),
                "-preset".into(), "veryfast".into(),
                "-global_quality".into(), "23".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
        _ => {
            args.extend([
                "-c:v".into(), "libx264".into(),
                "-preset".into(), "ultrafast".into(),
                "-crf".into(), "22".into(),
                "-threads".into(), "0".into(),
                "-pix_fmt".into(), "yuv420p".into(),
            ]);
        }
    }
    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        seg_path.to_string_lossy().to_string(),
    ]);

    let mut child = Command::new(ffmpeg_path)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start recorder: {e}"))?;

    let stdin = child.stdin.take();

    tokio::time::sleep(Duration::from_millis(250)).await;
    if let Ok(Some(_)) = child.try_wait() {
        let out = child.wait_with_output().await.ok();
        let err = out
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .unwrap_or_default();
        let _ = fs::remove_file(seg_path);
        return Err(if err.is_empty() {
            "Could not capture the selected screen region".to_string()
        } else {
            err
        });
    }

    Ok(ActiveSegment {
        child,
        stdin,
        path: seg_path.to_path_buf(),
    })
}

async fn finalize_record_segment(mut seg: ActiveSegment) -> Option<PathBuf> {
    if let Some(mut stdin) = seg.stdin.take() {
        let _ = stdin.write_all(b"q\n").await;
        let _ = stdin.flush().await;
        drop(stdin);
    }
    let waited = tokio::time::timeout(Duration::from_secs(8), seg.child.wait()).await;
    if waited.is_err() {
        let _ = seg.child.kill().await;
        let _ = seg.child.wait().await;
    }
    if seg.path.is_file() && fs::metadata(&seg.path).map(|m| m.len()).unwrap_or(0) > 0 {
        Some(seg.path)
    } else {
        let _ = fs::remove_file(&seg.path);
        None
    }
}

pub async fn start_screen_record(
    bin_dir: &Path,
    out_dir: &Path,
    gpu_enc: &str,
    req: ScreenRecordReq,
) -> Result<ActiveRecorder, String> {
    let st = locate_ffmpeg(bin_dir);
    if !st.ready {
        return Err("Video engine is not installed yet".to_string());
    }
    let stem = format!("Recording_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"));
    let final_output_path = unique_output_path(out_dir, &stem, "", "mp4");
    let temp_dir = std::env::temp_dir().join(format!(
        "mediakit_rec_{}",
        chrono::Local::now().timestamp_millis()
    ));
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    let seg0 = temp_dir.join("seg_000.mp4");
    let current = match spawn_record_segment(&st.ffmpeg_path, gpu_enc, &req, &seg0).await {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(e);
        }
    };

    Ok(ActiveRecorder {
        ffmpeg_path: st.ffmpeg_path,
        gpu_enc: gpu_enc.to_string(),
        req,
        temp_dir,
        final_output_path,
        segments: Vec::new(),
        current: Some(current),
        accumulated_secs: 0.0,
        segment_started_at: Some(Instant::now()),
        paused: false,
    })
}

pub async fn pause_screen_record(rec: &mut ActiveRecorder) -> Result<f64, String> {
    if rec.paused {
        return Ok(rec.accumulated_secs);
    }
    if let Some(started) = rec.segment_started_at.take() {
        rec.accumulated_secs += started.elapsed().as_secs_f64();
    }
    if let Some(seg) = rec.current.take() {
        if let Some(p) = finalize_record_segment(seg).await {
            rec.segments.push(p);
        }
    }
    rec.paused = true;
    Ok(rec.accumulated_secs)
}

pub async fn resume_screen_record(rec: &mut ActiveRecorder) -> Result<f64, String> {
    if !rec.paused {
        return Ok(rec.accumulated_secs);
    }
    let next_idx = rec.segments.len();
    let seg_path = rec.temp_dir.join(format!("seg_{next_idx:03}.mp4"));
    let seg = spawn_record_segment(&rec.ffmpeg_path, &rec.gpu_enc, &rec.req, &seg_path).await?;
    rec.current = Some(seg);
    rec.segment_started_at = Some(Instant::now());
    rec.paused = false;
    Ok(rec.accumulated_secs)
}

pub async fn stop_screen_record(mut rec: ActiveRecorder) -> Result<ExportResult, String> {
    if let Some(started) = rec.segment_started_at.take() {
        rec.accumulated_secs += started.elapsed().as_secs_f64();
    }
    if let Some(seg) = rec.current.take() {
        if let Some(p) = finalize_record_segment(seg).await {
            rec.segments.push(p);
        }
    }

    if rec.segments.is_empty() {
        let _ = fs::remove_dir_all(&rec.temp_dir);
        return Err("Recording was empty".to_string());
    }

    if rec.segments.len() == 1 {
        let src = &rec.segments[0];
        if fs::rename(src, &rec.final_output_path).is_err() {
            fs::copy(src, &rec.final_output_path)
                .map_err(|e| format!("Failed saving recording: {e}"))?;
        }
    } else {
        let list_path = rec.temp_dir.join("concat.txt");
        let mut txt = String::new();
        for p in &rec.segments {
            let esc = p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''");
            txt.push_str(&format!("file '{esc}'\n"));
        }
        fs::write(&list_path, &txt).map_err(|e| e.to_string())?;
        let out = Command::new(&rec.ffmpeg_path)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "concat",
                "-safe",
                "0",
                "-i",
                &list_path.to_string_lossy(),
                "-c",
                "copy",
                "-movflags",
                "+faststart",
                &rec.final_output_path.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .await
            .map_err(|e| format!("Failed combining segments: {e}"))?;
        if !out.status.success() {
            let _ = fs::remove_dir_all(&rec.temp_dir);
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "Failed stitching recording segments".to_string()
            } else {
                err
            });
        }
    }

    let _ = fs::remove_dir_all(&rec.temp_dir);

    if !rec.final_output_path.is_file() {
        return Err("Recording file was not saved".to_string());
    }
    let out_size = fs::metadata(&rec.final_output_path).map(|m| m.len()).unwrap_or(0);
    if out_size == 0 {
        let _ = fs::remove_file(&rec.final_output_path);
        return Err("Recording was empty".to_string());
    }
    Ok(ExportResult {
        ok: true,
        filename: rec
            .final_output_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Recording.mp4")
            .to_string(),
        output_path: rec.final_output_path.to_string_lossy().to_string(),
        size: out_size,
        original_size: 0,
        message: format!("Recorded {:.1}s video", rec.accumulated_secs),
    })
}

pub fn locate_ytdlp(bin_dir: &Path) -> YtdlpStatus {
    let local = bin_dir.join("yt-dlp.exe");
    if local.is_file() {
        return YtdlpStatus {
            ready: true,
            ytdlp_path: local.to_string_lossy().to_string(),
            source: "local".to_string(),
        };
    }
    let sys = std::process::Command::new("where")
        .arg("yt-dlp.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout).ok()
            } else {
                None
            }
        })
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .filter(|s| !s.is_empty());

    if let Some(p) = sys {
        return YtdlpStatus {
            ready: true,
            ytdlp_path: p,
            source: "system".to_string(),
        };
    }
    YtdlpStatus {
        ready: false,
        ytdlp_path: String::new(),
        source: "missing".to_string(),
    }
}

pub async fn download_ytdlp<F>(bin_dir: &Path, mut on_progress: F) -> Result<YtdlpStatus, String>
where
    F: FnMut(u32, String),
{
    fs::create_dir_all(bin_dir).map_err(|e| e.to_string())?;
    let tmp_path = bin_dir.join("yt-dlp.exe.tmp");
    let final_path = bin_dir.join("yt-dlp.exe");
    let _ = fs::remove_file(&tmp_path);

    on_progress(2, "Connecting to release server...".to_string());

    let ps_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$url = '{url}'
$out = '{tmp}'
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
        $pct = [int](($readTotal * 96) / $total)
        if ($pct -ne $lastPct) {{
            $mb = [math]::Round($readTotal / 1MB, 1)
            $totMb = [math]::Round($total / 1MB, 1)
            Write-Output "PCT:$pct|Downloading link engine ($mb / $totMb MB)..."
            $lastPct = $pct
        }}
    }}
}}
$outStream.Close()
$inStream.Close()
$resp.Close()
Move-Item -Force $out '{dst}'
Write-Output "PCT:100|Link downloader ready!"
"#,
        url = YTDLP_EXE_URL,
        tmp = tmp_path.to_string_lossy().replace('\'', "''"),
        dst = final_path.to_string_lossy().replace('\'', "''"),
    );

    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start installer: {e}"))?;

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
    let _ = fs::remove_file(&tmp_path);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Download failed — check your internet connection".to_string()
        } else {
            err
        });
    }

    let st = locate_ytdlp(bin_dir);
    if st.ready {
        Ok(st)
    } else {
        Err("Installer finished but downloader binary was not found".to_string())
    }
}

pub async fn run_ytdlp_download<F>(
    bin_dir: &Path,
    out_dir: &Path,
    req: YtdlpDownloadReq,
    tracker: &ActiveJobTracker,
    mut on_progress: F,
) -> Result<ExportResult, String>
where
    F: FnMut(u32, String),
{
    tracker.reset();
    let url = req.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.contains(char::is_whitespace) {
        return Err("Enter a valid http:// or https:// media URL".to_string());
    }
    let yt = locate_ytdlp(bin_dir);
    if !yt.ready {
        return Err("Link downloader is not installed yet".to_string());
    }
    let ff = locate_ffmpeg(bin_dir);
    let _ = fs::create_dir_all(out_dir);

    let out_tmpl = out_dir
        .join("%(title).80B [%(id)s].%(ext)s")
        .to_string_lossy()
        .to_string();

    let mut args: Vec<String> = vec![
        "--no-playlist".into(),
        "--windows-filenames".into(),
        "--newline".into(),
        "--no-warnings".into(),
        "--progress-template".into(),
        "download:DL:%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s".into(),
        "--print".into(),
        "after_move:FINALPATH:%(filepath)s".into(),
        "-o".into(),
        out_tmpl,
    ];

    if ff.ready {
        if let Some(parent) = Path::new(&ff.ffmpeg_path).parent() {
            args.extend(["--ffmpeg-location".into(), parent.to_string_lossy().to_string()]);
        }
    }

    match req.preset.as_str() {
        "1080p" => {
            args.extend([
                "-f".into(),
                "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]/b".into(),
                "--merge-output-format".into(),
                "mp4".into(),
            ]);
        }
        "720p" => {
            args.extend([
                "-f".into(),
                "bv*[height<=720][ext=mp4]+ba[ext=m4a]/bv*[height<=720]+ba/b[height<=720]/b".into(),
                "--merge-output-format".into(),
                "mp4".into(),
            ]);
        }
        "mp3" => {
            if !ff.ready {
                return Err("Install the video engine in Settings to extract MP3 audio".to_string());
            }
            args.extend(["-x".into(), "--audio-format".into(), "mp3".into(), "--audio-quality".into(), "0".into()]);
        }
        "wav" => {
            if !ff.ready {
                return Err("Install the video engine in Settings to extract WAV audio".to_string());
            }
            args.extend(["-x".into(), "--audio-format".into(), "wav".into()]);
        }
        _ => {
            args.extend([
                "-f".into(),
                "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b".into(),
                "--merge-output-format".into(),
                "mp4".into(),
            ]);
        }
    }
    args.push(url.to_string());

    let mut child = Command::new(&yt.ytdlp_path)
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start download: {e}"))?;

    tracker.set_pid(child.id());
    on_progress(3, "Fetching media info...".to_string());

    let mut final_path = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tracker.is_cancelled() {
                break;
            }
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("FINALPATH:") {
                let p = rest.trim();
                if !p.is_empty() {
                    final_path = p.to_string();
                }
            } else if let Some(rest) = t.strip_prefix("DL:") {
                let parts: Vec<&str> = rest.split('|').collect();
                let pct_raw = parts.first().copied().unwrap_or("0").trim().trim_end_matches('%');
                let speed = parts.get(1).copied().unwrap_or("").trim();
                if let Ok(pf) = pct_raw.parse::<f64>() {
                    let pct = (5.0 + pf * 0.88).clamp(5.0, 94.0) as u32;
                    let lbl = if !speed.is_empty() && speed != "NA" && speed != "Unknown B/s" {
                        format!("Downloading... {:.0}% ({speed})", pf)
                    } else {
                        format!("Downloading... {:.0}%", pf)
                    };
                    on_progress(pct, lbl);
                }
            } else if t.starts_with("[Merger]") || t.starts_with("[ExtractAudio]") {
                on_progress(95, "Finalizing media...".to_string());
            }
        }
    }

    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    tracker.clear_pid();
    if tracker.is_cancelled() {
        return Err("Cancelled".to_string());
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let clean_err = err
            .lines()
            .rev()
            .find(|l| l.contains("ERROR:"))
            .map(|l| l.trim_start_matches("ERROR:").trim().to_string())
            .unwrap_or_else(|| if err.is_empty() { "Download failed".to_string() } else { err });
        return Err(clean_err);
    }

    if final_path.is_empty() || !Path::new(&final_path).is_file() {
        return Err("Download completed, but output file could not be located".to_string());
    }

    on_progress(100, "Download complete!".to_string());
    let p = Path::new(&final_path);
    let out_size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    Ok(ExportResult {
        ok: true,
        filename: p.file_name().and_then(|s| s.to_str()).unwrap_or("download").to_string(),
        output_path: final_path,
        size: out_size,
        original_size: 0,
        message: "Downloaded media".to_string(),
    })
}
