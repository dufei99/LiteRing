//! 设置窗：编辑窗口大小与各组参数。
//!
//! 卡片是**固定 12 个槽位**、全部绑信号：增删组只改信号和显隐，窗口从不重建，
//! 所以没有任何闪烁。编辑值同样先落在信号里，「确定」时才写回全局状态并一次性改尺寸；
//! 但卡片上的开始/停止等动作会先把当前编辑落盘，保证刚改的时长立即生效。

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use windui::core::EventCtx;
use windui::geometry::Color;
use windui::prelude::*;
use windui::signal::{signal, Signal};

use crate::model::{AppState, Group};
use crate::ticker::Ticker;

/// 固定槽位数：卡片全部预先建好，超出就不允许再加。
const SLOTS: usize = 12;

/// 一个槽位的全部可变状态（全是信号，控件直接绑在上面）。
#[derive(Clone, Copy)]
struct Slot {
    work: Signal<f64>,
    rest: Signal<f64>,
    repeat: Signal<f64>,
    work_color: Signal<Color>,
    rest_color: Signal<Color>,
    enabled: Signal<bool>,
    visible: Signal<bool>,
    title: Signal<String>,
}

/// 同时打开的设置窗个数（正常只有一个，计数保证鼠标一定还回去）。
static OPEN_WINDOWS: AtomicUsize = AtomicUsize::new(0);

/// 新增组的配色轮换表：(工作色, 休息色)。
const PALETTE: [(u32, u32); 6] = [
    (0x4FC3F7, 0x81C784),
    (0xFFB74D, 0x9575CD),
    (0xF06292, 0x4DB6AC),
    (0x64B5F6, 0xFFD54F),
    (0xE57373, 0x9CCC65),
    (0x4DD0E1, 0xBA68C8),
];

pub fn open(ctx: &mut EventCtx, state: Signal<AppState>, ticker: Ticker) {
    let (groups, size) = state.with(|s| (s.groups.clone(), s.window_size));
    // 设置期间让出鼠标：主窗置顶，大尺寸时会盖住居中的设置窗。
    OPEN_WINDOWS.fetch_add(1, Ordering::Relaxed);
    crate::present::set_input_enabled(false);
    let req = Window::new("LiteRing 设置", 560, 640)
        .resizable(false)
        .centered(true)
        .on_close_request(|_ctx| {
            if OPEN_WINDOWS.fetch_sub(1, Ordering::Relaxed) == 1 {
                crate::present::set_input_enabled(true);
            }
            true
        })
        .content(move || build(groups, size, state, ticker));
    ctx.open_window(req);
}

/// 把槽位里**可见**的卡片读成配置（越界值在这里夹紧）。
fn collect(slots: &[Slot], size_norm: Signal<f32>) -> (Vec<Group>, f32) {
    let groups = slots
        .iter()
        .filter(|s| s.visible.get())
        .map(|s| {
            let mut g = Group::new(
                s.work.get().round().clamp(1.0, 86_400.0) as u32,
                s.rest.get().round().clamp(1.0, 86_400.0) as u32,
                s.work_color.get(),
                s.rest_color.get(),
                s.repeat.get().round().clamp(1.0, 999.0) as u32,
            );
            g.enabled = s.enabled.get();
            g
        })
        .collect();
    let new_size = (40.0 + size_norm.get() * 560.0).round().clamp(40.0, 600.0);
    (groups, new_size)
}

/// 写回全局状态、一次性应用窗口尺寸，并立刻落盘。
///
/// 配置与旧状态相同的组**沿用旧实例**（保留运行中 / 已完成 / 当前轮次等进度），
/// 只有真正改过时长或颜色的组才会被重建（进度归零）。
fn apply(groups: Vec<Group>, size: f32, state: Signal<AppState>, ticker: Ticker) {
    let old = state.with(|s| s.groups.clone());
    let mut used = vec![false; old.len()];
    let merged: Vec<Group> = groups
        .into_iter()
        .map(|g| {
            let hit = old.iter().enumerate().position(|(i, o)| {
                !used[i]
                    && o.work_seconds == g.work_seconds
                    && o.rest_seconds == g.rest_seconds
                    && o.repeat == g.repeat
                    && o.work_color == g.work_color
                    && o.rest_color == g.rest_color
            });
            match hit {
                Some(i) => {
                    used[i] = true;
                    let mut kept = old[i].clone();
                    kept.enabled = g.enabled;
                    kept
                }
                None => g,
            }
        })
        .collect();
    state.set(AppState::from_groups(merged, size));
    ticker.set(state.with(|s| s.any_running()));
    crate::request_resize(size);
    crate::store::save_now(state);
}

/// 用状态回填槽位：卡片顺序始终跟随排序后的全局状态，删掉多余槽位的可见性。
fn sync(slots: &[Slot], groups: &[Group]) {
    for (i, slot) in slots.iter().enumerate() {
        match groups.get(i) {
            Some(g) => {
                slot.work.set(g.work_seconds as f64);
                slot.rest.set(g.rest_seconds as f64);
                slot.repeat.set(g.repeat as f64);
                slot.work_color.set(g.work_color);
                slot.rest_color.set(g.rest_color);
                slot.enabled.set(g.enabled);
                slot.title.set(format!("组 {}", i + 1));
                slot.visible.set(true);
            }
            None => slot.visible.set(false),
        }
    }
}

fn build(groups: Vec<Group>, size: f32, state: Signal<AppState>, ticker: Ticker) -> Element {
    let slots: Rc<Vec<Slot>> = Rc::new(
        (0..SLOTS)
            .map(|_| Slot {
                work: signal(1.0),
                rest: signal(1.0),
                repeat: signal(1.0),
                work_color: signal(Color::hex(0x4FC3F7)),
                rest_color: signal(Color::hex(0x81C784)),
                enabled: signal(true),
                visible: signal(false),
                title: signal(String::new()),
            })
            .collect(),
    );
    sync(&slots, &groups);

    // 窗口大小：滑块按 0..1 绑定，显示与写回都换算成 40–600 px。
    // 注意：map 的闭包在**每次读取**时都会执行（设置窗每帧/每次悬停都会读），
    // 所以必须按「值真的变了」才发一次尺寸请求，否则会把通道刷爆。
    let size_norm = signal((((size - 40.0) / 560.0).clamp(0.0, 1.0)) as f32);
    let last_px = std::cell::Cell::new(size.round());
    let size_text = size_norm.map(move |v| {
        let px = (40.0 + v * 560.0).round();
        if (last_px.get() - px).abs() >= 0.5 {
            last_px.set(px);
            crate::request_resize(px);
        }
        format!("{px:.0} px")
    });

    let mut body = Element::col().width_match().spacing(10);
    for i in 0..SLOTS {
        body = body.child(card(i, &slots, state, ticker.clone(), size_norm));
    }

    // 添加一组：沿用最后一组的休息时长（工作 +5 分钟），配色按调色板轮换。
    let add_slots = slots.clone();
    let add_state = state;
    let add_ticker = ticker.clone();
    let on_add = move |_ctx: &mut EventCtx| {
        let (mut cfgs, new_size) = collect(&add_slots, size_norm);
        if cfgs.len() >= SLOTS {
            return;
        }
        let (work, rest) = match cfgs.last() {
            Some(g) => ((g.work_seconds + 300).min(86_400), g.rest_seconds),
            None => (1500, 300),
        };
        let (wc, rc) = PALETTE[cfgs.len() % PALETTE.len()];
        cfgs.push(Group::new(work, rest, Color::hex(wc), Color::hex(rc), 1));
        apply(cfgs, new_size, add_state, add_ticker.clone());
        let groups = add_state.with(|s| s.groups.clone());
        sync(&add_slots, &groups);
    };

    let confirm_slots = slots.clone();
    let confirm_state = state;
    let confirm_ticker = ticker.clone();
    let body = Element::col()
        .fill()
        .padding(16)
        .spacing(12)
        .child(Element::label("LiteRing 设置").font_size(18.0))
        .child(
            Element::scroll()
                .weight(1.0)
                .width_match()
                .child(body),
        )
        .child(Element::divider())
        .child(
            // 窗口大小单独一行
            Element::row()
                .width_match()
                .spacing(10)
                .cross(Align::Center)
                .child(
                    Element::label("窗口大小")
                        .fg_role(Role::TextMuted)
                        .font_size(12.0),
                )
                .child(Element::slider(size_norm).weight(1.0))
                .child(
                    Element::label_signal(size_text)
                        .fg_role(Role::TextMuted)
                        .font_size(12.0),
                ),
        )
        .child(
            Element::row()
                .width_match()
                .spacing(10)
                .cross(Align::Center)
                .child(Element::button("＋ 添加组").on_click(on_add))
                .child(Element::flex_spacer())
                .child(Element::button("确定").on_click(move |ctx| {
                    let (cfgs, new_size) = collect(&confirm_slots, size_norm);
                    apply(cfgs, new_size, confirm_state, confirm_ticker.clone());
                    ctx.request_close();
                })),
        );

    body
}

fn card(
    index: usize,
    slots: &Rc<Vec<Slot>>,
    state: Signal<AppState>,
    ticker: Ticker,
    size_norm: Signal<f32>,
) -> Element {
    let s = slots[index];

    // 暂停/停止/禁用即时作用于全局状态（卡片顺序与状态一致），不需要「确定」。
    let action = |act: crate::Act| {
        let st = state;
        let tk = ticker.clone();
        let all = slots.clone();
        move |_ctx: &mut EventCtx| {
            // 隐藏槽位理论上不该收到点击，但保险起见：下标越界直接忽略，避免 panic。
            if index >= st.with(|s| s.groups.len()) {
                return;
            }
            crate::apply_action(st, tk.clone(), index, act);
            // 禁用可能被「至少保留一组」挡下，回读状态让信号保持真实。
            let enabled = st.with(|st| st.groups.get(index).map(|g| g.enabled));
            if let Some(enabled) = enabled {
                all[index].enabled.set(enabled);
            }
        }
    };

    // 开始：先把草稿全部落盘（否则刚改的时长不生效），再启动这一组。
    let start_slots = slots.clone();
    let start_state = state;
    let start_ticker = ticker.clone();
    let on_start = move |_ctx: &mut EventCtx| {
        if index >= start_state.with(|s| s.groups.len()) {
            return;
        }
        let (cfgs, new_size) = collect(&start_slots, size_norm);
        let want = cfgs
            .get(index)
            .map(|g| (g.work_seconds, g.rest_seconds, g.repeat));
        apply(cfgs, new_size, start_state, start_ticker.clone());
        if let Some((w, r, rep)) = want {
            start_state.update(|s| {
                s.advance(Instant::now());
                if let Some(g) = s.groups.iter_mut().find(|g| {
                    g.enabled && g.work_seconds == w && g.rest_seconds == r && g.repeat == rep
                }) {
                    // 已在运行的组不重复 start（否则等于重开一遍）。
                    if !g.running {
                        g.start();
                    }
                }
            });
        }
        start_ticker.set(start_state.with(|s| s.any_running()));
        // 落盘会重排，把卡片顺序拉回状态顺序（先在外面取快照，避免在 with 里写信号）。
        let groups = start_state.with(|s| s.groups.clone());
        sync(&start_slots, &groups);
    };

    // 删除：保存其余卡片 → 写回状态 → 卡片跟随状态重排。
    let del_slots = slots.clone();
    let del_state = state;
    let del_ticker = ticker.clone();
    let on_delete = move |_ctx: &mut EventCtx| {
        let (mut cfgs, new_size) = collect(&del_slots, size_norm);
        if cfgs.len() <= 1 || index >= cfgs.len() {
            return;
        }
        cfgs.remove(index);
        apply(cfgs, new_size, del_state, del_ticker.clone());
        let groups = del_state.with(|s| s.groups.clone());
        sync(&del_slots, &groups);
    };

    Element::col()
        .width_match()
        .padding(12)
        .spacing(8)
        .bg_role(Role::SurfaceAlt)
        .corner(10.0)
        .visible_signal(s.visible)
        .child(
            Element::row()
                .width_match()
                .spacing(6)
                .cross(Align::Center)
                .child(Element::label_signal(s.title).font_size(13.0))
                .child(Element::flex_spacer())
                .child(
                    Element::icon_button("▶")
                        .tooltip("开始")
                        .on_click(on_start),
                )
                .child(
                    Element::icon_button("⏸")
                        .tooltip("暂停")
                        .on_click(action(crate::Act::Pause)),
                )
                .child(
                    Element::icon_button("⏹")
                        .tooltip("停止")
                        .on_click(action(crate::Act::Reset)),
                )
                .child(
                    Element::icon_button("⛔")
                        .tooltip("禁用 / 启用")
                        .on_click(action(crate::Act::ToggleEnabled)),
                )
                .child(
                    Element::icon_button("❌")
                        .tooltip("删除")
                        .on_click(on_delete),
                ),
        )
        .child(
            Element::row()
                .width_match()
                .spacing(10)
                .cross(Align::Center)
                .child(field(
                    "工作(秒)",
                    Element::number_input(s.work, 1.0, 86_400.0, 10.0),
                    64,
                ))
                .child(field(
                    "休息(秒)",
                    Element::number_input(s.rest, 1.0, 86_400.0, 10.0),
                    64,
                ))
                .child(field(
                    "重复",
                    // stepper = 数字框 + ± 按钮（number_input 是没有按钮的纯输入框）
                    Element::stepper(s.repeat, 1.0, 999.0, 1.0),
                    104,
                )),
        )
        .child(
            Element::row()
                .width_match()
                .spacing(10)
                .cross(Align::Center)
                .child(field(
                    "工作色",
                    Element::color_picker(s.work_color),
                    144,
                ))
                .child(field(
                    "休息色",
                    Element::color_picker(s.rest_color),
                    144,
                )),
        )
}

fn field(label: &str, el: Element, width: i32) -> Element {
    Element::row()
        .spacing(6)
        .cross(Align::Center)
        .child(
            Element::label(label)
                .fg_role(Role::TextMuted)
                .font_size(12.0),
        )
        .child(el.width(width))
}
