use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tauri::{AppHandle, Emitter};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CombineRgn, CreateFontW, CreatePen, CreateRectRgn, CreateRoundRectRgn,
    CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GetMonitorInfoW,
    InvalidateRect, MonitorFromPoint, RoundRect, SelectObject, SetBkMode, SetTextColor,
    SetWindowRgn, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DT_CENTER,
    DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_SEMIBOLD, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, RGN_DIFF, RGN_OR,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SetCursor, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
    IDC_SIZEWE, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE,
    WM_APP, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_OVERLAY_SYNC: u32 = WM_APP + 1;
const WM_OVERLAY_CLOSE: u32 = WM_APP + 2;
const TIMER_TICK_ID: usize = 1;

const BORDER: i32 = 6;
const TB_H: i32 = 40;
const TB_GAP: i32 = 6;
const TB_MIN_W: i32 = 340;
const TB_MAX_W: i32 = 430;
const MIN_REGION_W: i32 = 160;
const MIN_REGION_H: i32 = 100;

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayRecState {
    Idle,
    Recording,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitPart {
    None,
    Move,
    ResizeN,
    ResizeS,
    ResizeW,
    ResizeE,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
    BtnPrimary,   // Record (idle) OR Pause/Resume (recording/paused)
    BtnSecondary, // Close (idle) OR Stop (recording/paused)
}

#[derive(Clone, Copy)]
struct Layout {
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    frame_x: i32,
    frame_y: i32,
    frame_w: i32,
    frame_h: i32,
    tb_x: i32,
    tb_y: i32,
    tb_w: i32,
    tb_h: i32,
    btn1: RECT,
    btn2: RECT,
}

fn compute_layout(rx: i32, ry: i32, rw: i32, rh: i32, state: OverlayRecState) -> Layout {
    let rw = (rw.max(MIN_REGION_W) / 2) * 2;
    let rh = (rh.max(MIN_REGION_H) / 2) * 2;
    let frame_w = rw + BORDER * 2;
    let frame_h = rh + BORDER * 2;
    let tb_w = frame_w.clamp(TB_MIN_W, TB_MAX_W);
    let win_w = frame_w.max(tb_w);
    let frame_x = (win_w - frame_w) / 2;
    let win_x = rx - BORDER - frame_x;

    // Check if toolbar fits below the frame on the monitor; if not, place inside near top
    let mut tb_inside_top = false;
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: rx + rw / 2, y: ry + rh / 2 }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            if ry + rh + BORDER + TB_GAP + TB_H > mi.rcMonitor.bottom {
                tb_inside_top = true;
            }
        }
    }

    let (frame_y, tb_y, win_h, win_y) = if tb_inside_top {
        (0, BORDER + 10, frame_h, ry - BORDER)
    } else {
        (0, frame_h + TB_GAP, frame_h + TB_GAP + TB_H, ry - BORDER)
    };
    let tb_x = (win_w - tb_w) / 2;

    // Button rects inside toolbar
    let pad = 6;
    let bh = TB_H - pad * 2;
    let by = tb_y + pad;

    let (btn1, btn2) = match state {
        OverlayRecState::Idle => {
            let b2_w = 32;
            let b1_w = 88;
            let b2_x = tb_x + tb_w - pad - b2_w;
            let b1_x = b2_x - 6 - b1_w;
            (
                RECT { left: b1_x, top: by, right: b1_x + b1_w, bottom: by + bh },
                RECT { left: b2_x, top: by, right: b2_x + b2_w, bottom: by + bh },
            )
        }
        OverlayRecState::Recording | OverlayRecState::Paused => {
            let b2_w = 72;
            let b1_w = 84;
            let b2_x = tb_x + tb_w - pad - b2_w;
            let b1_x = b2_x - 6 - b1_w;
            (
                RECT { left: b1_x, top: by, right: b1_x + b1_w, bottom: by + bh },
                RECT { left: b2_x, top: by, right: b2_x + b2_w, bottom: by + bh },
            )
        }
    };

    Layout {
        win_x,
        win_y,
        win_w,
        win_h,
        frame_x,
        frame_y,
        frame_w,
        frame_h,
        tb_x,
        tb_y,
        tb_w,
        tb_h: TB_H,
        btn1,
        btn2,
    }
}

fn pt_in_rect(x: i32, y: i32, r: &RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn hit_test(l: &Layout, x: i32, y: i32, state: OverlayRecState) -> HitPart {
    if pt_in_rect(x, y, &l.btn1) {
        return HitPart::BtnPrimary;
    }
    if pt_in_rect(x, y, &l.btn2) {
        return HitPart::BtnSecondary;
    }
    let tb_rect = RECT {
        left: l.tb_x,
        top: l.tb_y,
        right: l.tb_x + l.tb_w,
        bottom: l.tb_y + l.tb_h,
    };
    if pt_in_rect(x, y, &tb_rect) {
        return if state == OverlayRecState::Idle { HitPart::Move } else { HitPart::None };
    }

    if state != OverlayRecState::Idle {
        return HitPart::None;
    }

    let fx1 = l.frame_x;
    let fy1 = l.frame_y;
    let fx2 = l.frame_x + l.frame_w;
    let fy2 = l.frame_y + l.frame_h;
    let corner = 16;

    let on_left = x >= fx1 && x <= fx1 + BORDER + 4;
    let on_right = x <= fx2 && x >= fx2 - BORDER - 4;
    let on_top = y >= fy1 && y <= fy1 + BORDER + 4;
    let on_bottom = y <= fy2 && y >= fy2 - BORDER - 4;

    if x >= fx1 && x <= fx2 && y >= fy1 && y <= fy2 {
        if x <= fx1 + corner && y <= fy1 + corner { return HitPart::ResizeNW; }
        if x >= fx2 - corner && y <= fy1 + corner { return HitPart::ResizeNE; }
        if x <= fx1 + corner && y >= fy2 - corner { return HitPart::ResizeSW; }
        if x >= fx2 - corner && y >= fy2 - corner { return HitPart::ResizeSE; }
        if on_left { return HitPart::ResizeW; }
        if on_right { return HitPart::ResizeE; }
        if on_top { return HitPart::ResizeN; }
        if on_bottom { return HitPart::ResizeS; }
    }
    HitPart::None
}

struct SharedOverlay {
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
    state: OverlayRecState,
    accumulated_secs: f64,
    segment_started_ms: u64,
    hover: HitPart,
    drag_mode: HitPart,
    drag_start_pt: POINT,
    drag_orig_rect: (i32, i32, i32, i32),
    tracking_leave: bool,
    app: AppHandle,
}

static OVERLAY_STATE: OnceLock<Mutex<Option<Arc<Mutex<SharedOverlay>>>>> = OnceLock::new();
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);
static OVERLAY_ACCENT: OnceLock<Mutex<(u8, u8, u8)>> = OnceLock::new();
static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

fn accent_slot() -> &'static Mutex<(u8, u8, u8)> {
    OVERLAY_ACCENT.get_or_init(|| Mutex::new((232, 108, 44)))
}

pub fn set_overlay_accent(r: u8, g: u8, b: u8) {
    *accent_slot().lock().unwrap() = (r, g, b);
    let raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_SYNC, WPARAM(0), LPARAM(0));
        }
    }
}

fn state_slot() -> &'static Mutex<Option<Arc<Mutex<SharedOverlay>>>> {
    OVERLAY_STATE.get_or_init(|| Mutex::new(None))
}

fn current_shared() -> Option<Arc<Mutex<SharedOverlay>>> {
    state_slot().lock().unwrap().clone()
}

unsafe fn apply_geometry_and_region(hwnd: HWND, s: &SharedOverlay) {
    let l = compute_layout(s.rx, s.ry, s.rw, s.rh, s.state);
    let _ = SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        l.win_x,
        l.win_y,
        l.win_w,
        l.win_h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );

    let outer = CreateRectRgn(l.frame_x, l.frame_y, l.frame_x + l.frame_w, l.frame_y + l.frame_h);
    let hole = CreateRectRgn(
        l.frame_x + BORDER,
        l.frame_y + BORDER,
        l.frame_x + l.frame_w - BORDER,
        l.frame_y + l.frame_h - BORDER,
    );
    let frame_rgn = CreateRectRgn(0, 0, 1, 1);
    CombineRgn(frame_rgn, outer, hole, RGN_DIFF);
    let _ = DeleteObject(outer);
    let _ = DeleteObject(hole);

    let tb_rgn = CreateRoundRectRgn(
        l.tb_x,
        l.tb_y,
        l.tb_x + l.tb_w + 1,
        l.tb_y + l.tb_h + 1,
        14,
        14,
    );
    let final_rgn = CreateRectRgn(0, 0, 1, 1);
    CombineRgn(final_rgn, frame_rgn, tb_rgn, RGN_OR);
    let _ = DeleteObject(frame_rgn);
    let _ = DeleteObject(tb_rgn);

    SetWindowRgn(hwnd, final_rgn, true);
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn paint_overlay(hwnd: HWND, s: &SharedOverlay) {
    let l = compute_layout(s.rx, s.ry, s.rw, s.rh, s.state);
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_invalid() {
        return;
    }

    // 1. Paint hollow border frame (dark outer 2px + vivid status accent inner 4px)
    let outer_rect = RECT {
        left: l.frame_x,
        top: l.frame_y,
        right: l.frame_x + l.frame_w,
        bottom: l.frame_y + l.frame_h,
    };
    let dark_br = CreateSolidBrush(rgb(24, 25, 28));
    FillRect(hdc, &outer_rect, dark_br);
    let _ = DeleteObject(dark_br);

    let (ar, ag, ab) = *accent_slot().lock().unwrap();
    let accent = match s.state {
        OverlayRecState::Idle => rgb(ar, ag, ab),
        OverlayRecState::Recording => rgb(218, 55, 60),
        OverlayRecState::Paused => rgb(240, 178, 50),
    };
    let accent_rect = RECT {
        left: l.frame_x + 2,
        top: l.frame_y + 2,
        right: l.frame_x + l.frame_w - 2,
        bottom: l.frame_y + l.frame_h - 2,
    };
    let acc_br = CreateSolidBrush(accent);
    FillRect(hdc, &accent_rect, acc_br);
    let _ = DeleteObject(acc_br);

    // Subtle white corner ticks when idle so user clearly sees it is resizable
    if s.state == OverlayRecState::Idle {
        let tick_br = CreateSolidBrush(rgb(242, 243, 245));
        let c = 14;
        let corners = [
            RECT { left: l.frame_x + 2, top: l.frame_y + 2, right: l.frame_x + c, bottom: l.frame_y + BORDER },
            RECT { left: l.frame_x + 2, top: l.frame_y + 2, right: l.frame_x + BORDER, bottom: l.frame_y + c },
            RECT { left: l.frame_x + l.frame_w - c, top: l.frame_y + 2, right: l.frame_x + l.frame_w - 2, bottom: l.frame_y + BORDER },
            RECT { left: l.frame_x + l.frame_w - BORDER, top: l.frame_y + 2, right: l.frame_x + l.frame_w - 2, bottom: l.frame_y + c },
            RECT { left: l.frame_x + 2, top: l.frame_y + l.frame_h - BORDER, right: l.frame_x + c, bottom: l.frame_y + l.frame_h - 2 },
            RECT { left: l.frame_x + 2, top: l.frame_y + l.frame_h - c, right: l.frame_x + BORDER, bottom: l.frame_y + l.frame_h - 2 },
            RECT { left: l.frame_x + l.frame_w - c, top: l.frame_y + l.frame_h - BORDER, right: l.frame_x + l.frame_w - 2, bottom: l.frame_y + l.frame_h - 2 },
            RECT { left: l.frame_x + l.frame_w - BORDER, top: l.frame_y + l.frame_h - c, right: l.frame_x + l.frame_w - 2, bottom: l.frame_y + l.frame_h - 2 },
        ];
        for cr in &corners {
            FillRect(hdc, cr, tick_br);
        }
        let _ = DeleteObject(tick_br);
    }

    // 2. Paint floating matte toolbar pill
    let tb_bg = CreateSolidBrush(rgb(30, 31, 34));
    let tb_pen = CreatePen(PS_SOLID, 1, rgb(63, 65, 71));
    let old_br = SelectObject(hdc, tb_bg);
    let old_pen = SelectObject(hdc, tb_pen);
    let _ = RoundRect(hdc, l.tb_x, l.tb_y, l.tb_x + l.tb_w, l.tb_y + l.tb_h, 14, 14);
    SelectObject(hdc, old_br);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(tb_bg);
    let _ = DeleteObject(tb_pen);

    // Status dot on left of toolbar
    let dot_col = match s.state {
        OverlayRecState::Idle => rgb(ar, ag, ab),
        OverlayRecState::Recording => rgb(218, 55, 60),
        OverlayRecState::Paused => rgb(240, 178, 50),
    };
    let dot_br = CreateSolidBrush(dot_col);
    let dot_pen = CreatePen(PS_SOLID, 1, dot_col);
    let ob = SelectObject(hdc, dot_br);
    let op = SelectObject(hdc, dot_pen);
    let dx = l.tb_x + 14;
    let dy = l.tb_y + l.tb_h / 2 - 4;
    let _ = Ellipse(hdc, dx, dy, dx + 9, dy + 9);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(dot_br);
    let _ = DeleteObject(dot_pen);

    // Font setup
    let font_name = to_wide_null("Segoe UI");
    let font = CreateFontW(
        -13,
        0,
        0,
        0,
        FW_SEMIBOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        DEFAULT_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        PCWSTR(font_name.as_ptr()),
    );
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, rgb(242, 243, 245));

    // Left status text (dimensions or live timer)
    let status_text = match s.state {
        OverlayRecState::Idle => format!("{} × {}", s.rw, s.rh),
        OverlayRecState::Recording => {
            let extra = (now_ms().saturating_sub(s.segment_started_ms)) as f64 / 1000.0;
            let total = s.accumulated_secs + extra;
            let mins = (total / 60.0).floor() as u32;
            let secs = total % 60.0;
            format!("{mins:02}:{secs:04.1}  REC")
        }
        OverlayRecState::Paused => {
            let mins = (s.accumulated_secs / 60.0).floor() as u32;
            let secs = s.accumulated_secs % 60.0;
            format!("{mins:02}:{secs:04.1}  PAUSED")
        }
    };
    let mut lbl_rect = RECT {
        left: l.tb_x + 30,
        top: l.tb_y,
        right: l.btn1.left - 8,
        bottom: l.tb_y + l.tb_h,
    };
    let mut status_w = to_wide_null(&status_text);
    status_w.pop();
    DrawTextW(hdc, &mut status_w, &mut lbl_rect, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Helper to paint flat rounded pill button
    let draw_btn = |r: &RECT, bg: COLORREF, text: &str, text_col: COLORREF| {
        let br = CreateSolidBrush(bg);
        let pen = CreatePen(PS_SOLID, 1, bg);
        let ob = SelectObject(hdc, br);
        let op = SelectObject(hdc, pen);
        let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, 8, 8);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(br);
        let _ = DeleteObject(pen);

        SetTextColor(hdc, text_col);
        let mut tr = *r;
        let mut tw = to_wide_null(text);
        tw.pop();
        DrawTextW(hdc, &mut tw, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    };

    let white = rgb(255, 255, 255);
    match s.state {
        OverlayRecState::Idle => {
            let b1_bg = if s.hover == HitPart::BtnPrimary { rgb(232, 68, 73) } else { rgb(218, 55, 60) };
            let b2_bg = if s.hover == HitPart::BtnSecondary { rgb(78, 80, 88) } else { rgb(56, 58, 64) };
            draw_btn(&l.btn1, b1_bg, "Record", white);
            draw_btn(&l.btn2, b2_bg, "×", rgb(210, 214, 220));
        }
        OverlayRecState::Recording => {
            let b1_bg = if s.hover == HitPart::BtnPrimary { rgb(78, 80, 88) } else { rgb(56, 58, 64) };
            let b2_bg = if s.hover == HitPart::BtnSecondary { rgb(232, 68, 73) } else { rgb(218, 55, 60) };
            draw_btn(&l.btn1, b1_bg, "Pause", white);
            draw_btn(&l.btn2, b2_bg, "Stop", white);
        }
        OverlayRecState::Paused => {
            let b1_bg = if s.hover == HitPart::BtnPrimary { rgb(42, 186, 102) } else { rgb(35, 165, 90) };
            let b2_bg = if s.hover == HitPart::BtnSecondary { rgb(232, 68, 73) } else { rgb(218, 55, 60) };
            draw_btn(&l.btn1, b1_bg, "Resume", white);
            draw_btn(&l.btn2, b2_bg, "Stop", white);
        }
    }

    let _ = FW_BOLD;
    SelectObject(hdc, old_font);
    let _ = DeleteObject(font);
    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            if let Some(arc) = current_shared() {
                let s = arc.lock().unwrap();
                paint_overlay(hwnd, &s);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TICK_ID {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_OVERLAY_SYNC => {
            if let Some(arc) = current_shared() {
                let s = arc.lock().unwrap();
                if s.state == OverlayRecState::Recording {
                    SetTimer(hwnd, TIMER_TICK_ID, 100, None);
                } else {
                    let _ = KillTimer(hwnd, TIMER_TICK_ID);
                }
                apply_geometry_and_region(hwnd, &s);
            }
            LRESULT(0)
        }
        WM_OVERLAY_CLOSE => {
            let _ = KillTimer(hwnd, TIMER_TICK_ID);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if let Some(arc) = current_shared() {
                let s = arc.lock().unwrap();
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let l = compute_layout(s.rx, s.ry, s.rw, s.rh, s.state);
                let hit = if s.drag_mode != HitPart::None {
                    s.drag_mode
                } else {
                    hit_test(&l, pt.x - l.win_x, pt.y - l.win_y, s.state)
                };
                let cur_id = match hit {
                    HitPart::BtnPrimary | HitPart::BtnSecondary => IDC_HAND,
                    HitPart::Move => IDC_SIZEALL,
                    HitPart::ResizeNW | HitPart::ResizeSE => IDC_SIZENWSE,
                    HitPart::ResizeNE | HitPart::ResizeSW => IDC_SIZENESW,
                    HitPart::ResizeW | HitPart::ResizeE => IDC_SIZEWE,
                    HitPart::ResizeN | HitPart::ResizeS => IDC_SIZENS,
                    HitPart::None => IDC_ARROW,
                };
                if let Ok(hcur) = LoadCursorW(None, cur_id) {
                    SetCursor(hcur);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            if let Some(arc) = current_shared() {
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                let mut action: Option<(&'static str, AppHandle)> = None;
                {
                    let mut s = arc.lock().unwrap();
                    let l = compute_layout(s.rx, s.ry, s.rw, s.rh, s.state);
                    let hit = hit_test(&l, x, y, s.state);
                    match hit {
                        HitPart::BtnPrimary => {
                            let act = match s.state {
                                OverlayRecState::Idle => "start",
                                OverlayRecState::Recording => "pause",
                                OverlayRecState::Paused => "resume",
                            };
                            action = Some((act, s.app.clone()));
                        }
                        HitPart::BtnSecondary => {
                            let act = match s.state {
                                OverlayRecState::Idle => "close",
                                OverlayRecState::Recording | OverlayRecState::Paused => "stop",
                            };
                            action = Some((act, s.app.clone()));
                        }
                        HitPart::Move
                        | HitPart::ResizeN
                        | HitPart::ResizeS
                        | HitPart::ResizeW
                        | HitPart::ResizeE
                        | HitPart::ResizeNW
                        | HitPart::ResizeNE
                        | HitPart::ResizeSW
                        | HitPart::ResizeSE => {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            s.drag_mode = hit;
                            s.drag_start_pt = pt;
                            s.drag_orig_rect = (s.rx, s.ry, s.rw, s.rh);
                            SetCapture(hwnd);
                        }
                        HitPart::None => {}
                    }
                }
                if let Some((act, app)) = action {
                    let _ = app.emit("rec-overlay-action", json!({ "action": act }));
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            if let Some(arc) = current_shared() {
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                let mut emit_region: Option<(AppHandle, i32, i32, i32, i32)> = None;
                {
                    let mut s = arc.lock().unwrap();
                    if !s.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        s.tracking_leave = true;
                    }
                    if s.drag_mode != HitPart::None {
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let dx = pt.x - s.drag_start_pt.x;
                        let dy = pt.y - s.drag_start_pt.y;
                        let (ox, oy, ow, oh) = s.drag_orig_rect;
                        let (mut nx, mut ny, mut nw, mut nh) = (ox, oy, ow, oh);
                        match s.drag_mode {
                            HitPart::Move => {
                                nx = ox + dx;
                                ny = oy + dy;
                            }
                            HitPart::ResizeE => nw = (ow + dx).max(MIN_REGION_W),
                            HitPart::ResizeS => nh = (oh + dy).max(MIN_REGION_H),
                            HitPart::ResizeW => {
                                nw = (ow - dx).max(MIN_REGION_W);
                                nx = ox + (ow - nw);
                            }
                            HitPart::ResizeN => {
                                nh = (oh - dy).max(MIN_REGION_H);
                                ny = oy + (oh - nh);
                            }
                            HitPart::ResizeSE => {
                                nw = (ow + dx).max(MIN_REGION_W);
                                nh = (oh + dy).max(MIN_REGION_H);
                            }
                            HitPart::ResizeSW => {
                                nw = (ow - dx).max(MIN_REGION_W);
                                nx = ox + (ow - nw);
                                nh = (oh + dy).max(MIN_REGION_H);
                            }
                            HitPart::ResizeNE => {
                                nw = (ow + dx).max(MIN_REGION_W);
                                nh = (oh - dy).max(MIN_REGION_H);
                                ny = oy + (oh - nh);
                            }
                            HitPart::ResizeNW => {
                                nw = (ow - dx).max(MIN_REGION_W);
                                nx = ox + (ow - nw);
                                nh = (oh - dy).max(MIN_REGION_H);
                                ny = oy + (oh - nh);
                            }
                            _ => {}
                        }
                        nw = (nw / 2) * 2;
                        nh = (nh / 2) * 2;
                        if (nx, ny, nw, nh) != (s.rx, s.ry, s.rw, s.rh) {
                            s.rx = nx;
                            s.ry = ny;
                            s.rw = nw;
                            s.rh = nh;
                            apply_geometry_and_region(hwnd, &s);
                            emit_region = Some((s.app.clone(), nx, ny, nw, nh));
                        }
                    } else {
                        let l = compute_layout(s.rx, s.ry, s.rw, s.rh, s.state);
                        let h = hit_test(&l, x, y, s.state);
                        if h != s.hover {
                            s.hover = h;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
                if let Some((app, rx, ry, rw, rh)) = emit_region {
                    let _ = app.emit(
                        "rec-region-changed",
                        json!({ "x": rx, "y": ry, "width": rw, "height": rh }),
                    );
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSELEAVE => {
            if let Some(arc) = current_shared() {
                let mut s = arc.lock().unwrap();
                s.tracking_leave = false;
                if s.hover != HitPart::None {
                    s.hover = HitPart::None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(arc) = current_shared() {
                let mut s = arc.lock().unwrap();
                if s.drag_mode != HitPart::None {
                    s.drag_mode = HitPart::None;
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            OVERLAY_HWND.store(0, Ordering::SeqCst);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show_overlay(app: AppHandle, x: i32, y: i32, width: i32, height: i32, state: OverlayRecState) {
    let rw = (width.max(MIN_REGION_W) / 2) * 2;
    let rh = (height.max(MIN_REGION_H) / 2) * 2;

    let raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        if let Some(arc) = current_shared() {
            let mut s = arc.lock().unwrap();
            s.rx = x;
            s.ry = y;
            s.rw = rw;
            s.rh = rh;
            s.state = state;
        }
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_SYNC, WPARAM(0), LPARAM(0));
        }
        return;
    }

    let shared = Arc::new(Mutex::new(SharedOverlay {
        rx: x,
        ry: y,
        rw,
        rh,
        state,
        accumulated_secs: 0.0,
        segment_started_ms: now_ms(),
        hover: HitPart::None,
        drag_mode: HitPart::None,
        drag_start_pt: POINT::default(),
        drag_orig_rect: (x, y, rw, rh),
        tracking_leave: false,
        app,
    }));
    *state_slot().lock().unwrap() = Some(shared.clone());

    thread::spawn(move || unsafe {
        let class_name = to_wide_null("MediaKit_RecRegionOverlay_v1");
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        CLASS_REGISTERED.get_or_init(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        });

        let l = {
            let s = shared.lock().unwrap();
            compute_layout(s.rx, s.ry, s.rw, s.rh, s.state)
        };
        let title = to_wide_null("MediaKit Region");
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            l.win_x,
            l.win_y,
            l.win_w,
            l.win_h,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        OVERLAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        // Hide overlay from Windows screen capture so border & controls never appear in the recording
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        {
            let s = shared.lock().unwrap();
            apply_geometry_and_region(hwnd, &s);
            if s.state == OverlayRecState::Recording {
                SetTimer(hwnd, TIMER_TICK_ID, 100, None);
            }
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        OVERLAY_HWND.store(0, Ordering::SeqCst);
    });
}

pub fn update_overlay_rect(x: i32, y: i32, width: i32, height: i32) {
    let raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    if let Some(arc) = current_shared() {
        let mut s = arc.lock().unwrap();
        if s.drag_mode != HitPart::None {
            return;
        }
        s.rx = x;
        s.ry = y;
        s.rw = (width.max(MIN_REGION_W) / 2) * 2;
        s.rh = (height.max(MIN_REGION_H) / 2) * 2;
    }
    unsafe {
        let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_SYNC, WPARAM(0), LPARAM(0));
    }
}

pub fn set_overlay_rec_state(state: OverlayRecState, accumulated_secs: f64) {
    let raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    if let Some(arc) = current_shared() {
        let mut s = arc.lock().unwrap();
        s.state = state;
        s.accumulated_secs = accumulated_secs;
        s.segment_started_ms = now_ms();
        s.hover = HitPart::None;
        s.drag_mode = HitPart::None;
    }
    unsafe {
        let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_SYNC, WPARAM(0), LPARAM(0));
    }
}

pub fn hide_overlay() {
    let raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_OVERLAY_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn is_overlay_visible() -> bool {
    OVERLAY_HWND.load(Ordering::SeqCst) != 0
}
