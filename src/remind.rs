//! 休息提醒窗：工作阶段结束时弹出，显示休息倒计时，休息结束自动关闭。
//!
//! 用 windui 的普通窗口承载，靠 `Window::single(key)` 拿到固定 key，
//! 之后由通道回调 `close_window(key)` 自动关闭（手动关也走同一条移除路径）。

use std::cell::RefCell;
use std::collections::HashMap;

use windui::core::EventCtx;
use windui::prelude::*;
use windui::signal::{signal, Signal};

use crate::model::{format_time, AppState, Phase};

thread_local! {
    /// 组下标 → 该组提醒窗里的倒计时文本信号。
    static OPEN: RefCell<HashMap<usize, Signal<String>>> = RefCell::new(HashMap::new());
}

fn key(index: usize) -> String {
    format!("remind-{index}")
}

/// 打开某组的休息提醒窗（同一组只保留一个）。
pub fn open_rest(ctx: &mut EventCtx, index: usize, title: String) {
    let text = signal(String::from("--:--"));
    OPEN.with(|m| {
        m.borrow_mut().insert(index, text);
    });
    let k = key(index);
    let k2 = k.clone();
    // 屏幕工作区正中，而不是贴着圆环窗口。
    let (wx, wy) = crate::present::screen_center_pos(300, 150);
    let req = Window::new("休息提醒", 300, 150)
        .single(k)
        .resizable(false)
        .position(wx, wy)
        .on_close_request(move |_ctx| {
            OPEN.with(|m| {
                m.borrow_mut().remove(&index);
            });
            let _ = &k2;
            true
        })
        .content(move || {
            Element::col()
                .fill()
                .padding(18)
                .spacing(8)
                .cross(Align::Center)
                .child(Element::label(title).font_size(15.0))
                .child(
                    Element::label_signal(text)
                        .font_size(34.0)
                        .weight(1.0),
                )
                .child(
                    Element::label("休息结束后自动关闭")
                        .fg_role(Role::TextMuted)
                        .font_size(12.0),
                )
        });
    ctx.open_window(req);
}

/// 每次推进时间后调用：刷新倒计时；该组已不在休息、被禁用或关掉提醒就关窗。
pub fn tick(ctx: &mut EventCtx, state: &AppState) {
    let mut close: Vec<usize> = Vec::new();
    OPEN.with(|m| {
        for (i, sig) in m.borrow().iter() {
            match state.groups.get(*i) {
                Some(g)
                    if g.phase == Phase::Rest && !g.finished && g.enabled && g.remind =>
                {
                    sig.set(format_time(g.remaining.max(0.0).ceil() as u64));
                }
                _ => close.push(*i),
            }
        }
    });
    for i in close {
        OPEN.with(|m| {
            m.borrow_mut().remove(&i);
        });
        ctx.close_window(key(i));
    }
}

/// 关闭所有休息提醒窗：删除组会让下标整体前移，留着会显示成别的组。
pub(crate) fn close_all(ctx: &mut EventCtx) {
    let all: Vec<usize> = OPEN.with(|m| m.borrow_mut().drain().map(|(i, _)| i).collect());
    for i in all {
        ctx.close_window(key(i));
    }
}
