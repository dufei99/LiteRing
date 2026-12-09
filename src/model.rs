//! 纯数据层：倒计时组、阶段状态机与全局状态。
//!
//! 这里不碰任何 UI / Win32，只负责「时间怎么走」。UI 线程通过
//! `Signal<AppState>` 读写它，写入会自动触发重绘。

use std::time::Instant;

use windui::geometry::Color;

/// 当前阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Work,
    Rest,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Work => "工作",
            Phase::Rest => "休息",
        }
    }
}

/// 一组倒计时：配置 + 运行时状态。
///
/// `remaining` 用浮点秒而不是整数秒，是为了让阶段切换发生在精确的截止时刻；
/// 界面上显示时再向上取整（见 [`Group::display_seconds`]）。
#[derive(Clone, Debug)]
pub struct Group {
    pub work_seconds: u32,
    pub rest_seconds: u32,
    pub work_color: Color,
    pub rest_color: Color,
    pub repeat: u32,

    pub current_round: u32,
    pub phase: Phase,
    pub remaining: f64,
    pub running: bool,
    pub finished: bool,
    /// 禁用后不绘制、不计时，也不参与「最外层」判定。
    pub enabled: bool,
    /// 工作结束提示音（文件名，空 = 静音）。
    pub sound_work: String,
    /// 休息结束提示音（文件名，空 = 静音）。
    pub sound_rest: String,
    /// 工作阶段结束计数：UI 侧据此弹休息提醒窗。
    pub work_ends: u32,
    /// 休息阶段结束计数：UI 侧据此播放「休息结束」提示音。
    pub rest_ends: u32,
    /// 工作结束时是否弹窗提醒。
    pub remind: bool,
    /// 自定义组名（空 = 显示「组 N」）。
    pub name: String,
}

impl Group {
    pub fn new(
        work_seconds: u32,
        rest_seconds: u32,
        work_color: Color,
        rest_color: Color,
        repeat: u32,
    ) -> Self {
        let work_seconds = work_seconds.clamp(1, 24 * 3600);
        let rest_seconds = rest_seconds.clamp(1, 24 * 3600);
        Self {
            work_seconds,
            rest_seconds,
            work_color,
            rest_color,
            repeat: repeat.max(1),
            current_round: 0,
            phase: Phase::Work,
            remaining: work_seconds as f64,
            running: false,
            finished: false,
            enabled: true,
            sound_work: String::new(),
            sound_rest: String::new(),
            work_ends: 0,
            rest_ends: 0,
            remind: false,
            name: String::new(),
        }
    }

    /// 当前阶段总时长（秒）。
    pub fn phase_total(&self) -> u32 {
        match self.phase {
            Phase::Work => self.work_seconds,
            Phase::Rest => self.rest_seconds,
        }
    }

    /// 当前阶段应该用的颜色。
    pub fn phase_color(&self) -> Color {
        match self.phase {
            Phase::Work => self.work_color,
            Phase::Rest => self.rest_color,
        }
    }

    /// 环形进度：剩余 / 当前阶段总时长。
    pub fn progress(&self) -> f32 {
        let total = self.phase_total() as f64;
        if total <= 0.0 {
            return 0.0;
        }
        (self.remaining / total).clamp(0.0, 1.0) as f32
    }

    /// 中间文字显示用的整秒数（向上取整，开始瞬间显示完整时长）。
    pub fn display_seconds(&self) -> u64 {
        self.remaining.max(0.0).ceil() as u64
    }

    pub fn reset(&mut self) {
        self.current_round = 0;
        self.phase = Phase::Work;
        self.remaining = self.work_seconds as f64;
        self.running = false;
        self.finished = false;
    }

    pub fn start(&mut self) {
        if self.finished {
            self.reset();
        }
        self.running = true;
    }

    pub fn pause(&mut self) {
        self.running = false;
    }

    /// 单击语义：暂停 ⇄ 继续；已完成时单击等于「重来一轮并开始」。
    pub fn toggle(&mut self) {
        if self.finished {
            self.reset();
            self.running = true;
        } else {
            self.running = !self.running;
        }
    }

    /// 推进 `dt` 秒，处理工作→休息→下一轮的状态迁移。
    ///
    /// 用 `while` 而不是 `if`：应用被挂起、系统休眠或调试断点之后，
    /// 一次唤醒可能跨过多个阶段，必须一路追平。
    pub fn advance(&mut self, dt: f64) {
        if !self.running || dt <= 0.0 {
            return;
        }
        let mut rem = self.remaining - dt;
        while rem <= 0.0 {
            match self.phase {
                Phase::Work => {
                    // 工作归零 → 进入休息，溢出时间从休息里扣。
                    self.work_ends = self.work_ends.wrapping_add(1);
                    self.phase = Phase::Rest;
                    rem += self.rest_seconds as f64;
                }
                Phase::Rest => {
                    // 休息归零 → 轮次 +1；还有下一轮就回到工作，否则整组完成并停止。
                    self.current_round += 1;
                    self.rest_ends = self.rest_ends.wrapping_add(1);
                    if self.current_round >= self.repeat {
                        self.remaining = 0.0;
                        self.finished = true;
                        self.running = false;
                        return;
                    }
                    self.phase = Phase::Work;
                    rem += self.work_seconds as f64;
                }
            }
        }
        self.remaining = rem;
    }
}

/// 全局状态：多组倒计时 + 窗口尺寸。
#[derive(Clone, Debug)]
pub struct AppState {
    pub groups: Vec<Group>,
    pub window_size: f32,
    /// 是否置顶（默认开启，可在右键 / 托盘菜单里切换）。
    pub topmost: bool,
    /// 上次推进时间的基准；暂停期间也照常前进，恢复时只看增量。
    pub last_tick: Instant,
}

impl Default for AppState {
    fn default() -> Self {
        // 默认两组：工作时长更短的画在最外层；休息色统一用中性灰蓝。
        let groups = vec![
            Group::new(
                15 * 60,
                3 * 60,
                Color::hex(0x4FC3F7),
                Color::hex(0x5F6672),
                4,
            ),
            Group::new(
                25 * 60,
                5 * 60,
                Color::hex(0xFFB74D),
                Color::hex(0x5F6672),
                1,
            ),
        ];
        Self {
            groups,
            window_size: 80.0,
            topmost: true,
            last_tick: Instant::now(),
        }
    }
}

impl AppState {
    /// 用一组新配置重建状态（没有可继承的运行时进度时调用）。运行时进度全部归零。
    ///
    /// 注意：**不排序**。状态里保持配置（卡片）顺序，绘制时再按工作时长决定
    /// 内外圈，这样设置窗里改时长不会让卡片跳来跳去。
    pub fn from_configs(mut groups: Vec<Group>, window_size: f32) -> Self {
        for g in &mut groups {
            g.reset();
        }
        Self {
            groups,
            window_size: window_size.clamp(40.0, 600.0),
            topmost: true,
            last_tick: Instant::now(),
        }
    }

    /// 用已带进度的组重建状态（不做 reset）：设置窗改配置时保住其他组的运行状态。
    pub fn from_groups(groups: Vec<Group>, window_size: f32) -> Self {
        Self {
            groups,
            window_size: window_size.clamp(40.0, 600.0),
            topmost: true,
            last_tick: Instant::now(),
        }
    }

    pub fn any_running(&self) -> bool {
        self.groups.iter().any(|g| g.enabled && g.running)
    }

    /// 把所有运行中的组推进到 `now`。
    pub fn advance(&mut self, now: Instant) {
        let dt = now.saturating_duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        if dt <= 0.0 {
            return;
        }
        for g in &mut self.groups {
            if g.enabled {
                g.advance(dt);
            }
        }
    }
}

/// 绘制顺序：工作时长升序（最短的在最外圈），时长相同按休息时长。
pub fn ring_order(groups: &[Group]) -> Vec<usize> {
    let mut idx: Vec<usize> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.enabled)
        .map(|(i, _)| i)
        .collect();
    idx.sort_by_key(|&i| (groups[i].work_seconds, groups[i].rest_seconds));
    idx
}

/// 中间文字格式：≥60 秒显示 mm:ss，否则只显示秒数。
pub fn format_time(seconds: u64) -> String {
    if seconds >= 60 {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}")
    }
}
