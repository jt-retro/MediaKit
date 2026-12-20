mod ffmpeg;
mod win_native;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, DragDropEvent, Emitter, State, WindowEvent};

use ffmpeg::{
    AudioTrimReq, ConvertFileReq, DiscordFitReq, ExportResult, FfmpegStatus, ImagesToGifReq,
    MediaInfo, TrimCropReq, VideoToGifReq,
};

struct AppConfigState {
    config_dir: PathBuf,
    bin_dir: PathBuf,
    default_output_dir: PathBuf,
    output_dir: Mutex<PathBuf>,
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

        let saved = fs::read_to_string(config_dir.join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get("output_dir").and_then(|x| x.as_str()).map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty());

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
        let cfg = json!({ "output_dir": new_dir.to_string_lossy() });
        if let Ok(j) = serde_json::to_string_pretty(&cfg) {
            let _ = fs::write(self.config_dir.join("config.json"), j);
        }
        Ok(new_dir)
    }
}

#[derive(Serialize)]
struct ConfigSummary {
    ffmpeg: FfmpegStatus,
    output_dir: String,
    default_output_dir: String,
}

#[tauri::command]
fn get_app_config(state: State<'_, AppConfigState>) -> ConfigSummary {
    ConfigSummary {
        ffmpeg: ffmpeg::locate_ffmpeg(&state.bin_dir),
        output_dir: state.get_output_dir().to_string_lossy().to_string(),
        default_output_dir: state.default_output_dir.to_string_lossy().to_string(),
    }
}

#[tauri::command]
async fn download_ffmpeg(
    app: AppHandle,
    state: State<'_, AppConfigState>,
) -> Result<FfmpegStatus, String> {
    let bin = state.bin_dir.clone();
    ffmpeg::download_portable_ffmpeg(&bin, |pct, label| {
        let _ = app.emit("ffmpeg-download-progress", json!({ "pct": pct, "label": label }));
    })
    .await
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
    ffmpeg::trim_crop_video(&state.bin_dir, &out, req, |pct, label| {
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
    ffmpeg::video_to_gif(&state.bin_dir, &out, req, |pct, label| {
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
    ffmpeg::images_to_gif(&state.bin_dir, &out, req, |pct, label| {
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
    ffmpeg::compress_to_target_size(&state.bin_dir, &out, req, |pct, label| {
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
    ffmpeg::trim_extract_audio(&state.bin_dir, &out, req, |pct, label| {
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
    ffmpeg::convert_file(&state.bin_dir, &out, req, |pct, label| {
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

pub fn run() {
    let Some(_single) = win_native::acquire_single_instance() else {
        return;
    };

    let config = AppConfigState::new();

    tauri::Builder::default()
        .manage(config)
        .invoke_handler(tauri::generate_handler![
            get_app_config,
            download_ffmpeg,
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
            save_canvas_image,
            copy_canvas_image
        ])
        .on_window_event(|window, event| {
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
