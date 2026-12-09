//! 自绘：把状态渲染到一张**带 per-pixel alpha** 的 tiny-skia 位图。
//!
//! 这里直接复用 windui 的软渲染栈（`PixmapTarget` + `SkiaCanvas` + DirectWrite），
//! 只是为了拿到一张真正的透明位图交给 `UpdateLayeredWindow`——走控件的
//! `canvas` 画出来的像素最终会被 GDI 呈现到不透明窗口上。
//!
//! 所有坐标都是**物理像素**：`make_canvas(engine, 1.0)` 关掉 DPI 缩放，
//! 由调用方按 `scale` 自己换算，保证高 DPI 下文字按物理字号排版。

use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::Pixmap;
use windui::geometry::{Color, Rect};
use windui::render::{Canvas, Paint, PixmapTarget, RenderTarget};
use windui::spec::Align;
use windui::text::{DWriteEngine, TextStyle};

use crate::model::{format_time, Group};

/// 渲染一帧，返回透明位图（预乘 alpha）。
pub fn render(
    groups: &[Group],
    logical: f32,
    px: u32,
    scale: f32,
    engine: &mut DWriteEngine,
) -> Pixmap {
    let mut pm = Pixmap::new(px, px).expect("申请透明位图失败");
    // 分层窗口按像素 alpha 做命中判定：alpha=0 的像素会把点击漏给下层窗口。
    // 铺一层 alpha=1（0.4% 黑，肉眼不可见）的底，整窗都能接收单击/右键/拖动。
    pm.fill(tiny_skia::Color::from_rgba8(0, 0, 0, 1));
    if groups.is_empty() || px < 3 {
        return pm;
    }
    {
        let order = crate::model::ring_order(groups);
        let mut target = PixmapTarget { pixmap: &mut pm };
        let mut canvas = target.make_canvas(engine, 1.0);
        paint_all(&mut *canvas, groups, &order, logical, px as f32, scale);
    }
    pm
}

/// 圆环带的几何：返回 (外半径, 环宽, 间距)。
///
/// 组数多到装不下时，环宽与间距一起等比压缩，保证所有圆都落在可用带内。
fn geom(logical: f32, size: f32, scale: f32, n: usize) -> (f32, f32, f32) {
    let margin = size * 0.045;
    let outer_r = size / 2.0 - margin;
    let n = n.max(1) as f32;
    let mut ring_w = (size * 0.055).max(1.5);
    let mut gap = (size * 0.022).max(1.0);
    // 中间留给文字的最小半径
    let text_r = (logical * 0.19).max(6.0) * scale;
    let need = n * ring_w + (n - 1.0) * gap;
    let avail = (outer_r - text_r).max(ring_w);
    if need > avail {
        let k = avail / need;
        ring_w *= k;
        gap *= k;
    }
    (outer_r, ring_w, gap)
}

/// 每一圈的半径带 `(内半径, 外半径)`，下标与 [`crate::model::ring_order`] 一致
/// （第 0 个是最外圈）。悬停/点击命中用同一套几何，保证点哪圈就是哪圈。
pub fn bands(logical: f32, size: f32, scale: f32, n: usize) -> Vec<(f32, f32)> {
    let (outer_r, ring_w, gap) = geom(logical, size, scale, n);
    (0..n)
        .map(|i| {
            let ro = outer_r - i as f32 * (ring_w + gap);
            let ri = (ro - ring_w).max(1.0);
            (ri, ro)
        })
        .collect()
}

/// 轮次小字相对主字的字号比例：只有秒时用小的，有分时放大一点。
const ROUND_RATIO_SHORT: f32 = 0.52;
const ROUND_RATIO_MIN: f32 = 0.8;

/// 量出中心文字整块（主字 + 可选轮次小字）在基准字号下的宽高。
/// 纵向范围与实际绘制位置一致：主字中心在 `cy - 0.18f`，轮次字顶在 `cy + 0.20f`。
fn block_size(
    canvas: &mut dyn Canvas,
    main: &str,
    round: Option<&str>,
    base: f32,
    ratio: f32,
) -> (f32, f32) {
    let m = canvas.measure_text(main, &TextStyle::new(base));
    match round {
        Some(r) => {
            let m2 = canvas.measure_text(r, &TextStyle::new(base * ratio));
            let top = -base * 0.18 - m.h as f32 / 2.0;
            let bottom = base * 0.20 + m2.h as f32;
            (m.w.max(m2.w) as f32, bottom - top)
        }
        None => (m.w as f32, m.h as f32),
    }
}

fn paint_all(
    canvas: &mut dyn Canvas,
    groups: &[Group],
    order: &[usize],
    logical: f32,
    size: f32,
    scale: f32,
) {
    let cx = size / 2.0;
    let cy = size / 2.0;
    let (outer_r, ring_w, gap) = geom(logical, size, scale, order.len());

    // 暂停/已完成的圈统一用浅灰，运行中才用阶段色。
    let paused = Color::hex(0xB0B6BD);

    for (k, &gi) in order.iter().enumerate() {
        let g = &groups[gi];
        let ro = outer_r - k as f32 * (ring_w + gap);
        let ri = (ro - ring_w).max(1.0);
        // 运行中：工作色/休息色；暂停：浅灰；已完成：浅灰再淡一点。
        let (color, alpha) = if g.running {
            (g.phase_color(), 1.0)
        } else if g.finished {
            (paused, 0.45)
        } else {
            (paused, 1.0)
        };

        // 只画进度弧（不留底环），背景保持纯透明。

        // 进度弧：从 12 点方向顺时针。剩余 0 时不画。
        let p = g.progress();
        if p > 0.001 {
            let start = -FRAC_PI_2;
            let sweep = TAU * p;
            draw_ring(
                canvas,
                cx,
                cy,
                ro,
                ri,
                start,
                start + sweep,
                color.scale_alpha(alpha),
            );
            // 两个圆头（只在弧不是整圈时画，整圈画了会凸出两个小包）
            if p < 0.995 && sweep > 0.02 {
                let mid = (ro + ri) / 2.0;
                let cap_r = ring_w / 2.0;
                canvas.fill_circle(
                    cx + start.cos() * mid,
                    cy + start.sin() * mid,
                    cap_r,
                    &Paint::fill(color.scale_alpha(alpha)),
                );
                canvas.fill_circle(
                    cx + (start + sweep).cos() * mid,
                    cy + (start + sweep).sin() * mid,
                    cap_r,
                    &Paint::fill(color.scale_alpha(alpha)),
                );
            }
        }
    }

    // —— 中间文字：由外向内找第一个**正在跑**的组；都在暂停/完成才回退到最外层未完成 ——
    let outer = order
        .iter()
        .map(|&i| &groups[i])
        .find(|g| g.running)
        .or_else(|| {
            order
                .iter()
                .map(|&i| &groups[i])
                .find(|g| !g.finished)
        })
        .unwrap_or(&groups[order[0]]);
    let text = format_time(outer.display_seconds());
    // 文字用该组的工作色，和它对应的圆环一眼对上。
    let text_color = outer.work_color;

    // 文字撑满最内圈的空洞，但最小宽度是外圈半径（外圈直径的一半）。
    //
    // 字数少时视觉上偏小：只有秒（无冒号）允许在基准上放大到 1.6 倍；
    // 有分时主字保持基准大小，只把轮次小字字号调大一点。
    let has_min = text.contains(':');
    let cap = if has_min { 1.0 } else { 1.6 };
    let round_ratio = if has_min {
        ROUND_RATIO_MIN
    } else {
        ROUND_RATIO_SHORT
    };
    let n = order.len().max(1) as f32;
    let hole_r = (outer_r - n * ring_w - (n - 1.0) * gap).max(2.0);
    let hole_d = hole_r * 2.0;
    let target_w = (hole_d * 0.92).max(outer_r);
    let limit_h = hole_d * 0.92;
    let base = (size * 0.25).max(6.0 * scale);
    let two_lines = outer.repeat > 1;
    let round_text = format!(
        "{}/{}",
        (outer.current_round + 1).min(outer.repeat),
        outer.repeat
    );
    let round_arg = if two_lines {
        Some(round_text.as_str())
    } else {
        None
    };
    let (aw, ah) = block_size(canvas, &text, round_arg, base, round_ratio);
    let (rw, rh) = block_size(canvas, "00:00", round_arg.map(|_| "0/0"), base, round_ratio);
    let fit_actual = if aw > 0.0 && ah > 0.0 {
        (target_w / aw).min(limit_h / ah)
    } else {
        1.0
    };
    let fit_ref = if rw > 0.0 && rh > 0.0 {
        (target_w / rw).min(limit_h / rh)
    } else {
        1.0
    };
    let font = (base * fit_actual.min(fit_ref * cap)).max(6.0 * scale);
    let ts = TextStyle::new(font);
    let m = canvas.measure_text(&text, &ts);

    let show_round = two_lines && font * round_ratio >= 6.0 * scale;
    let main_cy = if show_round {
        cy - font * 0.18
    } else {
        cy
    };

    draw_shadowed(
        canvas,
        &text,
        Rect::new(0, (main_cy - m.h as f32 / 2.0) as i32, size as i32, m.h.max(1)),
        &ts,
        text_color.scale_alpha(0.96),
        scale,
    );

    if show_round {
        // 轮次小字：1/4
        let ts2 = TextStyle::new(font * round_ratio);
        let m2 = canvas.measure_text(&round_text, &ts2);
        draw_shadowed(
            canvas,
            &round_text,
            Rect::new(
                0,
                (cy + font * 0.20) as i32,
                size as i32,
                m2.h.max(1),
            ),
            &ts2,
            text_color.scale_alpha(0.78),
            scale,
        );
    }
}

/// 画一段圆环（annulus sector）。
///
/// 必须拼成**一条**闭合轮廓：外弧正向走一遍，再从外圈跳到内圈反向走回来。
/// 若拆成两条轮廓，每条都会被隐式闭合（外弧两端连成一条弦），弧超过半圈时
/// 这条弦会横穿中间的洞，看起来就是「起点和终点之间多了一条直线」。
fn draw_ring(
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    ro: f32,
    ri: f32,
    a0: f32,
    a1: f32,
    color: Color,
) {
    let mut poly = arc_points(cx, cy, ro, a0, a1);
    poly.extend(arc_points(cx, cy, ri, a1, a0));
    canvas.fill_polygon(&[&poly], &Paint::fill(color));
}

fn arc_points(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    // 按弧长取步长（约 2px 一段），保证小窗口也没明显折线感。
    let steps = (((a1 - a0).abs() * r / 2.0).ceil() as usize).clamp(2, 720);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
        let (s, c) = a.sin_cos();
        pts.push((cx + c * r, cy + s * r));
    }
    pts
}

/// 带柔和描边的文字：透明背景下白字直接叠在壁纸上容易糊，先画一圈半透明黑影。
fn draw_shadowed(
    canvas: &mut dyn Canvas,
    text: &str,
    rect: Rect,
    ts: &TextStyle,
    color: Color,
    scale: f32,
) {
    let d = (scale * 1.2).max(1.0);
    let shadow = Color::rgba(0, 0, 0, 110);
    for (dx, dy) in [(d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)] {
        canvas.draw_text(
            text,
            Rect::new(rect.x + dx as i32, rect.y + dy as i32, rect.w, rect.h),
            shadow,
            Align::Center,
            ts,
        );
    }
    canvas.draw_text(text, rect, color, Align::Center, ts);
}
