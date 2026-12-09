//! LiteRing：透明悬浮倒计时。
//!
//! 结构：
//! - `model`   纯数据与状态机（工作/休息、轮次、剩余时间）
//! - `draw`    用 windui 的软渲染栈画一张带 per-pixel alpha 的位图
//! - `present` 把位图交给 `UpdateLayeredWindow`，实现真透明 + 置顶
//! - `ring`    唯一控件：单击暂停/继续、按住拖动窗口
//! - `settings` 设置窗（窗口大小 + 各组时长/颜色/重复）
//! - `ticker`  只在有组运行时每秒唤醒一次，空闲零唤醒
//!
//! 空闲零 CPU：没有定时器轮询；暂停时后台线程阻塞在条件变量上。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod draw;
mod about;
mod model;
mod native_menu;
mod present;
mod remind;
mod ring;
mod settings;
mod sound;
mod store;
mod ticker;
mod tray;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use windui::core::EventCtx;
use windui::prelude::*;

use crate::model::{format_time, AppState};
use crate::ring::RingWidget;
use crate::ticker::Ticker;

#[derive(Clone, Copy)]
pub(crate) enum Act {
    Start,
    Pause,
    Reset,
    /// 启用/禁用切换（禁用后不绘制、不计时）。
    ToggleEnabled,
}

pub(crate) fn apply_action(state: Signal<AppState>, ticker: Ticker, index: usize, act: Act) {
    state.update(|s| {
        s.advance(Instant::now());
        if let Act::ToggleEnabled = act {
            // 至少保留一组启用，否则窗口会变成纯透明、再也点不回来。
            let enabled_count = s.groups.iter().filter(|g| g.enabled).count();
            if let Some(g) = s.groups.get_mut(index) {
                if g.enabled && enabled_count > 1 {
                    g.enabled = false;
                    g.running = false;
                } else {
                    g.enabled = true;
                }
            }
            return;
        }
        if let Some(g) = s.groups.get_mut(index) {
            match act {
                Act::Start => g.start(),
                Act::Pause => g.pause(),
                Act::Reset => g.reset(),
                Act::ToggleEnabled => {}
            }
        }
    });
    ticker.set(state.with(|s| s.any_running()));
}

const MENU_SETTINGS: u32 = 900;
const MENU_QUIT: u32 = 901;
const MENU_TOPMOST: u32 = 902;
const MENU_ABOUT: u32 = 903;

/// 显示名：自定义组名优先，否则「组 N」。
pub(crate) fn group_title(index: usize, g: &crate::model::Group) -> String {
    if g.name.trim().is_empty() {
        format!("组 {}", index + 1)
    } else {
        g.name.clone()
    }
}

/// 每组占 10 个 id：10*(组号+1) + 1/2/3 = 开始/暂停/重置。
fn group_id(index: usize, action: u32) -> u32 {
    (index as u32 + 1) * 10 + action
}

/// 右键菜单的内容：按当前状态生成（悬浮窗和托盘共用同一份）。
pub(crate) fn menu_nodes(state: &AppState) -> Vec<native_menu::Node> {
    use native_menu::Node;

    let mut nodes = Vec::new();
    for (i, g) in state.groups.iter().enumerate() {
        let status = format!(
            "{} · 剩余 {} · 第 {}/{} 轮",
            g.phase.name(),
            format_time(g.display_seconds()),
            (g.current_round + 1).min(g.repeat),
            g.repeat
        );
        nodes.push(Node::Sub {
            label: format!(
                "{} {} · {}s / {}s ×{}",
                if g.enabled { "🟢" } else { "⚪" },
                group_title(i, g),
                g.work_seconds,
                g.rest_seconds,
                g.repeat
            ),
            children: vec![
                Node::Cmd {
                    label: status,
                    id: 0,
                    checked: false,
                    enabled: false,
                },
                Node::Sep,
                Node::Cmd {
                    label: "开始".into(),
                    id: group_id(i, 1),
                    checked: g.running,
                    enabled: !g.running,
                },
                Node::Cmd {
                    label: "暂停".into(),
                    id: group_id(i, 2),
                    checked: !g.running && !g.finished,
                    enabled: g.running,
                },
                Node::Cmd {
                    label: "重置".into(),
                    id: group_id(i, 3),
                    checked: false,
                    enabled: true,
                },
                Node::Cmd {
                    label: if g.enabled { "禁用" } else { "启用" }.into(),
                    id: group_id(i, 4),
                    checked: false,
                    enabled: true,
                },
            ],
        });
    }
    nodes.push(Node::Sep);
    nodes.push(Node::Cmd {
        label: "设置…".into(),
        id: MENU_SETTINGS,
        checked: false,
        enabled: true,
    });
    nodes.push(Node::Cmd {
        label: "置顶".into(),
        id: MENU_TOPMOST,
        checked: state.topmost,
        enabled: true,
    });
    nodes.push(Node::Cmd {
        label: "关于".into(),
        id: MENU_ABOUT,
        checked: false,
        enabled: true,
    });
    nodes.push(Node::Sep);
    nodes.push(Node::Cmd {
        label: "退出".into(),
        id: MENU_QUIT,
        checked: false,
        enabled: true,
    });
    nodes
}

/// 菜单选中后的动作。
fn run_menu_id(ctx: &mut EventCtx, state: Signal<AppState>, ticker: Ticker, id: u32) {
    match id {
        MENU_SETTINGS => settings::open(ctx, state, ticker),
        MENU_TOPMOST => {
            let on = !state.with(|s| s.topmost);
            state.update(|s| s.topmost = on);
            present::set_topmost(on);
            store::save_now(state);
        }
        MENU_ABOUT => about::open(ctx),
        MENU_QUIT => ctx.request_close(),
        _ => {
            let index = (id / 10) as usize - 1;
            let act = match id % 10 {
                1 => Act::Start,
                2 => Act::Pause,
                3 => Act::Reset,
                4 => Act::ToggleEnabled,
                _ => return,
            };
            apply_action(state, ticker, index, act);
        }
    }
}

/// 弹出右键菜单并执行选中的操作。
pub(crate) fn show_menu(ctx: &mut EventCtx, state: Signal<AppState>, ticker: Ticker) {
    let nodes = state.with(menu_nodes);
    let (x, y) = present::cursor_pos();
    let Some(id) = native_menu::popup(present::main_hwnd(), x, y, &nodes) else {
        return;
    };
    run_menu_id(ctx, state, ticker, id);
}

/// 托盘菜单里选了一项。托盘回调发生在 windui 的消息派发之外拿不到 `EventCtx`
/// （开设置窗需要它），所以这里只记 id，由通道回调带着 ctx 执行。
static PENDING_IDS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// 上一轮通道回调时是否有组在运行：用来检测「转入空闲」这个时刻。
static WAS_RUNNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn tray_pick(id: u32) {
    // 退出直接给主窗发 WM_CLOSE，不依赖通道回调里的 EventCtx。
    if id == MENU_QUIT {
        present::close_main_window();
        return;
    }
    PENDING_IDS.lock().unwrap().push(id);
    if let Some(tx) = RESIZE_TX.get() {
        let _ = tx.lock().unwrap().send(());
    }
}

/// 设置窗「确定」时只是登记新尺寸；真正改窗口放到主窗自己的回调里做，
/// 避免在另一个窗口的按钮回调栈里改尺寸导致 windui 布局/命中区滞后。
static PENDING_RESIZE: std::sync::Mutex<Option<f32>> = std::sync::Mutex::new(None);
static RESIZE_TX: std::sync::OnceLock<std::sync::Mutex<windui::prelude::Sender<()>>> =
    std::sync::OnceLock::new();

pub(crate) fn request_resize(size: f32) {
    *PENDING_RESIZE.lock().unwrap() = Some(size);
    poke();
}

/// 空唤醒：让通道回调跑一轮（推进时间、刷新实时编辑、处理排队的菜单动作）。
pub(crate) fn poke() {
    if let Some(tx) = RESIZE_TX.get() {
        let _ = tx.lock().unwrap().send(());
    }
}

fn main() {
    // 崩溃时把 panic 信息落到 %TEMP%\litring_panic.log，方便定位（release 是 abort，默认看不到输出）。
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(
            std::env::temp_dir().join("litring_panic.log"),
            format!("{info}\n"),
        );
    }));

    // 优先读上次保存的配置（组、尺寸、窗口位置），没有就用默认值。
    let saved = store::load();
    let (mut init, init_size, init_pos) = match &saved {
        Some(s) => (
            AppState::from_configs(s.groups.clone(), s.size),
            s.size,
            s.pos,
        ),
        None => (AppState::default(), 80.0, None),
    };
    if let Some(s) = &saved {
        init.topmost = s.topmost;
    }
    // 先记录置顶偏好：首个窗口套样式时按它决定 Z 序。
    present::set_topmost(init.topmost);
    let state = signal(init);
    let ticker = Ticker::new();

    let side = init_size.round() as i32;
    let app = App::new("LiteRing", side, side)
        .frameless()
        .resizable(false)
        .skip_taskbar(true)
        .min_size(40, 40)
        .max_size(600, 600)
        .window_corner(WindowCorner::Square)
        .window_outline(WindowOutline::Off)
        .escape_closes_window(false);
    let mut app = match init_pos {
        Some((x, y)) => app.position(x, y),
        None => app.centered(),
    };
    app = app.bg(Color::BLACK);

    // 计时通道：后台 ticker 每秒发一次，UI 线程推进状态；Signal 写入自动触发重绘。
    // 托盘菜单的动作也走这条通道（那时手里没有 EventCtx）。
    let ticker_for_tick = ticker.clone();
    // 每组上次看到的「阶段结束计数」：增加了说明刚刚跨过一个阶段，播一次提示音。
    let mut last_work_ends: Vec<u32> = Vec::new();
    let mut last_rest_ends: Vec<u32> = Vec::new();
    let tx = app.channel::<()>(move |ctx, ()| {
        let mut plays: Vec<String> = Vec::new();
        let mut reminds: Vec<usize> = Vec::new();
        state.update(|s| {
            s.advance(Instant::now());
            for (i, g) in s.groups.iter().enumerate() {
                let prev_w = last_work_ends.get(i).copied().unwrap_or(g.work_ends);
                if g.work_ends > prev_w {
                    plays.push(g.sound_work.clone());
                    if g.remind {
                        reminds.push(i);
                    }
                }
                let prev_r = last_rest_ends.get(i).copied().unwrap_or(g.rest_ends);
                if g.rest_ends > prev_r {
                    plays.push(g.sound_rest.clone());
                }
            }
            last_work_ends = s.groups.iter().map(|g| g.work_ends).collect();
            last_rest_ends = s.groups.iter().map(|g| g.rest_ends).collect();
        });
        for name in plays {
            sound::play(&name);
        }
        for i in reminds {
            let title = state.with(|s| {
                s.groups
                    .get(i)
                    .map(|g| group_title(i, g))
                    .unwrap_or_else(|| format!("组 {}", i + 1))
            });
            remind::open_rest(ctx, i, format!("{title} 工作结束，休息一下"));
        }
        // 刷新已打开的提醒窗，休息结束就自动关掉。
        let snapshot = state.with(|s| s.clone());
        remind::tick(ctx, &snapshot);
        // 设置窗开着时把编辑中的值即时写回状态（每 300ms 一次）。
        settings::flush_live();
        let running = state.with(|s| s.any_running());
        ticker_for_tick.set(running);
        // 从「有组在跑」转入「全部暂停/完成」时裁剪一次工作集，降低常驻内存。
        if WAS_RUNNING.swap(running, Ordering::Relaxed) && !running {
            present::trim_working_set();
        }
        if let Some(size) = PENDING_RESIZE.lock().unwrap().take() {
            // 先同步状态里的尺寸（圆圈/文字按它绘制），再改窗口矩形。
            state.update(|s| s.window_size = size.clamp(40.0, 600.0));
            present::resize_logical(size);
        }
        loop {
            let id = PENDING_IDS.lock().unwrap().pop();
            match id {
                Some(id) => run_menu_id(ctx, state, ticker_for_tick.clone(), id),
                None => break,
            }
        }
    });
    let _ = RESIZE_TX.set(std::sync::Mutex::new(tx.clone()));
    ticker.attach(tx);

    let ui = Element::leaf()
        .fill()
        .widget(RingWidget::new(state, ticker));

    tray::install(state);
    // 启动稳定后裁剪一次工作集：悬浮工具长期空闲，没必要常驻这些物理页。
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        present::trim_working_set();
    });
    app.content(ui).run();
    tray::remove();
}
