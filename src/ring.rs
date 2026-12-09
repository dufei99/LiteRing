//! 悬浮窗里唯一的控件：负责画圆环、中间文字，以及单击 / 拖动交互。

use std::cell::RefCell;
use std::time::Instant;

use windui::core::{EventCtx, Widget};
use windui::event::{Event, MouseButton, PointerKind};
use windui::geometry::{Insets, Rect, Size};
use windui::render::Canvas;
use windui::signal::Signal;
use windui::style::Style;
use windui::text::{DWriteEngine, TextEngine};

use crate::draw;
use crate::model::AppState;
use crate::present;
use crate::ticker::Ticker;

/// 拖动状态。屏幕坐标全部用物理像素，避免高 DPI 下漂移。
#[derive(Default)]
struct Drag {
    pressed: bool,
    dragging: bool,
    start_cursor: (i32, i32),
    start_win: (i32, i32),
    dpi: f32,
}

pub struct RingWidget {
    state: Signal<AppState>,
    ticker: Ticker,
    engine: RefCell<DWriteEngine>,
    drag: RefCell<Drag>,
}

impl RingWidget {
    pub fn new(state: Signal<AppState>, ticker: Ticker) -> Self {
        Self {
            state,
            ticker,
            engine: RefCell::new(DWriteEngine::new()),
            drag: RefCell::new(Drag::default()),
        }
    }

    /// 单击：暂停 / 继续**鼠标所在的那一圈**对应的组。
    ///
    /// 命中用与绘制完全相同的几何（[`draw::bands`]），并取距离最近的一圈，
    /// 这样点在环之间的缝隙或中心也能落到最接近的组上。
    fn toggle_at(&self, pos: windui::geometry::Point) {
        let logical = self.state.with(|s| s.window_size);
        let order = self.state.with(|s| crate::model::ring_order(&s.groups));
        if order.is_empty() {
            return;
        }
        // 控件坐标是**逻辑像素**（windui 的命中测试在同一空间），所以几何用 scale=1。
        let bands = draw::bands(logical, logical, 1.0, order.len());
        let c = logical / 2.0;
        let dx = pos.x as f32 - c;
        let dy = pos.y as f32 - c;
        let dist = (dx * dx + dy * dy).sqrt();
        let mut best = 0usize;
        let mut best_d = f32::MAX;
        for (k, (ri, ro)) in bands.iter().enumerate() {
            let d = (dist - (ri + ro) / 2.0).abs();
            if d < best_d {
                best_d = d;
                best = k;
            }
        }
        let index = order[best];
        self.state.update(|s| {
            s.advance(Instant::now());
            if let Some(g) = s.groups.get_mut(index) {
                g.toggle();
            }
        });
        self.ticker.set(self.state.with(|s| s.any_running()));
    }
}

impl Widget for RingWidget {
    fn measure(&self, _avail: Size, _style: &Style, _text: &mut dyn TextEngine) -> Size {
        let s = self.state.with(|s| s.window_size);
        Size::new(s as i32, s as i32)
    }

    fn paint(
        &self,
        _bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        // 取 DPI 用画布给的值（与平台层同源）；但自绘位图按物理像素渲染，
        // 所以下面传给 canvas 的 scale 是 1.0，几何全部自己乘 scale。
        let scale = canvas.dpi_scale();
        let (logical, groups) = self.state.with(|s| {
            (
                s.window_size,
                s.groups.iter().filter(|g| g.enabled).cloned().collect::<Vec<_>>(),
            )
        });
        let px = (logical * scale).round().max(1.0) as u32;

        // 注意：这里**不用** canvas 本身——windui 的软渲染会把整窗拷到不透明
        // 窗口上。我们另画一张透明位图，用 UpdateLayeredWindow 提交。
        if let Some(hwnd) = windui::platform::native_window_handle() {
            present::remember(hwnd);
            present::ensure_styled(hwnd);

            let mut engine = self.engine.borrow_mut();
            let pm = draw::render(&groups, logical, px, scale, &mut engine);
            drop(engine);
            present::present(hwnd, &pm);
        }
    }

    /// 右键要送到控件里自己弹菜单（菜单项按组生成，不能交给默认菜单）。
    fn wants_right_click(&self) -> bool {
        true
    }

    /// 命中区撑到最大窗口尺寸：窗口大小可在运行期改，windui 的布局树在下一次重排前
    /// 可能仍按旧尺寸算命中，会把新区域里的点击判成「窗口外」。控件本身就是整窗，
    /// 直接把 slop 放大即可，与布局是否跟上无关。
    fn hit_slop(&self) -> Insets {
        Insets::all(600)
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        if p.kind == PointerKind::Down && p.button == MouseButton::Right {
            crate::show_menu(ctx, self.state, self.ticker.clone());
            return true;
        }
        match p.kind {
            PointerKind::Down if p.button == MouseButton::Left => {
                let hwnd = present::main_hwnd();
                if hwnd == 0 {
                    return false;
                }
                ctx.capture();
                let mut d = self.drag.borrow_mut();
                d.pressed = true;
                d.dragging = false;
                d.start_cursor = present::cursor_pos();
                d.start_win = present::window_pos(hwnd);
                d.dpi = present::dpi_scale(hwnd);
                true
            }
            PointerKind::Move => {
                let mut d = self.drag.borrow_mut();
                if !d.pressed {
                    return false;
                }
                let (cx, cy) = present::cursor_pos();
                let dx = cx - d.start_cursor.0;
                let dy = cy - d.start_cursor.1;
                // 超过 3 个逻辑像素才算拖动，否则可能是手抖的单击。
                if !d.dragging {
                    let threshold = 3.0 * d.dpi;
                    if ((dx * dx + dy * dy) as f32).sqrt() >= threshold {
                        d.dragging = true;
                    }
                }
                if d.dragging {
                    present::move_window(
                        present::main_hwnd(),
                        d.start_win.0 + dx,
                        d.start_win.1 + dy,
                    );
                    return true;
                }
                false
            }
            PointerKind::Up if p.button == MouseButton::Left => {
                let mut d = self.drag.borrow_mut();
                if !d.pressed {
                    return false;
                }
                let was_drag = d.dragging;
                d.pressed = false;
                d.dragging = false;
                drop(d);
                ctx.release_capture();
                if !was_drag {
                    self.toggle_at(p.pos);
                } else {
                    // 拖动结束后记住窗口位置。
                    crate::store::save_now(self.state);
                }
                true
            }
            _ => false,
        }
    }
}
