//! 分层窗口呈现（Windows）。
//!
//! windui 的软渲染最终用 `SetDIBitsToDevice` 把一张**不透明**位图拷到窗口上，
//! 达不到悬浮工具需要的「背景完全透明」。这里改用 Win32 的标准做法：
//! `WS_EX_LAYERED` + `UpdateLayeredWindow`，直接把带预乘 alpha 的 BGRA 位图
//! 交给 DWM 合成。窗口的输入、事件循环、菜单仍由 windui 负责。
//!
//! 要点：
//! - 位图每帧复用一块 DIB section，只在尺寸变化时重建；
//! - `UpdateLayeredWindow` 的内容不会被随后的 GDI 拷屏覆盖（实测），
//!   所以 windui 自己的 WM_PAINT 拷屏对最终画面无影响；
//! - 窗口样式只在第一次拿到 HWND 时设置一次。

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::Pixmap;

#[cfg(windows)]
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, SetWindowRgn, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
};
#[cfg(windows)]
use windows::Win32::UI::HiDpi::GetDpiForWindow;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, UpdateLayeredWindow, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, ULW_ALPHA,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

thread_local! {
    /// 主窗句柄：第一次在绘制期拿到后缓存，设置窗改尺寸时也用它。
    static MAIN_HWND: Cell<isize> = const { Cell::new(0) };
    static STYLED: Cell<bool> = const { Cell::new(false) };
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
    /// 当前窗口区域对应的物理尺寸；改尺寸后要重设，否则旧区域会裁掉新内容。
    static RGN_SIZE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// 是否置顶（默认开启）。首次套样式时按它决定 Z 序，菜单切换时立即生效。
static TOPMOST: AtomicBool = AtomicBool::new(true);

/// 切换置顶：记录偏好并立刻作用到当前窗口（窗口尚未创建时只记偏好）。
pub fn set_topmost(on: bool) {
    TOPMOST.store(on, Ordering::Relaxed);
    #[cfg(windows)]
    unsafe {
        let hwnd = main_hwnd();
        if hwnd != 0 {
            let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(
                HWND(hwnd as *mut c_void),
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// 一块可复用的 DIB section + 兼容 DC。
#[cfg(windows)]
struct Surface {
    mem: windows::Win32::Graphics::Gdi::HDC,
    bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    bits: *mut u8,
    w: u32,
    h: u32,
}

#[cfg(windows)]
impl Surface {
    fn new(w: u32, h: u32) -> Option<Self> {
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    // 负高度 = top-down，行序与 tiny-skia 一致。
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                return None;
            }
            let mem = CreateCompatibleDC(None);
            SelectObject(mem, HGDIOBJ(bmp.0));
            Some(Self {
                mem,
                bmp,
                bits: bits as *mut u8,
                w,
                h,
            })
        }
    }

    /// tiny-skia 的像素是预乘 RGBA；DIB 要 BGRA，只换 R/B 通道。
    fn upload(&mut self, pm: &Pixmap) {
        let src = pm.data();
        let dst = self.bits;
        for i in 0..(self.w * self.h) as usize {
            let s = i * 4;
            unsafe {
                *dst.add(s) = src[s + 2];
                *dst.add(s + 1) = src[s + 1];
                *dst.add(s + 2) = src[s];
                *dst.add(s + 3) = src[s + 3];
            }
        }
    }
}

#[cfg(windows)]
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.mem);
        }
    }
}

/// 记录当前主窗句柄（每次绘制都会调用，句柄不变时什么也不做）。
pub fn remember(hwnd: isize) {
    let old = MAIN_HWND.with(|c| c.get());
    if old != hwnd {
        MAIN_HWND.with(|c| c.set(hwnd));
        STYLED.with(|c| c.set(false));
    }
}

pub fn main_hwnd() -> isize {
    MAIN_HWND.with(|c| c.get())
}

pub fn dpi_scale(hwnd: isize) -> f32 {
    #[cfg(windows)]
    unsafe {
        let d = GetDpiForWindow(HWND(hwnd as *mut c_void));
        if d == 0 {
            1.0
        } else {
            d as f32 / 96.0
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        1.0
    }
}

/// 首次拿到窗口时套上分层 / 工具窗 / 置顶样式。
pub fn ensure_styled(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        if STYLED.with(|c| c.get()) {
            return;
        }
        STYLED.with(|c| c.set(true));
        let h = HWND(hwnd as *mut c_void);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        // NOACTIVATE：点悬浮窗不抢前台焦点（不打断正在打字的程序），
        // 也不会出现「第一次点击只是激活、事件被吞掉」的问题。
        SetWindowLongPtrW(
            h,
            GWL_EXSTYLE,
            (ex | WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize,
        );
        // 置顶按当前偏好（默认置顶）+ 不抢焦点
        let after = if TOPMOST.load(Ordering::Relaxed) {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            h,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// 把一帧透明位图提交给 DWM。
pub fn present(hwnd: isize, pm: &Pixmap) {
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut c_void);
        let w = pm.width();
        let hgt = pm.height();

        // windui 建窗时铺过一块矩形窗口区域；程序化改尺寸后它不会跟着变大，
        // 会把新画面裁在左上角。这里按当前位图尺寸重设区域。
        if RGN_SIZE.with(|c| c.get()) != (w, hgt) {
            let rgn = CreateRectRgn(0, 0, w as i32, hgt as i32);
            if !rgn.is_invalid() && SetWindowRgn(h, Some(rgn), false) != 0 {
                RGN_SIZE.with(|c| c.set((w, hgt)));
            } else if !rgn.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(rgn.0));
            }
        }

        SURFACE.with(|cell| {
            let mut slot = cell.borrow_mut();
            let recreate = slot
                .as_ref()
                .map_or(true, |s| s.w != w || s.h != hgt);
            if recreate {
                *slot = Surface::new(w, hgt);
            }
            let Some(s) = slot.as_mut() else { return };
            s.upload(pm);

            let screen = GetDC(None);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let size = SIZE {
                cx: w as i32,
                cy: hgt as i32,
            };
            let src = POINT { x: 0, y: 0 };
            let mut wr = RECT::default();
            let _ = GetWindowRect(h, &mut wr);
            let dst = POINT {
                x: wr.left,
                y: wr.top,
            };
            let _ = UpdateLayeredWindow(
                h,
                Some(screen),
                Some(&dst),
                Some(&size),
                Some(s.mem),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, pm);
    }
}

/// 设置窗打开期间让主窗对鼠标透明。
///
/// 主窗置顶，尺寸调到 600 时会把居中的设置窗盖住（停用窗口仍会遮挡，只是不响应），
/// 加 `WS_EX_TRANSPARENT` 后点击才会穿透到下面的设置窗，改回小尺寸才有路可走。
pub fn set_input_enabled(on: bool) {
    #[cfg(windows)]
    unsafe {
        let hwnd = main_hwnd();
        if hwnd != 0 {
            let h = HWND(hwnd as *mut c_void);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let flags = if on {
                ex & !WS_EX_TRANSPARENT.0
            } else {
                ex | WS_EX_TRANSPARENT.0
            };
            SetWindowLongPtrW(h, GWL_EXSTYLE, flags as isize);
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// 托盘左键：显示 / 隐藏悬浮窗。
pub fn toggle_visible() {
    #[cfg(windows)]
    unsafe {
        let hwnd = main_hwnd();
        if hwnd != 0 {
            let h = HWND(hwnd as *mut c_void);
            let visible = IsWindowVisible(h).as_bool();
            let _ = ShowWindow(h, if visible { SW_HIDE } else { SW_SHOW });
        }
    }
}

/// 屏幕工作区（不含任务栏）中心摆放一个 `w×h` 逻辑尺寸窗口的左上角（物理像素）。
pub fn screen_center_pos(w_logical: i32, h_logical: i32) -> (i32, i32) {
    #[repr(C)]
    struct RectI {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, ini: u32) -> i32;
    }
    const SPI_GETWORKAREA: u32 = 0x0030;
    unsafe {
        let mut r = RectI {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut r as *mut RectI as *mut c_void,
            0,
        );
        if ok != 0 && r.right > r.left && r.bottom > r.top {
            let dpi = dpi_scale(main_hwnd()).max(1.0);
            let pw = (w_logical as f32 * dpi).round() as i32;
            let ph = (h_logical as f32 * dpi).round() as i32;
            return (
                r.left + ((r.right - r.left - pw) / 2),
                r.top + ((r.bottom - r.top - ph) / 2),
            );
        }
    }
    (0, 0)
}

/// 关闭主窗（托盘「退出」用，绕开 windui 的事件上下文）。
pub fn close_main_window() {
    #[cfg(windows)]
    unsafe {
        let hwnd = main_hwnd();
        if hwnd != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(HWND(hwnd as *mut c_void)),
                windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }
}

/// 程序化改窗口大小（设置窗「确定」时调用）。左上角不动。
pub fn resize_logical(logical: f32) {
    #[cfg(windows)]
    unsafe {
        let hwnd = main_hwnd();
        if hwnd == 0 {
            return;
        }
        let px = (logical.clamp(40.0, 600.0) * dpi_scale(hwnd)).round() as i32;
        let h = HWND(hwnd as *mut c_void);
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            px,
            px,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        // 请求一次重绘：分层位图与窗口区域都按新尺寸在下一次绘制里更新。
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(h), None, false);
    }
    #[cfg(not(windows))]
    let _ = logical;
}

/// 空闲时裁剪工作集：把暂时不用的物理内存页还给系统（需要时再自动换入）。
///
/// 悬浮工具大部分时间处于空闲，裁剪后任务管理器里的内存会明显下降。
pub fn trim_working_set() {
    #[cfg(windows)]
    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn SetProcessWorkingSetSize(h: *mut c_void, min: usize, max: usize) -> i32;
        }
        // (usize::MAX, usize::MAX) 即 (-1, -1)：尽量清空工作集。
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn cursor_pos() -> (i32, i32) {
    #[cfg(windows)]
    unsafe {
        let mut p = POINT::default();
        if GetCursorPos(&mut p).is_ok() {
            return (p.x, p.y);
        }
    }
    (0, 0)
}

pub fn window_pos(hwnd: isize) -> (i32, i32) {
    #[cfg(windows)]
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(HWND(hwnd as *mut c_void), &mut r).is_ok() {
            return (r.left, r.top);
        }
    }
    (0, 0)
}

pub fn move_window(hwnd: isize, x: i32, y: i32) {
    #[cfg(windows)]
    unsafe {
        let _ = SetWindowPos(
            HWND(hwnd as *mut c_void),
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, x, y);
    }
}

