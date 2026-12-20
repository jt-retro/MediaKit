use std::ffi::OsStr;
use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use image::ImageFormat;
use serde::Serialize;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, RECT,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
};

const CF_DIB: u32 = 8;
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn pwstr_to_string(pw: PWSTR) -> String {
    if pw.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *pw.0.add(len) != 0 {
        len += 1;
        if len > 4096 {
            break;
        }
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(pw.0, len))
}

pub fn reveal_in_explorer(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    let clean = path.to_string_lossy().replace('/', "\\");
    let mut cmd = Command::new("explorer.exe");
    if path.is_file() {
        cmd.raw_arg(format!("/select,\"{clean}\""));
    } else {
        cmd.raw_arg(format!("\"{clean}\""));
    }
    cmd.spawn().is_ok()
}

pub fn copy_image_bytes_to_clipboard(image_bytes: &[u8]) -> bool {
    let Ok(img) = image::load_from_memory(image_bytes) else {
        return false;
    };
    let mut bmp_buf = Cursor::new(Vec::new());
    if img.to_rgb8().write_to(&mut bmp_buf, ImageFormat::Bmp).is_err() {
        return false;
    }
    let full_bmp = bmp_buf.into_inner();
    if full_bmp.len() <= 14 {
        return false;
    }
    let dib = &full_bmp[14..];
    unsafe {
        for _ in 0..5 {
            if OpenClipboard(HWND(std::ptr::null_mut())).is_ok() {
                let _ = EmptyClipboard();
                let ok = if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
                    let ptr = GlobalLock(hmem) as *mut u8;
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr, dib.len());
                        let _ = GlobalUnlock(hmem);
                        if SetClipboardData(CF_DIB, HANDLE(hmem.0)).is_ok() {
                            true
                        } else {
                            let _ = GlobalFree(hmem);
                            false
                        }
                    } else {
                        let _ = GlobalFree(hmem);
                        false
                    }
                } else {
                    false
                };
                let _ = CloseClipboard();
                return ok;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    false
}

pub fn pick_folder_dialog(title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let init_owned = initial_dir.map(|p| p.to_path_buf());
    let title_owned = title.to_string();
    thread::spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();
        let chosen = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().unwrap_or_default();
            let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
            let title_w = to_wide_null(&title_owned);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            if let Some(ref init_path) = init_owned {
                if init_path.is_dir() {
                    let path_w = to_wide_null(&init_path.to_string_lossy());
                    if let Ok(folder_item) = SHCreateItemFromParsingName::<PCWSTR, _, IShellItem>(
                        PCWSTR(path_w.as_ptr()),
                        None,
                    ) {
                        let _ = dialog.SetFolder(&folder_item);
                    }
                }
            }
            if dialog.Show(HWND(std::ptr::null_mut())).is_err() {
                return None;
            }
            let result = dialog.GetResult().ok()?;
            let pw = result.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = pwstr_to_string(pw);
            CoTaskMemFree(Some(pw.0 as *const _));
            if s.is_empty() { None } else { Some(PathBuf::from(s)) }
        })();
        if need_uninit {
            CoUninitialize();
        }
        chosen
    })
    .join()
    .ok()
    .flatten()
}

pub fn pick_files_dialog(title: &str, multi: bool, filter_kind: &str) -> Vec<PathBuf> {
    let title_owned = title.to_string();
    let kind_owned = filter_kind.to_string();
    thread::spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();
        let chosen = (|| -> Option<Vec<PathBuf>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut opts = dialog.GetOptions().unwrap_or_default()
                | FOS_FORCEFILESYSTEM
                | FOS_FILEMUSTEXIST;
            if multi {
                opts |= FOS_ALLOWMULTISELECT;
            }
            let _ = dialog.SetOptions(opts);
            let title_w = to_wide_null(&title_owned);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            let (name_str, spec_str) = match kind_owned.as_str() {
                "video" => ("Video Files", "*.mp4;*.mkv;*.mov;*.webm;*.avi;*.wmv;*.flv;*.m4v;*.gif"),
                "audio" => ("Audio & Video Files", "*.mp3;*.wav;*.flac;*.ogg;*.m4a;*.aac;*.opus;*.wma;*.mp4;*.mkv;*.mov;*.webm"),
                "image" => ("Image Files", "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.ico;*.jfif"),
                "pdf" => ("PDF Documents", "*.pdf"),
                _ => ("All Media Files", "*.mp4;*.mkv;*.mov;*.webm;*.avi;*.gif;*.mp3;*.wav;*.flac;*.ogg;*.m4a;*.opus;*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.ico;*.pdf"),
            };
            let n1 = to_wide_null(name_str);
            let s1 = to_wide_null(spec_str);
            let n2 = to_wide_null("All Files");
            let s2 = to_wide_null("*.*");
            let specs = [
                COMDLG_FILTERSPEC { pszName: PCWSTR(n1.as_ptr()), pszSpec: PCWSTR(s1.as_ptr()) },
                COMDLG_FILTERSPEC { pszName: PCWSTR(n2.as_ptr()), pszSpec: PCWSTR(s2.as_ptr()) },
            ];
            let _ = dialog.SetFileTypes(&specs);

            if dialog.Show(HWND(std::ptr::null_mut())).is_err() {
                return None;
            }
            let mut out = Vec::new();
            if multi {
                let results = dialog.GetResults().ok()?;
                let count = results.GetCount().unwrap_or(0);
                for i in 0..count {
                    if let Ok(item) = results.GetItemAt(i) {
                        if let Ok(pw) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                            let s = pwstr_to_string(pw);
                            CoTaskMemFree(Some(pw.0 as *const _));
                            if !s.is_empty() {
                                out.push(PathBuf::from(s));
                            }
                        }
                    }
                }
            } else {
                let item = dialog.GetResult().ok()?;
                let pw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let s = pwstr_to_string(pw);
                CoTaskMemFree(Some(pw.0 as *const _));
                if !s.is_empty() {
                    out.push(PathBuf::from(s));
                }
            }
            Some(out)
        })()
        .unwrap_or_default();
        if need_uninit {
            CoUninitialize();
        }
        chosen
    })
    .join()
    .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct MonitorRect {
    pub index: usize,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

unsafe extern "system" fn enum_mon_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorRect>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
        let r = info.monitorInfo.rcMonitor;
        let primary = (info.monitorInfo.dwFlags & 1) != 0;
        let idx = list.len();
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        list.push(MonitorRect {
            index: idx,
            label: format!("Monitor {} ({}×{}){}", idx + 1, w, h, if primary { " · Primary" } else { "" }),
            x: r.left,
            y: r.top,
            width: w,
            height: h,
            primary,
        });
    }
    BOOL(1)
}

pub fn list_monitors() -> Vec<MonitorRect> {
    let mut list: Vec<MonitorRect> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC(std::ptr::null_mut()),
            None,
            Some(enum_mon_cb),
            LPARAM(&mut list as *mut _ as isize),
        );
    }
    list.sort_by_key(|m| (!m.primary, m.index));
    for (i, m) in list.iter_mut().enumerate() {
        m.index = i;
        m.label = format!("Monitor {} ({}×{}){}", i + 1, m.width, m.height, if m.primary { " · Primary" } else { "" });
    }
    list
}

pub struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

unsafe extern "system" fn focus_existing_cb(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 128];
    let len = GetWindowTextW(hwnd, &mut buf);
    if len > 0 {
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title == "MediaKit" || title.starts_with("MediaKit —") {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return BOOL(0);
        }
    }
    BOOL(1)
}

pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            attrs: *const std::ffi::c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut std::ffi::c_void;
    }
    let name = to_wide_null("Local\\MediaKit_Desktop_SingleInstance_v1");
    unsafe {
        let raw = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        if raw.is_null() {
            return None;
        }
        let handle = HANDLE(raw);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            let _ = EnumWindows(Some(focus_existing_cb), LPARAM(0));
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}
