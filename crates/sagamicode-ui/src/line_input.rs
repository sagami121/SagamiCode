//! 単一行入力欄の共通実装（カーソル・選択・クリック・ドラッグ）。
//!
//! 以前は各欄がただの `String` で、キャレットは常に末尾に描くだけ、
//! 矢印キー・クリックでの移動も無かった（空欄ではプレースホルダ表示の
//! 分岐に入ってキャレット自体が描かれなかった）。ここにカーソル位置・
//! 選択アンカー・横スクロールを一元化し、全欄（検索／置換／コミット／
//! スタッシュ／エクスプローラー名前／パレット／新規プロジェクト／
//! ブランチ名／アクセント色）で共有する。
//!
//! カーソル位置はバイトオフセット。所有者（owner）が現在の欄と違う
//! 場合は末尾扱いにし、プログラム側でフォーカスだけ切り替えた箇所でも
//! 壊れないようにする。IME変換中範囲（marked_utf16）は従来どおり
//! NoteApp 側で持ち、描画時に下線として重ねる。

use crate::{FocusTarget, NoteApp, Palette, utf16_to_byte};
use gpui::{
    Bounds, ClipboardItem, Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Styled, canvas, div, prelude::*, px, rgb,
};
use sagamicode_core::width::{char_width_px, col_for_text_width_px, text_width_px_up_to};
use std::cell::Cell;
use std::rc::Rc;

/// 欄1つ分の実測文字境界（対象文字列, (バイトオフセット, px)列）。
type FieldWidths = Option<(String, Vec<(usize, f32)>)>;

/// 単一行欄の数（Editor / Terminal を除く FocusTarget の数）。
const FIELD_COUNT: usize = 10;

/// 欄ごとのスロット番号。Editor / Terminal は None。
pub fn field_index(target: FocusTarget) -> Option<usize> {
    Some(match target {
        FocusTarget::Search => 0,
        FocusTarget::Replace => 1,
        FocusTarget::Commit => 2,
        FocusTarget::ExplorerInput => 3,
        FocusTarget::Palette => 4,
        FocusTarget::NewProject => 5,
        FocusTarget::BranchName => 6,
        FocusTarget::StashMessage => 7,
        FocusTarget::AccentColor => 8,
        FocusTarget::SettingsSearch => 9,
        FocusTarget::Editor | FocusTarget::Terminal => return None,
    })
}

pub struct LineInput {
    /// カーソル位置が属する欄。違う欄では末尾扱い。
    owner: Option<FocusTarget>,
    /// カーソル位置（バイトオフセット、文字境界）
    caret: usize,
    /// 選択のアンカー（バイトオフセット）。None か caret と同じなら選択なし。
    anchor: Option<usize>,
    /// ドラッグ選択中か
    dragging: bool,
    /// 欄ごとの描画矩形（canvasで記録。クリック位置変換用）
    bounds: [Rc<Cell<Bounds<Pixels>>>; FIELD_COUNT],
    /// 欄ごとの横スクロール量px（カーソルが見えるよう描画時に調整）
    scroll: [Cell<f32>; FIELD_COUNT],
    /// 欄ごとの実測した文字境界x座標（バイトオフセット, px）。
    /// ルート描画時にシェイプして更新する（クリック精度用）。
    widths: [FieldWidths; FIELD_COUNT],
}

impl Default for LineInput {
    fn default() -> Self {
        Self {
            owner: None,
            caret: 0,
            anchor: None,
            dragging: false,
            bounds: std::array::from_fn(|_| Rc::new(Cell::new(Bounds::default()))),
            scroll: std::array::from_fn(|_| Cell::new(0.0)),
            widths: std::array::from_fn(|_| None),
        }
    }
}

/// バイト位置を文字境界へ丸める（範囲外は端へ）。
pub fn clamp_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn prev_boundary(text: &str, byte: usize) -> usize {
    let byte = clamp_boundary(text, byte);
    text[..byte]
        .chars()
        .next_back()
        .map_or(0, |ch| byte - ch.len_utf8())
}

fn next_boundary(text: &str, byte: usize) -> usize {
    let byte = clamp_boundary(text, byte);
    text[byte..]
        .chars()
        .next()
        .map_or(text.len(), |ch| byte + ch.len_utf8())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Other,
}

fn char_class(ch: char) -> CharClass {
    if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Other
    }
}

/// Ctrl+← 相当: 空白を飛ばし、同じ文字種の塊の先頭へ。
pub fn prev_word_boundary(text: &str, byte: usize) -> usize {
    let mut pos = clamp_boundary(text, byte);
    // 空白を飛ばす
    while pos > 0 {
        let prev = prev_boundary(text, pos);
        let ch = text[prev..pos].chars().next().unwrap();
        if char_class(ch) != CharClass::Space {
            break;
        }
        pos = prev;
    }
    if pos == 0 {
        return 0;
    }
    let class = char_class(text[prev_boundary(text, pos)..pos].chars().next().unwrap());
    while pos > 0 {
        let prev = prev_boundary(text, pos);
        let ch = text[prev..pos].chars().next().unwrap();
        if char_class(ch) != class {
            break;
        }
        pos = prev;
    }
    pos
}

/// Ctrl+→ 相当: 同じ文字種の塊の末尾（＋後続空白の先頭）へ。
pub fn next_word_boundary(text: &str, byte: usize) -> usize {
    let mut pos = clamp_boundary(text, byte);
    // 空白を飛ばす
    while pos < text.len() {
        let ch = text[pos..].chars().next().unwrap();
        if char_class(ch) != CharClass::Space {
            break;
        }
        pos = next_boundary(text, pos);
    }
    if pos >= text.len() {
        return text.len();
    }
    let class = char_class(text[pos..].chars().next().unwrap());
    while pos < text.len() {
        let ch = text[pos..].chars().next().unwrap();
        if char_class(ch) != class {
            break;
        }
        pos = next_boundary(text, pos);
    }
    pos
}

/// クリック位置の単語範囲（ダブルクリック選択用）。
pub fn word_range_at(text: &str, byte: usize) -> (usize, usize) {
    let byte = clamp_boundary(text, byte);
    // カーソル直後の文字、無ければ直前の文字を基準にする
    let mut probe = if byte < text.len() {
        byte
    } else {
        prev_boundary(text, byte)
    };
    // 単語末尾（直後が空白）では直前の単語を選ぶ
    if byte > 0
        && probe < text.len()
        && char_class(text[probe..].chars().next().unwrap()) == CharClass::Space
    {
        probe = prev_boundary(text, byte);
    }
    if text.is_empty() {
        return (0, 0);
    }
    let class = char_class(text[probe..].chars().next().unwrap());
    if class == CharClass::Space {
        return (byte, byte);
    }
    let mut start = probe;
    while start > 0 {
        let prev = prev_boundary(text, start);
        if char_class(text[prev..start].chars().next().unwrap()) != class {
            break;
        }
        start = prev;
    }
    let mut end = probe;
    while end < text.len() {
        let ch = text[end..].chars().next().unwrap();
        if char_class(ch) != class {
            break;
        }
        end = next_boundary(text, end);
    }
    (start, end)
}

impl LineInput {
    /// 現在の欄に対する実効カーソル位置（所有者が違えば末尾）。
    pub fn caret_for(&self, target: FocusTarget, text: &str) -> usize {
        if self.owner == Some(target) {
            clamp_boundary(text, self.caret)
        } else {
            text.len()
        }
    }

    /// 現在の欄に対する選択範囲（開始, 終了）。選択が無ければ None。
    pub fn selection_for(&self, target: FocusTarget, text: &str) -> Option<(usize, usize)> {
        if self.owner != Some(target) {
            return None;
        }
        let anchor = clamp_boundary(text, self.anchor?);
        let caret = clamp_boundary(text, self.caret);
        if anchor == caret {
            None
        } else {
            Some((anchor.min(caret), anchor.max(caret)))
        }
    }

    /// カーソル・選択を確定させる（所有者を現在の欄にする）。
    pub fn set_caret(&mut self, target: FocusTarget, caret: usize, anchor: Option<usize>) {
        self.owner = Some(target);
        self.caret = caret;
        self.anchor = anchor;
    }

    /// 欄の末尾へカーソルを置く（プログラム側で文字列を差し替えたとき等）。
    pub fn reset_to_end(&mut self, target: FocusTarget, text: &str) {
        self.set_caret(target, text.len(), None);
        self.dragging = false;
        if let Some(index) = field_index(target) {
            self.scroll[index].set(0.0);
        }
    }

    fn bounds_cell(&self, target: FocusTarget) -> Option<Rc<Cell<Bounds<Pixels>>>> {
        field_index(target).map(|index| self.bounds[index].clone())
    }

    fn scroll_px(&self, target: FocusTarget) -> f32 {
        field_index(target).map_or(0.0, |index| self.scroll[index].get())
    }

    /// バイト位置のx座標px（実測があればそれ、無ければ表示幅で概算）。
    fn x_for_byte(&self, target: FocusTarget, text: &str, byte: usize) -> f32 {
        let byte = clamp_boundary(text, byte);
        if let Some(index) = field_index(target)
            && let Some((cached, points)) = &self.widths[index]
            && cached == text
        {
            // 境界点列から補間なしで引く（点は全文字境界分ある）
            let mut x = 0.0;
            for (offset, px) in points {
                if *offset > byte {
                    break;
                }
                x = *px;
            }
            return x;
        }
        let col = text[..byte].chars().count();
        text_width_px_up_to(text, col, char_width_px(14.0), 14.0)
    }

    fn text_width_px(&self, target: FocusTarget, text: &str) -> f32 {
        self.x_for_byte(target, text, text.len())
    }

    /// x座標px（欄内、スクロール込み）に対応するバイト位置。
    fn byte_for_x(&self, target: FocusTarget, text: &str, x: f32) -> usize {
        if x <= 0.0 {
            return 0;
        }
        if let Some(index) = field_index(target)
            && let Some((cached, points)) = &self.widths[index]
            && cached == text
            && !points.is_empty()
        {
            // 最も近い境界を選ぶ
            let mut best = (0usize, f32::MAX);
            for (offset, px) in points {
                let diff = (px - x).abs();
                if diff < best.1 {
                    best = (*offset, diff);
                }
            }
            return best.0;
        }
        let col = col_for_text_width_px(text, x, char_width_px(14.0), 14.0);
        text.char_indices()
            .nth(col)
            .map_or(text.len(), |(byte, _)| byte)
    }

    /// 描画時に横スクロールを調整し、現在のスクロール量を返す。
    /// アクティブな欄だけカーソル追従し、非アクティブは保持する。
    fn adjusted_scroll(&self, target: FocusTarget, text: &str, active: bool) -> f32 {
        let Some(index) = field_index(target) else {
            return 0.0;
        };
        let avail = f32::from(self.bounds[index].get().size.width);
        let mut scroll = self.scroll[index].get();
        if avail > 0.0 {
            let text_width = self.text_width_px(target, text);
            if text_width <= avail - 4.0 {
                scroll = 0.0;
            } else if active {
                let caret_x = self.x_for_byte(target, text, self.caret_for(target, text));
                if caret_x < scroll {
                    scroll = caret_x;
                } else if caret_x > scroll + avail - 6.0 {
                    scroll = caret_x - avail + 6.0;
                }
                scroll = scroll.clamp(0.0, (text_width - avail + 6.0).max(0.0));
            }
            self.scroll[index].set(scroll);
        }
        scroll
    }
}

impl NoteApp {
    /// 単一行欄の現在の文字列。
    pub fn field_text(&self, target: FocusTarget) -> String {
        match target {
            FocusTarget::Search => self.search_query.clone(),
            FocusTarget::Replace => self.replace_query.clone(),
            FocusTarget::Commit => self.commit_message.clone(),
            FocusTarget::StashMessage => self.stash_message.clone(),
            FocusTarget::ExplorerInput => self.explorer.input.clone(),
            FocusTarget::NewProject => self
                .new_project
                .as_ref()
                .map(|state| state.name.clone())
                .unwrap_or_default(),
            FocusTarget::Palette => self
                .palette_state
                .as_ref()
                .map(|state| state.query.clone())
                .unwrap_or_default(),
            FocusTarget::BranchName => self
                .branch_dialog
                .as_ref()
                .map(|dialog| dialog.new_name.clone())
                .unwrap_or_default(),
            FocusTarget::AccentColor => self.accent_input.clone(),
            FocusTarget::SettingsSearch => self.settings_query.clone(),
            FocusTarget::Editor | FocusTarget::Terminal => String::new(),
        }
    }

    /// 単一行欄の文字列を差し替え、欄ごとの副作用（エラー消去等）も行う。
    pub fn set_field_text(&mut self, target: FocusTarget, text: String) {
        match target {
            FocusTarget::Search => {
                self.search_query = text;
                // 入力のたびに最寄りの一致へ自動スクロールする
                self.on_search_query_changed();
            }
            FocusTarget::Replace => self.replace_query = text,
            FocusTarget::Commit => self.commit_message = text,
            FocusTarget::StashMessage => {
                self.stash_message = text;
                self.stash_error = None;
            }
            FocusTarget::ExplorerInput => self.explorer.input = text,
            FocusTarget::NewProject => {
                if let Some(state) = &mut self.new_project {
                    state.name = text;
                    state.error = None;
                }
            }
            FocusTarget::Palette => {
                if let Some(state) = &mut self.palette_state {
                    state.query = text;
                    state.selected = 0;
                }
            }
            FocusTarget::BranchName => {
                if let Some(dialog) = &mut self.branch_dialog {
                    dialog.new_name = text;
                    dialog.error = None;
                }
            }
            FocusTarget::AccentColor => {
                self.accent_input = text;
                self.accent_input_error = false;
            }
            FocusTarget::SettingsSearch => {
                self.settings_query = text;
                // 絞り込み結果の先頭から見せる
                self.settings_scroll
                    .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
            }
            FocusTarget::Editor | FocusTarget::Terminal => {}
        }
    }

    /// 欄にフォーカスし、カーソルを末尾に置く。
    pub fn focus_field_end(&mut self, target: FocusTarget) {
        let text = self.field_text(target);
        self.target = target;
        self.line_input.reset_to_end(target, &text);
        self.reset_caret_blink();
    }

    /// その欄が現在入力可能か（ダイアログが開いているか等）。
    /// モーダル表示中は背後の欄を編集させない。
    fn field_active(&self, target: FocusTarget) -> bool {
        if !self.error_dialogs.is_empty() || self.github_login_dialog || self.update.dialog_open {
            return false;
        }
        if self.show_settings || self.setup.is_some() {
            return (target == FocusTarget::AccentColor && self.accent_input_active())
                || (target == FocusTarget::SettingsSearch && self.show_settings);
        }
        if self.palette_state.is_some() {
            return target == FocusTarget::Palette;
        }
        if self.new_project.is_some() {
            return target == FocusTarget::NewProject
                && self
                    .new_project
                    .as_ref()
                    .is_some_and(|state| !state.creating);
        }
        if self.branch_dialog.is_some() {
            return target == FocusTarget::BranchName
                && self
                    .branch_dialog
                    .as_ref()
                    .is_some_and(|dialog| !dialog.busy);
        }
        if self.modal_open() {
            return false;
        }
        match target {
            FocusTarget::Search | FocusTarget::Replace => self.find_open,
            FocusTarget::Commit | FocusTarget::StashMessage | FocusTarget::ExplorerInput => true,
            FocusTarget::Palette => self.palette_state.is_some(),
            FocusTarget::NewProject => self
                .new_project
                .as_ref()
                .is_some_and(|state| !state.creating),
            FocusTarget::BranchName => self
                .branch_dialog
                .as_ref()
                .is_some_and(|dialog| !dialog.busy),
            FocusTarget::AccentColor => self.accent_input_active(),
            FocusTarget::SettingsSearch => self.show_settings,
            FocusTarget::Editor | FocusTarget::Terminal => false,
        }
    }

    /// 貼り付け文字列の欄ごとの整形（改行・禁止文字の除去）。
    fn sanitize_paste(target: FocusTarget, text: &str) -> String {
        match target {
            FocusTarget::AccentColor | FocusTarget::BranchName => {
                text.replace(['\n', '\r', ' '], "")
            }
            FocusTarget::ExplorerInput => text.replace(['\n', '\r', '/', '\\'], ""),
            FocusTarget::NewProject => text.replace(['\n', '\r'], ""),
            _ => text.replace(['\n', '\r'], " "),
        }
    }

    /// 選択範囲を文字列で置き換え、カーソルを挿入末尾へ置く。
    fn field_replace_selection(&mut self, target: FocusTarget, insert: &str) {
        let mut text = self.field_text(target);
        let (start, end) = self
            .line_input
            .selection_for(target, &text)
            .unwrap_or_else(|| {
                let caret = self.line_input.caret_for(target, &text);
                (caret, caret)
            });
        text.replace_range(start..end, insert);
        let caret = start + insert.len();
        self.set_field_text(target, text);
        self.line_input.set_caret(target, caret, None);
    }

    /// 単一行欄の編集キー処理。消費したら true。
    /// Enter / Esc / Tab 等の欄ごとの確定操作は呼び出し側に残す。
    pub fn handle_line_input_key(
        &mut self,
        key: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let target = self.target;
        if field_index(target).is_none() || alt || !self.field_active(target) {
            return false;
        }
        let text = self.field_text(target);
        let caret = self.line_input.caret_for(target, &text);
        let selection = self.line_input.selection_for(target, &text);
        // Shift+移動の起点（選択が無ければ現在カーソル）
        let anchor = if shift {
            Some(
                self.line_input
                    .selection_for(target, &text)
                    .map(|_| {
                        // 既存選択のアンカー側を保持する
                        if self.line_input.caret == selection.map(|s| s.0).unwrap_or(caret) {
                            selection.map(|s| s.1).unwrap_or(caret)
                        } else {
                            selection.map(|s| s.0).unwrap_or(caret)
                        }
                    })
                    .unwrap_or(caret),
            )
        } else {
            None
        };

        if ctrl {
            match key {
                "a" => {
                    self.line_input.set_caret(target, text.len(), Some(0));
                }
                "c" => {
                    if let Some((start, end)) = selection {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            text[start..end].to_string(),
                        ));
                    }
                }
                "x" => {
                    if let Some((start, end)) = selection {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            text[start..end].to_string(),
                        ));
                        self.field_replace_selection(target, "");
                    }
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(pasted) = item.text()
                    {
                        let pasted = Self::sanitize_paste(target, &pasted);
                        self.field_replace_selection(target, &pasted);
                    }
                }
                "left" => {
                    let next = prev_word_boundary(&text, caret);
                    self.line_input.set_caret(target, next, anchor);
                }
                "right" => {
                    let next = next_word_boundary(&text, caret);
                    self.line_input.set_caret(target, next, anchor);
                }
                "home" => self.line_input.set_caret(target, 0, anchor),
                "end" => self.line_input.set_caret(target, text.len(), anchor),
                "backspace" => {
                    if selection.is_some() {
                        self.field_replace_selection(target, "");
                    } else if caret > 0 {
                        let start = prev_word_boundary(&text, caret);
                        let mut next = text.clone();
                        next.replace_range(start..caret, "");
                        self.set_field_text(target, next);
                        self.line_input.set_caret(target, start, None);
                    }
                }
                "delete" => {
                    if selection.is_some() {
                        self.field_replace_selection(target, "");
                    } else if caret < text.len() {
                        let end = next_word_boundary(&text, caret);
                        let mut next = text.clone();
                        next.replace_range(caret..end, "");
                        self.set_field_text(target, next);
                        self.line_input.set_caret(target, caret, None);
                    }
                }
                _ => return false,
            }
            self.reset_caret_blink();
            cx.notify();
            return true;
        }

        match key {
            "left" => {
                let next = if !shift && let Some((start, _)) = selection {
                    start
                } else {
                    prev_boundary(&text, caret)
                };
                self.line_input.set_caret(target, next, anchor);
            }
            "right" => {
                let next = if !shift && let Some((_, end)) = selection {
                    end
                } else {
                    next_boundary(&text, caret)
                };
                self.line_input.set_caret(target, next, anchor);
            }
            "home" => self.line_input.set_caret(target, 0, anchor),
            "end" => self.line_input.set_caret(target, text.len(), anchor),
            "backspace" => {
                if selection.is_some() {
                    self.field_replace_selection(target, "");
                } else if caret > 0 {
                    let start = prev_boundary(&text, caret);
                    let mut next = text.clone();
                    next.replace_range(start..caret, "");
                    self.set_field_text(target, next);
                    self.line_input.set_caret(target, start, None);
                }
            }
            "delete" => {
                if selection.is_some() {
                    self.field_replace_selection(target, "");
                } else if caret < text.len() {
                    let end = next_boundary(&text, caret);
                    let mut next = text.clone();
                    next.replace_range(caret..end, "");
                    self.set_field_text(target, next);
                    self.line_input.set_caret(target, caret, None);
                }
            }
            _ => return false,
        }
        self.reset_caret_blink();
        cx.notify();
        true
    }

    /// クリック位置（ウィンドウ座標）から欄内のバイト位置を求める。
    fn field_byte_for_point(&self, target: FocusTarget, point: Point<Pixels>) -> usize {
        let text = self.field_text(target);
        let Some(index) = field_index(target) else {
            return text.len();
        };
        let bounds = self.line_input.bounds[index].get();
        let x = f32::from(point.x - bounds.origin.x) + self.line_input.scroll_px(target);
        self.line_input.byte_for_x(target, &text, x)
    }

    /// 欄のマウスダウン（フォーカス＋カーソル移動／単語選択／ドラッグ開始）。
    fn on_field_mouse_down(
        &mut self,
        target: FocusTarget,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.target != target {
            // 別欄の変換中範囲を持ち越さない
            self.marked_utf16 = None;
            self.marked_undo_recorded = false;
        }
        self.target = target;
        self.reset_caret_blink();
        let text = self.field_text(target);
        let byte = self.field_byte_for_point(target, event.position);
        if event.click_count >= 2 {
            let (start, end) = word_range_at(&text, byte);
            self.line_input.set_caret(target, end, Some(start));
            self.line_input.dragging = false;
        } else if event.modifiers.shift {
            let anchor = self
                .line_input
                .selection_for(target, &text)
                .map(|(start, end)| {
                    if self.line_input.caret_for(target, &text) == start {
                        end
                    } else {
                        start
                    }
                })
                .unwrap_or_else(|| self.line_input.caret_for(target, &text));
            self.line_input.set_caret(target, byte, Some(anchor));
            self.line_input.dragging = true;
        } else {
            self.line_input.set_caret(target, byte, Some(byte));
            self.line_input.dragging = true;
        }
        cx.notify();
    }

    /// ルートのマウス移動から呼ぶドラッグ選択の追従。
    pub fn on_line_input_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.line_input.dragging || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let target = self.target;
        if field_index(target).is_none() {
            self.line_input.dragging = false;
            return;
        }
        let text = self.field_text(target);
        let anchor = self
            .line_input
            .anchor
            .map(|anchor| clamp_boundary(&text, anchor))
            .unwrap_or_else(|| self.line_input.caret_for(target, &text));
        let byte = self.field_byte_for_point(target, event.position);
        self.line_input.set_caret(target, byte, Some(anchor));
        self.reset_caret_blink();
        cx.notify();
    }

    pub fn on_line_input_drag_end(&mut self) {
        self.line_input.dragging = false;
    }

    /// 全欄の文字境界x座標を実測してキャッシュする（ルート描画時）。
    /// 文字列が変わっていない欄は再計測しない。
    pub fn measure_line_inputs(&mut self, window: &mut gpui::Window) {
        for target in [
            FocusTarget::Search,
            FocusTarget::Replace,
            FocusTarget::Commit,
            FocusTarget::ExplorerInput,
            FocusTarget::Palette,
            FocusTarget::NewProject,
            FocusTarget::BranchName,
            FocusTarget::StashMessage,
            FocusTarget::AccentColor,
        ] {
            let index = field_index(target).unwrap();
            let text = self.field_text(target);
            if self.line_input.widths[index]
                .as_ref()
                .is_some_and(|(cached, _)| *cached == text)
            {
                continue;
            }
            if text.is_empty() {
                self.line_input.widths[index] = Some((text, vec![(0, 0.0)]));
                continue;
            }
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::font(".SystemUIFont"),
                color: rgb(0xffffff).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(
                gpui::SharedString::from(text.clone()),
                px(14.0),
                &[run],
                None,
            );
            let mut points: Vec<(usize, f32)> = text
                .char_indices()
                .map(|(byte, _)| (byte, f32::from(shaped.x_for_index(byte))))
                .collect();
            points.push((text.len(), f32::from(shaped.width)));
            self.line_input.widths[index] = Some((text, points));
        }
    }
}

/// 単一行欄の内側（テキスト＋選択＋キャレット／プレースホルダ）を描く。
/// 外側の枠・背景・パディングは呼び出し側が付け、この要素を flex_1 で
/// 入れる。空欄でもキャレットを描く（プレースホルダの左）。
pub fn render_line_input(
    app: &NoteApp,
    target: FocusTarget,
    text: &str,
    placeholder: Option<&str>,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> Div {
    let active = app.target == target;
    let caret = app.line_input.caret_for(target, text);
    let selection = if active {
        app.line_input.selection_for(target, text)
    } else {
        None
    };
    let marked = if active {
        app.marked_utf16.as_ref().map(|range| {
            (
                utf16_to_byte(text, range.start),
                utf16_to_byte(text, range.end),
            )
        })
    } else {
        None
    };
    let scroll = app.line_input.adjusted_scroll(target, text, active);
    let caret_x = app.line_input.x_for_byte(target, text, caret);
    let caret_visible = active && app.caret_visible();
    let bounds_cell = app.line_input.bounds_cell(target);

    let mut inner = div()
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(20.0))
        .line_height(px(20.0))
        .whitespace_nowrap()
        .ml(px(-scroll));

    if text.is_empty() {
        // 空欄: キャレット＋プレースホルダ（キャレット分だけ右へずれるが
        // 2pxなので見た目の問題はない。フォーカスが分かることを優先する）
        inner = inner
            .child(crate::cursor_bar(16.0, palette, caret_visible))
            .when_some(placeholder.map(|p| p.to_string()), |el, placeholder| {
                el.child(div().text_color(rgb(palette.muted)).child(placeholder))
            });
    } else {
        // 選択・変換中範囲・カーソル位置で区切って描く
        let mut points = vec![0, text.len()];
        if let Some((start, end)) = selection {
            points.push(start);
            points.push(end);
        }
        if let Some((start, end)) = marked {
            points.push(clamp_boundary(text, start));
            points.push(clamp_boundary(text, end));
        }
        points.sort_unstable();
        points.dedup();
        for pair in points.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start >= end {
                continue;
            }
            let selected = selection.is_some_and(|(s, e)| start >= s && end <= e);
            let underlined = marked.is_some_and(|(s, e)| start >= s && end <= e);
            let segment = text[start..end].to_string();
            inner = inner.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_color(rgb(palette.text))
                    .when(selected, |el| el.bg(rgb(palette.selection)))
                    .when(underlined, |el| el.underline())
                    .child(segment),
            );
        }
        // キャレットは重ね描き（文字位置をずらさない）
        inner = inner.child(
            div()
                .absolute()
                .left(px(caret_x - 1.0))
                .top(px(2.0))
                .w(px(2.0))
                .h(px(16.0))
                .when(caret_visible, |el| el.bg(rgb(palette.accent))),
        );
    }

    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(20.0))
        .flex()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.on_field_mouse_down(target, event, cx);
            }),
        )
        .child(inner)
        .when_some(bounds_cell, |el, cell| {
            el.child(
                canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
        })
        .when(active, |el| el.child(app.ime_canvas(cx, false, true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_japanese() {
        let text = "あいう";
        assert_eq!(prev_boundary(text, 6), 3);
        assert_eq!(next_boundary(text, 0), 3);
        assert_eq!(clamp_boundary(text, 4), 3);
        assert_eq!(clamp_boundary(text, 100), 9);
    }

    #[test]
    fn word_boundaries() {
        let text = "foo bar_baz  qux";
        assert_eq!(next_word_boundary(text, 0), 3);
        assert_eq!(next_word_boundary(text, 3), 11);
        assert_eq!(prev_word_boundary(text, 11), 4);
        assert_eq!(prev_word_boundary(text, 4), 0);
        assert_eq!(next_word_boundary(text, 11), 16);
        assert_eq!(prev_word_boundary(text, 16), 13);
    }

    #[test]
    fn word_boundaries_symbols_and_japanese() {
        let text = "abc::def あい";
        assert_eq!(next_word_boundary(text, 0), 3);
        assert_eq!(next_word_boundary(text, 3), 5);
        assert_eq!(prev_word_boundary(text, 8), 5);
        // 日本語は英数字扱いで塊になる
        assert_eq!(next_word_boundary(text, 9), text.len());
        assert_eq!(prev_word_boundary(text, text.len()), 9);
    }

    #[test]
    fn word_range() {
        let text = "foo bar";
        assert_eq!(word_range_at(text, 5), (4, 7));
        assert_eq!(word_range_at(text, 3), (0, 3));
        assert_eq!(word_range_at("", 0), (0, 0));
    }

    #[test]
    fn caret_and_selection_owner() {
        let mut input = LineInput::default();
        // 所有者が無ければ末尾
        assert_eq!(input.caret_for(FocusTarget::Commit, "abc"), 3);
        input.set_caret(FocusTarget::Commit, 1, Some(3));
        assert_eq!(input.caret_for(FocusTarget::Commit, "abc"), 1);
        assert_eq!(
            input.selection_for(FocusTarget::Commit, "abc"),
            Some((1, 3))
        );
        // 別欄では末尾・選択なし
        assert_eq!(input.caret_for(FocusTarget::Search, "abcd"), 4);
        assert_eq!(input.selection_for(FocusTarget::Search, "abcd"), None);
        // 文字列が短くなっても丸める
        assert_eq!(input.caret_for(FocusTarget::Commit, "a"), 1);
    }
}
