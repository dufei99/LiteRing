//! 托盘图标（自己接 `Shell_NotifyIcon`）。
//!
//! 为什么不用 windui 的托盘：它的菜单在启动时固定，增删组之后没法更新；
//! 这里每次右键都按**当前状态**重建菜单，和悬浮窗右键菜单同源（[`crate::menu_nodes`]）。

use std::cell::Cell;

use windui::signal::Signal;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyWindow, HICON, ICONINFO,
    RegisterClassW, WINDOW_STYLE, WM_APP, WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows::Win32::UI::WindowsAndMessaging::{HWND_MESSAGE, WINDOW_EX_STYLE};

use crate::model::AppState;

const WM_TRAY: u32 = WM_APP + 1;
const ICON: u32 = 32;

thread_local! {
    static STATE: Cell<Option<Signal<AppState>>> = const { Cell::new(None) };
    static TRAY_HWND: Cell<isize> = const { Cell::new(0) };
}

/// 32×32 蓝色圆环（非预乘 RGBA8，未画到的像素全透明）。
fn icon_rgba() -> Vec<u8> {
    let mut px = vec![0u8; (ICON * ICON * 4) as usize];
    let c = (ICON as f32 - 1.0) / 2.0;
    let (ro, ri) = (ICON as f32 * 0.46, ICON as f32 * 0.30);
    for y in 0..ICON {
        for x in 0..ICON {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            if d <= ro && d >= ri {
                let i = ((y * ICON + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[0x4F, 0xC3, 0xF7, 0xFF]);
            }
        }
    }
    px
}

unsafe fn make_icon() -> HICON {
    let rgba = icon_rgba();
    let hdc = GetDC(None);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON as i32,
            biHeight: -(ICON as i32), // 负数 = 自上而下，和我们的行序一致
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(color) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        ReleaseDC(None, hdc);
        return HICON::default();
    };
    // RGBA → BGRA
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
    for (i, p) in rgba.chunks(4).enumerate() {
        dst[i * 4] = p[2];
        dst[i * 4 + 1] = p[1];
        dst[i * 4 + 2] = p[0];
        dst[i * 4 + 3] = p[3];
    }
    // AND 掩码全 0（不挖空），透明度交给 32bpp 的 alpha 通道
    let and = vec![0u8; ((ICON * ICON) / 8) as usize];
    let mask = CreateBitmap(
        ICON as i32,
        ICON as i32,
        1,
        1,
        Some(and.as_ptr() as *const _),
    );
    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteObject(HGDIOBJ(mask.0));
    ReleaseDC(None, hdc);
    icon
}

/// 安装托盘图标。必须在主线程（windui 事件循环所在线程）调用：
/// 托盘窗口的 `WM_APP` 回调会在那条消息循环里派发。
pub fn install(state: Signal<AppState>) {
    unsafe {
        STATE.with(|c| c.set(Some(state)));
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("LiteRingTray"),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LiteRingTray"),
            w!("LiteRingTray"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        TRAY_HWND.with(|c| c.set(hwnd.0 as isize));
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: make_icon(),
            ..Default::default()
        };
        for (i, u) in "LiteRing".encode_utf16().enumerate() {
            nid.szTip[i] = u;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// 退出前把图标撤掉（否则残影要等鼠标划过才消失）。
pub fn remove() {
    let h = TRAY_HWND.with(|c| c.take());
    if h == 0 {
        return;
    }
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(h as *mut core::ffi::c_void),
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyWindow(HWND(h as *mut core::ffi::c_void));
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        match lp.0 as u32 {
            WM_LBUTTONUP => crate::present::toggle_visible(),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                if let Some(state) = STATE.with(|c| c.get()) {
                    let nodes = state.with(|s| crate::menu_nodes(s));
                    let (x, y) = crate::present::cursor_pos();
                    if let Some(id) = crate::native_menu::popup(hwnd.0 as isize, x, y, &nodes) {
                        crate::tray_pick(id);
                    }
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}
