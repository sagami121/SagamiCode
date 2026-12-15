//! ボタンのツールチップ（ホバーで説明を表示）。
//!
//! GPUI標準の `tooltip()` を使う。表示は500ms遅延、クリックやスクロールで
//! 消え、画面端では位置が自動調整される。ここでは見た目だけを揃える。

use crate::Palette;
use gpui::{
    AnyView, App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px, rgb,
};

struct TextTooltip {
    text: SharedString,
    palette: Palette,
}

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(320.0))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(self.palette.menu))
            .border_1()
            .border_color(rgb(self.palette.border))
            .shadow_md()
            .text_xs()
            .whitespace_normal()
            .text_color(rgb(self.palette.text))
            .child(self.text.clone())
    }
}

/// `.tooltip(text_tooltip("説明", palette))` の形で使う。
pub fn text_tooltip(
    text: impl Into<SharedString>,
    palette: Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        cx.new(|_| TextTooltip {
            text: text.clone(),
            palette,
        })
        .into()
    }
}
