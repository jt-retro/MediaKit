mod ffmpeg;
mod overlay;
mod pdf_tools;
mod win_native;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, DragDropEvent, Emitter, State, WindowEvent};

use ffmpeg::{
    ActiveJobTracker, ActiveRecorder, AudioTrimReq, ConvertFileReq, DiscordFitReq, ExportResult,
    FfmpegStatus, ImagesToGifReq, MediaInfo, MergeVideosReq, MuxAudioReq, ScreenRecordReq,
    TrimCropReq, VideoToGifReq, YtdlpDownloadReq, YtdlpStatus,
};
use pdf_tools::{ImagesToPdfReq, MergePdfsReq, PdfInfo, SplitPdfReq};
use win_native::MonitorRect;

struct AppConfigState {
    config_dir: PathBuf,
    bin_dir: PathBuf,
    default_output_dir: PathBuf,
    output_dir: Mutex<PathBuf>,
    use_gpu: Mutex<bool>,
    theme: Mutex<String>,
    gpu_encoder: Mutex<Option<String>>,
    active_job: ActiveJobTracker,
    active_recorder: tokio::sync::Mutex<Option<ActiveRecorder>>,
}

fn theme_accent_rgb(theme: &str) -> (u8, u8, u8) {
    match theme {
        "obsidian-blue" => (47, 129, 247),
        "warm-terracotta" => (217, 119, 87),
        "graphite-emerald" => (30, 166, 104),
        "slate-crimson" => (229, 72, 77),
        "classic-blurple" => (88, 101, 242),
        _ => (232, 108, 44), // carbon-amber
    }
}

fn sanitize_theme(theme: &str) -> String {
    match theme {
        "carbon-amber" | "obsidian-blue" | "warm-terracotta" | "graphite-emerald"
        | "slate-crimson" | "classic-blurple" => theme.to_string(),
        _ => "carbon-amber".to_string(),
    }
}

impl AppConfigState {
    fn new() -> Self {
        let config_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MediaKit");
        let bin_dir = config_dir.join("bin");
        let default_output_dir = dirs::download_dir()
            .unwrap_or_else(|| config_dir.clone())
            .join("MediaKit");
        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&bin_dir);

        let cfg_val = fs::read_to_string(config_dir.join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());

        let saved = cfg_val
            .as_ref()
            .and_then(|v| v.get("output_dir").and_then(|x| x.as_str()).map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty());

        let use_gpu = cfg_val
            .as_ref()
            .and_then(|v| v.get("use_gpu").and_then(|x| x.as_bool()))
            .unwrap_or(true);

        let theme = cfg_val
            .as_ref()
            .and_then(|v| v.get("theme").and_then(|x| x.as_str()))
            .map(sanitize_theme)
            .unwrap_or_else(|| "carbon-amber".to_string());

        let (r, g, b) = theme_accent_rgb(&theme);
        overlay::set_overlay_accent(r, g, b);

        let output_dir = match saved {
            Some(p) if fs::create_dir_all(&p).is_ok() => p,
            _ => {
                let _ = fs::create_dir_all(&default_output_dir);
                default_output_dir.clone()
            }
        };

        Self {
            config_dir,
            bin_dir,
            default_output_dir,
            output_dir: Mutex::new(output_dir),
            use_gpu: Mutex::new(use_gpu),
            theme: Mutex::new(theme),
            gpu_encoder: Mutex::new(None),
            active_job: ActiveJobTracker::default(),
            active_recorder: tokio::sync::Mutex::new(None),
        }
    }

    fn save_config(&self) {
        let out = self.get_output_dir();
        let gpu = *self.use_gpu.lock().unwrap();
        let theme = self.theme.lock().unwrap().clone();
        let cfg = json!({
            "output_dir": out.to_string_lossy(),
            "use_gpu": gpu,
            "theme": theme,
        });
        if let Ok(j) = serde_json::to_string_pretty(&cfg) {
            let _ = fs::write(self.config_dir.join("config.json"), j);
        }
    }

    fn get_output_dir(&self) -> PathBuf {
        self.output_dir.lock().unwrap().clone()
    }

    fn set_output_dir(&self, new_dir: PathBuf) -> Result<PathBuf, String> {
        fs::create_dir_all(&new_dir).map_err(|e| format!("Cannot access folder: {e}"))?;
        if !new_dir.is_dir() {
            return Err("Not a folder".to_string());
        }
        *self.output_dir.lock().unwrap() = new_dir.clone();
        self.save_config();
        Ok(new_dir)
    }

    fn detect_or_cached_gpu(&self, ff_path: &str) -> String {
        if ff_path.is_empty() {
            return String::new();
        }
        if let Some(ref cached) = *self.gpu_encoder.lock().unwrap() {
            return cached.clone();
        }
        let detected = ffmpeg::detect_gpu_encoder(ff_path);
        *self.gpu_encoder.lock().unwrap() = Some(detected.clone());
        detected
    }

    fn active_gpu_encoder(&self) -> String {
        if !*self.use_gpu.lock().unwrap() {
            return String::new();
        }
        let st = ffmpeg::locate_ffmpeg(&self.bin_dir);
        if !st.ready {
            return String::new();
        }
        self.detect_or_cached_gpu(&st.ffmpeg_path)
    }
}

#[derive(Serialize)]
struct ConfigSummary {
    ffmpeg: FfmpegStatus,
    ytdlp: YtdlpStatus,
    monitors: Vec<MonitorRect>,
    output_dir: String,
    default_output_dir: String,
    use_gpu: bool,
    theme: String,
}

#[tauri::command]
async fn get_app_config(state: State<'_, AppConfigState>) -> Result<ConfigSummary, String> {
    let mut ff = ffmpeg::locate_ffmpeg(&state.bin_dir);
    if ff.ready {
        let ff_path = ff.ffmpeg_path.clone();
        let cached = state.gpu_encoder.lock().unwrap().clone();
        let gpu = match cached {
            Some(g) => g,
            None => {
                let g = tokio::task::spawn_blocking(move || ffmpeg::detect_gpu_encoder(&ff_path))
                    .await
                    .unwrap_or_default();
                *state.gpu_encoder.lock().unwrap() = Some(g.clone());
                g
            }
        };
        ff.gpu_encoder = gpu;
    }
    let ytdlp = ffmpeg::locate_ytdlp(&state.bin_dir);
    let monitors = win_native::list_monitors();
    Ok(ConfigSummary {
        ffmpeg: ff,
        ytdlp,
        monitors,
        output_dir: state.get_output_dir().to_string_lossy().to_string(),
        default_output_dir: state.default_output_dir.to_string_lossy().to_string(),
        use_gpu: *state.use_gpu.lock().unwrap(),
        theme: state.theme.lock().unwrap().clone(),
    })
}

#[tauri::command]
fn set_theme(state: State<'_, AppConfigState>, theme: String) -> String {
    let clean = sanitize_theme(&theme);
    *state.theme.lock().unwrap() = clean.clone();
    let (r, g, b) = theme_accent_rgb(&clean);
    overlay::set_overlay_accent(r, g, b);
    state.save_config();
    clean
}

#[tauri::command]
fn cancel_active_job(state: State<'_, AppConfigState>) -> bool {
    state.active_job.cancel()
}

#[tauri::command]
fn list_monitors() -> Vec<MonitorRect> {
    win_native::list_monitors()
}

#[tauri::command]
async fn generate_filmstrip(
    state: State<'_, AppConfigState>,
    path: String,
) -> Result<String, String> {
    ffmpeg::generate_filmstrip(&state.bin_dir, &path).await
}

#[tauri::command]
async fn prepare_gif_preview(
    state: State<'_, AppConfigState>,
    path: String,
) -> Result<String, String> {
    ffmpeg::prepare_gif_preview(&state.bin_dir, &path).await
}

#[tauri::command]
async fn show_rec_overlay(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<bool, String> {
    let rec_state = {
        let g = state.active_recorder.lock().await;
        match g.as_ref() {
            Some(r) if r.paused => overlay::OverlayRecState::Paused,
            Some(_) => overlay::OverlayRecState::Recording,
            None => overlay::OverlayRecState::Idle,
        }
    };
    overlay::show_overlay(app, x, y, width, height, rec_state);
    Ok(true)
}

#[tauri::command]
fn update_rec_overlay(x: i32, y: i32, width: i32, height: i32) {
    overlay::update_overlay_rect(x, y, width, height);
}

#[tauri::command]
fn hide_rec_overlay() {
    overlay::hide_overlay();
}

#[tauri::command]
async fn start_screen_record(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: ScreenRecordReq,
    show_frame: Option<bool>,
) -> Result<bool, String> {
    let mut guard = state.active_recorder.lock().await;
    if guard.is_some() {
        return Err("Recording is already active".to_string());
    }
    let out = state.get_output_dir();
    let gpu = state.active_gpu_encoder();
    let rec = ffmpeg::start_screen_record(&state.bin_dir, &out, &gpu, req.clone()).await?;
    *guard = Some(rec);
    if show_frame.unwrap_or(false) || overlay::is_overlay_visible() {
        overlay::show_overlay(
            app,
            req.x,
            req.y,
            req.width as i32,
            req.height as i32,
            overlay::OverlayRecState::Recording,
        );
        overlay::set_overlay_rec_state(overlay::OverlayRecState::Recording, 0.0);
    }
    Ok(true)
}

#[tauri::command]
async fn pause_screen_record(state: State<'_, AppConfigState>) -> Result<f64, String> {
    let mut guard = state.active_recorder.lock().await;
    let Some(rec) = guard.as_mut() else {
        return Err("No active recording".to_string());
    };
    let secs = ffmpeg::pause_screen_record(rec).await?;
    overlay::set_overlay_rec_state(overlay::OverlayRecState::Paused, secs);
    Ok(secs)
}

#[tauri::command]
async fn resume_screen_record(state: State<'_, AppConfigState>) -> Result<f64, String> {
    let mut guard = state.active_recorder.lock().await;
    let Some(rec) = guard.as_mut() else {
        return Err("No active recording".to_string());
    };
    let secs = ffmpeg::resume_screen_record(rec).await?;
    overlay::set_overlay_rec_state(overlay::OverlayRecState::Recording, secs);
    Ok(secs)
}

#[tauri::command]
async fn stop_screen_record(state: State<'_, AppConfigState>) -> Result<ExportResult, String> {
    let rec = {
        let mut guard = state.active_recorder.lock().await;
        guard.take()
    };
    let Some(rec) = rec else {
        overlay::set_overlay_rec_state(overlay::OverlayRecState::Idle, 0.0);
        return Err("No active recording".to_string());
    };
    let res = ffmpeg::stop_screen_record(rec).await;
    overlay::set_overlay_rec_state(overlay::OverlayRecState::Idle, 0.0);
    res
}

#[tauri::command]
async fn download_ytdlp(
    app: AppHandle,
    state: State<'_, AppConfigState>,
) -> Result<YtdlpStatus, String> {
    let bin = state.bin_dir.clone();
    ffmpeg::download_ytdlp(&bin, |pct, label| {
        let _ = app.emit("ytdlp-download-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_ytdlp_download(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: YtdlpDownloadReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    ffmpeg::run_ytdlp_download(&state.bin_dir, &out, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn get_pdf_info(path: String) -> Result<PdfInfo, String> {
    tokio::task::spawn_blocking(move || pdf_tools::get_pdf_info(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_images_to_pdf(
    state: State<'_, AppConfigState>,
    req: ImagesToPdfReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    tokio::task::spawn_blocking(move || pdf_tools::images_to_pdf(&out, req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_merge_pdfs(
    state: State<'_, AppConfigState>,
    req: MergePdfsReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    tokio::task::spawn_blocking(move || pdf_tools::merge_pdfs(&out, req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_split_pdf(
    state: State<'_, AppConfigState>,
    req: SplitPdfReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    tokio::task::spawn_blocking(move || pdf_tools::split_pdf(&out, req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn set_use_gpu(state: State<'_, AppConfigState>, enabled: bool) -> bool {
    *state.use_gpu.lock().unwrap() = enabled;
    state.save_config();
    enabled
}

#[tauri::command]
async fn download_ffmpeg(
    app: AppHandle,
    state: State<'_, AppConfigState>,
) -> Result<FfmpegStatus, String> {
    let bin = state.bin_dir.clone();
    let mut st = ffmpeg::download_portable_ffmpeg(&bin, |pct, label| {
        let _ = app.emit("ffmpeg-download-progress", json!({ "pct": pct, "label": label }));
    })
    .await?;
    if st.ready {
        let p = st.ffmpeg_path.clone();
        let g = tokio::task::spawn_blocking(move || ffmpeg::detect_gpu_encoder(&p))
            .await
            .unwrap_or_default();
        *state.gpu_encoder.lock().unwrap() = Some(g.clone());
        st.gpu_encoder = g;
    }
    Ok(st)
}

#[tauri::command]
async fn pick_output_dir(state: State<'_, AppConfigState>) -> Result<Option<String>, String> {
    let cur = state.get_output_dir();
    let chosen = tokio::task::spawn_blocking(move || {
        win_native::pick_folder_dialog("Select MediaKit Output Folder", Some(&cur))
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(p) = chosen {
        let saved = state.set_output_dir(p)?;
        Ok(Some(saved.to_string_lossy().to_string()))
    } else {
        Ok(None)
    }
}

#[tauri::command]
fn reset_output_dir(state: State<'_, AppConfigState>) -> Result<String, String> {
    let saved = state.set_output_dir(state.default_output_dir.clone())?;
    Ok(saved.to_string_lossy().to_string())
}

#[tauri::command]
fn open_output_dir(state: State<'_, AppConfigState>) -> bool {
    let dir = state.get_output_dir();
    let _ = fs::create_dir_all(&dir);
    win_native::reveal_in_explorer(&dir)
}

#[tauri::command]
fn reveal_file(path: String) -> bool {
    win_native::reveal_in_explorer(Path::new(&path))
}

#[tauri::command]
async fn pick_files(title: String, multi: bool, filter_kind: String) -> Vec<String> {
    tokio::task::spawn_blocking(move || {
        win_native::pick_files_dialog(&title, multi, &filter_kind)
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn probe_media(state: State<'_, AppConfigState>, path: String) -> Result<MediaInfo, String> {
    ffmpeg::probe_media(&state.bin_dir, &path).await
}

#[tauri::command]
async fn run_trim_crop(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: TrimCropReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    let gpu = state.active_gpu_encoder();
    ffmpeg::trim_crop_video(&state.bin_dir, &out, &gpu, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_video_to_gif(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: VideoToGifReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    ffmpeg::video_to_gif(&state.bin_dir, &out, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_images_to_gif(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: ImagesToGifReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    ffmpeg::images_to_gif(&state.bin_dir, &out, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_discord_fit(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: DiscordFitReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    let gpu = state.active_gpu_encoder();
    ffmpeg::compress_to_target_size(&state.bin_dir, &out, &gpu, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_audio_trim(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: AudioTrimReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    ffmpeg::trim_extract_audio(&state.bin_dir, &out, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_convert_file(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: ConvertFileReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    let gpu = state.active_gpu_encoder();
    ffmpeg::convert_file(&state.bin_dir, &out, &gpu, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_merge_videos(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: MergeVideosReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    let gpu = state.active_gpu_encoder();
    ffmpeg::merge_videos(&state.bin_dir, &out, &gpu, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

#[tauri::command]
async fn run_mux_audio(
    app: AppHandle,
    state: State<'_, AppConfigState>,
    req: MuxAudioReq,
) -> Result<ExportResult, String> {
    let out = state.get_output_dir();
    ffmpeg::mux_video_audio(&state.bin_dir, &out, req, &state.active_job, |pct, label| {
        let _ = app.emit("job-progress", json!({ "pct": pct, "label": label }));
    })
    .await
}

fn decode_data_url_b64(data_b64: &str) -> Result<Vec<u8>, String> {
    let clean = match data_b64.split_once(",") {
        Some((_, rhs)) => rhs,
        None => data_b64,
    };
    base64::engine::general_purpose::STANDARD
        .decode(clean.trim())
        .map_err(|e| format!("Invalid image data: {e}"))
}

#[tauri::command]
async fn save_canvas_image(
    state: State<'_, AppConfigState>,
    data_b64: String,
    stem: String,
    ext: String,
    copy_clipboard: bool,
) -> Result<ExportResult, String> {
    let bytes = decode_data_url_b64(&data_b64)?;
    let out_dir = state.get_output_dir();
    let clean_ext = match ext.to_lowercase().as_str() {
        "jpg" | "jpeg" => "jpg",
        "webp" => "webp",
        _ => "png",
    };
    let out_path = ffmpeg::unique_output_path(&out_dir, &stem, "", clean_ext);
    fs::write(&out_path, &bytes).map_err(|e| format!("Failed saving file: {e}"))?;

    if copy_clipboard {
        let copy_buf = bytes.clone();
        let _ = tokio::task::spawn_blocking(move || win_native::copy_image_bytes_to_clipboard(&copy_buf)).await;
    }

    Ok(ExportResult {
        ok: true,
        filename: out_path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        size: bytes.len() as u64,
        original_size: 0,
        message: if copy_clipboard {
            "Saved & copied to clipboard".to_string()
        } else {
            "Image saved".to_string()
        },
    })
}

#[tauri::command]
async fn copy_canvas_image(data_b64: String) -> Result<bool, String> {
    let bytes = decode_data_url_b64(&data_b64)?;
    let ok = tokio::task::spawn_blocking(move || win_native::copy_image_bytes_to_clipboard(&bytes))
        .await
        .map_err(|e| e.to_string())?;
    Ok(ok)
}

fn cleanup_old_temp_previews() {
    std::thread::spawn(|| {
        let dir = std::env::temp_dir();
        let Ok(entries) = fs::read_dir(dir) else { return; };
        let cutoff = std::time::Duration::from_secs(24 * 60 * 60);
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("mediakit_gifprev_") || s.starts_with("mediakit_concat_") {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(modified) = meta.modified() {
                        if modified.elapsed().map(|e| e > cutoff).unwrap_or(false) {
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }
    });
}

pub fn run() {
    let Some(_single) = win_native::acquire_single_instance() else {
        return;
    };

    cleanup_old_temp_previews();
    let config = AppConfigState::new();

    tauri::Builder::default()
        .manage(config)
        .invoke_handler(tauri::generate_handler![
            get_app_config,
            set_use_gpu,
            set_theme,
            download_ffmpeg,
            download_ytdlp,
            cancel_active_job,
            generate_filmstrip,
            prepare_gif_preview,
            list_monitors,
            show_rec_overlay,
            update_rec_overlay,
            hide_rec_overlay,
            start_screen_record,
            pause_screen_record,
            resume_screen_record,
            stop_screen_record,
            run_ytdlp_download,
            get_pdf_info,
            run_images_to_pdf,
            run_merge_pdfs,
            run_split_pdf,
            pick_output_dir,
            reset_output_dir,
            open_output_dir,
            reveal_file,
            pick_files,
            probe_media,
            run_trim_crop,
            run_video_to_gif,
            run_images_to_gif,
            run_discord_fit,
            run_audio_trim,
            run_convert_file,
            run_merge_videos,
            run_mux_audio,
            save_canvas_image,
            copy_canvas_image
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::Destroyed = event {
                overlay::hide_overlay();
            }
            if let WindowEvent::DragDrop(ev) = event {
                match ev {
                    DragDropEvent::Enter { .. } => {
                        let _ = window.emit("native-drag-hover", true);
                    }
                    DragDropEvent::Leave => {
                        let _ = window.emit("native-drag-hover", false);
                    }
                    DragDropEvent::Drop { paths, .. } => {
                        let _ = window.emit("native-drag-hover", false);
                        let list: Vec<String> = paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        let _ = window.emit("native-drop-paths", list);
                    }
                    _ => {}
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running MediaKit");
}
