//! 关于窗：功能用法 + 微信赞赏码。
//!
//! 赞赏码图片用 `include_bytes!` 编进 exe，保持单文件分发，
//! 运行时不依赖任何外部图片。

use windui::core::EventCtx;
use windui::prelude::*;

/// 赞赏码（docs/wechat.png）在编译期嵌入。
const QR: &[u8] = include_bytes!("../docs/wechat.png");

/// 打开「关于」窗口：按屏幕居中，期间像设置窗一样让出主窗鼠标。
pub fn open(ctx: &mut EventCtx) {
    crate::settings::modal_add();
    let (wx, wy) = crate::present::screen_center_pos(400, 490);
    let req = Window::new("关于 LiteRing", 400, 490)
        .resizable(false)
        .position(wx, wy)
        .on_close_request(|_ctx| {
            crate::settings::modal_sub();
            true
        })
        .content(build);
    ctx.open_window(req);
}

fn build() -> Element {
    let line = |s: &str| {
        Element::label(s)
            .font_size(13.0)
            .fg_role(Role::TextMuted)
    };
    Element::col()
        .fill()
        .padding(20)
        .spacing(10)
        .cross(Align::Center)
        .child(Element::label("LiteRing").font_size(20.0))
        .child(
            Element::label("透明悬浮倒计时小工具")
                .font_size(12.0)
                .fg_role(Role::TextMuted),
        )
        .child(Element::divider())
        .child(line("左键点圆环：暂停 / 继续该圈计时"))
        .child(line("按住拖动：移动窗口；右键：菜单"))
        .child(line("托盘左键：显示 / 隐藏；右键：同一菜单"))
        .child(line("设置里可改组名、时长、颜色、重复与提示音"))
        .child(
            Element::link("github.com/dufei99/LiteRing")
                .url("https://github.com/dufei99/LiteRing")
                .font_size(13.0),
        )
        // 168 逻辑像素：125% 缩放下正好显示为 210 物理像素。
        .child(Element::image_bytes(QR).width(168).height(168))
        .child(Element::button("关闭").on_click(|ctx| ctx.request_close()))
}
