//! 設定画面・ダイアログ・履歴パネル・ソース管理パネル。
//! 設定画面はWindows 11 Fluent風、ソース管理はカード型のFluent寄り。

use crate::anim;
use crate::github_ui::{GithubDialog, GithubState};
use crate::scrollbar::{self, ScrollTarget};
use crate::tooltip::{CommitCard, commit_tooltip, text_tooltip};
use crate::translations::{format_commit_date, localize_git_message, t, tf};
use crate::{
    Confirm, FocusTarget, LONG_LINE_CHARS, MAX_DIFF_LINES, NoteApp, Palette, accent, editor_font,
    icon, icon_colored, line_window, styled_line_div, token_color,
};
use gpui::{
    Context, Div, IntoElement, MouseButton, ParentElement, ScrollWheelEvent, Stateful, Styled,
    Window, canvas, div, img, prelude::*, px, relative, rgb,
};
use sagamicode_core::textio::Encoding;
use sagamicode_git::DiffLineKind;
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
                palette.button
            } else {
                palette.hover
            }),
            if primary {
                palette.button_hover
            } else {
                anim::blend_rgb(palette.hover, palette.text, 0.14)
            },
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

/// 未保存変更・再読込・全変更コミットの確認ダイアログ。
/// 保存に失敗した場合はタブを閉じず／終了しない。
pub fn render_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let (title, message, primary_label, secondary_label, show_dont_ask_again) = match app.confirm {
        Some(Confirm::CloseTab(id)) => (
            t("dialog.unsaved_title"),
            tf(
                "dialog.unsaved_close",
                &[(
                    "title",
                    &app.tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.display_title())
                        .unwrap_or_default(),
                )],
            ),
            t("dialog.save"),
            Some(t("dialog.dont_save")),
            false,
        ),
        Some(Confirm::Quit) => {
            // 未保存と実行中ターミナルの有無で文面・ボタンを出し分ける。
            // どちらか一方だけなら確認は1回で済ませる。
            let dirty = app.tabs.iter().any(|tab| tab.dirty);
            let terminal_running =
                app.any_terminal_unfinished() && app.config.confirm_quit_with_running_terminal;
            if dirty {
                let mut message = t("dialog.unsaved_quit").to_string();
                if terminal_running {
                    message.push(' ');
                    message.push_str(t("dialog.quit_terminal_note"));
                }
                (
                    t("dialog.unsaved_title"),
                    message,
                    t("dialog.save"),
                    Some(t("dialog.dont_save")),
                    // 未保存確認はデータ損失系なので対象外
                    false,
                )
            } else {
                (
                    t("dialog.quit_terminal_title"),
                    t("dialog.quit_terminal_body").to_string(),
                    t("common.quit"),
                    None,
                    true,
                )
            }
        }
        Some(Confirm::ReloadTab(id)) => (
            t("dialog.unsaved_title"),
            tf(
                "dialog.reload_unsaved_body",
                &[(
                    "title",
                    &app.tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.display_title())
                        .unwrap_or_default(),
                )],
            ),
            t("dialog.reload"),
            None,
            false,
        ),
        Some(Confirm::CommitAll(_)) => {
            let count = app
                .scm
                .as_ref()
                .map(|scm| scm.status.changes.len())
                .unwrap_or(0);
            (
                t("dialog.commit_all_title"),
                tf("dialog.commit_all_body", &[("count", &count.to_string())]),
                t("dialog.commit_all"),
                None,
                false,
            )
        }
        None => (
            t("dialog.unsaved_title"),
            String::new(),
            t("dialog.save"),
            None,
            false,
        ),
    };
    let mut buttons = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap_2()
        .child(dialog_button(
            app,
            primary_label,
            true,
            palette,
            |this, window, cx| match this.confirm.take() {
                Some(Confirm::CloseTab(id)) => {
                    let Some(index) = this.tab_index_by_id(id) else {
                        return;
                    };
                    if this.tabs[index].path.is_some() {
                        // 保存失敗時は閉じない
                        if this.save_tab(index, true, cx) {
                            if let Some(index) = this.tab_index_by_id(id) {
                                this.do_close_tab(index);
                            }
                        } else {
                            this.active = index;
                        }
                    } else {
                        this.active = index;
                        this.status = t("dialog.choose_save_location_close").to_string();
                        this.save_active_as(cx);
                    }
                }
                Some(Confirm::Quit) => {
                    let ids: Vec<u64> = this.tabs.iter().map(|tab| tab.id).collect();
                    let mut all_saved = true;
                    let mut first_problem: Option<usize> = None;
                    for id in ids {
                        let Some(index) = this.tab_index_by_id(id) else {
                            continue;
                        };
                        if !this.tabs[index].dirty {
                            continue;
                        }
                        if this.tabs[index].path.is_some() {
                            if !this.save_tab(index, true, cx) {
                                all_saved = false;
                                if first_problem.is_none() {
                                    first_problem = Some(index);
                                }
                            }
                        } else {
                            all_saved = false;
                            if first_problem.is_none() {
                                first_problem = Some(index);
                            }
                        }
                    }
                    if all_saved {
                        // チェックして「終了」したときだけ次回から出さない
                        if this.quit_terminal_dont_ask_again {
                            this.config.confirm_quit_with_running_terminal = false;
                            this.save_config();
                        }
                        this.finish_quit(false);
                        window.remove_window();
                    } else {
                        if let Some(index) = first_problem {
                            this.active = index;
                        }
                        if this.external_confirm.is_none() {
                            this.status = t("dialog.untitled_choose_location").to_string();
                        }
                    }
                }
                Some(Confirm::ReloadTab(id)) => {
                    if let Some(index) = this.tab_index_by_id(id) {
                        this.reload_tab_inner(index, true, cx);
                    }
                }
                Some(Confirm::CommitAll(mode)) => {
                    this.git_commit_inner(mode, true, cx);
                }
                None => {}
            },
            cx,
        ));
    if let Some(secondary_label) = secondary_label {
        buttons = buttons.child(dialog_button(
            app,
            secondary_label,
            false,
            palette,
            |this, window, _cx| match this.confirm.take() {
                Some(Confirm::CloseTab(id)) => {
                    if let Some(index) = this.tab_index_by_id(id) {
                        this.do_close_tab(index);
                    }
                }
                Some(Confirm::Quit) => {
                    this.finish_quit(true);
                    window.remove_window();
                }
                _ => {}
            },
            cx,
        ));
    }
    buttons = buttons.child(dialog_button(
        app,
        t("common.cancel"),
        false,
        palette,
        |this, _, _| {
            this.confirm = None;
            this.quit_terminal_dont_ask_again = false;
        },
        cx,
    ));
    let checked = app.quit_terminal_dont_ask_again;
    let dont_ask_again = show_dont_ask_again.then(|| {
        div()
            .id("quit-terminal-dont-ask-again")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .active(|s| s.opacity(0.85))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.quit_terminal_dont_ask_again = !this.quit_terminal_dont_ask_again;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(18.0))
                    .h(px(18.0))
                    .flex_shrink_0()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if checked {
                        palette.button
                    } else {
                        palette.border
                    }))
                    .bg(rgb(if checked {
                        palette.button
                    } else {
                        palette.surface
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |el| {
                        el.child(icon_colored("check", 0xffffff, 14.0))
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .child(t("dialog.dont_show_again")),
            )
    });
    dialog_overlay(
        "confirm",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| {
            this.confirm = None;
            this.quit_terminal_dont_ask_again = false;
        }),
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
            .child(div().text_color(rgb(palette.text)).child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(message),
            )
            .children(dont_ask_again)
            .child(buttons),
    )
}

/// エラーダイアログ（git/GitHub等の失敗）。何が失敗したかと
/// エラー文全体を表示し、コピーできる。閉じるまで消えない。
pub fn render_error_dialog(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let Some(dialog) = app.error_dialogs.front() else {
        return dialog_overlay(
            "error-dialog",
            app.animations_enabled(),
            overlay_backdrop(palette, cx, |_| {}),
            div(),
        );
    };
    let title = dialog.title.clone();
    let message = dialog.message.clone();
    let copied = dialog.copied;
    let remaining = app.error_dialogs.len() - 1;
    let mut body = div()
        .id("error-dialog-body")
        .max_h(px(300.0))
        .overflow_y_scroll()
        .p_3()
        .rounded_md()
        .bg(rgb(palette.input))
        .border_1()
        .border_color(rgb(palette.border))
        .flex()
        .flex_col()
        .gap_1();
    for line in message.lines() {
        body = body.child(
            div()
                .whitespace_normal()
                .text_sm()
                .text_color(rgb(palette.text))
                .child(if line.is_empty() {
                    " ".to_string()
                } else {
                    line.to_string()
                }),
        );
    }
    dialog_overlay(
        "error-dialog",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.close_error_dialog()),
        div()
            .w(px(540.0))
            .max_w(relative(0.94))
            .p_4()
            .rounded_lg()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(0xf85149))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(icon_colored("warning", 0xf85149, 20.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(title),
                    ),
            )
            .child(body)
            .when(remaining > 0, |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(tf("error.more", &[("count", &remaining.to_string())])),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        if copied {
                            t("error.copied")
                        } else {
                            t("common.copy")
                        },
                        false,
                        palette,
                        |this, _, cx| {
                            if let Some(dialog) = this.error_dialogs.front_mut() {
                                let text = format!("{}\n{}", dialog.title, dialog.message);
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                dialog.copied = true;
                            }
                        },
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("common.close"),
                        true,
                        palette,
                        |this, _, _| this.close_error_dialog(),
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
                    .child(t("dialog.recovery_title")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(t("dialog.recovery_body")),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        t("dialog.recover"),
                        true,
                        palette,
                        |this, _, cx| this.restore_recovery(cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("dialog.discard"),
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
                        .child(t("dialog.recent_opened")),
                ),
        );
    if app.config.recent.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("dialog.none_yet")),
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
                    .child(t("dialog.file_history_hint")),
            )
            .child(
                div()
                    .id("history-close")
                    .tooltip(text_tooltip(t("dialog.close_history_panel"), palette))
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
                            format_commit_date(&commit.date)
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
                        t("dialog.restore_this_version"),
                        true,
                        palette,
                        |this, _, _| this.restore_preview(),
                        cx,
                    ))
                    .child(
                        div()
                            .id("preview-close")
                            .tooltip(text_tooltip(t("dialog.close_preview"), palette))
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

/// アクセント色プリセットの表示名。
fn accent_preset_name(id: &str) -> &'static str {
    match id {
        "green" => t("settings.accent_green"),
        "purple" => t("settings.accent_purple"),
        "pink" => t("settings.accent_pink"),
        "orange" => t("settings.accent_orange"),
        "teal" => t("settings.accent_teal"),
        _ => t("settings.accent_blue"),
    }
}

/// アクセント色選択カード（設定画面と初回セットアップで共用）。
/// プリセットのスウォッチ＋カスタム色（#RRGGBB）入力。選ぶと即時反映される。
fn accent_card(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    id_prefix: &'static str,
    cx: &mut Context<NoteApp>,
) -> Div {
    let dark = !light;
    let current = app.config.accent_color.clone();
    let custom_selected = current.starts_with('#');

    // プリセットのスウォッチ（円＋名前。選択中はリング＋チェック）
    let swatches: Vec<_> = accent::PRESETS
        .iter()
        .map(|preset| {
            let selected = current == preset.id;
            let name = accent_preset_name(preset.id);
            let id = format!("{id_prefix}-{}", preset.id);
            let hover_id = id.clone();
            let ring = if selected {
                palette.accent
            } else {
                anim::blend_rgb(palette.card, palette.muted, app.hover_factor(&id))
            };
            div()
                .id(gpui::SharedString::from(id.clone()))
                .tooltip(text_tooltip(
                    tf("settings.set_to", &[("label", name)]),
                    palette,
                ))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(&hover_id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.set_accent_color(preset.id);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(ring))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(30.0))
                                .h(px(30.0))
                                .rounded_full()
                                .bg(rgb(accent::swatch_color(preset.id, dark)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(selected, |el| {
                                    // 明るいスウォッチでは白チェックが見えないので濃色にする
                                    let swatch = accent::swatch_color(preset.id, dark);
                                    let check = if accent::contrast_ratio(swatch, 0xffffff) >= 2.5 {
                                        0xffffff
                                    } else {
                                        0x1b1b1b
                                    };
                                    el.child(icon_colored("check", check, 18.0))
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if selected {
                            palette.text
                        } else {
                            palette.muted
                        }))
                        .child(name),
                )
        })
        .collect();

    // カスタム色入力（#RRGGBB、Enter／適用ボタンで反映）
    let focused = app.target == FocusTarget::AccentColor;
    let input_text = app.accent_input.clone();
    // 入力中の色のプレビュー（不正なら現在のカスタム色、それも無ければ枠色）
    let preview = sagamicode_config::normalize_accent_color(&input_text)
        .filter(|value| value.starts_with('#'))
        .map(|value| accent::swatch_color(&value, dark))
        .or_else(|| custom_selected.then(|| accent::swatch_color(&current, dark)))
        .unwrap_or(palette.border);
    let apply_id = format!("{id_prefix}-apply");
    let apply_hover_id = apply_id.clone();
    let custom_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .text_sm()
                .text_color(rgb(if custom_selected {
                    palette.text
                } else {
                    palette.muted
                }))
                .child(t("settings.accent_custom")),
        )
        .child(
            div()
                .flex_shrink_0()
                .w(px(20.0))
                .h(px(20.0))
                .rounded_full()
                .bg(rgb(preview))
                .border_1()
                .border_color(rgb(if custom_selected {
                    palette.accent
                } else {
                    palette.border
                })),
        )
        .child(
            div()
                .id(gpui::SharedString::from(format!("{id_prefix}-input")))
                .relative()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .w(px(132.0))
                .min_h(px(30.0))
                .px_2()
                .rounded_md()
                .bg(rgb(palette.input))
                .border_1()
                .border_color(rgb(if app.accent_input_error {
                    0xf85149
                } else if focused {
                    palette.accent
                } else {
                    palette.border
                }))
                .text_sm()
                .line_height(px(20.0))
                .overflow_hidden()
                .child(crate::line_input::render_line_input(
                    app,
                    FocusTarget::AccentColor,
                    &input_text,
                    Some("#RRGGBB"),
                    palette,
                    cx,
                )),
        )
        .child(
            div()
                .id(gpui::SharedString::from(apply_id.clone()))
                .tooltip(text_tooltip(t("settings.accent_apply"), palette))
                .flex_shrink_0()
                .px_3()
                .py_1()
                .rounded_full()
                .text_sm()
                .cursor_pointer()
                .bg(app.hover_bg(&apply_id, Some(palette.button), palette.button_hover))
                .text_color(rgb(0xffffff))
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(&apply_hover_id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.apply_accent_input();
                        cx.notify();
                    }),
                )
                .child(t("settings.accent_apply")),
        );

    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .bg(rgb(palette.card))
        .border_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    // 現在のアクセント色の円（アイコン代わり）
                    div()
                        .flex_shrink_0()
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded_full()
                        .bg(rgb(palette.button)),
                )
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
                                .child(t("settings.accent_color")),
                        )
                        .child(
                            div()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(rgb(palette.muted))
                                .child(t("settings.accent_color_desc")),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_3()
                .children(swatches),
        )
        .child(custom_row)
        .child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(rgb(if app.accent_input_error {
                    0xf85149
                } else {
                    palette.muted
                }))
                .child(if app.accent_input_error {
                    t("settings.accent_invalid")
                } else {
                    t("settings.accent_custom_hint")
                }),
        )
}

/// 設定カテゴリの数（一般／外観／エディタ／Git／GitHub／ターミナル／
/// アップデート／情報）。
pub const SETTINGS_TAB_COUNT: usize = 8;
/// GitHubカテゴリの番号（上部バーのアカウントメニューから開く）。
pub const SETTINGS_TAB_GITHUB: usize = 4;

/// Fluent風設定画面（Zed風の大規模レイアウト: 左ナビ＋検索、右コンテンツ）。
/// 検索中は全カテゴリから項目名・説明で絞り込み、カテゴリ見出し付きで並べる。
pub fn render_settings(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let nav: [(&'static str, &'static str, &'static str); SETTINGS_TAB_COUNT] = [
        ("tune", t("settings.general"), t("settings.general_tip")),
        (
            "dark_mode",
            t("settings.appearance"),
            t("settings.appearance_tip"),
        ),
        ("edit", t("settings.editor"), t("settings.editor_tip")),
        ("branch", t("settings.git"), t("settings.git_tip")),
        ("sync", t("github.title"), t("settings.github_tip")),
        (
            "terminal",
            t("settings.terminal"),
            t("settings.terminal_tip"),
        ),
        ("refresh", t("update.title"), t("settings.update_tip")),
        ("info", t("settings.about"), t("settings.about_tip")),
    ];
    let tab = app.settings_tab.min(SETTINGS_TAB_COUNT - 1);
    let query = app.settings_query.trim().to_lowercase();
    let searching = !query.is_empty();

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
                        palette.button,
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
            .tooltip(text_tooltip(
                tf("settings.set_to", &[("label", label)]),
                palette,
            ))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                label,
                Some(if selected {
                    palette.button
                } else {
                    palette.hover
                }),
                if selected {
                    palette.button_hover
                } else {
                    anim::blend_rgb(palette.hover, palette.text, 0.14)
                },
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

    // チップ選択カードは2段構成（上段: アイコン＋ラベル、下段: チップを折り返し）。
    // 1段に並べるとチップが横幅を取り、ラベル列が1文字幅まで潰れるため。
    let chip_card = |title: &'static str,
                     description: &'static str,
                     icon_name: &'static str,
                     chips: Vec<Stateful<Div>>| {
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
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
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(chips),
            )
    };

    let font_size = app.config.font_size;
    let autosave_secs = app.config.autosave_secs;
    // ターミナルのシェル選択（Windows: pwsh等、Unix: bash/zsh/fish）
    let mut terminal_shell_chips = vec![chip(
        t("settings.terminal_shell_auto"),
        app.config.terminal_shell == "auto",
        |this| this.config.terminal_shell = "auto".to_string(),
        cx,
    )];
    #[cfg(windows)]
    {
        terminal_shell_chips.push(chip(
            "pwsh",
            app.config.terminal_shell == "pwsh",
            |this| this.config.terminal_shell = "pwsh".to_string(),
            cx,
        ));
        terminal_shell_chips.push(chip(
            "Windows PowerShell",
            app.config.terminal_shell == "powershell",
            |this| this.config.terminal_shell = "powershell".to_string(),
            cx,
        ));
        terminal_shell_chips.push(chip(
            "cmd",
            app.config.terminal_shell == "cmd",
            |this| this.config.terminal_shell = "cmd".to_string(),
            cx,
        ));
    }
    #[cfg(not(windows))]
    {
        terminal_shell_chips.push(chip(
            "bash",
            app.config.terminal_shell == "bash",
            |this| this.config.terminal_shell = "bash".to_string(),
            cx,
        ));
        terminal_shell_chips.push(chip(
            "zsh",
            app.config.terminal_shell == "zsh",
            |this| this.config.terminal_shell = "zsh".to_string(),
            cx,
        ));
        terminal_shell_chips.push(chip(
            "fish",
            app.config.terminal_shell == "fish",
            |this| this.config.terminal_shell = "fish".to_string(),
            cx,
        ));
    }
    // 「Windowsの既定アプリ設定を開く」ボタン（Windowsのみ表示するカード用）
    #[cfg_attr(not(windows), allow(unused_variables))]
    let default_apps_button = {
        let label = t("settings.default_apps_open");
        div()
            .id(label)
            .tooltip(text_tooltip(t("settings.default_apps_open_tip"), palette))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                label,
                Some(palette.hover),
                anim::blend_rgb(palette.hover, palette.text, 0.14),
            ))
            .text_color(rgb(palette.text))
            .active(|s| s.opacity(0.85))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(label, *hovered);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_default_apps_settings();
                    cx.notify();
                }),
            )
            .child(label)
    };

    // GitHubログインカード（一般タブ先頭）
    let github_button = |label: &'static str,
                         primary: bool,
                         action: fn(&mut NoteApp, &mut Context<NoteApp>),
                         cx: &mut Context<NoteApp>| {
        div()
            .id(label)
            .tooltip(text_tooltip(label, palette))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                label,
                Some(if primary {
                    palette.button
                } else {
                    palette.hover
                }),
                if primary {
                    palette.button_hover
                } else {
                    anim::blend_rgb(palette.hover, palette.text, 0.14)
                },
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
                    action(this, cx);
                    cx.notify();
                }),
            )
            .child(label)
    };
    let github_card = {
        let mut card = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(icon("sync", light, 20.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(palette.text))
                                    .child(t("github.title")),
                            )
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_xs()
                                    .text_color(rgb(palette.muted))
                                    .child(t("github.desc")),
                            ),
                    ),
            );
        card = match &app.github_state {
            GithubState::LoggedOut => {
                card.child(div().flex().flex_row().justify_end().child(github_button(
                    t("github.login"),
                    true,
                    |this, cx| this.github_login(cx),
                    cx,
                )))
            }
            // 復元確認中はログインボタンを出さない（押すと復元が破棄されるため）
            GithubState::Restoring => card.child(
                div().flex().flex_row().justify_end().child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("github.checking")),
                ),
            ),
            // 認証コードは専用ダイアログに表示する。カードは状態と再表示だけ
            GithubState::Starting | GithubState::Waiting { .. } => card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("github.waiting_short")),
                    )
                    .child(github_button(
                        t("github.show_code"),
                        false,
                        |this, _| this.open_github_login_dialog(),
                        cx,
                    )),
            ),
            GithubState::LoggedIn { user, avatar } => {
                let initial = user.login.chars().next().unwrap_or('?').to_string();
                let avatar_el = match avatar {
                    Some(image) => div()
                        .w(px(32.0))
                        .h(px(32.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .overflow_hidden()
                        .child(img(image.clone()).w(px(32.0)).h(px(32.0)).rounded_full()),
                    None => div()
                        .w(px(32.0))
                        .h(px(32.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.button))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgb(0xffffff))
                        .child(initial),
                };
                let display_name = user
                    .name
                    .clone()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| user.login.clone());
                card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(avatar_el)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .text_color(rgb(palette.text))
                                        .child(display_name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(rgb(palette.muted))
                                        .child(user.login.clone()),
                                ),
                        )
                        .child(github_button(
                            t("github.logout"),
                            false,
                            |this, _| this.github_logout(),
                            cx,
                        )),
                )
            }
        };
        card
    };
    // アップデート確認カード（現在のバージョン・直近結果・手動確認）
    let update_card = {
        let detail = app.update.message.clone().unwrap_or_else(|| {
            tf(
                "update.current_version",
                &[("version", crate::update_ui::CURRENT_VERSION)],
            )
        });
        let has_update = app.update.release().is_some();
        div()
            .p_4()
            .rounded_xl()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(
                div()
                    .w(px(36.0))
                    .h(px(36.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(palette.button))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon_colored("south", 0xffffff, 18.0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(t("update.title")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(rgb(palette.muted))
                            .child(detail),
                    ),
            )
            .child(if has_update {
                github_button(
                    t("update.button"),
                    true,
                    |this, cx| {
                        this.show_settings = false;
                        this.open_update_dialog();
                        cx.notify();
                    },
                    cx,
                )
            } else {
                github_button(
                    t("update.check_now"),
                    false,
                    |this, cx| {
                        this.update_check(true, cx);
                        cx.notify();
                    },
                    cx,
                )
            })
    };
    // 全設定項目（カテゴリ番号, 項目名, 説明, 要素）。
    // 検索で絞り込めるよう、表示中カテゴリだけでなく全件を構築する。
    let mut items: Vec<(usize, &'static str, &'static str, gpui::AnyElement)> = Vec::new();
    let push =
        |cat: usize,
         title: &'static str,
         desc: &'static str,
         el: gpui::AnyElement,
         items: &mut Vec<(usize, &'static str, &'static str, gpui::AnyElement)>| {
            items.push((cat, title, desc, el));
        };

    // ---- 一般 ----
    push(
        0,
        t("settings.language"),
        t("settings.language_desc"),
        chip_card(
            t("settings.language"),
            t("settings.language_desc"),
            "language",
            vec![
                chip(
                    t("settings.language_system"),
                    app.config.language == "system",
                    |this| this.set_language("system"),
                    cx,
                ),
                chip(
                    "日本語",
                    app.config.language == "ja",
                    |this| this.set_language("ja"),
                    cx,
                ),
                chip(
                    "English",
                    app.config.language == "en",
                    |this| this.set_language("en"),
                    cx,
                ),
                chip(
                    "简体中文",
                    app.config.language == "zh-CN",
                    |this| this.set_language("zh-CN"),
                    cx,
                ),
                chip(
                    "한국어",
                    app.config.language == "ko",
                    |this| this.set_language("ko"),
                    cx,
                ),
            ],
        )
        .into_any_element(),
        &mut items,
    );
    push(
        0,
        t("settings.restore_session"),
        t("settings.restore_session_desc"),
        toggle(
            t("settings.restore_session"),
            t("settings.restore_session_desc"),
            "history",
            app.config.restore_session,
            |this| this.config.restore_session = !this.config.restore_session,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        0,
        t("settings.autosave"),
        t("settings.autosave_desc"),
        toggle(
            t("settings.autosave"),
            t("settings.autosave_desc"),
            "save",
            app.config.autosave,
            |this| this.config.autosave = !this.config.autosave,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        0,
        t("settings.autosave_interval"),
        t("settings.autosave_interval_desc"),
        chip_card(
            t("settings.autosave_interval"),
            t("settings.autosave_interval_desc"),
            "history",
            vec![
                chip(
                    t("settings.seconds_30"),
                    autosave_secs == 30,
                    |this| this.config.autosave_secs = 30,
                    cx,
                ),
                chip(
                    t("settings.seconds_60"),
                    autosave_secs == 60,
                    |this| this.config.autosave_secs = 60,
                    cx,
                ),
                chip(
                    t("settings.minutes_5"),
                    autosave_secs == 300,
                    |this| this.config.autosave_secs = 300,
                    cx,
                ),
            ],
        )
        .into_any_element(),
        &mut items,
    );
    push(
        0,
        t("settings.save_encoding"),
        t("settings.save_encoding_desc"),
        chip_card(
            t("settings.save_encoding"),
            t("settings.save_encoding_desc"),
            "edit",
            vec![
                chip(
                    "UTF-8",
                    app.config.save_encoding == "utf-8",
                    |this| {
                        this.config.save_encoding = "utf-8".to_string();
                        this.set_tab_encoding(Encoding::Utf8);
                    },
                    cx,
                ),
                chip(
                    "Shift_JIS",
                    app.config.save_encoding == "shift_jis",
                    |this| {
                        this.config.save_encoding = "shift_jis".to_string();
                        this.set_tab_encoding(Encoding::ShiftJis);
                    },
                    cx,
                ),
            ],
        )
        .into_any_element(),
        &mut items,
    );
    // ファイル関連付けは Windows のみ（他OSでは項目自体を出さない）
    if cfg!(windows) {
        push(
            0,
            t("settings.file_assoc"),
            t("settings.file_assoc_desc"),
            toggle(
                t("settings.file_assoc"),
                t("settings.file_assoc_desc"),
                "description",
                app.config.file_associations,
                |this| this.toggle_file_associations(),
                cx,
            )
            .into_any_element(),
            &mut items,
        );
        push(
            0,
            t("settings.file_assoc"),
            t("settings.default_apps_open_tip"),
            chip_card(
                t("settings.file_assoc"),
                t("settings.default_apps_open_tip"),
                "settings",
                vec![default_apps_button],
            )
            .into_any_element(),
            &mut items,
        );
    }
    push(
        0,
        t("setup.reopen"),
        t("setup.reopen_desc"),
        chip_card(
            t("setup.reopen"),
            t("setup.reopen_desc"),
            "tune",
            vec![github_button(
                t("setup.reopen"),
                false,
                |this, _| this.open_setup(),
                cx,
            )],
        )
        .into_any_element(),
        &mut items,
    );

    // ---- 外観 ----
    push(
        1,
        t("common.dark_theme"),
        t("settings.dark_theme_desc"),
        toggle(
            t("common.dark_theme"),
            t("settings.dark_theme_desc"),
            "dark_mode",
            app.config.dark,
            |this| this.config.dark = !this.config.dark,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        1,
        t("settings.accent_color"),
        t("settings.accent_color_desc"),
        accent_card(app, palette, light, "settings-accent", cx).into_any_element(),
        &mut items,
    );
    push(
        1,
        t("common.animations"),
        t("settings.animations_desc"),
        toggle(
            t("common.animations"),
            t("settings.animations_desc"),
            "visibility",
            app.config.animations,
            |this| this.config.animations = !this.config.animations,
            cx,
        )
        .into_any_element(),
        &mut items,
    );

    // ---- エディタ ----
    push(
        2,
        t("settings.font_size"),
        t("settings.font_size_desc"),
        chip_card(
            t("settings.font_size"),
            t("settings.font_size_desc"),
            "text_fields",
            vec![
                chip(
                    "12",
                    font_size == 12.0,
                    |this| this.config.font_size = 12.0,
                    cx,
                ),
                chip(
                    "14",
                    font_size == 14.0,
                    |this| this.config.font_size = 14.0,
                    cx,
                ),
                chip(
                    "16",
                    font_size == 16.0,
                    |this| this.config.font_size = 16.0,
                    cx,
                ),
                chip(
                    "18",
                    font_size == 18.0,
                    |this| this.config.font_size = 18.0,
                    cx,
                ),
                chip(
                    "20",
                    font_size == 20.0,
                    |this| this.config.font_size = 20.0,
                    cx,
                ),
            ],
        )
        .into_any_element(),
        &mut items,
    );
    push(
        2,
        t("common.word_wrap"),
        t("settings.word_wrap_desc"),
        toggle(
            t("common.word_wrap"),
            t("settings.word_wrap_desc"),
            "wrap_text",
            app.config.word_wrap,
            |this| this.toggle_word_wrap(),
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        2,
        t("common.line_numbers"),
        t("settings.line_numbers_desc"),
        toggle(
            t("common.line_numbers"),
            t("settings.line_numbers_desc"),
            "description",
            app.config.show_line_numbers,
            |this| this.config.show_line_numbers = !this.config.show_line_numbers,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        2,
        t("common.syntax_highlight"),
        t("settings.syntax_highlight_desc"),
        toggle(
            t("common.syntax_highlight"),
            t("settings.syntax_highlight_desc"),
            "edit",
            app.config.syntax_highlight,
            |this| this.config.syntax_highlight = !this.config.syntax_highlight,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        2,
        t("common.minimap"),
        t("settings.minimap_desc"),
        toggle(
            t("common.minimap"),
            t("settings.minimap_desc"),
            "split_screen",
            app.config.show_minimap,
            |this| this.config.show_minimap = !this.config.show_minimap,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        2,
        t("common.indent_guides"),
        t("settings.indent_guides_desc"),
        toggle(
            t("common.indent_guides"),
            t("settings.indent_guides_desc"),
            "text_fields",
            app.config.show_indent_guides,
            |this| this.config.show_indent_guides = !this.config.show_indent_guides,
            cx,
        )
        .into_any_element(),
        &mut items,
    );

    // ---- Git ----
    push(
        3,
        t("settings.git_auto_commit"),
        t("settings.git_auto_commit_desc"),
        toggle(
            t("settings.git_auto_commit"),
            t("settings.git_auto_commit_desc"),
            "check_circle",
            app.config.git_auto_commit,
            |this| this.config.git_auto_commit = !this.config.git_auto_commit,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        3,
        t("settings.git_about_title"),
        t("settings.git_about_body"),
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
                    .child(t("settings.git_about_title")),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(t("settings.git_about_body")),
            )
            .into_any_element(),
        &mut items,
    );

    // ---- GitHub ----
    push(
        SETTINGS_TAB_GITHUB,
        t("github.title"),
        t("github.desc"),
        github_card.into_any_element(),
        &mut items,
    );

    // ---- ターミナル ----
    push(
        5,
        t("settings.terminal_shell"),
        t("settings.terminal_shell_desc"),
        chip_card(
            t("settings.terminal_shell"),
            t("settings.terminal_shell_desc"),
            "terminal",
            terminal_shell_chips,
        )
        .into_any_element(),
        &mut items,
    );

    push(
        5,
        t("settings.confirm_quit_terminal"),
        t("settings.confirm_quit_terminal_desc"),
        toggle(
            t("settings.confirm_quit_terminal"),
            t("settings.confirm_quit_terminal_desc"),
            "terminal",
            app.config.confirm_quit_with_running_terminal,
            |this| {
                this.config.confirm_quit_with_running_terminal =
                    !this.config.confirm_quit_with_running_terminal
            },
            cx,
        )
        .into_any_element(),
        &mut items,
    );

    // ---- アップデート ----
    push(
        6,
        t("update.settings_check"),
        t("update.settings_check_desc"),
        toggle(
            t("update.settings_check"),
            t("update.settings_check_desc"),
            "refresh",
            app.config.check_updates,
            |this| this.config.check_updates = !this.config.check_updates,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        6,
        t("update.settings_auto"),
        t("update.settings_auto_desc"),
        toggle(
            t("update.settings_auto"),
            t("update.settings_auto_desc"),
            "south",
            app.config.auto_update,
            |this| this.config.auto_update = !this.config.auto_update,
            cx,
        )
        .into_any_element(),
        &mut items,
    );
    push(
        6,
        t("update.title"),
        t("update.settings_check_desc"),
        update_card.into_any_element(),
        &mut items,
    );

    // ---- 情報 ----
    push(
        7,
        "SagamiCode",
        t("settings.about_body"),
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
                    .child(concat!("SagamiCode ", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(t("settings.about_body")),
            )
            .into_any_element(),
        &mut items,
    );

    // 検索の一致判定（項目名・説明・カテゴリ名、大文字小文字不問）
    let matches = |cat: usize, title: &str, desc: &str| {
        !searching
            || title.to_lowercase().contains(&query)
            || desc.to_lowercase().contains(&query)
            || nav[cat].1.to_lowercase().contains(&query)
    };
    // ナビの件数バッジ用（検索中のみ）
    let mut match_counts = [0usize; SETTINGS_TAB_COUNT];
    for (cat, title, desc, _) in &items {
        if matches(*cat, title, desc) {
            match_counts[*cat] += 1;
        }
    }

    // コンテンツ: 通常は選択カテゴリ、検索中は一致項目をカテゴリ見出し付きで
    let mut content = div().flex().flex_col().gap_2();
    if searching {
        let mut any = false;
        let mut rest = items;
        for (cat, (_, label, _)) in nav.iter().enumerate() {
            let (matched, others): (Vec<_>, Vec<_>) = rest
                .into_iter()
                .partition(|(c, title, desc, _)| *c == cat && matches(*c, title, desc));
            rest = others;
            if matched.is_empty() {
                continue;
            }
            any = true;
            content = content.child(
                div()
                    .flex_shrink_0()
                    .pt_2()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.text))
                    .child(*label),
            );
            for (_, _, _, el) in matched {
                content = content.child(div().flex_shrink_0().child(el));
            }
        }
        if !any {
            content = content.child(
                div()
                    .flex_shrink_0()
                    .p_4()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(tf(
                        "settings.search_no_results",
                        &[("query", app.settings_query.trim())],
                    )),
            );
        }
    } else {
        for (cat, _, _, el) in items {
            if cat == tab {
                content = content.child(div().flex_shrink_0().child(el));
            }
        }
    }

    // 検索ボックス（左ナビ上部。line_input 共通実装）
    let search_active = app.target == FocusTarget::SettingsSearch;
    let search_box = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(palette.card))
        .border_1()
        .border_color(rgb(if search_active {
            palette.accent
        } else {
            palette.border
        }))
        .child(icon("search", light, 16.0))
        .child(crate::line_input::render_line_input(
            app,
            FocusTarget::SettingsSearch,
            &app.settings_query,
            Some(t("settings.search_placeholder")),
            palette,
            cx,
        ))
        .when(searching, |el| {
            el.child(
                div()
                    .id("settings-search-clear")
                    .tooltip(text_tooltip(t("common.close"), palette))
                    .flex_shrink_0()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(app.hover_bg("settings-search-clear", None, palette.hover))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_hover("settings-search-clear", *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.settings_query.clear();
                            this.focus_field_end(FocusTarget::SettingsSearch);
                            cx.notify();
                        }),
                    )
                    .child(icon("close", light, 14.0)),
            )
        });

    dialog_overlay(
        "settings",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |this| this.show_settings = false),
        div()
            .w(px(980.0))
            .max_w(relative(0.96))
            .h(px(680.0))
            .max_h(relative(0.94))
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
                    .w(px((app.viewport_width * 0.26).clamp(180.0, 240.0)))
                    .flex_shrink_0()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_r_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .px_2()
                            .pt_1()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(t("common.settings")),
                    )
                    .child(search_box)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(nav.into_iter().enumerate().map(
                                |(i, (icon_name, label, tip))| {
                                    let selected = !searching && tab == i;
                                    let count = match_counts[i];
                                    div()
                                        .id(label)
                                        .tooltip(text_tooltip(tip, palette))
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
                                        .on_hover(cx.listener(
                                            move |this, hovered: &bool, _, cx| {
                                                this.set_hover(label, *hovered);
                                                cx.notify();
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.settings_tab = i;
                                                this.settings_query.clear();
                                                this.settings_scroll
                                                    .set_offset(gpui::point(px(0.0), px(0.0)));
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon(icon_name, light, 18.0))
                                        .child(div().flex_1().min_w_0().truncate().child(label))
                                        .when(searching && count > 0, |el| {
                                            el.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_2()
                                                    .rounded_full()
                                                    .bg(rgb(palette.button))
                                                    .text_xs()
                                                    .text_color(rgb(0xffffff))
                                                    .child(count.to_string()),
                                            )
                                        })
                                },
                            )),
                    ),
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
                            .p_5()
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
                                                    .min_w_0()
                                                    .text_lg()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rgb(palette.text))
                                                    .child(if searching {
                                                        t("common.settings")
                                                    } else {
                                                        nav[tab].1
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .id("settings-close")
                                                    .tooltip(text_tooltip(
                                                        t("settings.close_tip"),
                                                        palette,
                                                    ))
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
                                            "settings-content-anim-{}",
                                            if searching { "search" } else { nav[tab].1 }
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
// 描画・計算に必要な値が多く、構造体にまとめるより引数の方が読みやすいため許容する。
#[allow(clippy::too_many_arguments)]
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
        'C' => ("!".to_string(), 0xf14c4c),
        other => (other.to_string(), 0x9d9d9d),
    }
}

/// 追加/削除行数の表示（+12 -3、緑/赤）。統計なし・増減なしは空。
fn diff_stats(added: Option<usize>, deleted: Option<usize>, light: bool) -> Div {
    let (add_color, del_color) = if light {
        (0x116329, 0xcf222e)
    } else {
        (0x3fb950, 0xf85149)
    };
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .text_xs();
    if let Some(added) = added
        && added > 0
    {
        row = row.child(div().text_color(rgb(add_color)).child(format!("+{added}")));
    }
    if let Some(deleted) = deleted
        && deleted > 0
    {
        row = row.child(
            div()
                .text_color(rgb(del_color))
                .child(format!("-{deleted}")),
        );
    }
    row
}

/// 変更ファイル1行。クリックでdiffタブ、ホバーで開く／破棄／ステージ。
#[allow(clippy::too_many_arguments)]
fn change_row(
    app: &NoteApp,
    rel_path: String,
    status: char,
    staged: bool,
    added: Option<usize>,
    deleted: Option<usize>,
    orig_path: Option<String>,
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
            cx.listener(move |this, _event: &gpui::MouseDownEvent, _, cx| {
                // VSCode風: クリックでdiffタブを開く
                this.open_diff(diff_rel.clone(), staged, status, orig_path.clone(), cx);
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
                    format!("open-{staged}-{rel_path}"),
                    "edit",
                    t("scm.open_file_tip"),
                    light,
                    palette,
                    busy,
                    move |this, cx| {
                        this.open_change_file(&open_rel, cx);
                        if this.show_scm {
                            this.refresh_scm(cx);
                        }
                    },
                    cx,
                ))
                .child(scm_icon_button(
                    app,
                    format!("discard-{staged}-{rel_path}"),
                    "undo",
                    t("scm.discard_change"),
                    light,
                    palette,
                    busy,
                    move |this, _| {
                        this.discard_confirm = Some((discard_rel.clone(), status, staged))
                    },
                    cx,
                ))
                .child(scm_icon_button(
                    app,
                    format!("stage-{staged}-{rel_path}"),
                    if staged { "remove" } else { "add" },
                    if staged {
                        t("scm.unstage_change")
                    } else {
                        t("scm.stage_change")
                    },
                    light,
                    palette,
                    busy,
                    move |this, cx| this.git_stage(stage_rel.clone(), !staged, cx),
                    cx,
                )),
        )
        .child(diff_stats(added, deleted, light))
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

/// セクション見出し（件数バッジ＋合計の追加/削除行数付き）。
fn scm_section_header(
    label: &'static str,
    count: usize,
    added: usize,
    deleted: usize,
    palette: Palette,
    light: bool,
) -> impl IntoElement {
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
        .child(diff_stats(Some(added), Some(deleted), light))
}

/// スタッシュセクション内の小さいピル型ボタン。
#[allow(clippy::too_many_arguments)]
fn stash_small_button(
    app: &NoteApp,
    id: String,
    label: &'static str,
    tip: &'static str,
    palette: Palette,
    primary: bool,
    danger: bool,
    disabled: bool,
    action: impl Fn(&mut NoteApp, &mut Context<NoteApp>) + 'static,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let base = if danger {
        Some(0xc42b1c)
    } else if primary {
        Some(palette.button)
    } else {
        None
    };
    let hover = if primary {
        palette.button_hover
    } else {
        anim::blend_rgb(base.unwrap_or(palette.hover), 0xffffff, 0.14)
    };
    div()
        .id(gpui::SharedString::from(id.clone()))
        .tooltip(text_tooltip(tip, palette))
        .flex_shrink_0()
        .px_2()
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(rgb(base.unwrap_or(palette.border)))
        .text_xs()
        .text_color(rgb(if primary || danger {
            0xffffff
        } else {
            palette.text
        }))
        .cursor_pointer()
        .when(disabled, |el| el.opacity(0.45))
        .bg(app.hover_bg(&id, base, hover))
        .active(|s| s.opacity(0.85))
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
        .child(label)
}

/// ソース管理パネルのスタッシュセクション（一覧・退避フォーム・
/// 適用／Pop／削除）。失敗理由はセクション内に表示する。
fn render_stash_section(
    app: &NoteApp,
    scm: &crate::ScmState,
    palette: Palette,
    light: bool,
    busy: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let mut section = div().flex_shrink_0().flex().flex_col().pb_1();

    // 見出し（タイトル＋件数＋退避ボタン）
    section = section.child(
        div()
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
                    .child(t("stash.title")),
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
                    .child(format!("{}", scm.stashes.len())),
            )
            .child(div().flex_1())
            .child(stash_small_button(
                app,
                "stash-create-open".to_string(),
                t("stash.create"),
                t("stash.create_tip"),
                palette,
                false,
                false,
                busy,
                |this, cx| {
                    if this.stash_form_open {
                        this.close_stash_form();
                    } else {
                        this.open_stash_form(cx);
                    }
                },
                cx,
            )),
    );

    // 操作の失敗理由（競合ファイル等の詳細行を含む）
    if let Some(error) = &app.stash_error {
        let mut error_box = div()
            .mx_3()
            .mb_2()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(0xf85149))
            .flex()
            .flex_col()
            .gap_1();
        for line in error.lines() {
            error_box = error_box.child(
                div()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(0xf85149))
                    .child(line.to_string()),
            );
        }
        section = section.child(error_box);
    }

    // 退避フォーム（メッセージ＋未追跡指定＋退避／キャンセル）
    if app.stash_form_open {
        let focused = app.target == FocusTarget::StashMessage;
        let message = app.stash_message.clone();
        let include_untracked = app.stash_include_untracked;
        section = section.child(
            div()
                .mx_3()
                .mb_2()
                .p_3()
                .rounded_xl()
                .bg(rgb(palette.card))
                .border_1()
                .border_color(rgb(palette.border))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id("stash-message-input")
                        .relative()
                        .flex()
                        .flex_row()
                        .items_center()
                        .min_h(px(30.0))
                        .px_2()
                        .rounded_md()
                        .bg(rgb(palette.input))
                        .border_1()
                        .border_color(rgb(if focused {
                            palette.accent
                        } else {
                            palette.border
                        }))
                        .text_sm()
                        .line_height(px(20.0))
                        .overflow_hidden()
                        .child(crate::line_input::render_line_input(
                            app,
                            FocusTarget::StashMessage,
                            &message,
                            Some(t("stash.message_placeholder")),
                            palette,
                            cx,
                        )),
                )
                .child(
                    div()
                        .id("stash-include-untracked")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .py(px(2.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(palette.hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.stash_include_untracked = !this.stash_include_untracked;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w(px(16.0))
                                .h(px(16.0))
                                .flex_shrink_0()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(if include_untracked {
                                    palette.button
                                } else {
                                    palette.border
                                }))
                                .when(include_untracked, |el| {
                                    el.bg(rgb(palette.button))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon("check", false, 12.0))
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.text))
                                .child(t("stash.include_untracked")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .child(stash_small_button(
                            app,
                            "stash-create-cancel".to_string(),
                            t("common.cancel"),
                            t("common.cancel"),
                            palette,
                            false,
                            false,
                            busy,
                            |this, _| this.close_stash_form(),
                            cx,
                        ))
                        .child(stash_small_button(
                            app,
                            "stash-create-submit".to_string(),
                            t("stash.create_submit"),
                            t("stash.create_tip"),
                            palette,
                            true,
                            false,
                            busy,
                            |this, cx| this.create_stash(cx),
                            cx,
                        )),
                ),
        );
    }

    // 一覧
    if let Some(error) = &scm.stash_list_error {
        let localized = localize_git_message(error);
        section = section.child(
            div()
                .px_4()
                .py_1()
                .whitespace_normal()
                .text_xs()
                .text_color(rgb(0xf85149))
                .child(tf("stash.list_failed", &[("error", &localized)])),
        );
    } else if scm.stashes.is_empty() {
        section = section.child(
            div()
                .px_4()
                .py_1()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("stash.empty")),
        );
    }
    for entry in &scm.stashes {
        let reference = entry.reference.clone();
        let hash = entry.hash.clone();
        let apply_reference = reference.clone();
        let apply_hash = hash.clone();
        let pop_reference = reference.clone();
        let pop_hash = hash.clone();
        let drop_reference = reference.clone();
        let drop_hash = hash.clone();
        let confirming = app
            .stash_drop_confirm
            .as_ref()
            .is_some_and(|(r, h)| r == &reference && h == &hash);
        let mut sub = reference.clone();
        if let Some(branch) = &entry.branch {
            sub.push_str(" · ");
            sub.push_str(branch);
        }
        sub.push_str(" · ");
        sub.push_str(&format_commit_date(&entry.date));
        let tooltip_text = format!("{}\n{sub}", entry.message);
        let mut row = div()
            .id(gpui::SharedString::from(format!(
                "stash-row-{}",
                entry.index
            )))
            .tooltip(text_tooltip(tooltip_text, palette))
            .mx_2()
            .px_2()
            .py(px(4.0))
            .rounded_lg()
            .flex()
            .flex_col()
            .hover(|style| style.bg(rgb(palette.hover)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(entry.message.clone()),
                    )
                    .child(stash_small_button(
                        app,
                        format!("stash-apply-{}", entry.index),
                        t("stash.apply"),
                        t("stash.apply_tip"),
                        palette,
                        false,
                        false,
                        busy,
                        move |this, cx| {
                            this.apply_stash(apply_reference.clone(), apply_hash.clone(), false, cx)
                        },
                        cx,
                    ))
                    .child(stash_small_button(
                        app,
                        format!("stash-pop-{}", entry.index),
                        t("stash.pop"),
                        t("stash.pop_tip"),
                        palette,
                        false,
                        false,
                        busy,
                        move |this, cx| {
                            this.apply_stash(pop_reference.clone(), pop_hash.clone(), true, cx)
                        },
                        cx,
                    ))
                    .child(scm_icon_button(
                        app,
                        format!("stash-drop-{}", entry.index),
                        "delete",
                        t("stash.drop_tip"),
                        light,
                        palette,
                        busy,
                        move |this, _| {
                            this.stash_drop_confirm =
                                Some((drop_reference.clone(), drop_hash.clone()));
                        },
                        cx,
                    )),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(sub),
            );
        if confirming {
            let confirm_reference = reference.clone();
            let confirm_hash = hash.clone();
            row = row.child(
                div()
                    .pt_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(0xf85149))
                            .child(tf("stash.drop_confirm", &[("reference", &reference)])),
                    )
                    .child(stash_small_button(
                        app,
                        format!("stash-drop-confirm-{}", entry.index),
                        t("common.delete"),
                        t("stash.drop_tip"),
                        palette,
                        false,
                        true,
                        busy,
                        move |this, cx| {
                            this.drop_stash(confirm_reference.clone(), confirm_hash.clone(), cx)
                        },
                        cx,
                    ))
                    .child(stash_small_button(
                        app,
                        format!("stash-drop-cancel-{}", entry.index),
                        t("common.cancel"),
                        t("common.cancel"),
                        palette,
                        false,
                        false,
                        busy,
                        |this, _| this.stash_drop_confirm = None,
                        cx,
                    )),
            );
        }
        section = section.child(row);
    }
    section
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
                        .child(t("common.source_control")),
                )
                .when(app.scm_loading, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("scm.updating")),
                    )
                })
                .when_some(app.git_busy, |el, label| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(tf("msg.running", &[("label", label)])),
                    )
                })
                .child(scm_icon_button(
                    app,
                    "scm-refresh".to_string(),
                    "refresh",
                    t("common.refresh"),
                    light,
                    palette,
                    busy,
                    |this, cx| this.refresh_scm(cx),
                    cx,
                )),
        );

    let Some(scm) = &app.scm else {
        // 状態取得エラーは「リポジトリなし」と区別して理由を表示する
        if let Some(error) = &app.scm_error {
            let mut error_box = div()
                .mx_3()
                .my_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(rgb(0xf85149))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(0xf85149))
                        .child(t("error.scm_failed")),
                );
            for line in error.lines() {
                error_box = error_box.child(
                    div()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(rgb(palette.text))
                        .child(line.to_string()),
                );
            }
            return panel.child(error_box);
        }
        // リポジトリなし／無題タブ
        let message = if app.scm_loading {
            t("common.loading")
        } else if app.tab().path.is_none() {
            t("scm.open_file_hint")
        } else {
            t("scm.no_repository")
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
    type ChangeRow = (String, char, Option<usize>, Option<usize>, Option<String>);
    let staged: Vec<ChangeRow> = scm
        .status
        .changes
        .iter()
        .filter(|c| c.staged)
        .map(|c| {
            (
                c.rel_path.clone(),
                c.status,
                c.added,
                c.deleted,
                c.orig_path.clone(),
            )
        })
        .collect();
    let unstaged: Vec<ChangeRow> = scm
        .status
        .changes
        .iter()
        .filter(|c| !c.staged)
        .map(|c| {
            (
                c.rel_path.clone(),
                c.status,
                c.added,
                c.deleted,
                c.orig_path.clone(),
            )
        })
        .collect();
    let totals = |rows: &[ChangeRow]| {
        (
            rows.iter().filter_map(|r| r.2).sum::<usize>(),
            rows.iter().filter_map(|r| r.3).sum::<usize>(),
        )
    };
    let (staged_added, staged_deleted) = totals(&staged);
    let (unstaged_added, unstaged_deleted) = totals(&unstaged);
    let ahead = scm.status.ahead;
    let behind = scm.status.behind;

    // コミットメッセージ欄（IME対応、プレースホルダにブランチ名）
    let commit_focused = app.target == FocusTarget::Commit;
    let message = app.commit_message.clone();
    let placeholder = tf("scm.commit_placeholder", &[("branch", &branch)]);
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
        .overflow_hidden()
        .child(crate::line_input::render_line_input(
            app,
            FocusTarget::Commit,
            &message,
            Some(&placeholder),
            palette,
            cx,
        ));

    let has_staged = scm.status.changes.iter().any(|change| change.staged);
    let commit_tip = if has_staged || scm.status.changes.is_empty() {
        t("scm.commit_staged_tip")
    } else {
        t("scm.commit_all_tip")
    };
    // コミットボタン（Fluent風ピル型、∨でコミットしてプッシュ／同期）
    let commit_button = div()
        .flex()
        .flex_row()
        .gap_1()
        .child(
            div()
                .id("commit-button")
                .tooltip(text_tooltip(commit_tip, palette))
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
                .bg(app.hover_bg("commit-button", Some(palette.button), palette.button_hover))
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
                .child(if busy {
                    t("scm.running")
                } else {
                    t("common.commit")
                }),
        )
        .child(
            div()
                .id("commit-menu-button")
                .tooltip(text_tooltip(t("scm.commit_push_sync_tip"), palette))
                .w(px(28.0))
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .bg(app.hover_bg(
                    "commit-menu-button",
                    Some(palette.button),
                    palette.button_hover,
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
                .id("scm-branch")
                .tooltip(text_tooltip(t("branch.switch_tip"), palette))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .py(px(2.0))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(palette.muted))
                .hover(|style| style.bg(rgb(palette.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.open_branch_dialog(cx);
                        cx.notify();
                    }),
                )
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
                .child(menu_item(t("scm.commit_and_push"), 1, cx))
                .child(menu_item(t("scm.commit_and_sync"), 2, cx)),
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
            t("scm.staged_changes"),
            staged.len(),
            staged_added,
            staged_deleted,
            palette,
            light,
        ));
        for (rel_path, status, added, deleted, orig_path) in staged {
            scroll = scroll.child(change_row(
                app, rel_path, status, true, added, deleted, orig_path, palette, light, busy, cx,
            ));
        }
    }
    scroll = scroll.child(scm_section_header(
        t("scm.changes"),
        unstaged.len(),
        unstaged_added,
        unstaged_deleted,
        palette,
        light,
    ));
    if unstaged.is_empty() && scm.status.changes.is_empty() {
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("scm.no_changes")),
        );
    }
    for (rel_path, status, added, deleted, orig_path) in unstaged {
        scroll = scroll.child(change_row(
            app, rel_path, status, false, added, deleted, orig_path, palette, light, busy, cx,
        ));
    }

    // スタッシュ（一覧・退避・適用／Pop／削除）
    scroll = scroll.child(render_stash_section(app, scm, palette, light, busy, cx));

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
                    .child(t("scm.history_graph")),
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
                t("scm.sync_tip"),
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
                t("scm.pull_tip"),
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
                t("scm.push_tip"),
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
                t("common.refresh"),
                light,
                palette,
                busy,
                |this, cx| this.refresh_scm(cx),
                cx,
            )),
    );
    if let Some(error) = &scm.log_error {
        // git のエラー文は複数行・長文になりがちなので、
        // パネルからはみ出さないよう要約して表示する。
        let localized = localize_git_message(error);
        let mut summary: String = localized.lines().take(2).collect::<Vec<_>>().join(" ");
        if localized.lines().count() > 2 || summary.chars().count() > 240 {
            summary = summary.chars().take(240).collect();
            summary.push('…');
        }
        scroll = scroll.child(
            div()
                .flex_shrink_0()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px_3()
                .py_1()
                .whitespace_normal()
                .text_xs()
                .text_color(rgb(0xf85149))
                .child(tf("msg.history_failed", &[("error", &summary)])),
        );
    }
    for (index, entry) in scm.log.iter().enumerate() {
        let selected = app.selected_commit.as_deref() == Some(entry.hash.as_str());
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
        let graph_hash = hash.clone();
        scroll = scroll.child(
            div()
                .id(gpui::SharedString::from(format!("graph-{index}")))
                .tooltip(commit_tooltip(
                    CommitCard {
                        author: entry.author.clone(),
                        email: entry.email.clone(),
                        subject: entry.subject.clone(),
                        body: entry.body.clone(),
                        date: format_commit_date(&entry.date),
                        short_hash: entry.hash[..entry.hash.len().min(7)].to_string(),
                        avatar: app.commit_avatar_image(&entry.email, &entry.author),
                    },
                    palette,
                ))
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
                        this.selected_commit =
                            if this.selected_commit.as_deref() == Some(graph_hash.as_str()) {
                                None
                            } else {
                                Some(graph_hash.clone())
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
                                format_commit_date(&entry.date)
                            )),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("graph-preview-{index}")))
                            .tooltip(text_tooltip(t("scm.preview_commit_tip"), palette))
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
                            .child(t("scm.preview_version")),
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
    let (rel_path, discard_status, discard_staged) =
        app.discard_confirm.clone().unwrap_or_default();
    let discard_rel = rel_path.clone();
    // git_discard の範囲決定と文面を一致させる
    let discard_message = if discard_status == 'U' {
        tf("dialog.discard_untracked", &[("path", &rel_path)])
    } else if discard_status == 'A' && discard_staged {
        tf("dialog.discard_staged_new", &[("path", &rel_path)])
    } else if discard_staged {
        tf("dialog.discard_tracked", &[("path", &rel_path)])
    } else {
        tf("dialog.discard_worktree", &[("path", &rel_path)])
    };
    let button = |label: &'static str,
                  primary: bool,
                  action: fn(&mut NoteApp, &mut Context<NoteApp>, (String, char, bool)),
                  rel: (String, char, bool),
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
            .child(
                div()
                    .text_color(rgb(palette.text))
                    .child(t("msg.discard_changes")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(discard_message),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(button(
                        t("dialog.discard"),
                        true,
                        |this, cx, (rel, status, staged)| this.git_discard(rel, status, staged, cx),
                        (discard_rel, discard_status, discard_staged),
                        cx,
                    ))
                    .child(button(
                        t("common.cancel"),
                        false,
                        |this, _, _| this.discard_confirm = None,
                        (rel_path, discard_status, discard_staged),
                        cx,
                    )),
            ),
    )
}

/// diffタブ（読み取り専用）。追加=緑背景、削除=赤背景、旧/新行番号付き。
/// 表示行だけ描画し、長大行は表示窓だけ切り出す（メモリ爆発防止）。
pub fn render_diff_tab(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let tab = app.tab();
    let pane = tab.pane;
    let diff = tab.diff_tab.as_ref().unwrap();
    let font_size = app.config.font_size;
    let line_height = app.line_height();
    let (add_bg, del_bg, hunk_bg) = if light {
        (0xe6ffec, 0xffebe9, 0xddf4ff)
    } else {
        (0x12261a, 0x2d1215, 0x121d2d)
    };
    // ガター: 旧行番号 + 新行番号 + 符号
    let gutter_width = 96.0;
    let visible = app.visible_lines() + 2;
    let start = tab.scroll_line.min(diff.lines.len().saturating_sub(1));
    let end = (start + visible).min(diff.lines.len());
    let bounds_width = f32::from(app.editor_bounds[app.tab().pane].get().size.width);
    let width_budget = if bounds_width > 0.0 {
        ((bounds_width - gutter_width - 12.0) / app.editor_char_widths().0 + 8.0).clamp(40.0, 800.0)
    } else {
        200.0
    };
    let language = if app.config.syntax_highlight {
        sagamicode_syntax::language_for_path(diff.root.join(&diff.rel_path))
            .filter(|l| *l != sagamicode_syntax::Language::PlainText)
    } else {
        None
    };

    let mut lines = div().flex().flex_col().w_full();
    // ヘッダー: パス + 統計 + ファイルを開く
    let open_rel = diff.rel_path.clone();
    lines = lines.child(
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(32.0))
            .border_b_1()
            .border_color(rgb(palette.border))
            .child(icon("diff", light, 15.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .child(diff.rel_path.clone()),
            )
            .child(diff_stats(Some(diff.added), Some(diff.deleted), light))
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(t("diff.readonly")),
            )
            .child(scm_icon_button(
                app,
                format!("diff-open-file-{pane}"),
                "edit",
                t("diff.open_file"),
                light,
                palette,
                false,
                move |this, cx| {
                    this.focus_pane(pane, cx);
                    this.open_change_file(&open_rel, cx);
                    if this.show_scm {
                        this.refresh_scm(cx);
                    }
                },
                cx,
            )),
    );

    if diff.loading && diff.lines.is_empty() {
        lines = lines.child(
            div()
                .px_4()
                .py_2()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("common.loading")),
        );
    } else if diff.lines.is_empty() {
        lines = lines.child(
            div()
                .px_4()
                .py_2()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("msg.no_diff")),
        );
    }

    // ハイライト開始状態が未計算の間は、表示範囲の先頭から状態を辿る。
    // 計算済み状態と同じく旧／新で分ける（削除行のコメント開始等が
    // 文脈行へ漏れないように）。
    let mut carry_old = sagamicode_syntax::State::normal();
    let mut carry_new = sagamicode_syntax::State::normal();
    for index in start..end {
        let line = &diff.lines[index];
        let (bg, sign, sign_color) = match line.kind {
            DiffLineKind::Added => (Some(add_bg), "+", if light { 0x116329 } else { 0x3fb950 }),
            DiffLineKind::Deleted => (Some(del_bg), "-", if light { 0xcf222e } else { 0xf85149 }),
            DiffLineKind::Hunk => (Some(hunk_bg), " ", palette.accent),
            DiffLineKind::Header | DiffLineKind::Note => (None, " ", palette.muted),
            DiffLineKind::Context => (None, " ", palette.muted),
        };
        let fg = match line.kind {
            DiffLineKind::Hunk => palette.accent,
            DiffLineKind::Header | DiffLineKind::Note => palette.muted,
            _ => palette.text,
        };
        // 表示窓だけ切り出す（長大行対策）
        let (col_offset, _, window_text, _, skipped_width) =
            line_window(&line.text, tab.scroll_col, width_budget);
        // シンタックスハイライト（文脈/追加/削除行のみ、状態は取得時に計算済み）
        let mut segments: Vec<(String, u32)> = Vec::new();
        if let Some(language) = language
            && matches!(
                line.kind,
                DiffLineKind::Context | DiffLineKind::Added | DiffLineKind::Deleted
            )
        {
            let state = diff.states.get(index).cloned().unwrap_or_else(|| {
                if line.kind == DiffLineKind::Deleted {
                    carry_old.clone()
                } else {
                    carry_new.clone()
                }
            });
            let (source, base_col) = if line.text.len() <= LONG_LINE_CHARS * 4 {
                (line.text.as_str(), 0usize)
            } else {
                (window_text.as_str(), col_offset)
            };
            let (tokens, next_state) = sagamicode_syntax::highlight_line(language, source, &state);
            match line.kind {
                DiffLineKind::Added => carry_new = next_state,
                DiffLineKind::Deleted => carry_old = next_state,
                _ => {
                    // 文脈行は両側に存在する。未計算時の近似では
                    // 表示用に辿った状態を両方へ引き継ぐ。
                    carry_old = next_state.clone();
                    carry_new = next_state;
                }
            }
            let window_chars = window_text.chars().count();
            let mut char_pos = base_col;
            for token in tokens {
                let token_text = &source[token.range.clone()];
                let token_chars = token_text.chars().count();
                let token_start = char_pos;
                let token_end = char_pos + token_chars;
                char_pos = token_end;
                if token_end <= col_offset {
                    continue;
                }
                if token_start >= col_offset + window_chars {
                    break;
                }
                let from = col_offset.saturating_sub(token_start);
                // 表示窓の右端で切る（長い文字列トークン等を窓の外まで
                // 描画・シェイプしないため）
                let window_left = (col_offset + window_chars).saturating_sub(token_start + from);
                let take = (token_chars - from).min(window_left);
                let piece: String = token_text.chars().skip(from).take(take).collect();
                if !piece.is_empty() {
                    segments.push((piece, token_color(token.kind, !light, palette)));
                }
            }
        }
        if segments.is_empty() {
            segments.push((window_text.clone(), fg));
        }
        let half_px = app.editor_char_widths().0;
        let shift_px = skipped_width * half_px - tab.scroll_col as f32 * half_px;
        let mut text_row = div()
            .flex()
            .flex_row()
            .items_start()
            .flex_1()
            .min_w_0()
            .ml(px(shift_px))
            .font(editor_font())
            .text_size(px(font_size))
            .line_height(px(line_height))
            .text_color(rgb(fg));
        text_row = text_row.child(styled_line_div(
            segments
                .iter()
                .map(|(segment, color)| (segment.as_str(), None, false, *color))
                .collect(),
            palette,
        ));
        if window_text.is_empty() {
            text_row = text_row.child(div().h(px(line_height)).child(" "));
        }
        let num = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
        lines = lines.child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_start()
                .w_full()
                .when_some(bg, |el, bg| el.bg(rgb(bg)))
                .child(
                    div()
                        .w(px(gutter_width))
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .text_size(px(font_size * 0.85))
                        .line_height(px(line_height))
                        .text_color(rgb(palette.gutter))
                        .child(
                            div()
                                .w(px(40.0))
                                .pr_2()
                                .text_right()
                                .child(num(line.old_no)),
                        )
                        .child(
                            div()
                                .w(px(40.0))
                                .pr_2()
                                .text_right()
                                .child(num(line.new_no)),
                        )
                        .child(
                            div()
                                .w(px(16.0))
                                .text_center()
                                .text_color(rgb(sign_color))
                                .child(sign),
                        ),
                )
                .child(div().flex_1().min_w_0().overflow_hidden().child(text_row)),
        );
    }
    if diff.total_lines > MAX_DIFF_LINES && end >= diff.lines.len() {
        lines = lines.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(tf(
                    "dialog.diff_truncated",
                    &[
                        ("total", &diff.total_lines.to_string()),
                        ("shown", &MAX_DIFF_LINES.to_string()),
                    ],
                )),
        );
    }

    let (v_bar, h_bar) = app.editor_scrollbar_geoms(gutter_width, false);
    let bounds_cell = app.editor_bounds[app.tab().pane].clone();
    div()
        .id(gpui::SharedString::from(format!("diff-tab-{pane}")))
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(rgb(palette.editor))
        .overflow_hidden()
        .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
            this.with_pane_active(pane, |this| this.on_editor_scroll(event, cx));
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.open_menu = None;
                this.show_recent = false;
                this.focus_pane(pane, cx);
                this.target = FocusTarget::Editor;
                cx.notify();
            }),
        )
        .child(lines)
        // エディタ領域boundsの記録（スクロールバー・表示窓計算用）
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_cell.set(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(scrollbar::render_bar(
            app,
            ScrollTarget::EditorVertical,
            v_bar,
            palette,
            cx,
        ))
        .child(scrollbar::render_bar(
            app,
            ScrollTarget::EditorHorizontal,
            h_bar,
            palette,
            cx,
        ))
}

/// 外部変更の確認ダイアログ（編集中タブのファイルが外部で変わったとき）。
pub fn render_external_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let title = app
        .external_confirm
        .and_then(|id| app.tabs.iter().find(|tab| tab.id == id))
        .map(|tab| tab.display_title())
        .unwrap_or_default();
    dialog_overlay(
        "external-confirm",
        app.animations_enabled(),
        overlay_backdrop(palette, cx, |_| {}),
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
                    .child(t("dialog.external_changed_title")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(tf("dialog.external_changed_body", &[("title", &title)])),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        t("dialog.reload"),
                        true,
                        palette,
                        |this, _, cx| this.resolve_external_confirm(true, cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("dialog.keep_mine"),
                        false,
                        palette,
                        |this, _, cx| this.resolve_external_confirm(false, cx),
                        cx,
                    )),
            ),
    )
}

/// アップデートダイアログ（新バージョン・リリースノート・進捗・失敗）。
pub fn render_update_dialog(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    use crate::update_ui::UpdateState;
    let backdrop = overlay_backdrop(palette, cx, |this| {
        this.close_update_dialog();
    });
    let release = app.update.release().cloned();
    let mut card = div()
        .w(px(520.0))
        .max_w(gpui::relative(0.92))
        .max_h(px(600.0))
        .p_5()
        .rounded_xl()
        .bg(rgb(palette.card))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(36.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.button))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_colored("south", 0xffffff, 18.0)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(t("update.title")),
                )
                .child(
                    div()
                        .id("update-dialog-close")
                        .w(px(28.0))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(palette.hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_update_dialog();
                                cx.notify();
                            }),
                        )
                        .child(icon("close", light, 14.0)),
                ),
        );
    if let Some(release) = &release {
        card = card.child(
            div()
                .text_sm()
                .whitespace_normal()
                .text_color(rgb(palette.text))
                .child(tf(
                    "update.available_body",
                    &[
                        ("version", release.version()),
                        ("current", crate::update_ui::CURRENT_VERSION),
                    ],
                )),
        );
        // リリースノート要約（長すぎる場合は切り詰めてスクロール表示）
        let notes = crate::update_ui::latest_changelog_section(
            &release.body.clone().unwrap_or_default(),
            release.version(),
        );
        if !notes.trim().is_empty() {
            let mut lines = div().flex().flex_col().gap_1();
            for (shown, line) in notes.lines().enumerate() {
                if shown >= 120 {
                    lines = lines.child(div().text_xs().text_color(rgb(palette.muted)).child("…"));
                    break;
                }
                if line.trim().is_empty() {
                    lines = lines.child(div().h(px(6.0)));
                } else {
                    lines = lines.child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(rgb(palette.muted))
                            .child(line.chars().take(300).collect::<String>()),
                    );
                }
            }
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.muted))
                            .child(t("update.release_notes")),
                    )
                    .child(
                        div()
                            .id("update-notes-scroll")
                            .max_h(px(220.0))
                            .overflow_y_scroll()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(lines),
                    ),
            );
        }
    }
    // 状態ごとの追加表示とボタン
    let mut buttons = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap_2()
        .pt_1();
    match &app.update.state {
        UpdateState::Downloading {
            downloaded, total, ..
        } => {
            let percent = if *total > 0 {
                downloaded * 100 / total
            } else {
                0
            };
            let fraction = if *total > 0 {
                (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(palette.text)).child(tf(
                        "update.downloading",
                        &[("percent", &percent.to_string())],
                    )))
                    .child(
                        div()
                            .w_full()
                            .h(px(8.0))
                            .rounded_full()
                            .bg(rgb(palette.hover))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fraction))
                                    .rounded_full()
                                    .bg(rgb(palette.button)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(format!(
                                "{:.1} MB / {:.1} MB",
                                *downloaded as f64 / 1_048_576.0,
                                *total as f64 / 1_048_576.0
                            )),
                    ),
            );
            buttons = buttons
                .child(dialog_button(
                    app,
                    t("common.close"),
                    false,
                    palette,
                    |this, _window, _cx| this.close_update_dialog(),
                    cx,
                ))
                .child(dialog_button(
                    app,
                    t("common.cancel"),
                    true,
                    palette,
                    |this, _window, _cx| this.update_cancel_download(),
                    cx,
                ));
        }
        UpdateState::Failed { error, .. } => {
            card = card.child(
                div()
                    .text_sm()
                    .whitespace_normal()
                    .text_color(rgb(if light { 0xc42b1c } else { 0xff8a80 }))
                    .child(error.clone()),
            );
            buttons = buttons
                .child(dialog_button(
                    app,
                    t("update.later"),
                    false,
                    palette,
                    |this, _window, _cx| this.close_update_dialog(),
                    cx,
                ))
                .child(dialog_button(
                    app,
                    t("update.open_release"),
                    false,
                    palette,
                    |this, _window, cx| this.update_open_release_page(cx),
                    cx,
                ));
            buttons = buttons.child(dialog_button(
                app,
                if cfg!(windows) {
                    t("update.update_now")
                } else {
                    t("update.open_release")
                },
                true,
                palette,
                |this, _window, cx| this.update_start(cx),
                cx,
            ));
        }
        _ => {
            buttons = buttons.child(dialog_button(
                app,
                t("update.later"),
                false,
                palette,
                |this, _window, _cx| this.close_update_dialog(),
                cx,
            ));
            #[cfg(windows)]
            {
                buttons = buttons
                    .child(dialog_button(
                        app,
                        t("update.open_release"),
                        false,
                        palette,
                        |this, _window, cx| this.update_open_release_page(cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("update.update_now"),
                        true,
                        palette,
                        |this, _window, cx| this.update_start(cx),
                        cx,
                    ));
            }
            #[cfg(not(windows))]
            {
                // 非 Windows は Release ページを開く案内のみ
                // （update_start が Release ページを開く）
                buttons = buttons.child(dialog_button(
                    app,
                    t("update.open_release"),
                    true,
                    palette,
                    |this, _window, cx| this.update_start(cx),
                    cx,
                ));
            }
        }
    }
    card = card.child(buttons);
    dialog_overlay("update-dialog", app.config.animations, backdrop, card)
}

/// GitHubログインの認証コード専用ダイアログ。
/// 設定画面／上部バー／セットアップのどの入口からでもここに表示し、
/// 設定やウィザードより前面に重ねる。承認成功で自動クローズ、
/// 失敗・期限切れはダイアログ内に表示する。
pub fn render_github_login_dialog(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    // 背景クリックは閉じるだけ（承認待ちは続け、上部バーから再表示できる）
    let backdrop = overlay_backdrop(palette, cx, |this| this.close_github_login_dialog());
    let mut card = div()
        .w(px(420.0))
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(36.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.button))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("sync", false, 20.0)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_base()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(t("github.login")),
                )
                .child(
                    div()
                        .id("github-login-close")
                        .flex_shrink_0()
                        .p_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(palette.hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_github_login_dialog();
                                cx.notify();
                            }),
                        )
                        .child(icon("close", light, 16.0)),
                ),
        );
    if let Some(error) = &app.github_login_error {
        // 失敗・期限切れ・キャンセル（GitHub側）はここで分かるようにする
        card = card
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(icon("warning", light, 18.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(error.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        t("github.close"),
                        false,
                        palette,
                        |this, _, _| this.close_github_login_dialog(),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("github.retry"),
                        true,
                        palette,
                        |this, _, cx| this.github_login(cx),
                        cx,
                    )),
            );
    } else {
        match &app.github_state {
            GithubState::Starting => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(palette.muted))
                            .child(t("common.loading")),
                    )
                    .child(div().flex().flex_row().justify_end().child(dialog_button(
                        app,
                        t("github.cancel"),
                        false,
                        palette,
                        |this, _, _| this.github_login_cancel_dialog(),
                        cx,
                    )));
            }
            GithubState::Waiting { user_code, .. } => {
                let copy_label = if app.github_code_copied {
                    t("github.copied")
                } else {
                    t("common.copy")
                };
                card = card
                    .child(
                        div()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(palette.muted))
                            .child(t("github.code_desc")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .px_4()
                            .py_3()
                            .rounded_lg()
                            .bg(rgb(palette.editor))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .font(editor_font())
                                    .text_size(px(32.0))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(palette.text))
                                    .child(user_code.clone()),
                            )
                            .child(dialog_button(
                                app,
                                copy_label,
                                false,
                                palette,
                                |this, _, cx| this.github_copy_code(cx),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon("sync", light, 14.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.muted))
                                    .child(t("github.waiting_short")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(dialog_button(
                                app,
                                t("github.cancel"),
                                false,
                                palette,
                                |this, _, _| this.github_login_cancel_dialog(),
                                cx,
                            ))
                            .child(dialog_button(
                                app,
                                t("github.open_browser"),
                                true,
                                palette,
                                |this, _, cx| this.github_open_browser(cx),
                                cx,
                            )),
                    );
            }
            // 成功時は自動クローズするので通常ここには来ない
            GithubState::LoggedIn { user, .. } => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(tf("github.logged_in", &[("login", &user.login)])),
                    )
                    .child(div().flex().flex_row().justify_end().child(dialog_button(
                        app,
                        t("github.close"),
                        true,
                        palette,
                        |this, _, _| this.close_github_login_dialog(),
                        cx,
                    )));
            }
            // 復元確認中は通常ダイアログを開かないが、開いていたら確認中と出す
            GithubState::Restoring => {
                card = card
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(palette.muted))
                            .child(t("github.checking")),
                    )
                    .child(div().flex().flex_row().justify_end().child(dialog_button(
                        app,
                        t("github.close"),
                        false,
                        palette,
                        |this, _, _| this.close_github_login_dialog(),
                        cx,
                    )));
            }
            GithubState::LoggedOut => {
                card = card.child(div().flex().flex_row().justify_end().child(dialog_button(
                    app,
                    t("github.close"),
                    false,
                    palette,
                    |this, _, _| this.close_github_login_dialog(),
                    cx,
                )));
            }
        }
    }
    dialog_overlay(
        "github-login-dialog",
        app.animations_enabled(),
        backdrop,
        card,
    )
}

/// GitHubダイアログ（Gist公開範囲選択／Issue・PR一覧）。
pub fn render_github_dialog(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let backdrop = overlay_backdrop(palette, cx, |this| this.github_close_dialog());
    let card_base = div()
        .w(px(520.0))
        .max_h(px(560.0))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let card = match &app.github_dialog {
        Some(GithubDialog::GistChoice) => card_base
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.text))
                    .child(t("github.gist_title")),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(t("github.gist_desc")),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button(
                        app,
                        t("github.cancel"),
                        false,
                        palette,
                        |this, _, _| this.github_close_dialog(),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("github.gist_secret"),
                        false,
                        palette,
                        |this, _, cx| this.github_create_gist(false, cx),
                        cx,
                    ))
                    .child(dialog_button(
                        app,
                        t("github.gist_public"),
                        true,
                        palette,
                        |this, _, cx| this.github_create_gist(true, cx),
                        cx,
                    )),
            ),
        Some(GithubDialog::Issues { repo, items }) => {
            let title = if repo.is_empty() {
                t("github.issues_title").to_string()
            } else {
                tf("github.issues_repo", &[("repo", repo)])
            };
            let mut card = card_base.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(title),
                    )
                    .child(dialog_button(
                        app,
                        t("github.close"),
                        false,
                        palette,
                        |this, _, _| this.github_close_dialog(),
                        cx,
                    )),
            );
            match items {
                None => {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("common.loading")),
                    );
                }
                Some(Err(error)) => {
                    card = card.child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(0xf85149))
                            .child(tf("github.issues_failed", &[("error", error)])),
                    );
                }
                Some(Ok(list)) if list.is_empty() => {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("github.issues_empty")),
                    );
                }
                Some(Ok(list)) => {
                    let mut rows = div()
                        .id("github-issues-scroll")
                        .flex()
                        .flex_col()
                        .gap_1()
                        .overflow_y_scroll();
                    for (index, issue) in list.iter().enumerate() {
                        let url = issue.html_url.clone();
                        let kind = if issue.is_pull_request() {
                            if issue.draft {
                                t("github.pr_draft")
                            } else {
                                t("github.pr")
                            }
                        } else {
                            t("github.issue")
                        };
                        rows = rows.child(
                            div()
                                .id(gpui::SharedString::from(format!("gh-issue-{index}")))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(palette.hover)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.open_url(&url);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .rounded_full()
                                        .bg(gpui::rgba((palette.accent << 8) | 0x26))
                                        .text_xs()
                                        .text_color(rgb(palette.accent))
                                        .child(kind),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(rgb(palette.text))
                                        .child(format!("#{} {}", issue.number, issue.title)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(rgb(palette.muted))
                                        .child(issue.user.login.clone()),
                                ),
                        );
                    }
                    card = card.child(rows);
                }
            }
            card
        }
        None => card_base,
    };
    dialog_overlay("github-dialog", app.animations_enabled(), backdrop, card)
}

/// ブランチ切替・作成ダイアログ。
pub fn render_branch_dialog(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let backdrop = overlay_backdrop(palette, cx, |this| this.close_branch_dialog());
    let Some(dialog) = &app.branch_dialog else {
        return dialog_overlay("branch-dialog", app.animations_enabled(), backdrop, div());
    };
    let name = dialog.new_name.clone();
    let active = app.target == FocusTarget::BranchName;

    let mut card = div()
        .w(px(480.0))
        .max_h(px(560.0))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(t("branch.title")),
                )
                .child(dialog_button(
                    app,
                    t("github.close"),
                    false,
                    palette,
                    |this, _, _| this.close_branch_dialog(),
                    cx,
                )),
        );

    // detached HEAD 表示
    if let Some(Ok(list)) = &dialog.list
        && let Some(detached) = &list.detached
    {
        card = card.child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(tf("branch.detached", &[("hash", detached)])),
        );
    }

    match &dialog.list {
        None => {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(t("common.loading")),
            );
        }
        Some(Err(error)) => {
            card = card.child(
                div()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(0xf85149))
                    .child(tf("branch.list_failed", &[("error", error)])),
            );
        }
        Some(Ok(list)) => {
            let mut rows = div()
                .id("branch-list-scroll")
                .flex()
                .flex_col()
                .gap_1()
                .overflow_y_scroll();
            let mut section_remote = false;
            for (index, branch) in list.branches.iter().enumerate() {
                if branch.remote && !section_remote {
                    section_remote = true;
                    rows = rows.child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("branch.remote")),
                    );
                }
                let branch_name = branch.name.clone();
                let remote = branch.remote;
                let current = branch.current;
                let mut row = div()
                    .id(gpui::SharedString::from(format!("branch-{index}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(16.0))
                            .text_xs()
                            .text_color(rgb(palette.accent))
                            .child(if current { "●" } else { "" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .child(branch.name.clone()),
                    );
                if let Some(upstream) = &branch.upstream {
                    row = row.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(upstream.clone()),
                    );
                }
                if current {
                    row = row.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(t("branch.current")),
                    );
                } else if !dialog.busy {
                    row = row
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.checkout_branch(branch_name.clone(), remote, cx);
                                cx.notify();
                            }),
                        );
                }
                rows = rows.child(row);
            }
            if list.branches.is_empty() {
                rows = rows.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("branch.empty")),
                );
            }
            card = card.child(rows);
        }
    }

    if let Some(error) = &dialog.error {
        card = card.child(
            div()
                .whitespace_normal()
                .text_xs()
                .text_color(rgb(0xf85149))
                .child(error.clone()),
        );
    }

    // 新規作成（名前入力＋ボタン）
    card = card.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if active {
                        palette.accent
                    } else {
                        palette.border
                    }))
                    .bg(rgb(palette.input))
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .overflow_hidden()
                    .child(crate::line_input::render_line_input(
                        app,
                        FocusTarget::BranchName,
                        &name,
                        Some(t("branch.new_placeholder")),
                        palette,
                        cx,
                    )),
            )
            .child(dialog_button(
                app,
                t("branch.create"),
                true,
                palette,
                |this, _, cx| this.create_branch(cx),
                cx,
            )),
    );

    dialog_overlay("branch-dialog", app.animations_enabled(), backdrop, card)
}

// ---------- 初回起動セットアップ（ウェルカムウィザード） ----------

/// ステップ式セットアップダイアログ。見た目は設定画面（Fluent風カード）に
/// 合わせ、ライト／ダーク両対応。閉じる操作はすべて完了扱い
/// （setup_ui::NoteApp::close_setup）。
pub fn render_setup(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    use crate::setup_ui::SetupStep;
    let backdrop = overlay_backdrop(palette, cx, |this| this.close_setup());
    let Some(state) = &app.setup else {
        return dialog_overlay("setup", app.animations_enabled(), backdrop, div());
    };
    let step = state.current();
    let step_index = state.step;
    let total = state.total();

    // 選択チップ（設定画面と同じ見た目。idは設定画面と重ならないよう分ける）
    let chip = |id: &'static str,
                label: &'static str,
                selected: bool,
                action: fn(&mut NoteApp),
                cx: &mut Context<NoteApp>| {
        div()
            .id(id)
            .tooltip(text_tooltip(
                tf("settings.set_to", &[("label", label)]),
                palette,
            ))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                id,
                Some(if selected {
                    palette.button
                } else {
                    palette.hover
                }),
                if selected {
                    palette.button_hover
                } else {
                    anim::blend_rgb(palette.hover, palette.text, 0.14)
                },
            ))
            .text_color(rgb(if selected { 0xffffff } else { palette.text }))
            .active(|s| s.opacity(0.85))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(id, *hovered);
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

    // ON/OFFトグル行（設定画面と同じ見た目）
    let toggle = |id: &'static str,
                  label: &'static str,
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
                    .id(id)
                    .tooltip(text_tooltip(description, palette))
                    .relative()
                    .flex_shrink_0()
                    .w(px(44.0))
                    .h(px(24.0))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(anim::blend_rgb(
                        palette.border,
                        palette.button,
                        app.toggle_value(id, value),
                    )))
                    .active(|s| s.opacity(0.85))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.note_toggle_anim(id, value);
                            action(this);
                            this.save_config();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(anim::lerp(4.0, 24.0, app.toggle_value(id, value))))
                            .top(px(4.0))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .shadow_sm(),
                    ),
            )
    };

    // チップ選択カード（2段構成。設定画面と同じ理由）
    let chip_card = |title: &'static str,
                     description: &'static str,
                     icon_name: &'static str,
                     chips: Vec<Stateful<Div>>| {
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.card))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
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
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(chips),
            )
    };

    let heading = |title: &'static str, description: &'static str| {
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .whitespace_normal()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.text))
                    .child(title),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(description),
            )
    };

    // GitHubステップ用ボタン（設定画面のGitHubカードとidが重ならないよう分ける）
    let github_button = |id: &'static str,
                         label: &'static str,
                         primary: bool,
                         action: fn(&mut NoteApp, &mut Context<NoteApp>),
                         cx: &mut Context<NoteApp>| {
        div()
            .id(id)
            .tooltip(text_tooltip(label, palette))
            .flex_shrink_0()
            .px_3()
            .py_1()
            .rounded_full()
            .text_sm()
            .cursor_pointer()
            .bg(app.hover_bg(
                id,
                Some(if primary {
                    palette.button
                } else {
                    palette.hover
                }),
                if primary {
                    palette.button_hover
                } else {
                    anim::blend_rgb(palette.hover, palette.text, 0.14)
                },
            ))
            .text_color(rgb(if primary { 0xffffff } else { palette.text }))
            .active(|s| s.opacity(0.85))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(id, *hovered);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    action(this, cx);
                    cx.notify();
                }),
            )
            .child(label)
    };

    let font_size = app.config.font_size;
    let content = match step {
        SetupStep::Welcome => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(t("setup.welcome_title"), t("setup.welcome_desc")))
            .child(chip_card(
                t("settings.language"),
                t("settings.language_desc"),
                "language",
                vec![
                    chip(
                        "setup-lang-system",
                        t("settings.language_system"),
                        app.config.language == "system",
                        |this| this.set_language("system"),
                        cx,
                    ),
                    chip(
                        "setup-lang-ja",
                        "日本語",
                        app.config.language == "ja",
                        |this| this.set_language("ja"),
                        cx,
                    ),
                    chip(
                        "setup-lang-en",
                        "English",
                        app.config.language == "en",
                        |this| this.set_language("en"),
                        cx,
                    ),
                    chip(
                        "setup-lang-zh",
                        "简体中文",
                        app.config.language == "zh-CN",
                        |this| this.set_language("zh-CN"),
                        cx,
                    ),
                    chip(
                        "setup-lang-ko",
                        "한국어",
                        app.config.language == "ko",
                        |this| this.set_language("ko"),
                        cx,
                    ),
                ],
            )),
        SetupStep::Appearance => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(
                t("setup.appearance_title"),
                t("setup.appearance_desc"),
            ))
            .child(chip_card(
                t("common.dark_theme"),
                t("settings.dark_theme_desc"),
                "dark_mode",
                vec![
                    chip(
                        "setup-theme-light",
                        t("setup.theme_light"),
                        !app.config.dark,
                        |this| this.config.dark = false,
                        cx,
                    ),
                    chip(
                        "setup-theme-dark",
                        t("setup.theme_dark"),
                        app.config.dark,
                        |this| this.config.dark = true,
                        cx,
                    ),
                ],
            ))
            .child(accent_card(app, palette, light, "setup-accent", cx))
            .child(chip_card(
                t("settings.font_size"),
                t("settings.font_size_desc"),
                "text_fields",
                vec![
                    chip(
                        "setup-font-12",
                        "12",
                        font_size == 12.0,
                        |this| this.config.font_size = 12.0,
                        cx,
                    ),
                    chip(
                        "setup-font-14",
                        "14",
                        font_size == 14.0,
                        |this| this.config.font_size = 14.0,
                        cx,
                    ),
                    chip(
                        "setup-font-16",
                        "16",
                        font_size == 16.0,
                        |this| this.config.font_size = 16.0,
                        cx,
                    ),
                    chip(
                        "setup-font-18",
                        "18",
                        font_size == 18.0,
                        |this| this.config.font_size = 18.0,
                        cx,
                    ),
                    chip(
                        "setup-font-20",
                        "20",
                        font_size == 20.0,
                        |this| this.config.font_size = 20.0,
                        cx,
                    ),
                ],
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(palette.editor))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .text_size(px(font_size))
                    .text_color(rgb(palette.text))
                    .child(t("setup.font_preview")),
            ),
        SetupStep::Editor => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(t("setup.editor_title"), t("setup.editor_desc")))
            .child(toggle(
                "setup-toggle-wrap",
                t("common.word_wrap"),
                t("settings.word_wrap_desc"),
                "wrap_text",
                app.config.word_wrap,
                |this| this.toggle_word_wrap(),
                cx,
            ))
            .child(toggle(
                "setup-toggle-minimap",
                t("common.minimap"),
                t("settings.minimap_desc"),
                "split_screen",
                app.config.show_minimap,
                |this| this.config.show_minimap = !this.config.show_minimap,
                cx,
            ))
            .child(toggle(
                "setup-toggle-line-numbers",
                t("common.line_numbers"),
                t("settings.line_numbers_desc"),
                "description",
                app.config.show_line_numbers,
                |this| this.config.show_line_numbers = !this.config.show_line_numbers,
                cx,
            )),
        SetupStep::Github => {
            let mut body = div()
                .flex()
                .flex_col()
                .gap_3()
                .child(heading(t("github.title"), t("setup.github_desc")));
            body = match &app.github_state {
                GithubState::LoggedOut => body.child(div().flex().flex_row().child(github_button(
                    "setup-github-login",
                    t("github.login"),
                    true,
                    |this, cx| this.github_login(cx),
                    cx,
                ))),
                // 復元確認中はログインボタンを出さない
                GithubState::Restoring => body.child(
                    div()
                        .text_sm()
                        .text_color(rgb(palette.muted))
                        .child(t("github.checking")),
                ),
                // 認証コードは専用ダイアログ（ウィザードの前面）に表示する
                GithubState::Starting | GithubState::Waiting { .. } => body.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(palette.muted))
                                .child(t("github.waiting_short")),
                        )
                        .child(github_button(
                            "setup-github-show-code",
                            t("github.show_code"),
                            false,
                            |this, _| this.open_github_login_dialog(),
                            cx,
                        )),
                ),
                GithubState::LoggedIn { user, avatar } => {
                    let initial = user.login.chars().next().unwrap_or('?').to_string();
                    let avatar_el = match avatar {
                        Some(image) => div()
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .overflow_hidden()
                            .child(img(image.clone()).w(px(32.0)).h(px(32.0)).rounded_full()),
                        None => div()
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(palette.button))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(rgb(0xffffff))
                            .child(initial),
                    };
                    let display_name = user
                        .name
                        .clone()
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| user.login.clone());
                    body.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(palette.card))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(avatar_el)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .text_color(rgb(palette.text))
                                            .child(display_name),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(rgb(palette.muted))
                                            .child(user.login.clone()),
                                    ),
                            )
                            .child(icon("check_circle", light, 20.0)),
                    )
                }
            };
            body
        }
        #[cfg(windows)]
        SetupStep::FileAssoc => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading(
                t("settings.file_assoc"),
                t("setup.file_assoc_note"),
            ))
            .child(toggle(
                "setup-toggle-file-assoc",
                t("settings.file_assoc"),
                t("settings.file_assoc_desc"),
                "description",
                app.config.file_associations,
                |this| this.toggle_file_associations(),
                cx,
            )),
        SetupStep::Done => div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .pt_6()
            .child(icon("check_circle", light, 48.0))
            .child(
                div()
                    .whitespace_normal()
                    .text_center()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.text))
                    .child(t("setup.done_title")),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_center()
                    .text_sm()
                    .text_color(rgb(palette.muted))
                    .child(t("setup.done_desc")),
            ),
    };

    // 進捗ドット
    let dots = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .children((0..total).map(|i| {
            div()
                .w(px(if i == step_index { 18.0 } else { 8.0 }))
                .h(px(8.0))
                .rounded_full()
                .bg(rgb(if i <= step_index {
                    palette.button
                } else {
                    palette.border
                }))
        }));

    let mut footer = div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_2();
    if !state.is_last() {
        footer = footer.child(dialog_button(
            app,
            t("setup.skip"),
            false,
            palette,
            |this, _, _| this.close_setup(),
            cx,
        ));
    }
    footer = footer
        .child(div().flex_1())
        .child(dots)
        .child(div().flex_1());
    if !state.is_first() {
        footer = footer.child(dialog_button(
            app,
            t("setup.back"),
            false,
            palette,
            |this, _, _| this.setup_back(),
            cx,
        ));
    }
    footer = footer.child(dialog_button(
        app,
        if state.is_last() {
            t("setup.finish")
        } else {
            t("setup.next")
        },
        true,
        palette,
        |this, _, _| this.setup_next(),
        cx,
    ));

    let card = div()
        .w(px(640.0))
        .max_w(relative(0.94))
        .h(px(520.0))
        .max_h(relative(0.92))
        .rounded_lg()
        .bg(rgb(palette.bg))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(t("setup.title")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(tf(
                            "setup.step_of",
                            &[
                                ("current", &(step_index + 1).to_string()),
                                ("total", &total.to_string()),
                            ],
                        )),
                )
                .child(
                    div()
                        .id("setup-close")
                        .tooltip(text_tooltip(t("setup.close_tip"), palette))
                        .p_1()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(app.hover_bg("setup-close", None, palette.hover))
                        .active(|s| s.opacity(0.8))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.set_hover("setup-close", *hovered);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_setup();
                                cx.notify();
                            }),
                        )
                        .child(icon("close", light, 18.0)),
                ),
        )
        .child(
            // スクロール専用div > 内側flex列（小さいウィンドウでもはみ出さない）
            div()
                .id("setup-content")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .child(anim::fade_slide(
                    content,
                    gpui::SharedString::from(format!("setup-content-anim-{step_index}")),
                    app.animations_enabled(),
                    8.0,
                    0.0,
                )),
        )
        .child(footer);

    dialog_overlay("setup", app.animations_enabled(), backdrop, card)
}
