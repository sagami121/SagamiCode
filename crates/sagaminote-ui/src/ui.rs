//! 設定画面・ダイアログ・履歴パネル・ソース管理パネル。
//! 設定画面はWindows 11 Fluent風、ソース管理はカード型のFluent寄り。

use crate::anim;
use crate::scrollbar::{self, ScrollTarget};
use crate::tooltip::text_tooltip;
use crate::{Confirm, FocusTarget, NoteApp, Palette, editor_font, icon, utf16_to_byte};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, Window, div, prelude::*, px,
    relative, rgb,
};
use sagaminote_core::textio::Encoding;
use std::path::PathBuf;

fn dialog_button(
    app: &NoteApp,
    label: &'static str,
    primary: bool,
    palette: Palette,
    action: fn(&mut NoteApp, &mut Window, &mut Context<NoteApp>),
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    div()
        .id(label)
        .flex_shrink_0()
        .px_4()
        .py_2()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .bg(app.hover_bg(
            label,
            Some(if primary {
                palette.accent
            } else {
                palette.hover
            }),
            anim::blend_rgb(
                if primary {
                    palette.accent
                } else {
                    palette.hover
                },
                if primary { 0xffffff } else { palette.text },
                0.14,
            ),
        ))
        .text_color(rgb(if primary { 0xffffff } else { palette.text }))
        .active(|s| s.opacity(0.85))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.set_hover(label, *hovered);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                action(this, window, cx);
                cx.notify();
            }),
        )
        .child(label)
}

/// ダイアログの背景（クリックで閉じる）。
fn overlay_backdrop(
    palette: Palette,
    cx: &mut Context<NoteApp>,
    on_background: fn(&mut NoteApp),
) -> gpui::Div {
    let _ = palette;
    div()
        .absolute()
        .occlude()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(0x00000066))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                on_background(this);
                cx.notify();
            }),
        )
}

/// 背景＋カードに出現アニメーション（背景フェード＋カードの上昇）を付ける。
fn dialog_overlay(
    id: &'static str,
    enabled: bool,
    backdrop: gpui::Div,
    card: gpui::Div,
) -> gpui::AnyElement {
    anim::backdrop_fade(
        backdrop.child(anim::fade_slide(
            card,
            gpui::SharedString::from(format!("{id}-card-anim")),
            enabled,
            12.0,
            0.0,
        )),
        gpui::SharedString::from(format!("{id}-backdrop-anim")),
        enabled,
        0.4,
    )
}

/// 未保存変更の確認ダイアログ。
pub fn render_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let message = match app.confirm {
        Some(Confirm::CloseTab(index)) => format!(
            "「{}」に未保存の変更があります。保存しますか？",
            app.tabs
                .get(index)
                .map(|t| t.title.clone())
                .unwrap_or_default()
        ),
        Some(Confirm::Quit) => "未保存の変更があります。すべて保存して終了しますか？".to_string(),
        None => String::new(),
    };
    dialog_overlay(
        "confirm",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.confirm = None),
        div()
            .w(px(420.0))
            .max_w(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_color(rgb(palette.text)).child("未保存の変更"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(message),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        "保存する",
                        true,
                        palette,
                        |this, window, cx| match this.confirm.take() {
                            Some(Confirm::CloseTab(index)) => {
                                if this.tabs[index].path.is_some() {
                                    this.save_tab(index, true, cx);
                                    this.do_close_tab(index);
                                } else {
                                    // 名前未設定は保存先を選んでもらう（タブは閉じない）
                                    this.active = index;
                                    this.status = "保存先を選んでから閉じてください".to_string();
                                }
                            }
                            Some(Confirm::Quit) => {
                                let mut all_saved = true;
                                for index in 0..this.tabs.len() {
                                    if this.tabs[index].dirty {
                                        if this.tabs[index].path.is_some() {
                                            this.save_tab(index, true, cx);
                                        } else {
                                            all_saved = false;
                                        }
                                    }
                                }
                                if all_saved {
                                    this.write_session_sync(false);
                                    this.cleanup_recovery();
                                    window.remove_window();
                                } else {
                                    this.status =
                                        "名前未設定のタブがあります。保存先を選んでください"
                                            .to_string();
                                }
                            }
                            None => {}
                        },
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        "保存しない",
                        false,
                        palette,
                        |this, window, _cx| match this.confirm.take() {
                            Some(Confirm::CloseTab(index)) => this.do_close_tab(index),
                            Some(Confirm::Quit) => {
                                // 保存しない場合は未保存内容をセッションに残さない
                                this.write_session_sync(true);
                                this.cleanup_recovery();
                                window.remove_window();
                            }
                            None => {}
                        },
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        "キャンセル",
                        false,
                        palette,
                        |this, _, _| this.confirm = None,
                        cx,
                    )),
            ),
    )
}

/// クラッシュ復旧の提案ダイアログ。
pub fn render_recovery(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    dialog_overlay(
        "recovery",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |_| {}),
        div()
            .w(px(420.0))
            .max_w(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_color(rgb(palette.text))
                    .child("未保存メモの復旧"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child("前回、保存されていないメモが残っています。復旧しますか？"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        "復旧する",
                        true,
                        palette,
                        |this, _, cx| this.restore_recovery(cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        "破棄する",
                        false,
                        palette,
                        |this, _, _| {
                            this.recovery_offer = false;
                            this.cleanup_recovery();
                        },
                        cx,
                    )),
            ),
    )
}

/// 最近開いたファイル（ファイルメニューから開くドロップダウン風パネル）。
pub fn render_recent(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let left = 40.0;
    let mut list = div()
        .absolute()
        .top(px(34.0))
        .left(px(left))
        .w(px(520.0))
        .max_w(relative(0.92))
        .max_h(px(420.0))
        .p_1()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .child(icon("history", light, 16.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(palette.muted))
                        .child("最近開いたファイル"),
                ),
        );
    if app.config.recent.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child("（まだありません）"),
        );
    }
    for path in app.config.recent.clone() {
        let open_path = path.clone();
        let name = PathBuf::from(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("recent-{path}")))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(app.hover_bg(&path, None, palette.hover))
                .active(|s| s.opacity(0.85))
                .on_hover({
                    let hover_id = path.clone();
                    cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(&hover_id, *hovered);
                        cx.notify();
                    })
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.open_path(PathBuf::from(&open_path), cx);
                        this.show_recent = false;
                        if this.show_scm {
                            this.refresh_scm(cx);
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .text_sm()
                        .flex_shrink_0()
                        .text_color(rgb(palette.text))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(path),
                ),
        );
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .top(px(36.0))
                .left_0()
                .right_0()
                .bottom_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.show_recent = false;
                        cx.notify();
                    }),
                ),
        )
        .child(anim::fade_slide(
            list,
            "recent-anim",
            app.animations_enabled(),
            -6.0,
            0.0,
        ))
}

/// コミット履歴パネル（右側）。
pub fn render_history(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let panel = app
        .history
        .as_ref()
        .or(app.history_closing.as_ref())
        .unwrap();
    // 外側パネル > relativeラッパー > スクロール専用div > 内側flex列
    // （子はshrink禁止）。スクロールバーはラッパーにオーバーレイ。
    let mut list = div().flex().flex_col().gap_1().child(
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(icon("history", light, 16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child("ファイル履歴（クリックでプレビュー）"),
            )
            .child(
                div()
                    .id("history-close")
                    .tooltip(text_tooltip("履歴パネルを閉じる", palette))
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(app.hover_bg("history-close", None, palette.hover))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_hover("history-close", *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_history();
                            cx.notify();
                        }),
                    )
                    .child(icon("close", light, 14.0)),
            ),
    );
    for (index, commit) in panel.commits.iter().enumerate() {
        let selected = panel.selected == Some(index);
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("commit-{index}")))
                .flex_shrink_0()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(palette.hover)))
                .hover(|s| s.bg(rgb(palette.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.preview_commit(index, cx);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .child(commit.subject.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(format!(
                            "{} {}",
                            &commit.hash[..commit.hash.len().min(7)],
                            commit.date
                        )),
                ),
        );
    }
    div()
        .w(px(app.panel_width()))
        .flex_shrink_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette.bg))
        .border_l_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("history-panel")
                        .absolute()
                        .inset_0()
                        .p_2()
                        .overflow_y_scroll()
                        .overflow_x_hidden()
                        .track_scroll(&app.history_scroll)
                        .child(list),
                )
                .child(scrollbar::render_bar(
                    app,
                    ScrollTarget::History,
                    scrollbar::handle_geom(&app.history_scroll),
                    palette,
                    cx,
                )),
        )
}

/// 過去版プレビュー。
pub fn render_preview(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let preview = app.preview.as_ref().unwrap();
    dialog_overlay(
        "commit-preview",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.preview = None),
        div()
            .w(px(720.0))
            .max_w(relative(0.94))
            .h(px(520.0))
            .max_h(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(preview.title.clone()),
                    )
                    .child(dialog_button(
                        app,
                        "この版に戻す",
                        true,
                        palette,
                        |this, _, _| this.restore_preview(),
                        cx,
                    ))
                    .child(
                        div()
                            .id("preview-close")
                            .tooltip(text_tooltip("プレビューを閉じる", palette))
                            .p_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(app.hover_bg("preview-close", None, palette.hover))
                            .active(|s| s.opacity(0.8))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.set_hover("preview-close", *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.preview = None;
                                    cx.notify();
                                }),
                            )
                            .child(icon("close", light, 18.0)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("preview-body")
                            .absolute()
                            .inset_0()
                            .p_2()
                            .bg(rgb(palette.bg))
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .track_scroll(&app.commit_preview_scroll)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_sm()
                                    .font(editor_font())
                                    .text_color(rgb(palette.text))
                                    .child(preview.text.clone()),
                            ),
                    )
                    .child(scrollbar::render_bar(
                        app,
                        ScrollTarget::CommitPreview,
                        scrollbar::handle_geom(&app.commit_preview_scroll),
                        palette,
                        cx,
                    )),
            ),
    )
}

/// Fluent風設定画面。
pub fn render_settings(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let nav = [("tune", "一般"), ("sync", "git連動"), ("info", "情報")];
    let tab = app.settings_tab.min(2);

    let toggle = |label: &'static str,
                  description: &'static str,
                  icon_name: &'static str,
                  value: bool,
                  action: fn(&mut NoteApp),
                  cx: &mut Context<NoteApp>| {
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .child(icon(icon_name, light, 20.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(label),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(description),
                    ),
            )
            .child(
                div()
                    .id(label)
                    .tooltip(text_tooltip(description, palette))
                    .relative()
                    .flex_shrink_0()
                    .w(px(44.0))
                    .h(px(24.0))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(anim::blend_rgb(
                        palette.border,
                        palette.accent,
                        app.toggle_value(label, value),
                    )))
                    .active(|s| s.opacity(0.85))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.note_toggle_anim(label, value);
                            action(this);
                            this.save_config();
                            cx.notify();
                        }),
                    )
                    .child(
                        // つまみ（オン／オフで左右にスライド）
                        div()
                            .absolute()
                            .left(px(anim::lerp(4.0, 24.0, app.toggle_value(label, value))))
                            .top(px(4.0))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .shadow_sm(),
                    ),
            )
    };

    let chip = |label: &'static str,
                selected: bool,
                action: fn(&mut NoteApp),
                cx: &mut Context<NoteApp>| {
        div()
            .id(label)
            .tooltip(text_tooltip(format!("{label} に設定"), palette))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                label,
                Some(if selected {
                    palette.accent
                } else {
                    palette.hover
                }),
                anim::blend_rgb(
                    if selected {
                        palette.accent
                    } else {
                        palette.hover
                    },
                    if selected { 0xffffff } else { palette.text },
                    0.14,
                ),
            ))
            .text_color(rgb(if selected { 0xffffff } else { palette.text }))
            .active(|s| s.opacity(0.85))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(label, *hovered);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    action(this);
                    this.save_config();
                    cx.notify();
                }),
            )
            .child(label)
    };

    let card = |title: &'static str, description: &'static str, icon_name: &'static str| {
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .child(icon(icon_name, light, 20.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(description),
                    ),
            )
    };

    let font_size = app.config.font_size;
    let autosave_secs = app.config.autosave_secs;
    let content = match tab {
        0 => div()
            .flex()
            .flex_col()
            .gap_2()
            .child(toggle(
                "ダークテーマ",
                "オフでライトテーマ（Windows 11 Fluent風）",
                "dark_mode",
                app.config.dark,
                |this| this.config.dark = !this.config.dark,
                cx,
            ))
            .child(
                card("フォントサイズ", "エディタの文字サイズ", "text_fields")
                    .child(chip("12", font_size == 12.0, |this| {
                        this.config.font_size = 12.0
                    }, cx))
                    .child(chip("14", font_size == 14.0, |this| {
                        this.config.font_size = 14.0
                    }, cx))
                    .child(chip("16", font_size == 16.0, |this| {
                        this.config.font_size = 16.0
                    }, cx))
                    .child(chip("18", font_size == 18.0, |this| {
                        this.config.font_size = 18.0
                    }, cx))
                    .child(chip("20", font_size == 20.0, |this| {
                        this.config.font_size = 20.0
                    }, cx)),
            )
            .child(toggle(
                "行番号",
                "左端に行番号を表示する",
                "description",
                app.config.show_line_numbers,
                |this| this.config.show_line_numbers = !this.config.show_line_numbers,
                cx,
            ))
            .child(toggle(
                "シンタックスハイライト",
                "コードや設定ファイルのキーワード・文字列・コメント等を色分けする",
                "edit",
                app.config.syntax_highlight,
                |this| this.config.syntax_highlight = !this.config.syntax_highlight,
                cx,
            ))
            .child(toggle(
                "アニメーション",
                "パネルやメニュー、ダイアログの開閉に滑らかな動きを付ける",
                "visibility",
                app.config.animations,
                |this| this.config.animations = !this.config.animations,
                cx,
            ))
            .child(toggle(
                "折り返し",
                "現在は横スクロールで表示します（折り返し表示は今後対応）",
                "wrap_text",
                app.config.word_wrap,
                |this| this.config.word_wrap = !this.config.word_wrap,
                cx,
            ))
            .child(toggle(
                "前回のタブを復元",
                "起動時に前回開いていたファイル・無題メモ・カーソル位置を復元する",
                "history",
                app.config.restore_session,
                |this| this.config.restore_session = !this.config.restore_session,
                cx,
            ))
            .child(toggle(
                "自動保存",
                "ファイルがあるタブを定期的に保存する（gitコミットはしない）",
                "save",
                app.config.autosave,
                |this| this.config.autosave = !this.config.autosave,
                cx,
            ))
            .child(
                card("自動保存の間隔", "秒", "history")
                    .child(chip("30秒", autosave_secs == 30, |this| {
                        this.config.autosave_secs = 30
                    }, cx))
                    .child(chip("60秒", autosave_secs == 60, |this| {
                        this.config.autosave_secs = 60
                    }, cx))
                    .child(chip("5分", autosave_secs == 300, |this| {
                        this.config.autosave_secs = 300
                    }, cx)),
            )
            .child(
                card(
                    "保存時の文字コード",
                    "新規ファイルと現在のタブに適用（開いたファイルは判定結果を保持）",
                    "edit",
                )
                .child(chip(
                    "UTF-8",
                    app.config.save_encoding == "utf-8",
                    |this| {
                        this.config.save_encoding = "utf-8".to_string();
                        this.tab_mut().encoding = Encoding::Utf8;
                    },
                    cx,
                ))
                .child(chip(
                    "Shift_JIS",
                    app.config.save_encoding == "shift_jis",
                    |this| {
                        this.config.save_encoding = "shift_jis".to_string();
                        this.tab_mut().encoding = Encoding::ShiftJis;
                    },
                    cx,
                )),
            ),
        1 => div()
            .flex()
            .flex_col()
            .gap_2()
            .child(toggle(
                "保存時に自動コミット",
                "gitリポジトリ内のファイルを手動保存したとき、そのファイルだけコミットする",
                "check_circle",
                app.config.git_auto_commit,
                |this| this.config.git_auto_commit = !this.config.git_auto_commit,
                cx,
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(palette.card))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child("git連動について"),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(
                                "リポジトリ内のファイルでは、ステータスバーにブランチと変更状態、\
                                 左端に前回コミットとの差分（緑=追加、黄=変更、赤=削除）を表示します。\
                                 左端のブランチアイコン（または表示メニュー、Ctrl+Shift+G）で開く\
                                 ソース管理パネルから、ステージ・コミット・同期（pull / push）・\
                                 変更ファイルの差分確認・コミットグラフの閲覧ができます。\
                                 「ファイル履歴」で過去版のプレビューと復元もできます。\
                                 認証はgitのcredential helperに任せます。gitが入っていない環境では通常のメモ帳として動きます。",
                            ),
                    ),
            ),
        _ => div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(palette.card))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_color(rgb(palette.text))
                            .child("SagamiNote 0.1.0"),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(palette.muted))
                            .child(
                                "git連動のメモ帳。Rust + GPUI製。アイコンは Google Material Symbols（Apache-2.0）。",
                            ),
                    ),
            ),
    };

    dialog_overlay(
        "settings",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.show_settings = false),
        div()
            .w(px(760.0))
            .max_w(relative(0.94))
            .h(px(520.0))
            .max_h(relative(0.92))
            .rounded_lg()
            .bg(rgb(palette.bg))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_row()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(200.0))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .py_2()
                            .text_color(rgb(palette.text))
                            .child("設定"),
                    )
                    .children(nav.into_iter().enumerate().map(|(i, (icon_name, label))| {
                        let selected = tab == i;
                        div()
                            .id(label)
                            .tooltip(text_tooltip(
                                match label {
                                    "一般" => "テーマ・フォント・保存などの設定",
                                    "git連動" => "自動コミットなどの設定",
                                    _ => "アプリ情報",
                                },
                                palette,
                            ))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_2()
                            .rounded_md()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .cursor_pointer()
                            .bg(app.hover_bg(
                                label,
                                if selected { Some(palette.hover) } else { None },
                                palette.hover,
                            ))
                            .active(|s| s.opacity(0.85))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.set_hover(label, *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings_tab = i;
                                    cx.notify();
                                }),
                            )
                            .child(icon(icon_name, light, 18.0))
                            .child(label)
                    })),
            )
            .child(
                // relativeラッパー > スクロール専用div > 内側flex列（子はshrink禁止）
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .id("settings-content")
                            .absolute()
                            .inset_0()
                            .p_4()
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .track_scroll(&app.settings_scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .text_color(rgb(palette.text))
                                                    .child(nav[tab].1),
                                            )
                                            .child(
                                                div()
                                                    .id("settings-close")
                                                    .tooltip(text_tooltip("設定を閉じる", palette))
                                                    .p_1()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .bg(app.hover_bg(
                                                        "settings-close",
                                                        None,
                                                        palette.hover,
                                                    ))
                                                    .active(|s| s.opacity(0.8))
                                                    .on_hover(cx.listener(
                                                        |this, hovered: &bool, _, cx| {
                                                            this.set_hover(
                                                                "settings-close",
                                                                *hovered,
                                                            );
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.show_settings = false;
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(icon("close", light, 18.0)),
                                            ),
                                    )
                                    .child(div().flex_shrink_0().child(anim::fade_slide(
                                        content,
                                        gpui::SharedString::from(format!(
                                            "settings-content-anim-{tab}"
                                        )),
                                        app.animations_enabled(),
                                        8.0,
                                        0.0,
                                    ))),
                            ),
                    )
                    .child(scrollbar::render_bar(
                        app,
                        ScrollTarget::Settings,
                        scrollbar::handle_geom(&app.settings_scroll),
                        palette,
                        cx,
                    )),
            ),
    )
}

// ---------- ソース管理パネル（カード型・Fluent寄り） ----------

/// パネル内の小さいアイコンボタン。
fn scm_icon_button(
    app: &NoteApp,
    id: String,
    icon_name: &'static str,
    tip: &'static str,
    light: bool,
    palette: Palette,
    disabled: bool,
    action: impl Fn(&mut NoteApp, &mut Context<NoteApp>) + 'static,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    div()
        .id(gpui::SharedString::from(id.clone()))
        .tooltip(text_tooltip(tip, palette))
        .p_1()
        .flex_shrink_0()
        .rounded_md()
        .cursor_pointer()
        .when(disabled, |el| el.opacity(0.4))
        .bg(app.hover_bg(&id, None, palette.hover))
        .active(|s| s.opacity(0.8))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.set_hover(&id, *hovered);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !disabled {
                    action(this, cx);
                }
                cx.notify();
            }),
        )
        .child(icon(icon_name, light, 16.0))
}

/// 変更状態バッジの色と表示文字（M=黄、U/A=緑、D=赤）。
fn status_badge(status: char) -> (String, u32) {
    match status {
        'M' => ("M".to_string(), 0xe2c08d),
        'A' => ("A".to_string(), 0x73c991),
        'U' | '?' => ("U".to_string(), 0x73c991),
        'D' => ("D".to_string(), 0xf14c4c),
        'R' => ("R".to_string(), 0x73c991),
        'C' => ("C".to_string(), 0x73c991),
        other => (other.to_string(), 0x9d9d9d),
    }
}

/// 変更ファイル1行（ホバーでステージ／破棄／差分アイコン）。
#[allow(clippy::too_many_arguments)]
fn change_row(
    app: &NoteApp,
    rel_path: String,
    status: char,
    staged: bool,
    palette: Palette,
    light: bool,
    busy: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let (dir, name) = match rel_path.rfind('/') {
        Some(at) => (rel_path[..at].to_string(), rel_path[at + 1..].to_string()),
        None => (String::new(), rel_path.clone()),
    };
    let (badge, badge_color) = status_badge(status);
    let group = format!("chg-{}-{rel_path}", if staged { "staged" } else { "work" });
    let open_rel = rel_path.clone();
    let diff_rel = rel_path.clone();
    let stage_rel = rel_path.clone();
    let discard_rel = rel_path.clone();
    div()
        .id(gpui::SharedString::from(group.clone()))
        .group(group.clone())
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .mx_2()
        .px_2()
        .py(px(4.0))
        .rounded_lg()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(palette.hover)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                if event.click_count >= 2 {
                    // ダブルクリックで差分プレビュー
                    this.open_diff(open_rel.clone(), cx);
                } else {
                    this.open_change_file(&open_rel, cx);
                    if this.show_scm {
                        this.refresh_scm(cx);
                    }
                }
                cx.notify();
            }),
        )
        .child(icon("description", light, 14.0))
        .child(
            div()
                .max_w(px(130.0))
                .truncate()
                .text_sm()
                .text_color(rgb(palette.text))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(dir),
        )
        // ホバーで現れる操作アイコン
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .opacity(0.0)
                .group_hover(group, |s| s.opacity(1.0))
                .child(scm_icon_button(
                    app,
                    format!("diff-{staged}-{rel_path}"),
                    "diff",
                    "差分を表示",
                    light,
                    palette,
                    busy,
                    move |this, cx| this.open_diff(diff_rel.clone(), cx),
                    cx,
                ))
                .child(scm_icon_button(
                    app,
                    format!("discard-{staged}-{rel_path}"),
                    "undo",
                    "変更を破棄",
                    light,
                    palette,
                    busy,
                    move |this, _| this.discard_confirm = Some(discard_rel.clone()),
                    cx,
                ))
                .child(scm_icon_button(
                    app,
                    format!("stage-{staged}-{rel_path}"),
                    if staged { "remove" } else { "add" },
                    if staged {
                        "ステージを取り消す"
                    } else {
                        "変更をステージ"
                    },
                    light,
                    palette,
                    busy,
                    move |this, cx| this.git_stage(stage_rel.clone(), !staged, cx),
                    cx,
                )),
        )
        .child(
            div()
                .w(px(14.0))
                .flex_shrink_0()
                .text_center()
                .text_xs()
                .text_color(rgb(badge_color))
                .child(badge),
        )
}

/// セクション見出し（件数バッジ付き）。
fn scm_section_header(label: &'static str, count: usize, palette: Palette) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_4()
        .pt_3()
        .pb_1()
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child(label),
        )
        .child(
            div()
                .min_w(px(18.0))
                .h(px(16.0))
                .px_1()
                .rounded_full()
                .bg(rgb(palette.hover))
                .text_xs()
                .text_color(rgb(palette.text))
                .flex()
                .items_center()
                .justify_center()
                .child(format!("{count}")),
        )
}

/// ソース管理パネル（左側、幅は境界ドラッグで可変）。
/// 見た目はカード＋角丸＋余白のFluent寄りで、VSCodeの模倣にはしない。
pub fn render_scm_panel(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let busy = app.git_busy.is_some();
    let mut panel = div()
        .w(px(app.panel_width()))
        .flex_shrink_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette.bg))
        .border_r_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .h(px(37.0))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("ソース管理"),
                )
                .when(app.scm_loading, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child("更新中…"),
                    )
                })
                .when_some(app.git_busy, |el, label| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(format!("{label}実行中…")),
                    )
                })
                .child(scm_icon_button(
                    app,
                    "scm-refresh".to_string(),
                    "refresh",
                    "最新の状態に更新",
                    light,
                    palette,
                    busy,
                    |this, cx| this.refresh_scm(cx),
                    cx,
                )),
        );

    let Some(scm) = &app.scm else {
        // リポジトリなし／無題タブ
        let message = if app.scm_loading {
            "読み込み中…"
        } else if app.tab().path.is_none() {
            "ファイルを開くと、そのファイルが属するリポジトリを表示します。"
        } else {
            "リポジトリがありません。このファイルはgitリポジトリの外にあります。"
        };
        return panel.child(
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(message),
        );
    };

    let branch = scm.status.branch.clone();
    let root_name = scm
        .status
        .root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| scm.status.root.to_string_lossy().into_owned());
    let staged: Vec<(String, char)> = scm
        .status
        .changes
        .iter()
        .filter(|c| c.staged)
        .map(|c| (c.rel_path.clone(), c.status))
        .collect();
    let unstaged: Vec<(String, char)> = scm
        .status
        .changes
        .iter()
        .filter(|c| !c.staged)
        .map(|c| (c.rel_path.clone(), c.status))
        .collect();
    let ahead = scm.status.ahead;
    let behind = scm.status.behind;

    // コミットメッセージ欄（IME対応、プレースホルダにブランチ名）
    let commit_focused = app.target == FocusTarget::Commit;
    let message = app.commit_message.clone();
    let (before, marked, after) = if commit_focused {
        if let Some(range) = &app.marked_utf16 {
            let start = utf16_to_byte(&message, range.start);
            let end = utf16_to_byte(&message, range.end);
            (
                message[..start].to_string(),
                message[start..end].to_string(),
                message[end..].to_string(),
            )
        } else {
            (message.clone(), String::new(), String::new())
        }
    } else {
        (message.clone(), String::new(), String::new())
    };
    let placeholder = format!("メッセージ (Ctrl+Enter で \"{branch}\" にコミット)");
    let commit_input = div()
        .id("commit-input")
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .min_h(px(30.0))
        .px_2()
        .rounded_md()
        .bg(rgb(palette.input))
        .border_1()
        .border_color(rgb(if commit_focused {
            palette.accent
        } else {
            palette.border
        }))
        .text_sm()
        .line_height(px(20.0))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.reset_caret_blink();
                this.target = FocusTarget::Commit;
                cx.notify();
            }),
        )
        .overflow_hidden()
        .child(if message.is_empty() && marked.is_empty() {
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(20.0))
                .text_color(rgb(palette.muted))
                .truncate()
                .child(placeholder)
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(20.0))
                .line_height(px(20.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgb(palette.text))
                .child(before)
                .when(!marked.is_empty(), |el| {
                    el.child(div().underline().child(marked))
                })
                .child(after)
                .when(commit_focused, |el| {
                    el.child(
                        div()
                            .w(px(2.0))
                            .h(px(16.0))
                            .flex_shrink_0()
                            .when(app.caret_visible(), |el| el.bg(rgb(palette.accent))),
                    )
                })
        })
        .when(commit_focused, |el| el.child(app.ime_canvas(cx, false)));

    // コミットボタン（Fluent風ピル型、∨でコミットしてプッシュ／同期）
    let commit_button = div()
        .flex()
        .flex_row()
        .gap_1()
        .child(
            div()
                .id("commit-button")
                .tooltip(text_tooltip(
                    "ステージ済みの変更をコミット (Ctrl+Enter)",
                    palette,
                ))
                .flex_1()
                .h(px(30.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                .rounded_full()
                .text_sm()
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .bg(app.hover_bg(
                    "commit-button",
                    Some(palette.commit_button),
                    anim::blend_rgb(palette.commit_button, 0xffffff, 0.16),
                ))
                .when(busy, |el| el.opacity(0.55))
                .active(|s| s.opacity(0.9))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_hover("commit-button", *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.git_busy.is_none() {
                            this.git_commit(0, cx);
                        }
                        cx.notify();
                    }),
                )
                .child(icon("check", false, 16.0))
                .child(if busy { "実行中…" } else { "コミット" }),
        )
        .child(
            div()
                .id("commit-menu-button")
                .tooltip(text_tooltip("コミットしてプッシュ／同期", palette))
                .w(px(28.0))
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .bg(app.hover_bg(
                    "commit-menu-button",
                    Some(palette.commit_button),
                    anim::blend_rgb(palette.commit_button, 0xffffff, 0.16),
                ))
                .when(busy, |el| el.opacity(0.55))
                .active(|s| s.opacity(0.9))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_hover("commit-menu-button", *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.git_busy.is_none() {
                            this.commit_menu_open = !this.commit_menu_open;
                        }
                        cx.notify();
                    }),
                )
                .child(icon("chevron_down", false, 16.0)),
        );

    let mut commit_area = div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .mx_3()
        .mt_1()
        .mb_2()
        .p_3()
        .rounded_xl()
        .bg(rgb(palette.card))
        .border_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(icon("branch", light, 13.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{branch} — {root_name}")),
                ),
        )
        .child(commit_input)
        .child(commit_button);
    if app.commit_menu_open {
        let menu_item = |label: &'static str, mode: u8, cx: &mut Context<NoteApp>| {
            div()
                .id(label)
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .text_color(rgb(palette.text))
                .cursor_pointer()
                .bg(app.hover_bg(label, None, palette.hover))
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(label, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.git_commit(mode, cx);
                        cx.notify();
                    }),
                )
                .child(label)
        };
        commit_area = commit_area.child(anim::fade_slide(
            div()
                .p_1()
                .rounded_lg()
                .bg(rgb(palette.menu))
                .border_1()
                .border_color(rgb(palette.border))
                .shadow_lg()
                .flex()
                .flex_col()
                .child(menu_item("コミットしてプッシュ", 1, cx))
                .child(menu_item("コミットして同期", 2, cx)),
            "commit-menu-anim",
            app.animations_enabled(),
            -6.0,
            0.0,
        ));
    }
    panel = panel.child(commit_area);

    // 変更一覧＋グラフ（スクロール領域の内側flex列。子はshrink禁止）
    let mut scroll = div().flex().flex_col().pb_2();
    if !staged.is_empty() {
        scroll = scroll.child(scm_section_header(
            "ステージされている変更",
            staged.len(),
            palette,
        ));
        for (rel_path, status) in staged {
            scroll = scroll.child(change_row(
                app, rel_path, status, true, palette, light, busy, cx,
            ));
        }
    }
    scroll = scroll.child(scm_section_header("変更", unstaged.len(), palette));
    if unstaged.is_empty() && scm.status.changes.is_empty() {
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child("変更はありません"),
        );
    }
    for (rel_path, status) in unstaged {
        scroll = scroll.child(change_row(
            app, rel_path, status, false, palette, light, busy, cx,
        ));
    }

    // グラフ（コミット履歴）
    scroll = scroll.child(
        div()
            .flex_shrink_0()
            .mt_2()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_4()
            .pt_3()
            .pb_1()
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.text))
                    .child("履歴グラフ"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .when(behind > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .child(icon("south", light, 11.0))
                                .child(format!("{behind}")),
                        )
                    })
                    .when(ahead > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .child(icon("north", light, 11.0))
                                .child(format!("{ahead}")),
                        )
                    }),
            )
            .child(scm_icon_button(
                app,
                "graph-sync".to_string(),
                "sync",
                "同期（pull してから push）",
                light,
                palette,
                busy,
                |this, cx| this.git_sync(cx),
                cx,
            ))
            .child(scm_icon_button(
                app,
                "graph-pull".to_string(),
                "south",
                "プル（リモートの変更を取り込む）",
                light,
                palette,
                busy,
                |this, cx| this.git_push_pull(false, cx),
                cx,
            ))
            .child(scm_icon_button(
                app,
                "graph-push".to_string(),
                "north",
                "プッシュ（コミットをリモートへ送る）",
                light,
                palette,
                busy,
                |this, cx| this.git_push_pull(true, cx),
                cx,
            ))
            .child(scm_icon_button(
                app,
                "graph-refresh".to_string(),
                "refresh",
                "最新の状態に更新",
                light,
                palette,
                busy,
                |this, cx| this.refresh_scm(cx),
                cx,
            )),
    );
    if let Some(error) = &scm.log_error {
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(format!("履歴を取得できませんでした: {error}")),
        );
    }
    for (index, entry) in scm.log.iter().enumerate() {
        let selected = app.selected_commit == Some(index);
        let hash = entry.hash.clone();
        let subject = entry.subject.clone();
        // バッジが多いときは最大4件＋「+n」に省略し、行は折り返して
        // パネル幅内に収める（バッジ自体も長ければ省略表示）。
        // 全件は「+n」のツールチップで確認できる。
        const MAX_BADGES: usize = 4;
        let mut subject_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .min_w_0();
        for reference in entry.refs.iter().take(MAX_BADGES) {
            subject_row = subject_row.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(100.0))
                    .truncate()
                    .px_2()
                    .rounded_full()
                    .bg(gpui::rgba((palette.accent << 8) | 0x26))
                    .text_xs()
                    .text_color(rgb(palette.accent))
                    .child(reference.clone()),
            );
        }
        if entry.refs.len() > MAX_BADGES {
            subject_row = subject_row.child(
                div()
                    .id(gpui::SharedString::from(format!("graph-refs-{index}")))
                    .tooltip(text_tooltip(entry.refs.join("\n"), palette))
                    .flex_shrink_0()
                    .px_2()
                    .rounded_full()
                    .bg(gpui::rgba((palette.accent << 8) | 0x26))
                    .text_xs()
                    .text_color(rgb(palette.accent))
                    .child(format!("+{}", entry.refs.len() - MAX_BADGES)),
            );
        }
        subject_row = subject_row.child(
            div()
                .flex_1()
                .min_w(px(70.0))
                .truncate()
                .text_sm()
                .text_color(rgb(palette.text))
                .child(entry.subject.clone()),
        );
        scroll = scroll.child(
            div()
                .id(gpui::SharedString::from(format!("graph-{index}")))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .mx_2()
                .px_2()
                .rounded_lg()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(palette.hover)))
                .hover(|s| s.bg(rgb(palette.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.selected_commit = if this.selected_commit == Some(index) {
                            None
                        } else {
                            Some(index)
                        };
                        cx.notify();
                    }),
                )
                // 縦線＋ドット
                .child(
                    div()
                        .relative()
                        .w(px(16.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .absolute()
                                .left(px(7.0))
                                .top_0()
                                .bottom_0()
                                .w(px(2.0))
                                .bg(rgb(palette.border)),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(4.0))
                                .top(px(7.0))
                                .w(px(8.0))
                                .h(px(8.0))
                                .rounded_full()
                                .border_2()
                                .border_color(rgb(palette.accent))
                                .bg(rgb(palette.bg)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .py_1()
                        .flex()
                        .flex_col()
                        .child(subject_row)
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(palette.muted))
                                .child(entry.author.clone()),
                        ),
                ),
        );
        if selected {
            scroll = scroll.child(
                div()
                    .flex_shrink_0()
                    .pl(px(31.0))
                    .pr_3()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(format!(
                                "{}  {}",
                                &entry.hash[..entry.hash.len().min(7)],
                                entry.date
                            )),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("graph-preview-{index}")))
                            .tooltip(text_tooltip(
                                "現在のファイルをこのコミットの内容でプレビュー",
                                palette,
                            ))
                            .truncate()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(palette.border))
                            .text_xs()
                            .text_color(rgb(palette.text))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(palette.hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let title = format!("{} {subject}", &hash[..hash.len().min(7)]);
                                    this.preview_at(&hash, title, cx);
                                    cx.notify();
                                }),
                            )
                            .child("現在のファイルをこの版でプレビュー"),
                    ),
            );
        }
    }
    panel.child(
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("scm-scroll")
                    .absolute()
                    .inset_0()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&app.scm_scroll)
                    .child(scroll),
            )
            .child(scrollbar::render_bar(
                app,
                ScrollTarget::Scm,
                scrollbar::handle_geom(&app.scm_scroll),
                palette,
                cx,
            )),
    )
}

/// 変更破棄の確認ダイアログ。
pub fn render_discard_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let rel_path = app.discard_confirm.clone().unwrap_or_default();
    let discard_rel = rel_path.clone();
    let button = |label: &'static str,
                  primary: bool,
                  action: fn(&mut NoteApp, &mut Context<NoteApp>, String),
                  rel: String,
                  cx: &mut Context<NoteApp>| {
        div()
            .id(label)
            .px_4()
            .py_2()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                label,
                Some(if primary { 0xc42b1c } else { palette.hover }),
                anim::blend_rgb(
                    if primary { 0xc42b1c } else { palette.hover },
                    0xffffff,
                    0.14,
                ),
            ))
            .text_color(rgb(if primary { 0xffffff } else { palette.text }))
            .active(|s| s.opacity(0.85))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(label, *hovered);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    action(this, cx, rel.clone());
                    cx.notify();
                }),
            )
            .child(label)
    };
    dialog_overlay(
        "discard-confirm",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.discard_confirm = None),
        div()
            .w(px(420.0))
            .max_w(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_color(rgb(palette.text)).child("変更の破棄"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(format!(
                        "「{rel_path}」の変更を破棄しますか？この操作は元に戻せません。"
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button(
                        "破棄する",
                        true,
                        |this, cx, rel| this.git_discard(rel, cx),
                        discard_rel,
                        cx,
                    ))
                    .child(button(
                        "キャンセル",
                        false,
                        |this, _, _| this.discard_confirm = None,
                        rel_path,
                        cx,
                    )),
            ),
    )
}

/// 差分プレビュー（読み取り専用、追加=緑・削除=赤）。
pub fn render_diff_view(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let diff = app.diff_view.as_ref().unwrap();
    let (add_fg, add_bg, del_fg, del_bg) = if light {
        (0x116329, 0xe6ffec, 0x82071e, 0xffebe9)
    } else {
        (0x3fb950, 0x12261a, 0xf85149, 0x2d1215)
    };
    const MAX_LINES: usize = 3000;
    let total = diff.text.lines().count();
    let mut body = div().flex().flex_col().w_full();
    for line in diff.text.lines().take(MAX_LINES) {
        let (fg, bg) = if line.starts_with('+') && !line.starts_with("+++") {
            (add_fg, Some(add_bg))
        } else if line.starts_with('-') && !line.starts_with("---") {
            (del_fg, Some(del_bg))
        } else if line.starts_with("@@") {
            (palette.accent, None)
        } else if line.starts_with("diff ")
            || line.starts_with("index ")
            || line.starts_with("---")
            || line.starts_with("+++")
        {
            (palette.muted, None)
        } else {
            (palette.text, None)
        };
        body = body.child(
            div()
                .flex_shrink_0()
                .px_2()
                .whitespace_nowrap()
                .overflow_hidden()
                .font(editor_font())
                .text_xs()
                .text_color(rgb(fg))
                .when_some(bg, |el, bg| el.bg(rgb(bg)))
                .child(if line.is_empty() {
                    " ".to_string()
                } else {
                    line.to_string()
                }),
        );
    }
    if total > MAX_LINES {
        body = body.child(
            div()
                .flex_shrink_0()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(format!("…以降 {total} 行中 {MAX_LINES} 行まで表示")),
        );
    }
    dialog_overlay(
        "diff-view",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.diff_view = None),
        div()
            .w(px(780.0))
            .max_w(relative(0.94))
            .h(px(560.0))
            .max_h(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(diff.title.clone()),
                    )
                    .child(
                        div()
                            .id("diff-close")
                            .tooltip(text_tooltip("差分表示を閉じる", palette))
                            .p_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(app.hover_bg("diff-close", None, palette.hover))
                            .active(|s| s.opacity(0.8))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.set_hover("diff-close", *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.diff_view = None;
                                    cx.notify();
                                }),
                            )
                            .child(icon("close", light, 18.0)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("diff-body")
                            .absolute()
                            .inset_0()
                            .py_1()
                            .bg(rgb(palette.editor))
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .track_scroll(&app.diff_scroll)
                            .child(body),
                    )
                    .child(scrollbar::render_bar(
                        app,
                        ScrollTarget::Diff,
                        scrollbar::handle_geom(&app.diff_scroll),
                        palette,
                        cx,
                    )),
            ),
    )
}

/// 外部変更の確認ダイアログ（編集中タブのファイルが外部で変わったとき）。
pub fn render_external_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let title = app
        .external_confirm
        .and_then(|index| app.tabs.get(index))
        .map(|t| t.title.clone())
        .unwrap_or_default();
    dialog_overlay("external-confirm", app.animations_enabled(), overlay_backdrop(palette, cx, |_| {}),
        div()
            .w(px(440.0))
            .max_w(relative(0.92))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_color(rgb(palette.text))
                    .child("外部で変更されました"),
            )
            .child(div().text_sm().text_color(rgb(palette.muted)).child(format!(
                "「{title}」が他のアプリや git pull などで変更されました。未保存の変更があります。どうしますか？"
            )))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        "再読込する",
                        true,
                        palette,
                        |this, _, cx| this.resolve_external_confirm(true, cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        "自分の変更を保持",
                        false,
                        palette,
                        |this, _, cx| this.resolve_external_confirm(false, cx),
                        cx,
                    )),
            ),
    )
}
