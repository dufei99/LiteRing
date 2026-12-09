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
    /// 组名（可编辑，空 = 显示「组 N」）。
    name: Signal<String>,
    /// 提示音下拉框的选中索引（0 = 静音）：工作结束 / 休息结束各一个。
    sound_work_idx: Signal<usize>,
    sound_rest_idx: Signal<usize>,
    /// 工作结束时是否弹窗提醒。
    remind: Signal<bool>,
}

/// 同时打开的设置窗个数（正常只有一个，计数保证鼠标一定还回去）。
static OPEN_WINDOWS: AtomicUsize = AtomicUsize::new(0);

/// 打开一个模态子窗（设置 / 关于）：期间让出鼠标，主窗置顶也不挡点击。
pub(crate) fn modal_add() {
    OPEN_WINDOWS.fetch_add(1, Ordering::Relaxed);
    crate::present::set_input_enabled(false);
}

/// 关闭一个模态子窗；最后一个关掉时把鼠标还给主窗。
pub(crate) fn modal_sub() {
    if OPEN_WINDOWS.fetch_sub(1, Ordering::Relaxed) == 1 {
        crate::present::set_input_enabled(true);
        LIVE.with(|l| *l.borrow_mut() = None);
    }
}

thread_local! {
    /// 上次已试听/已知的音效索引（12 个槽位，工作/休息各一），避免实时通道重复播放。
    static LAST_IDX: std::cell::RefCell<Vec<(usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 立即试听并把索引记进 LAST_IDX（`which`: 0=工作结束音，1=休息结束音）。
fn audition(i: usize, which: usize, idx: usize) {
    crate::sound::play(&sound_name(idx));
    LAST_IDX.with(|l| {
        let mut v = l.borrow_mut();
        if let Some(e) = v.get_mut(i) {
            if which == 0 {
                e.0 = idx;
            } else {
                e.1 = idx;
            }
        }
    });
}

/// 新增组的配色轮换表：(工作色, 休息色)。休息色统一用中性灰蓝，仍可逐组自定义。
const PALETTE: [(u32, u32); 6] = [
    (0x4FC3F7, 0x5F6672),
    (0xFFB74D, 0x5F6672),
    (0xF06292, 0x5F6672),
    (0x64B5F6, 0x5F6672),
    (0xE57373, 0x5F6672),
    (0x4DD0E1, 0x5F6672),
];

// 当前设置窗可选的系统音效（`%WINDIR%\Media\*.wav`，已排序）。
// 下拉框的索引 0 表示静音，1..=n 对应这里的第 0..n-1 项。
thread_local! {
    static SOUNDS: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
}

fn sound_name(idx: usize) -> String {
    if idx == 0 {
        return String::new();
    }
    SOUNDS.with(|s| s.borrow().get(idx - 1).cloned().unwrap_or_default())
}

fn sound_index(name: &str) -> usize {
    if name.is_empty() {
        return 0;
    }
    SOUNDS.with(|s| s.borrow().iter().position(|n| n == name).map(|i| i + 1).unwrap_or(0))
}

/// 设置窗的实时上下文：通道回调每 300ms 唤醒一次，把这里读到的当前值写回状态。
struct Live {
    slots: Rc<Vec<Slot>>,
    size_norm: Signal<f32>,
    state: Signal<AppState>,
    ticker: Ticker,
}

thread_local! {
    static LIVE: std::cell::RefCell<Option<Live>> = std::cell::RefCell::new(None);
}

// 上次看到的音效索引：用来在下拉切换时立刻试听（每张卡片一项）。
thread_local! {
}

/// 设置窗里的改动即时生效：把槽位当前值**原地**写回状态（不排序、不重建组），
/// 所以改时长/颜色/启用状态都不会让卡片跳动，也不会打断其他组的计时。
pub(crate) fn flush_live() {
    LIVE.with(|live| {
        let borrowed = live.borrow();
        let Some(live) = borrowed.as_ref() else {
            return;
        };
        // 试听：下拉索引一变就播该音效。
        let mut preview: Vec<String> = Vec::new();
        LAST_IDX.with(|last| {
            let mut last = last.borrow_mut();
            for (i, slot) in live.slots.iter().enumerate() {
                if !slot.visible.get() {
                    continue;
                }
                let w = slot.sound_work_idx.get();
                let r = slot.sound_rest_idx.get();
                if last.get(i).copied() != Some((w, r)) {
                    if i < last.len() {
                        let (pw, pr) = last[i];
                        last[i] = (w, r);
                        if pw != w {
                            preview.push(sound_name(w));
                        } else if pr != r {
                            preview.push(sound_name(r));
                        }
                    }
                }
            }
        });
        for name in preview {
            crate::sound::play(&name);
        }
        let (cfgs, _) = collect(&live.slots, live.size_norm);
        let cur = live.state.with(|s| s.groups.clone());
        // 增删组走各自路径（数量会变），这里只处理同数量时的参数变化。
        if cur.len() != cfgs.len() {
            return;
        }
        let changed = cur.iter().zip(cfgs.iter()).any(|(a, b)| {
            a.work_seconds != b.work_seconds
                || a.rest_seconds != b.rest_seconds
                || a.repeat != b.repeat
                || a.work_color != b.work_color
                || a.rest_color != b.rest_color
                || a.enabled != b.enabled
                || a.sound_work != b.sound_work
                || a.sound_rest != b.sound_rest
                || a.name != b.name
                || a.remind != b.remind
        });
        if !changed {
            return;
        }
        live.state.update(|s| {
            s.advance(Instant::now());
            for (g, c) in s.groups.iter_mut().zip(cfgs.iter()) {
                let dur_changed = g.work_seconds != c.work_seconds
                    || g.rest_seconds != c.rest_seconds
                    || g.repeat != c.repeat;
                g.work_seconds = c.work_seconds;
                g.rest_seconds = c.rest_seconds;
                g.repeat = c.repeat;
                g.work_color = c.work_color;
                g.rest_color = c.rest_color;
                g.enabled = c.enabled;
                g.sound_work = c.sound_work.clone();
                g.sound_rest = c.sound_rest.clone();
                g.name = c.name.clone();
                g.remind = c.remind;
                if dur_changed {
                    // 时长改了才从头开始，单纯改颜色/启用不影响进度。
                    g.reset();
                }
            }
        });
        live.ticker.set(live.state.with(|s| s.any_running()));
    });
}

pub fn open(ctx: &mut EventCtx, state: Signal<AppState>, ticker: Ticker) {
    let (groups, size) = state.with(|s| (s.groups.clone(), s.window_size));
    // 设置期间让出鼠标：主窗置顶，大尺寸时会盖住居中的设置窗。
    modal_add();
    // 位置按**屏幕**中心算（winui 的 centered 是相对主窗的，会跟着圆环跑）。
    let (wx, wy) = crate::present::screen_center_pos(560, 680);
    let req = Window::new("LiteRing 设置", 560, 680)
        .resizable(false)
        .position(wx, wy)
        .on_close_request(move |_ctx| {
            // 实时编辑已经写进状态，这里补一次落盘；尺寸拖过的也一并保存。
            crate::store::save_now(state);
            modal_sub();
            true
        })
        .content(move || build(groups, size, state, ticker));
    ctx.open_window(req);

    // 实时生效的驱动：设置窗开着期间每 300ms 戳一次通道，由通道回调把
    // 槽位里的当前值写回状态（windui 的输入控件没有 on_change 回调）。
    std::thread::spawn(|| {
        while OPEN_WINDOWS.load(Ordering::Relaxed) > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
            if OPEN_WINDOWS.load(Ordering::Relaxed) == 0 {
                break;
            }
            crate::poke();
        }
    });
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
            g.sound_work = sound_name(s.sound_work_idx.get());
            g.sound_rest = sound_name(s.sound_rest_idx.get());
            g.name = s.name.get().trim().to_string();
            g.remind = s.remind.get();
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
                    kept.sound_work = g.sound_work.clone();
                    kept.sound_rest = g.sound_rest.clone();
                    kept.name = g.name.clone();
                    kept.remind = g.remind;
                    kept
                }
                None => g,
            }
        })
        .collect();
    let mut next = AppState::from_groups(merged, size);
    // 置顶偏好不属于设置窗内容，写回时保持原值。
    next.topmost = state.with(|s| s.topmost);
    state.set(next);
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
                slot.name.set(g.name.clone());
                slot.sound_work_idx.set(sound_index(&g.sound_work));
                slot.sound_rest_idx.set(sound_index(&g.sound_rest));
                slot.remind.set(g.remind);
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
                rest_color: signal(Color::hex(0x5F6672)),
                enabled: signal(true),
                visible: signal(false),
                name: signal(String::new()),
                sound_work_idx: signal(0),
                sound_rest_idx: signal(0),
                remind: signal(false),
            })
            .collect(),
    );
    SOUNDS.with(|s| *s.borrow_mut() = crate::sound::list());
    sync(&slots, &groups);
    LAST_IDX.with(|l| {
        let mut v = l.borrow_mut();
        v.clear();
        for s in slots.iter() {
            v.push(if s.visible.get() {
                (s.sound_work_idx.get(), s.sound_rest_idx.get())
            } else {
                (0, 0)
            });
        }
    });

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

    // 登记实时上下文：设置窗开着期间，通道回调每 300ms 把当前值写回状态。
    LIVE.with(|l| {
        *l.borrow_mut() = Some(Live {
            slots: slots.clone(),
            size_norm,
            state,
            ticker: ticker.clone(),
        });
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
        let already = cfgs
            .get(index)
            .map(|g| (g.work_seconds, g.rest_seconds, g.repeat));
        apply(cfgs, new_size, start_state, start_ticker.clone());
        if already.is_some() {
            start_state.update(|s| {
                s.advance(Instant::now());
                // apply 不改组顺序，直接按下标取，避免两组配置相同时启错组。
                if let Some(g) = s.groups.get_mut(index) {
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
    let on_delete = move |ctx: &mut EventCtx| {
        let (mut cfgs, new_size) = collect(&del_slots, size_norm);
        if cfgs.len() <= 1 || index >= cfgs.len() {
            return;
        }
        cfgs.remove(index);
        apply(cfgs, new_size, del_state, del_ticker.clone());
        // 组下标整体前移了，已打开的提醒窗必须关掉，否则会显示成别的组。
        crate::remind::close_all(ctx);
        let groups = del_state.with(|s| s.groups.clone());
        sync(&del_slots, &groups);
    };

    // 提示音：下拉列表（支持滚轮/上下键快速切换），切换后立刻试听。
    let sound_options: Vec<String> = std::iter::once("无（静音）".to_string())
        .chain(SOUNDS.with(|s| s.borrow().clone()))
        .collect();

    // 启用 ↔ 禁用是同一位置切换显示；开始/暂停/停止各自独立可点。
    let off = s.enabled.map(|v| !*v);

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
                .child(
                    Element::text_input(s.name, format!("组 {}", index + 1))
                        .width(150)
                        .font_size(13.0),
                )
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
                    Element::icon_button("🟢")
                        .tooltip("点击禁用")
                        .visible_signal(s.enabled)
                        .on_click(action(crate::Act::ToggleEnabled)),
                )
                .child(
                    Element::icon_button("⚪")
                        .tooltip("点击启用")
                        .visible_signal(off)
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
        .child(
            Element::row()
                .width_match()
                .spacing(8)
                .cross(Align::Center)
                .child(Element::checkbox("工作结束时弹窗提醒", s.remind)),
        )
        .child(
            Element::row()
                .width_match()
                .spacing(10)
                .cross(Align::Center)
                .child(sound_row("工作音", index, 0, s.sound_work_idx, &sound_options))
                .child(sound_row("休息音", index, 1, s.sound_rest_idx, &sound_options)),
        )
}

/// 一行音效选择：◀ [下拉] ▶。两侧箭头点一下切上一个/下一个并立即试听。
/// 箭头只用文字宽度的点击区，不占按钮那么大。
fn sound_row(
    label: &str,
    index: usize,
    which: usize,
    idx: Signal<usize>,
    options: &[String],
) -> Element {
    let n = options.len().max(1);
    let step = |d: usize| {
        let idx = idx;
        move |_ctx: &mut EventCtx| {
            let next = (idx.get() + d) % n;
            idx.set(next);
            audition(index, which, next);
        }
    };
    let arrow = |text: &'static str, tip: &'static str, d: usize| {
        Element::row()
            .clickable()
            .tooltip(tip)
            .on_click(step(d))
            .child(Element::label(text).font_size(13.0))
    };
    Element::row()
        .spacing(2)
        .cross(Align::Center)
        .child(
            Element::label(label)
                .fg_role(Role::TextMuted)
                .font_size(12.0)
                .width(40),
        )
        .child(arrow("〈", "上一个（试听）", n - 1))
        .child(
            Element::dropdown(options.to_vec(), idx)
                .width(160)
                .max_width(160),
        )
        .child(arrow("〉", "下一个（试听）", 1))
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
