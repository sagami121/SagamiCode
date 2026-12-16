//! ボタンのツールチップ（ホバーで説明を表示）。
//!
//! GPUI標準の `tooltip()` を使う。表示は500ms遅延、クリックやスクロールで
//! 消え、画面端では位置が自動調整される。ここでは見た目だけを揃える。

use crate::Palette;
use gpui::{
    AnyView, App, Context, Image, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, img, prelude::*, px, rgb,
};
use std::sync::Arc;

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

/// 履歴グラフのコミットホバーカード（VSCode風）。
pub struct CommitCard {
    pub author: String,
    pub email: String,
    pub subject: String,
    pub body: String,
    pub date: String,
    pub short_hash: String,
    /// GitHubアバター（取得済みの場合のみ。無ければ頭文字丸）
    pub avatar: Option<Arc<Image>>,
}

struct CommitTooltip {
    card: CommitCard,
    palette: Palette,
}

impl Render for CommitTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let initial = self.card.author.chars().next().unwrap_or('?').to_string();
        let mut message = div().flex().flex_col().gap_1().child(
            div()
                .text_sm()
                .whitespace_normal()
                .text_color(rgb(palette.text))
                .child(self.card.subject.clone()),
        );
        if !self.card.body.is_empty() {
            message = message.child(
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(rgb(palette.muted))
                    .child(self.card.body.clone()),
            );
        }
        div()
            .w(px(360.0))
            .max_w(px(360.0))
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.menu))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(match &self.card.avatar {
                        Some(image) => div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .overflow_hidden()
                            .child(img(image.clone()).w(px(20.0)).h(px(20.0)).rounded_full()),
                        None => div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(palette.button))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(0xffffff))
                            .child(initial),
                    })
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(self.card.author.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(self.card.email.clone()),
                    ),
            )
            .child(message)
            .child(div().h(px(1.0)).bg(rgb(palette.border)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(self.card.date.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(self.card.short_hash.clone()),
                    ),
            )
    }
}

/// `.tooltip(commit_tooltip(card, palette))` の形で使う。
pub fn commit_tooltip(
    card: CommitCard,
    palette: Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let card = std::sync::Arc::new(card);
    move |_window, cx| {
        let card = card.clone();
        cx.new(|_| CommitTooltip {
            card: CommitCard {
                author: card.author.clone(),
                email: card.email.clone(),
                subject: card.subject.clone(),
                body: card.body.clone(),
                date: card.date.clone(),
                short_hash: card.short_hash.clone(),
                avatar: card.avatar.clone(),
            },
            palette,
        })
        .into()
    }
}
