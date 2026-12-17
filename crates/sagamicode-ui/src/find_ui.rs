//! 検索バー（Windows 11 メモ帳風のフローティングバー）と検索ロジック。
//!
//! - エディタ上部中央に浮かぶ角丸バー。左に置換行の開閉シェブロン、
//!   検索入力欄（件数表示付き）、次へ／前へ、オプション（スライダー）、
//!   閉じる。分割時はフォーカスペインの内容の上にだけ出す。
//! - 入力のたびに一致を数え直し、検索開始位置以降の最初の一致へ
//!   自動スクロール＋選択する（インクリメンタル検索）。
//! - 一致一覧は（バッファID・版番号・クエリ・オプション）でペインごとに
//!   キャッシュし、描画（他の一致のハイライト・ミニマップマーカー・
//!   件数）では再走査しない。

use crate::{FocusTarget, NoteApp, Palette, anim, icon, line_input, t, tf, tooltip};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, deferred, div, prelude::*, px, rgb,
};
use sagamicode_core::editor::{Pos, SearchOptions};
use std::cell::RefCell;
use std::rc::Rc;

/// 一致一覧の上限。これを超える分はハイライト・件数に含めない
/// （件数は「10000+」表示）。次へ／前へもこの範囲で循環する。
pub const MAX_FIND_MATCHES: usize = 10_000;

/// 一致一覧の取得結果（一致一覧, 上限で打ち切ったか, 正規表現エラー）。
pub type FindMatches = (Rc<Vec<(Pos, Pos)>>, bool, Option<String>);

/// 一致一覧キャッシュ（ペインごと）。
pub struct FindCache {
    /// （バッファID, 版番号, クエリ, 大小区別, 単語単位, 正規表現）
    key: (u64, u64, String, bool, bool, bool),
    pub matches: Rc<Vec<(Pos, Pos)>>,
    pub truncated: bool,
    /// 正規表現が不正なときのエラーメッセージ
    pub error: Option<String>,
}

impl NoteApp {
    pub fn search_options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.search_regex,
        }
    }

    /// 現在タブの一致一覧（キャッシュ付き）。検索バーが閉じている・
    /// クエリが空のときは空一覧。描画側（&self）からも呼べる。
    pub fn find_matches(&self) -> FindMatches {
        if !self.find_open || self.search_query.is_empty() {
            return (Rc::new(Vec::new()), false, None);
        }
        let tab = self.tab();
        let key = (
            tab.buffer.id(),
            tab.buffer.version(),
            self.search_query.clone(),
            self.case_sensitive,
            self.whole_word,
            self.search_regex,
        );
        let mut caches = self.find_cache.borrow_mut();
        let slot = &mut caches[tab.pane.min(1)];
        if let Some(cache) = slot
            && cache.key == key
        {
            return (cache.matches.clone(), cache.truncated, cache.error.clone());
        }
        let (matches, truncated, error) =
            match tab
                .buffer
                .find_all(&self.search_query, self.search_options(), MAX_FIND_MATCHES)
            {
                Ok((matches, truncated)) => (matches, truncated, None),
                Err(error) => (Vec::new(), false, Some(error)),
            };
        let cache = FindCache {
            key,
            matches: Rc::new(matches),
            truncated,
            error,
        };
        let result = (cache.matches.clone(), cache.truncated, cache.error.clone());
        *slot = Some(cache);
        result
    }

    /// 検索バーを開く。`replace` なら置換行も開く。
    /// エディタで単一行選択中ならその文字列をクエリにする。
    pub fn open_find(&mut self, replace: bool) {
        let was_open = self.find_open;
        self.find_open = true;
        if replace {
            self.replace_open = true;
        }
        // インクリメンタル検索の起点は、開いた時点の選択開始／カーソル
        let tab = self.tab();
        let anchor = tab
            .buffer
            .selection_range()
            .map(|(start, _)| start)
            .unwrap_or_else(|| tab.buffer.cursor());
        self.find_anchor = Some((tab.id, anchor));
        if !was_open
            && self.target == FocusTarget::Editor
            && let Some(text) = self.tab().buffer.selected_text()
            && !text.contains('\n')
            && !text.is_empty()
        {
            self.search_query = text;
        }
        self.focus_field_end(FocusTarget::Search);
        // 既存クエリがあれば最寄りの一致へ寄せる
        self.select_incremental_match();
    }

    /// 検索バーを閉じてエディタへフォーカスを戻す。
    pub fn close_find(&mut self) {
        self.find_open = false;
        self.replace_open = false;
        self.find_options_open = false;
        if matches!(self.target, FocusTarget::Search | FocusTarget::Replace) {
            self.target = FocusTarget::Editor;
        }
    }

    /// クエリ／オプションが変わったときのインクリメンタル検索。
    /// 起点以降の最初の一致（無ければ先頭へ回り込み）を選択し、
    /// 自動でその場所へスクロールする。
    pub fn on_search_query_changed(&mut self) {
        if !self.find_open {
            return;
        }
        self.select_incremental_match();
    }

    fn select_incremental_match(&mut self) {
        if self.search_query.is_empty() {
            // クエリを消したら一致選択も解除する（カーソルはその場）
            let cursor = self.tab().buffer.cursor();
            let start = self
                .tab()
                .buffer
                .selection_range()
                .map(|(start, _)| start)
                .unwrap_or(cursor);
            self.tab_mut().buffer.set_cursor(start, false);
            return;
        }
        let (matches, _, error) = self.find_matches();
        if error.is_some() || matches.is_empty() {
            return;
        }
        let tab_id = self.tab().id;
        let anchor = match self.find_anchor {
            Some((id, pos)) if id == tab_id => pos,
            _ => {
                let pos = self
                    .tab()
                    .buffer
                    .selection_range()
                    .map(|(start, _)| start)
                    .unwrap_or_else(|| self.tab().buffer.cursor());
                self.find_anchor = Some((tab_id, pos));
                pos
            }
        };
        let index = matches
            .iter()
            .position(|(start, _)| *start >= anchor)
            .unwrap_or(0);
        self.select_match(matches[index]);
    }

    /// 一致を選択して見える位置へスクロールする。
    /// フローティングバーが上部数行を覆うので、一致がその下に
    /// 隠れる場合は少し上へスクロールしてバーの下へ出す。
    fn select_match(&mut self, (start, end): (Pos, Pos)) {
        let tab = self.tab_mut();
        tab.buffer.set_cursor(start, false);
        tab.buffer.set_cursor(end, true);
        self.ensure_cursor_visible();
        let bar_height = if self.replace_open { 92.0 } else { 50.0 };
        let margin_rows = ((bar_height + 8.0) / self.line_height()).ceil() as usize;
        if self.wrap_enabled() {
            let layout = self.wrap_layout();
            let (line, segment, _, _) = self.cursor_visual();
            let cursor_index = layout.get(line).copied().unwrap_or(0) + segment;
            let scroll_index = self.scroll_visual_index();
            if cursor_index < scroll_index + margin_rows {
                let back = (scroll_index + margin_rows - cursor_index) as isize;
                self.scroll_visual_rows(-back);
            }
        } else {
            let tab = self.tab_mut();
            if start.line < tab.scroll_line + margin_rows {
                tab.scroll_line = start.line.saturating_sub(margin_rows);
            }
        }
    }

    /// 現在の選択と一致する一致のindex（無ければ None）。
    fn current_match_index(&self, matches: &[(Pos, Pos)]) -> Option<usize> {
        let selection = self.tab().buffer.selection_range()?;
        matches.iter().position(|matched| *matched == selection)
    }

    /// 件数表示用の (現在, 合計文字列)。現在は1始まり、一致選択が
    /// 無いときはカーソルより前の一致数（0なら0）。
    fn find_count_label(&self) -> Option<String> {
        if self.search_query.is_empty() {
            return None;
        }
        let (matches, truncated, error) = self.find_matches();
        if error.is_some() {
            return Some(t("find.invalid_regex").to_string());
        }
        let total = if truncated {
            format!("{}+", matches.len())
        } else {
            matches.len().to_string()
        };
        let current = match self.current_match_index(&matches) {
            Some(index) => index + 1,
            None => {
                let reference = self
                    .tab()
                    .buffer
                    .selection_range()
                    .map(|(start, _)| start)
                    .unwrap_or_else(|| self.tab().buffer.cursor());
                matches
                    .iter()
                    .take_while(|(start, _)| *start < reference)
                    .count()
            }
        };
        Some(format!("{current}/{total}"))
    }

    pub fn find_next(&mut self, forward: bool) {
        if self.search_query.is_empty() {
            return;
        }
        let (matches, _, error) = self.find_matches();
        if let Some(error) = error {
            self.status = tf("find.regex_error", &[("error", &error)]);
            return;
        }
        if matches.is_empty() {
            self.status = tf("msg.not_found", &[("query", &self.search_query.clone())]);
            return;
        }
        let index = match self.current_match_index(&matches) {
            Some(current) => {
                if forward {
                    (current + 1) % matches.len()
                } else {
                    (current + matches.len() - 1) % matches.len()
                }
            }
            None => {
                let reference = self
                    .tab()
                    .buffer
                    .selection_range()
                    .map(|(start, end)| if forward { end } else { start })
                    .unwrap_or_else(|| self.tab().buffer.cursor());
                if forward {
                    matches
                        .iter()
                        .position(|(start, _)| *start >= reference)
                        .unwrap_or(0)
                } else {
                    matches
                        .iter()
                        .rposition(|(start, _)| *start < reference)
                        .unwrap_or(matches.len() - 1)
                }
            }
        };
        let matched = matches[index];
        // 以後のインクリメンタル検索はこの一致を起点にする
        self.find_anchor = Some((self.tab().id, matched.0));
        self.select_match(matched);
        self.status = tf(
            "msg.found_line",
            &[("line", &(matched.0.line + 1).to_string())],
        );
    }

    pub fn replace_one(&mut self) {
        if self.tab().is_readonly() || self.search_query.is_empty() {
            return;
        }
        let query = self.search_query.clone();
        let replacement = self.replace_query.clone();
        let options = self.search_options();
        let expanded = self
            .tab()
            .buffer
            .selection_range()
            .and_then(|(start, end)| {
                self.tab()
                    .buffer
                    .replacement_for_match(start, end, &query, options, &replacement)
                    .map(|expanded| (start, expanded))
            });
        match expanded {
            Some((start, expanded)) => {
                self.tab_mut().buffer.insert_text(&expanded);
                self.mark_dirty();
                // 置換した場所の直後から次の一致を探す
                let after = self.tab().buffer.cursor();
                self.find_anchor = Some((self.tab().id, after.max(start)));
                let (matches, _, _) = self.find_matches();
                if let Some(matched) = matches
                    .iter()
                    .find(|(match_start, _)| *match_start >= after)
                    .or_else(|| matches.first())
                    .copied()
                {
                    self.find_anchor = Some((self.tab().id, matched.0));
                    self.select_match(matched);
                }
            }
            None => self.find_next(true),
        }
    }

    pub fn replace_all(&mut self) {
        if self.tab().is_readonly() || self.search_query.is_empty() {
            return;
        }
        let query = self.search_query.clone();
        let replacement = self.replace_query.clone();
        let options = self.search_options();
        match self
            .tab_mut()
            .buffer
            .replace_all_with_options(&query, &replacement, options)
        {
            Ok(count) => {
                if count > 0 {
                    self.mark_dirty();
                }
                self.status = tf("msg.replaced_count", &[("count", &count.to_string())]);
                // 置換文字列がクエリを含む等で一致が残れば先頭へ寄せる
                self.find_anchor = Some((self.tab().id, self.tab().buffer.cursor()));
                self.select_incremental_match();
            }
            Err(error) => {
                self.status = tf("find.regex_error", &[("error", &error)]);
            }
        }
    }

    /// オプション切替（現在位置の一致をできるだけ保って再検索）。
    fn toggle_search_option(&mut self, which: u8) {
        if let Some((start, _)) = self.tab().buffer.selection_range() {
            self.find_anchor = Some((self.tab().id, start));
        }
        match which {
            0 => self.case_sensitive = !self.case_sensitive,
            1 => self.whole_word = !self.whole_word,
            _ => self.search_regex = !self.search_regex,
        }
        self.select_incremental_match();
    }

    /// フローティング検索バー。`pane_width` は表示先ペインの概算幅で、
    /// バー幅の上限に使う。
    pub fn render_find_bar(
        &self,
        palette: Palette,
        light: bool,
        pane_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bar_width = (pane_width - 24.0).clamp(320.0, 660.0);
        let count_label = self.find_count_label();
        let (_, _, regex_error) = self.find_matches();
        let no_match = !self.search_query.is_empty()
            && regex_error.is_none()
            && self.find_matches().0.is_empty();

        // アイコンボタン（次へ／前へ／オプション／閉じる／シェブロン）
        let icon_button = |id: &'static str,
                           icon_name: &'static str,
                           tip: &'static str,
                           active: bool,
                           action: fn(&mut NoteApp),
                           cx: &mut Context<NoteApp>| {
            div()
                .id(id)
                .tooltip(tooltip::text_tooltip(tip, palette))
                .w(px(32.0))
                .h(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .bg(if active {
                    rgb(palette.selection)
                } else {
                    self.hover_bg(id, None, palette.hover)
                })
                .active(|s| s.opacity(0.8))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        action(this);
                        cx.notify();
                    }),
                )
                .child(icon(icon_name, light, 18.0))
        };

        let search_field = div()
            .flex_1()
            .min_w_0()
            .h(px(34.0))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .rounded_md()
            .bg(rgb(palette.input))
            .border_1()
            .border_color(rgb(if regex_error.is_some() || no_match {
                0xd13438
            } else if self.target == FocusTarget::Search {
                palette.accent
            } else {
                palette.border
            }))
            .text_sm()
            .line_height(px(20.0))
            .text_color(rgb(palette.text))
            .overflow_hidden()
            .child(line_input::render_line_input(
                self,
                FocusTarget::Search,
                &self.search_query,
                Some(t("common.find")),
                palette,
                cx,
            ))
            .when_some(count_label, |el, label| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .line_height(px(20.0))
                        .text_color(rgb(if regex_error.is_some() || no_match {
                            0xd13438
                        } else {
                            palette.muted
                        }))
                        .child(label),
                )
            });

        let options_menu = self.find_options_open.then(|| {
            let item = |id: &'static str,
                        label: &'static str,
                        checked: bool,
                        which: u8,
                        cx: &mut Context<NoteApp>| {
                div()
                    .id(id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .cursor_pointer()
                    .bg(self.hover_bg(id, None, palette.hover))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(id, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_search_option(which);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(16.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked, |el| el.child(icon("check", light, 14.0))),
                    )
                    .child(label)
            };
            deferred(
                div()
                    .absolute()
                    .top(px(52.0))
                    .right(px(44.0))
                    .w(px(240.0))
                    .p_1()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .bg(rgb(palette.menu))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .shadow_lg()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(item(
                        "find-opt-case",
                        t("find.case_sensitive"),
                        self.case_sensitive,
                        0,
                        cx,
                    ))
                    .child(item(
                        "find-opt-word",
                        t("find.whole_word"),
                        self.whole_word,
                        1,
                        cx,
                    ))
                    .child(item(
                        "find-opt-regex",
                        t("find.regex"),
                        self.search_regex,
                        2,
                        cx,
                    )),
            )
        });

        let replace_row = self.replace_open.then(|| {
            let small_button = |label: &'static str,
                                tip: &'static str,
                                action: fn(&mut NoteApp),
                                cx: &mut Context<NoteApp>| {
                div()
                    .id(label)
                    .tooltip(tooltip::text_tooltip(tip, palette))
                    .px_2()
                    .py_1()
                    .flex_shrink_0()
                    .rounded_md()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .cursor_pointer()
                    .bg(self.hover_bg(label, None, palette.hover))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(label, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            action(this);
                            cx.notify();
                        }),
                    )
                    .child(label)
            };
            anim::fade_in(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl(px(36.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .px_2()
                            .rounded_md()
                            .bg(rgb(palette.input))
                            .border_1()
                            .border_color(rgb(if self.target == FocusTarget::Replace {
                                palette.accent
                            } else {
                                palette.border
                            }))
                            .text_sm()
                            .line_height(px(20.0))
                            .text_color(rgb(palette.text))
                            .overflow_hidden()
                            .child(line_input::render_line_input(
                                self,
                                FocusTarget::Replace,
                                &self.replace_query,
                                Some(t("common.replace")),
                                palette,
                                cx,
                            )),
                    )
                    .child(small_button(
                        t("common.replace"),
                        t("find.replace_next_tip"),
                        |this| this.replace_one(),
                        cx,
                    ))
                    .child(small_button(
                        t("find.replace_all"),
                        t("find.replace_all_tip"),
                        |this| this.replace_all(),
                        cx,
                    )),
                "replace-row-anim",
                self.animations_enabled(),
            )
        });

        anim::fade_slide(
            div()
                .relative()
                .w(px(bar_width))
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_lg()
                .bg(rgb(palette.card))
                .border_1()
                .border_color(rgb(palette.border))
                .shadow_lg()
                // バー上のクリックでエディタへフォーカスが移らないようにする
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(icon_button(
                            "find-toggle-replace",
                            if self.replace_open {
                                "chevron_up"
                            } else {
                                "chevron_down"
                            },
                            if self.replace_open {
                                t("find.hide_replace")
                            } else {
                                t("find.show_replace")
                            },
                            false,
                            |this| {
                                this.replace_open = !this.replace_open;
                                if this.replace_open {
                                    this.focus_field_end(FocusTarget::Replace);
                                } else if this.target == FocusTarget::Replace {
                                    this.focus_field_end(FocusTarget::Search);
                                }
                            },
                            cx,
                        ))
                        .child(search_field)
                        .child(icon_button(
                            "find-next",
                            "south",
                            t("find.next_tip"),
                            false,
                            |this| this.find_next(true),
                            cx,
                        ))
                        .child(icon_button(
                            "find-previous",
                            "north",
                            t("find.previous_tip"),
                            false,
                            |this| this.find_next(false),
                            cx,
                        ))
                        .child(icon_button(
                            "find-options",
                            "tune",
                            t("find.options"),
                            self.find_options_open
                                || self.case_sensitive
                                || self.whole_word
                                || self.search_regex,
                            |this| this.find_options_open = !this.find_options_open,
                            cx,
                        ))
                        .child(icon_button(
                            "find-close",
                            "close",
                            t("find.close_tip"),
                            false,
                            |this| this.close_find(),
                            cx,
                        )),
                )
                .when_some(replace_row, |el, row| el.child(row))
                .when_some(options_menu, |el, menu| el.child(menu)),
            "find-bar-anim",
            self.animations_enabled(),
            -6.0,
            0.0,
        )
    }
}

/// 検索バー用キャッシュの初期値。
pub fn empty_find_cache() -> RefCell<[Option<FindCache>; 2]> {
    RefCell::new([None, None])
}
