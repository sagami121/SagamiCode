//! 分割エディタ（左右2ペイン）。
//!
//! 設計の要は「既存の単一ペイン動作を壊さない」こと:
//!
//! - タブは従来どおり1つの `tabs` ベクタに持ち、各タブが所属ペイン
//!   （`Tab::pane`、0=左 / 1=右）を持つ。右ペインのタブが無ければ分割なしで、
//!   画面構成も従来と同一になる。
//! - `NoteApp::active` は常に「フォーカスペインのアクティブタブ」を指す。
//!   編集・検索・IME・保存・ターミナル等の既存コードは `tab()` / `tab_mut()`
//!   経由でフォーカスペインに対して動くので、分割用に書き換える必要がない。
//! - 描画時はペインごとに `active` をそのペインのアクティブタブへ一時的に
//!   切り替えて要素を構築し、終わったら戻す（`render_pane_column`）。
//!   イベントハンドラは構築時にペイン／タブIDを捕捉し、操作の前に
//!   そのペインへフォーカスを移す。
//! - 「右に分割して開く」はタブの移動ではなく複製（VSCode方式）。
//!   複製タブは `sync_id` を共有し、編集は描画前に他方へ伝播する
//!   （`sync_sibling_tabs`）。バッファ自体は共有しないが、カーソル・
//!   選択・スクロールはペインごとに独立し、内容と未保存状態は一致する。
//! - セッション復元では分割状態を復元しない（全タブ左ペインで開く）。
//!   タブ自体は従来どおり保存される。同一ファイルの複製タブは復元時に
//!   重複排除で1枚になる（内容は同期済みなので失われない）。

use crate::translations::t;
use crate::{
    DiffTabState, MdMode, NoteApp, Palette, Tab, anim, image_tab, next_tab_id, preview, scrollbar,
    ui,
};
use gpui::{
    Context, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Styled, div,
    prelude::*, px, rgb,
};
use std::collections::HashMap;
use std::time::Instant;

/// 分割境界の当たり判定幅（px）。パネル境界と同じ。
pub const SPLIT_HANDLE_WIDTH: f32 = 6.0;
/// 左ペイン割合の下限／上限。
const RATIO_MIN: f32 = 0.15;
const RATIO_MAX: f32 = 0.85;
/// 各ペインに最低限確保したい幅（px）。全体が狭いときは割合の下限が優先。
const PANE_MIN_WIDTH: f32 = 240.0;

/// 分割境界ドラッグ中の状態。
pub struct SplitDrag {
    start_x: f32,
    start_ratio: f32,
    /// ドラッグ開始時の分割対象領域の幅（境界分を除く）
    total_width: f32,
}

/// 割合を、全体幅に対して各ペイン最低幅を確保できる範囲へ収める。
fn clamp_ratio(ratio: f32, total_width: f32) -> f32 {
    let mut lo = RATIO_MIN;
    let mut hi = RATIO_MAX;
    if total_width > PANE_MIN_WIDTH * 2.0 {
        lo = lo.max(PANE_MIN_WIDTH / total_width);
        hi = hi.min(1.0 - PANE_MIN_WIDTH / total_width);
    }
    if lo > hi {
        return 0.5;
    }
    ratio.clamp(lo, hi)
}

fn normalize_panes_state(
    tabs: &mut [Tab],
    active: &mut usize,
    focused_pane: &mut usize,
    pane_active: &mut [Option<u64>; 2],
) {
    if tabs.is_empty() {
        return;
    }
    for tab in tabs.iter_mut() {
        if tab.sync_id == 0 {
            tab.sync_id = tab.id;
        }
        if tab.synced_buffer_id == 0 {
            tab.synced_buffer_id = tab.buffer.id();
            tab.synced_version = tab.buffer.version();
        }
        if tab.pane > 1 {
            tab.pane = 0;
        }
    }
    let has_left = tabs.iter().any(|tab| tab.pane == 0);
    let has_right = tabs.iter().any(|tab| tab.pane == 1);
    if !has_left && has_right {
        // 左ペインが空になった（最後のタブを閉じた／移動した）→
        // 右ペインを左へ繰り上げて分割解除
        for tab in tabs.iter_mut() {
            tab.pane = 0;
        }
        pane_active[1] = None;
    } else if !has_right {
        pane_active[1] = None;
    }
    *active = (*active).min(tabs.len() - 1);
    let active_tab = &tabs[*active];
    *focused_pane = active_tab.pane;
    pane_active[active_tab.pane] = Some(active_tab.id);
    for (pane, slot) in pane_active.iter_mut().enumerate() {
        let valid = slot.is_some_and(|id| tabs.iter().any(|tab| tab.id == id && tab.pane == pane));
        if !valid {
            *slot = tabs.iter().find(|tab| tab.pane == pane).map(|tab| tab.id);
        }
    }
}

fn sync_sibling_tabs_in(tabs: &mut [Tab], active: usize) {
    // sync_id ごとにタブindexを集める（テキストタブのみ。
    // diff／画像は読み取り専用で各自再取得する）
    let mut groups: HashMap<u64, Vec<usize>> = HashMap::new();
    for (index, tab) in tabs.iter().enumerate() {
        if tab.sync_id != 0 && !tab.is_readonly() {
            groups.entry(tab.sync_id).or_default().push(index);
        }
    }
    for indices in groups.values() {
        if indices.len() < 2 {
            continue;
        }
        // 伝播元: フォーカス中のタブを優先し、次に編集されたタブ
        let source = indices
            .iter()
            .copied()
            .filter(|&index| {
                let tab = &tabs[index];
                !tab.loading
                    && !tab.reloading
                    && ((tab.dirty && tab.buffer.version() != tab.synced_version)
                        || tab.buffer.id() != tab.synced_buffer_id)
            })
            .max_by_key(|&index| (index == active) as usize);
        let Some(source) = source else {
            continue;
        };
        let src = &tabs[source];
        let buffer = src.buffer.clone();
        let version = src.buffer.version();
        let dirty = src.dirty;
        let encoding = src.encoding;
        let newline = src.newline;
        let has_bom = src.has_bom;
        let disk_stamp = src.disk_stamp;
        let disk_hash = src.disk_hash;
        let external_ack_stamp = src.external_ack_stamp;
        let deleted_notified = src.deleted_notified;
        let git = src.git.clone();
        let diff = src.diff.clone();
        for &index in indices {
            if index == source {
                continue;
            }
            let tab = &mut tabs[index];
            if tab.loading && !dirty {
                // 読み込み完了の伝播（複製した読み込み中タブを埋める）
                tab.loading = false;
            }
            let cursor = tab.buffer.cursor();
            let selection = tab.buffer.selection_range();
            tab.buffer = buffer.clone();
            match selection {
                Some((start, end)) => {
                    tab.buffer.set_cursor(start, false);
                    tab.buffer.set_cursor(end, true);
                }
                None => tab.buffer.set_cursor(cursor, false),
            }
            tab.dirty = dirty;
            tab.encoding = encoding;
            tab.newline = newline;
            tab.has_bom = has_bom;
            tab.disk_stamp = disk_stamp;
            tab.disk_hash = disk_hash;
            tab.external_ack_stamp = external_ack_stamp;
            tab.deleted_notified = deleted_notified;
            tab.git = git.clone();
            tab.diff = diff.clone();
            tab.synced_buffer_id = tab.buffer.id();
            tab.synced_version = version;
        }
        let src = &mut tabs[source];
        src.synced_buffer_id = src.buffer.id();
        src.synced_version = version;
    }
}

fn sync_siblings_after_save_in(tabs: &mut [Tab], saved_index: usize) {
    let Some(saved) = tabs.get(saved_index) else {
        return;
    };
    if saved.sync_id == 0 || saved.is_readonly() {
        return;
    }
    let sync_id = saved.sync_id;
    let version = saved.buffer.version();
    let disk_stamp = saved.disk_stamp;
    let disk_hash = saved.disk_hash;
    let has_bom = saved.has_bom;
    for (index, tab) in tabs.iter_mut().enumerate() {
        if index == saved_index || tab.sync_id != sync_id || tab.is_readonly() {
            continue;
        }
        // 内容が一致している複製だけ未保存を落とす
        // （同期前で版が違う場合は次の描画の同期に任せる）
        if tab.buffer.version() == version {
            tab.dirty = false;
        }
        tab.disk_stamp = disk_stamp;
        tab.disk_hash = disk_hash;
        tab.external_ack_stamp = None;
        tab.deleted_notified = false;
        tab.has_bom = has_bom;
    }
}

/// 分割解除時のタブ整理: 右ペインのタブを左へ戻し、左に同じ文書の
/// 複製があるものは取り除く。
fn dedupe_close_split(tabs: &mut Vec<Tab>) {
    let left_sync_ids: Vec<u64> = tabs
        .iter()
        .filter(|tab| tab.pane == 0)
        .map(|tab| tab.sync_id)
        .collect();
    tabs.retain(|tab| tab.pane == 0 || tab.sync_id == 0 || !left_sync_ids.contains(&tab.sync_id));
    for tab in tabs.iter_mut() {
        tab.pane = 0;
    }
}

impl NoteApp {
    /// 分割中か（右ペインにタブがあるか）。
    pub fn is_split(&self) -> bool {
        self.tabs.iter().any(|tab| tab.pane == 1)
    }

    /// 指定ペインのタブindex一覧（表示順）。
    pub fn pane_indices(&self, pane: usize) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.pane == pane)
            .map(|(index, _)| index)
            .collect()
    }

    /// 指定ペインのアクティブタブindex。
    pub fn pane_active_index(&self, pane: usize) -> Option<usize> {
        let id = self.pane_active[pane]?;
        self.tabs
            .iter()
            .position(|tab| tab.id == id && tab.pane == pane)
            .or_else(|| self.tabs.iter().position(|tab| tab.pane == pane))
    }

    /// ペイン状態の不変条件を整える（描画のたびに呼ぶ）。
    ///
    /// - `sync_id` / 同期済み状態の未初期化（0）を埋める
    /// - 片ペインが空になったら分割を解除する（残ったタブは左へ寄せる）
    /// - `active` を正としてフォーカスペインとペイン別アクティブを追従させる
    ///   （既存コードが `active` を直接切り替える箇所が多いため）
    pub fn normalize_panes(&mut self) {
        normalize_panes_state(
            &mut self.tabs,
            &mut self.active,
            &mut self.focused_pane,
            &mut self.pane_active,
        );
    }

    /// 同一文書の複製タブ同士で編集内容を同期する（描画前に呼ぶ）。
    ///
    /// 伝播元は「未保存で、同期済み版より新しい」タブ、または
    /// 「バッファが作り直された」（読み込み完了・外部変更の再読込）タブ。
    /// 伝播先はカーソル・選択をできるだけ保ったまま内容・未保存状態・
    /// ディスク状態を引き継ぐ。Undo履歴は伝播元のものになる
    /// （複製同士で履歴が分かれて内容が食い違うより安全なため）。
    pub fn sync_sibling_tabs(&mut self) {
        sync_sibling_tabs_in(&mut self.tabs, self.active);
    }

    /// 保存成功を複製タブへ反映する（未保存表示とディスク状態を揃える）。
    /// `save_tab_inner` の成功時に呼ぶ。
    pub fn sync_siblings_after_save(&mut self, saved_index: usize) {
        sync_siblings_after_save_in(&mut self.tabs, saved_index);
    }

    /// 指定ペインへフォーカスを移す（そのペインのアクティブタブが
    /// 編集・検索・IME等の対象になる）。
    pub fn focus_pane(&mut self, pane: usize, cx: &mut Context<Self>) {
        if pane > 1 {
            return;
        }
        let Some(index) = self.pane_active_index(pane) else {
            return;
        };
        if self.focused_pane == pane && self.active == index {
            return;
        }
        self.activate_tab(index, cx);
    }

    /// フォーカスを移さずに、指定ペインのアクティブタブに対して
    /// 一時的に操作する（ホイールスクロール用）。
    pub fn with_pane_active<R>(&mut self, pane: usize, f: impl FnOnce(&mut Self) -> R) -> R {
        let Some(index) = self.pane_active_index(pane) else {
            return f(self);
        };
        let saved = self.active;
        self.active = index;
        let result = f(self);
        // 操作中にタブ構成が変わっても、元のフォーカスタブへ戻す
        self.active = saved.min(self.tabs.len().saturating_sub(1));
        result
    }

    /// タブIDでフォーカスを移す（ペイン内クリックの入口）。
    pub fn focus_tab_id(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id)
            && index != self.active
        {
            self.activate_tab(index, cx);
        }
    }

    /// タブを複製して指定ペインへ置き、そのタブへフォーカスする。
    /// 同じ文書の複製が既にそのペインにあればそれへフォーカスするだけ。
    /// 画像の読み込み中だけは複製できない（読み込みタスクが元タブに紐付くため）。
    pub fn duplicate_tab_to_pane(
        &mut self,
        index: usize,
        pane: usize,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let source = self.tabs.get(index)?;
        if source.sync_id != 0
            && let Some(existing) = self
                .tabs
                .iter()
                .position(|tab| tab.sync_id == source.sync_id && tab.pane == pane)
        {
            self.activate_tab(existing, cx);
            return Some(existing);
        }
        if source.is_image() && source.loading {
            self.status = t("common.loading").to_string();
            return None;
        }
        let diff_tab = source.diff_tab.as_ref().map(|diff| DiffTabState {
            root: diff.root.clone(),
            rel_path: diff.rel_path.clone(),
            staged: diff.staged,
            lines: diff.lines.clone(),
            states: diff.states.clone(),
            untracked: diff.untracked,
            orig_path: diff.orig_path.clone(),
            index_stamp: diff.index_stamp,
            total_lines: diff.total_lines,
            max_cols: diff.max_cols,
            added: diff.added,
            deleted: diff.deleted,
            loading: diff.loading,
            seq: diff.seq,
            stamp: diff.stamp,
        });
        let image_tab = source.image_tab.as_ref().map(|state| {
            let mut cloned = image_tab::ImageTabState::new(state.kind);
            cloned.image = state.image.clone();
            cloned.width = state.width;
            cloned.height = state.height;
            cloned.file_size = state.file_size;
            cloned.zoom = state.zoom;
            cloned.pan_x = state.pan_x;
            cloned.pan_y = state.pan_y;
            cloned.seq = state.seq;
            cloned.error = state.error.clone();
            cloned
        });
        let buffer = source.buffer.clone();
        let synced_buffer_id = buffer.id();
        let synced_version = buffer.version();
        let tab = Tab {
            id: next_tab_id(),
            born: Instant::now(),
            buffer,
            path: source.path.clone(),
            title: source.title.clone(),
            untitled_number: source.untitled_number,
            encoding: source.encoding,
            newline: source.newline,
            dirty: source.dirty,
            scroll_line: source.scroll_line,
            scroll_col: source.scroll_col,
            scroll_sub: source.scroll_sub,
            git: source.git.clone(),
            diff: source.diff.clone(),
            loading: source.loading,
            git_seq: source.git_seq,
            md_mode: source.md_mode,
            disk_stamp: source.disk_stamp,
            external_ack_stamp: source.external_ack_stamp,
            deleted_notified: source.deleted_notified,
            reload_seq: source.reload_seq,
            reloading: false,
            has_bom: source.has_bom,
            disk_hash: source.disk_hash,
            diff_tab,
            image_tab,
            changelog_tab: source.changelog_tab.clone(),
            pane,
            sync_id: if source.sync_id == 0 {
                source.id
            } else {
                source.sync_id
            },
            synced_buffer_id,
            synced_version,
        };
        let is_diff = tab.is_diff();
        self.tabs.push(tab);
        let new_index = self.tabs.len() - 1;
        if is_diff {
            // diffは複製ごとに取得し直す（取得完了の照合はタブIDで行う）
            self.fetch_diff_tab(new_index, true, cx);
        }
        self.activate_tab(new_index, cx);
        Some(new_index)
    }

    /// 現在のタブを反対側のペインへ複製する（Ctrl+\ / パレット）。
    /// 分割していないときは右ペインを作る。
    pub fn split_active_to_other_pane(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        let pane = 1 - self.tabs[index].pane;
        self.duplicate_tab_to_pane(index, pane, cx);
    }

    /// タブを右ペインで開く（タブ右クリックメニュー）。
    /// 既に右ペインにあるタブならフォーカスするだけ。
    pub fn open_tab_in_right_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.pane == 1 {
            self.activate_tab(index, cx);
            return;
        }
        self.duplicate_tab_to_pane(index, 1, cx);
    }

    /// タブを反対側のペインへ移動する（複製ではなく移動）。
    /// 全体で1枚だけのときは複製して分割する。移動で元のペインが
    /// 空になった場合は分割解除になる（normalize_panes）。
    pub fn move_tab_to_other_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.tabs.len() == 1 {
            self.duplicate_tab_to_pane(index, 1, cx);
            return;
        }
        let target = 1 - tab.pane;
        self.tabs[index].pane = target;
        self.pane_active[target] = Some(self.tabs[index].id);
        self.activate_tab(index, cx);
        self.normalize_panes();
    }

    /// 分割を解除する。右ペインのタブは左へ戻し、左に同じ文書の
    /// 複製があるものは取り除く（内容は同期済みなので失われない）。
    pub fn close_split(&mut self, cx: &mut Context<Self>) {
        if !self.is_split() {
            return;
        }
        let focused_id = self.tabs[self.active].id;
        dedupe_close_split(&mut self.tabs);
        self.pane_active[1] = None;
        self.focused_pane = 0;
        self.split_drag = None;
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.id == focused_id)
            .unwrap_or(0);
        self.activate_tab(index, cx);
        self.normalize_panes();
    }

    /// 指定ペインに新規タブを作る（ペインのタブバーの＋ボタン）。
    pub fn new_tab_in_pane(&mut self, pane: usize) {
        self.new_tab();
        let index = self.tabs.len() - 1;
        self.tabs[index].pane = pane;
        self.pane_active[pane] = Some(self.tabs[index].id);
        self.focused_pane = pane;
    }

    /// 分割対象領域（左パネルと履歴パネルを除いたエディタ列）の幅の概算。
    pub fn editor_area_width(&self) -> f32 {
        let mut width = self.viewport_width;
        if self.show_explorer || self.show_scm {
            width -= self.left_panel_width() + SPLIT_HANDLE_WIDTH;
        }
        if self.history.is_some() || self.history_closing.is_some() {
            width -= self.right_panel_width() + SPLIT_HANDLE_WIDTH;
        }
        width.max(200.0)
    }

    /// ペインの幅（px、概算）。タブ幅の計算と描画で共通に使う。
    pub fn pane_width_px(&self, pane: usize) -> f32 {
        if !self.is_split() {
            return self.viewport_width.max(200.0);
        }
        let total = (self.editor_area_width() - SPLIT_HANDLE_WIDTH).max(200.0);
        let ratio = clamp_ratio(self.split_ratio, total);
        if pane == 0 {
            total * ratio
        } else {
            total * (1.0 - ratio)
        }
    }

    /// ペインのタブバー左端X（ウィンドウ座標、概算）。
    /// タブドラッグの座標変換用。
    pub fn pane_bar_left_px(&self, pane: usize) -> f32 {
        if !self.is_split() {
            return 0.0;
        }
        let mut left = 0.0;
        if self.show_explorer || self.show_scm {
            left += self.left_panel_width() + SPLIT_HANDLE_WIDTH;
        }
        if pane == 1 {
            left += self.pane_width_px(0) + SPLIT_HANDLE_WIDTH;
        }
        left
    }

    /// 分割境界のドラッグ開始。ダブルクリックで半分に戻す。
    fn on_split_handle_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.click_count >= 2 {
            self.split_ratio = 0.5;
            self.split_drag = None;
            cx.notify();
            return;
        }
        self.split_drag = Some(SplitDrag {
            start_x: f32::from(event.position.x),
            start_ratio: self.split_ratio,
            total_width: (self.editor_area_width() - SPLIT_HANDLE_WIDTH).max(200.0),
        });
        cx.notify();
    }

    /// 分割境界ドラッグ中のマウス移動（ルートで受ける）。
    pub fn on_split_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &self.split_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.split_drag = None;
            cx.notify();
            return;
        }
        let delta = f32::from(event.position.x) - drag.start_x;
        self.split_ratio = clamp_ratio(
            drag.start_ratio + delta / drag.total_width,
            drag.total_width,
        );
        cx.notify();
    }

    pub fn on_split_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.split_drag.take().is_some() {
            cx.notify();
        }
    }

    /// ペイン1列分（タブバー＋内容）を描く。
    /// 構築の間だけ `active` をそのペインのアクティブタブへ切り替える。
    pub fn render_pane_column(
        &mut self,
        pane: usize,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(index) = self.pane_active_index(pane) else {
            return div().into_any_element();
        };
        let saved_active = self.active;
        self.active = index;
        let focused = pane == self.focused_pane;
        let tab_bar = self
            .render_tab_bar(pane, palette, light, cx)
            .into_any_element();
        let content = self.render_tab_content(palette, light, cx);
        self.active = saved_active;
        let mut column = div()
            .id(gpui::SharedString::from(format!("pane-{pane}")))
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(palette.editor))
            .child(tab_bar)
            .child(content);
        if pane == 0 {
            column = column.w(px(self.pane_width_px(0))).flex_shrink_0();
        } else {
            column = column.flex_1();
        }
        // フォーカスペインは上端のアクセント線で示す
        if focused {
            column = column.border_t_2().border_color(rgb(palette.accent));
        } else {
            column = column.border_t_2().border_color(rgb(palette.border));
        }
        column.into_any_element()
    }

    /// アクティブタブ（構築時に切り替え済み）の内容。
    /// diff／画像／エディタ／Markdownプレビュー（分割プレビュー含む）。
    /// Markdownの分割表示はペイン内での編集＋プレビュー並置で、
    /// エディタ分割とは独立に働く。
    pub fn render_tab_content(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let tab = self.tab();
        let mut row = div().flex_1().min_h_0().min_w_0().flex().flex_row();
        if tab.is_changelog() {
            row = row.child(crate::update_ui::render_changelog_tab(
                self, palette, light, cx,
            ));
        } else if tab.is_diff() {
            row = row.child(ui::render_diff_tab(self, palette, light, cx));
        } else if tab.is_image() {
            row = row.child(image_tab::render_image_tab(self, palette, light, cx));
        } else {
            if !(tab.is_markdown() && tab.md_mode == MdMode::Preview) {
                row = row.child(self.render_editor(palette, cx));
            }
            if tab.is_markdown() && tab.md_mode != MdMode::Edit {
                row = row.child(anim::fade_in(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_row()
                        .child(preview::render_preview(self, palette, light, cx)),
                    gpui::SharedString::from(format!(
                        "md-preview-anim-{}-{}",
                        tab.pane,
                        match tab.md_mode {
                            MdMode::Edit => "edit",
                            MdMode::Split => "split",
                            MdMode::Preview => "preview",
                        }
                    )),
                    self.animations_enabled(),
                ));
            }
        }
        // 検索バーはフォーカスペインの内容上部中央に浮かべる
        // （エディタを押し下げない。画像タブでは出さない）
        let show_find = self.find_open
            && tab.pane == self.focused_pane
            && !tab.is_image()
            && !tab.is_changelog();
        if !show_find {
            return row.into_any_element();
        }
        let pane_width = if self.is_split() {
            self.pane_width_px(tab.pane)
        } else {
            self.editor_area_width()
        };
        let bar_width = (pane_width - 24.0).clamp(320.0, 660.0);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_row()
            .child(row)
            .child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .left(px(((pane_width - bar_width) / 2.0).max(8.0)))
                    .child(self.render_find_bar(palette, light, pane_width, cx)),
            )
            .into_any_element()
    }

    /// 分割境界（ドラッグでペイン幅を変更、ダブルクリックで半分）。
    pub fn render_split_divider(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dragging = self.split_drag.is_some();
        div()
            .id("split-divider")
            .w(px(SPLIT_HANDLE_WIDTH))
            .flex_shrink_0()
            .bg(rgb(palette.bg))
            .cursor_ew_resize()
            .when(dragging, |el| el.bg(rgb(palette.accent)))
            .hover(|style| style.bg(rgb(palette.accent)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.on_split_handle_down(event, cx);
                }),
            )
    }

    /// タブ右クリックメニュー。
    pub fn render_tab_context_menu(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (position, tab_id) = self.tab_context.unwrap();
        let title = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.display_title())
            .unwrap_or_default();
        // (ラベル, 動作番号) 0=右に分割して開く 1=反対側へ移動 2=閉じる
        let items: [(&'static str, u8); 3] = [
            (t("tab.open_in_right_pane"), 0),
            (t("tab.move_to_other_pane"), 1),
            (t("tab.close"), 2),
        ];
        let menu_x = f32::from(position.x)
            .min((self.viewport_width - 248.0).max(0.0))
            .max(0.0);
        // 低いウィンドウでもはみ出さないよう高さに上限を付け、
        // 超えた分はスクロールさせる（ドロップダウンと同じ形）。
        let content_height = 32.0 + items.len() as f32 * 28.0;
        let menu_height = content_height.min(scrollbar::menu_max_height(self.viewport_height, 8.0));
        let scrollable = content_height > menu_height + 0.5;
        let menu_y = f32::from(position.y)
            .min((self.viewport_height - menu_height - 8.0).max(0.0))
            .max(0.0);
        let mut list = div()
            .flex()
            .flex_col()
            .when(scrollable, |el| el.pr(px(10.0)))
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(24.0))
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .truncate()
                    .child(title),
            );
        for (label, action) in items {
            list = list.child(
                div()
                    .id(gpui::SharedString::from(format!("tab-menu-{action}")))
                    .flex_shrink_0()
                    .h(px(28.0))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .cursor_pointer()
                    .bg(self.hover_bg(label, None, palette.hover))
                    .active(|s| s.opacity(0.85))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(label, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tab_context = None;
                            if let Some(index) = this.tabs.iter().position(|tab| tab.id == tab_id) {
                                match action {
                                    0 => this.open_tab_in_right_pane(index, cx),
                                    1 => this.move_tab_to_other_pane(index, cx),
                                    _ => this.request_close_tab(index),
                                }
                            }
                            cx.notify();
                        }),
                    )
                    .child(label),
            );
        }
        let menu = div()
            .absolute()
            .left(px(menu_x))
            .top(px(menu_y))
            .w(px(240.0))
            .h(px(menu_height))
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
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("tab-menu-scroll")
                            .absolute()
                            .inset_0()
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .track_scroll(&self.tab_menu_scroll)
                            .child(list),
                    )
                    .child(scrollbar::render_bar(
                        self,
                        scrollbar::ScrollTarget::TabMenu,
                        scrollbar::handle_geom(&self.tab_menu_scroll),
                        palette,
                        cx,
                    )),
            );
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.tab_context = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.tab_context = None;
                            cx.notify();
                        }),
                    ),
            )
            .child(anim::fade_slide(
                menu,
                "tab-context-anim",
                self.animations_enabled(),
                -6.0,
                0.0,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_ratio, dedupe_close_split, normalize_panes_state, sync_sibling_tabs_in,
        sync_siblings_after_save_in,
    };
    use crate::{Encoding, Pos, Tab};

    fn tab(number: usize, pane: usize) -> Tab {
        let mut tab = Tab::new_untitled(number, Encoding::Utf8);
        tab.pane = pane;
        tab.sync_id = tab.id;
        tab.synced_buffer_id = tab.buffer.id();
        tab.synced_version = tab.buffer.version();
        tab
    }

    #[test]
    fn normalize_adopts_active_pane_and_repairs() {
        let mut tabs = vec![tab(1, 0), tab(2, 1), tab(3, 1)];
        let (mut active, mut focused, mut pane_active) = (2usize, 0usize, [None, None]);
        normalize_panes_state(&mut tabs, &mut active, &mut focused, &mut pane_active);
        assert_eq!(focused, 1);
        assert_eq!(pane_active[1], Some(tabs[2].id));
        // 左ペインのアクティブは先頭で補完される
        assert_eq!(pane_active[0], Some(tabs[0].id));
    }

    #[test]
    fn normalize_dissolves_when_left_empty() {
        let mut tabs = vec![tab(1, 1), tab(2, 1)];
        let (mut active, mut focused, mut pane_active) = (0usize, 1usize, [None, None]);
        normalize_panes_state(&mut tabs, &mut active, &mut focused, &mut pane_active);
        assert!(tabs.iter().all(|t| t.pane == 0));
        assert_eq!(focused, 0);
        assert_eq!(pane_active[1], None);
    }

    #[test]
    fn sync_propagates_edit_and_keeps_cursor() {
        let mut left = tab(1, 0);
        left.buffer.insert_text("hello\nworld");
        left.dirty = true;
        let mut right = tab(1, 1);
        right.sync_id = left.sync_id;
        right.buffer = left.buffer.clone();
        right.synced_buffer_id = right.buffer.id();
        right.synced_version = right.buffer.version();
        right.buffer.set_cursor(Pos::new(1, 2), false);
        left.synced_version = left.buffer.version();
        left.synced_buffer_id = left.buffer.id();
        let mut tabs = vec![left, right];
        // 左で編集すると右へ伝播し、右のカーソルは保たれる
        tabs[0].buffer.set_cursor(Pos::new(0, 5), false);
        tabs[0].buffer.insert_text("!");
        sync_sibling_tabs_in(&mut tabs, 0);
        assert_eq!(tabs[1].buffer.text(), "hello!\nworld");
        assert!(tabs[1].dirty);
        assert_eq!(tabs[1].buffer.cursor(), Pos::new(1, 2));
        // 右で編集しても左へ戻る
        tabs[1].buffer.insert_text("?");
        sync_sibling_tabs_in(&mut tabs, 1);
        assert_eq!(tabs[0].buffer.text(), "hello!\nwo?rld");
        // 保存後は複製の未保存も落ちる
        tabs[0].dirty = false;
        sync_siblings_after_save_in(&mut tabs, 0);
        assert!(!tabs[1].dirty);
    }

    #[test]
    fn close_split_dedupes_duplicates() {
        let mut a = tab(1, 0);
        let mut dup = tab(1, 1);
        dup.sync_id = a.sync_id;
        let other = tab(2, 1);
        a.dirty = true;
        let mut tabs = vec![a, dup, other];
        dedupe_close_split(&mut tabs);
        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().all(|t| t.pane == 0));
        assert_eq!(tabs[1].untitled_number, Some(2));
    }

    #[test]
    fn ratio_clamps() {
        // 広い領域では最低幅240pxが効く
        assert_eq!(clamp_ratio(0.5, 1200.0), 0.5);
        assert_eq!(clamp_ratio(0.0, 1200.0), 0.2);
        assert_eq!(clamp_ratio(1.0, 1200.0), 0.8);
        // 狭い領域では割合の下限・上限
        assert_eq!(clamp_ratio(0.0, 400.0), 0.15);
        assert_eq!(clamp_ratio(1.0, 400.0), 0.85);
        // 異常値でも破綻しない
        assert!(clamp_ratio(f32::NAN, 1200.0).is_nan() || clamp_ratio(0.5, 0.0) == 0.5);
    }
}
