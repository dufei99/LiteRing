//! 原生右键菜单。
//!
//! 为什么不用 windui 的菜单浮层：windui 的菜单是画在**同一个窗口内部**的浮层，
//! 而本工具的窗口只有 40–600px、且内容完全由 `UpdateLayeredWindow` 接管；
//! 浮层既放不下也会被透明位图盖掉。这里直接用 Win32 的 `TrackPopupMenuEx`，
//! 系统级弹出菜单，天然支持子菜单 / 勾选 / 置灰，也不会被 63px 的窗口裁掉。

#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, SetForegroundWindow,
    TrackPopupMenuEx, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

/// 菜单节点。
pub enum Node {
    Cmd {
        label: String,
        id: u32,
        checked: bool,
        enabled: bool,
    },
    Sep,
    Sub { label: String, children: Vec<Node> },
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 在屏幕坐标 (x, y) 弹出菜单；返回被选中的命令 id。
pub fn popup(hwnd: isize, x: i32, y: i32, nodes: &[Node]) -> Option<u32> {
    #[cfg(windows)]
    unsafe {
        let h = HWND(hwnd as *mut std::ffi::c_void);
        let mut all: Vec<HMENU> = Vec::new();
        let menu = build(nodes, &mut all);
        all.push(menu);

        // 不先抢前台，点菜单外面不会自动收起。
        let _ = SetForegroundWindow(h);
        let cmd = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0,
            x,
            y,
            h,
            None,
        );
        // 经典收尾：让菜单正确释放鼠标捕获。
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));

        for m in all {
            let _ = DestroyMenu(m);
        }
        let id = cmd.0 as u32;
        if id == 0 {
            None
        } else {
            Some(id)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, x, y, nodes);
        None
    }
}

#[cfg(windows)]
unsafe fn build(nodes: &[Node], all: &mut Vec<HMENU>) -> HMENU {
    let menu = CreatePopupMenu().unwrap_or_default();
    for n in nodes {
        match n {
            Node::Sep => {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            Node::Cmd {
                label,
                id,
                checked,
                enabled,
            } => {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let w = wide(label);
                let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(w.as_ptr()));
            }
            Node::Sub { label, children } => {
                let sub = build(children, all);
                all.push(sub);
                let w = wide(label);
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(w.as_ptr()));
            }
        }
    }
    menu
}
