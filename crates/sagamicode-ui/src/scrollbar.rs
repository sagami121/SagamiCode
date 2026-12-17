//! スクロールバーUI（トラック＋つまみ、オーバーレイ表示）。
//!
//! GPUIの `overflow_y_scroll` はスクロールバー自体を描かないので、
//! スクロール領域の上に absolute 配置で重ねる。レイアウトは押し広げない。
//!
//! - `ScrollHandle` がある場所は `bounds()` / `max_offset()` / `offset()`
//!   からつまみを計算し、ドラッグでは `set_offset()` で動かす。
//! - エディタは自前スクロール（`tab.scroll_line` / `tab.scroll_col`）
//!   なので、行数・列数と可視範囲からジオメトリを作って渡す。
//! - ドラッグ状態は `NoteApp::scrollbar_drag` に保持し、マウス移動・
//!   離しはルート（main.rs の render）で受ける。パネル幅ドラッグと同じ形。

use crate::{NoteApp, Palette};
use gpui::{
    Context, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Point,
    ScrollHandle, Styled, div, point, prelude::*, px,
};

/// スクロールバーの当たり判定幅（px）。つまみはこの中で細く描く。
const TRACK_WIDTH: f32 = 12.0;
/// 通常時のつまみの太さ（px）。
const THUMB_WIDTH: f32 = 6.0;
/// ホバー／ドラッグ時のつまみの太さ（px）。
const THUMB_WIDTH_HOVER: f32 = 10.0;
/// つまみの最小長（px）。巨大なドキュメントでも掴めるようにする。
const THUMB_MIN_LEN: f32 = 28.0;
/// トラック両端・端からの余白（px）。
const INSET: f32 = 2.0;

/// どのスクロールバーを掴んでいるか。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScrollTarget {
    EditorVertical,
    EditorHorizontal,
    MdPreview,
    Explorer,
    Scm,
    History,
    Settings,
    CommitPreview,
    Terminal,
    /// メニューバーのドロップダウン（ファイル／編集／表示／GitHub）
    Menu,
    /// タブ右クリックメニュー
    TabMenu,
    /// エクスプローラー右クリックメニュー
    ExplorerMenu,
}

impl ScrollTarget {
    fn id(self) -> &'static str {
        match self {
            ScrollTarget::EditorVertical => "scrollbar-editor-v",
            ScrollTarget::EditorHorizontal => "scrollbar-editor-h",
            ScrollTarget::MdPreview => "scrollbar-md-preview",
            ScrollTarget::Explorer => "scrollbar-explorer",
            ScrollTarget::Scm => "scrollbar-scm",
            ScrollTarget::History => "scrollbar-history",
            ScrollTarget::Settings => "scrollbar-settings",
            ScrollTarget::CommitPreview => "scrollbar-commit-preview",
            ScrollTarget::Terminal => "scrollbar-terminal",
            ScrollTarget::Menu => "scrollbar-menu",
            ScrollTarget::TabMenu => "scrollbar-tab-menu",
            ScrollTarget::ExplorerMenu => "scrollbar-explorer-menu",
        }
    }

    fn horizontal(self) -> bool {
        self == ScrollTarget::EditorHorizontal
    }
}

/// スクロールバーのジオメトリ（描画とドラッグ計算で共通）。
///
/// `track_start` / `track_len` はウィンドウ座標（px）でのトラック位置、
/// `thumb_pos` はトラック先頭からのつまみ位置、`max_scroll` は
/// スクロール量の最大値（ScrollHandle系はpx、エディタは行数／列数）。
/// `inset_*` は親（relativeなラッパー）からの absolute 配置用。
#[derive(Clone, Copy)]
pub struct BarGeom {
    pub track_start: f32,
    pub track_len: f32,
    pub thumb_pos: f32,
    pub thumb_len: f32,
    pub max_scroll: f32,
    pub inset_start: f32,
    pub inset_end: f32,
    pub inset_cross: f32,
}

impl BarGeom {
    /// 内容量・可視量・現在位置からつまみを計算する。
    /// スクロール不要（内容が収まる）なら `None`（非表示）。
    // 描画・計算に必要な値が多く、構造体にまとめるより引数の方が読みやすいため許容する。
    #[allow(clippy::too_many_arguments)]
    pub fn from_content(
        track_start: f32,
        track_len: f32,
        inset_start: f32,
        inset_end: f32,
        content: f32,
        visible: f32,
        position: f32,
        max_scroll: f32,
    ) -> Option<Self> {
        if !track_len.is_finite()
            || !content.is_finite()
            || !visible.is_finite()
            || !position.is_finite()
            || !max_scroll.is_finite()
            || track_len <= 0.0
            || content <= visible
            || visible <= 0.0
            || max_scroll <= 0.0
        {
            return None;
        }
        let thumb_len =
            (track_len * visible / content).clamp(THUMB_MIN_LEN.min(track_len), track_len);
        let fraction = (position / max_scroll).clamp(0.0, 1.0);
        Some(Self {
            track_start,
            track_len,
            thumb_pos: fraction * (track_len - thumb_len),
            thumb_len,
            max_scroll,
            inset_start,
            inset_end,
            inset_cross: INSET,
        })
    }
}

/// `ScrollHandle`（縦スクロール）からジオメトリを作る。
/// 初回描画時はまだ bounds が確定していない（0）ので `None` になり、
/// 次の再描画（カーソル点滅等）で現れる。
pub fn handle_geom(handle: &ScrollHandle) -> Option<BarGeom> {
    let bounds = handle.bounds();
    let max_offset = f32::from(handle.max_offset().height);
    let viewport = f32::from(bounds.size.height);
    if viewport <= 0.0 || max_offset <= 0.5 {
        return None;
    }
    BarGeom::from_content(
        f32::from(bounds.origin.y) + INSET,
        viewport - INSET * 2.0,
        INSET,
        INSET,
        viewport + max_offset,
        viewport,
        -f32::from(handle.offset().y),
        max_offset,
    )
}

/// ドラッグ中の状態。掴んだ時点のトラック形状を保持するので、
/// ドラッグ中にレイアウトが少し変わってもつまみが飛ばない。
pub struct ScrollbarDrag {
    target: ScrollTarget,
    geom: BarGeom,
    /// つまみ先頭から掴んだ位置までの距離（px、軸方向）
    grab_offset: f32,
}

/// Palette色（0xRRGGBB）にアルファを付けた色。
fn alpha(color: u32, alpha: u32) -> gpui::Rgba {
    gpui::rgba((color << 8) | alpha)
}

/// スクロールバー1本を描く。`geom` が `None` なら何も描かない
/// （スクロール不要なときは非表示）。
/// 親は relative で、スクロール領域と同じ大きさであること。
pub fn render_bar(
    app: &NoteApp,
    target: ScrollTarget,
    geom: Option<BarGeom>,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let Some(geom) = geom else {
        return div().into_any_element();
    };
    // 代替画面ではターミナルのスクロールバーを出さない
    // （呼び出し側が geom を渡してもここで遮断する）
    if target == ScrollTarget::Terminal && app.terminal.active_is_alt_screen() {
        return div().into_any_element();
    }
    let horizontal = target.horizontal();
    // 構築時のアクティブタブのペイン（分割描画ではペインごとに切り替わる）
    let pane = app.tab().pane;
    let dragging = app
        .scrollbar_drag
        .as_ref()
        .is_some_and(|drag| drag.target == target);
    let group = target.id().to_string();
    let thumb_color = if dragging {
        alpha(palette.accent, 0xb3)
    } else {
        alpha(palette.muted, 0x59)
    };
    let thumb_hover_color = alpha(palette.muted, 0x8c);
    let track_hover_color = alpha(palette.border, 0x40);
    let thumb_width = if dragging {
        THUMB_WIDTH_HOVER
    } else {
        THUMB_WIDTH
    };

    let thumb = if horizontal {
        div()
            .absolute()
            .left(px(geom.thumb_pos))
            .bottom(px(1.0))
            .w(px(geom.thumb_len))
            .h(px(thumb_width))
            .rounded_full()
            .bg(thumb_color)
            .group_hover(group.clone(), |s| {
                s.h(px(THUMB_WIDTH_HOVER)).bg(thumb_hover_color)
            })
    } else {
        div()
            .absolute()
            .top(px(geom.thumb_pos))
            .right(px(1.0))
            .w(px(thumb_width))
            .h(px(geom.thumb_len))
            .rounded_full()
            .bg(thumb_color)
            .group_hover(group.clone(), |s| {
                s.w(px(THUMB_WIDTH_HOVER)).bg(thumb_hover_color)
            })
    };

    let track = div()
        .id(gpui::SharedString::from(format!("{}-{pane}", target.id())))
        .group(group)
        .absolute()
        .cursor_default()
        .when(dragging, |el| el.bg(track_hover_color))
        .hover(|s| s.bg(track_hover_color))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                // 下のエディタ／行／リンク等にクリックを渡さない
                cx.stop_propagation();
                if matches!(
                    target,
                    ScrollTarget::EditorVertical
                        | ScrollTarget::EditorHorizontal
                        | ScrollTarget::MdPreview
                ) {
                    this.focus_pane(pane, cx);
                }
                this.begin_scrollbar_drag(target, geom, event, cx);
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                // 本来はルートで受けるが、オーバーレイ内でも確実に終わらせる
                this.end_scrollbar_drag(cx);
            }),
        )
        .child(thumb);

    if horizontal {
        track
            .left(px(geom.inset_start))
            .right(px(geom.inset_end))
            .bottom(px(geom.inset_cross))
            .h(px(TRACK_WIDTH))
            .into_any_element()
    } else {
        track
            .top(px(geom.inset_start))
            .bottom(px(geom.inset_end))
            .right(px(geom.inset_cross))
            .w(px(TRACK_WIDTH))
            .into_any_element()
    }
}

impl NoteApp {
    /// 対象の `ScrollHandle`（エディタ系は自前スクロールなので `None`）。
    fn scroll_handle(&self, target: ScrollTarget) -> Option<ScrollHandle> {
        match target {
            ScrollTarget::EditorVertical
            | ScrollTarget::EditorHorizontal
            | ScrollTarget::Terminal => None,
            ScrollTarget::MdPreview => Some(self.md_scroll[self.focused_pane].clone()),
            ScrollTarget::Explorer => Some(self.explorer.scroll.clone()),
            ScrollTarget::Scm => Some(self.scm_scroll.clone()),
            ScrollTarget::History => Some(self.history_scroll.clone()),
            ScrollTarget::Settings => Some(self.settings_scroll.clone()),
            ScrollTarget::CommitPreview => Some(self.commit_preview_scroll.clone()),
            ScrollTarget::Menu => Some(self.menu_scroll.clone()),
            ScrollTarget::TabMenu => Some(self.tab_menu_scroll.clone()),
            ScrollTarget::ExplorerMenu => Some(self.explorer.context_scroll.clone()),
        }
    }

    /// つまみを掴む／トラックをクリックしてジャンプする。
    /// トラッククリック時はつまみの中心がクリック位置に来るよう移動し、
    /// そのままドラッグを続けられるようにする。
    pub fn begin_scrollbar_drag(
        &mut self,
        target: ScrollTarget,
        geom: BarGeom,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        // 代替画面ではドラッグ自体を開始しない（主画面の
        // スクロールバックを代替画面表示中に動かさない）
        if target == ScrollTarget::Terminal && self.terminal.active_is_alt_screen() {
            return;
        }
        let pointer = if target.horizontal() {
            f32::from(event.position.x)
        } else {
            f32::from(event.position.y)
        };
        let thumb_start = geom.track_start + geom.thumb_pos;
        let grab_offset = if (thumb_start..=thumb_start + geom.thumb_len).contains(&pointer) {
            pointer - thumb_start
        } else {
            geom.thumb_len / 2.0
        };
        self.scrollbar_drag = Some(ScrollbarDrag {
            target,
            geom,
            grab_offset,
        });
        self.apply_scrollbar_drag(event.position);
        cx.notify();
    }

    /// ドラッグ中のマウス移動（ルートで受けるので、ポインタが
    /// トラックやパネルの外へ出ても追従する）。
    pub fn on_scrollbar_drag_move(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        if self.scrollbar_drag.is_none() {
            return;
        }
        // ドラッグ中に代替画面へ入ったらドラッグを打ち切る
        if self
            .scrollbar_drag
            .as_ref()
            .is_some_and(|drag| drag.target == ScrollTarget::Terminal)
            && self.terminal.active_is_alt_screen()
        {
            self.end_scrollbar_drag(cx);
            return;
        }
        // ウィンドウ外でボタンを離した場合も、次にポインタが戻った時点で確定する
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_scrollbar_drag(cx);
            return;
        }
        self.apply_scrollbar_drag(event.position);
        cx.notify();
    }

    pub fn end_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.scrollbar_drag.take().is_some() {
            cx.notify();
        }
    }

    /// 現在のポインタ位置からスクロール量を求めて反映する。
    fn apply_scrollbar_drag(&mut self, position: Point<gpui::Pixels>) {
        let Some(drag) = &self.scrollbar_drag else {
            return;
        };
        let (target, geom, grab_offset) = (drag.target, drag.geom, drag.grab_offset);
        let pointer = if target.horizontal() {
            f32::from(position.x)
        } else {
            f32::from(position.y)
        };
        if !pointer.is_finite() || !grab_offset.is_finite() {
            return;
        }
        let travel = (geom.track_len - geom.thumb_len).max(1.0);
        let fraction = ((pointer - grab_offset - geom.track_start) / travel).clamp(0.0, 1.0);
        let value = fraction * geom.max_scroll;
        match target {
            ScrollTarget::EditorVertical => {
                if self.wrap_enabled() {
                    // つまみ位置は視覚行番号
                    self.scroll_to_visual_index(value.round() as usize);
                } else {
                    let tab = self.tab_mut();
                    tab.scroll_line = value.round() as usize;
                    tab.scroll_sub = 0;
                }
            }
            ScrollTarget::EditorHorizontal => {
                self.tab_mut().scroll_col = value.round() as usize;
            }
            ScrollTarget::Terminal => {
                if self.terminal.active_is_alt_screen() {
                    return;
                }
                // valueは表示開始行（0=最古）。遡り量へ変換する
                let index = self.terminal.active;
                if let Some(session) = self.terminal.sessions.get_mut(index) {
                    session.scroll_offset =
                        (geom.max_scroll - value.round()).clamp(0.0, geom.max_scroll) as usize;
                }
            }
            _ => {
                if let Some(handle) = self.scroll_handle(target) {
                    // 横方向のオフセットはそのまま（縦バーしかない）
                    let x = handle.offset().x;
                    handle.set_offset(point(x, px(-value)));
                }
            }
        }
    }
}

/// ドロップダウンメニューの最大高さ（px）。
///
/// ウィンドウ下端からはみ出さない範囲（上端 `top` から下余白8pxまで）と
/// ウィンドウ高さの90%の小さい方。極端に低いウィンドウでも
/// 数項目は見えるよう下限を設ける（その場合は下端に寄せる側で調整する）。
pub fn menu_max_height(viewport_height: f32, top: f32) -> f32 {
    if !viewport_height.is_finite() || viewport_height <= 0.0 {
        return 48.0;
    }
    let available = viewport_height - top.max(0.0) - 8.0;
    available.min(viewport_height * 0.9).max(48.0)
}

#[cfg(test)]
mod tests {
    use super::menu_max_height;

    #[test]
    fn menu_max_height_fits_viewport() {
        // 通常のウィンドウ: 高さの90%が上限（表示メニューはここでスクロール）
        assert_eq!(menu_max_height(700.0, 34.0), 630.0);
        // 低いウィンドウ: 下端までの残りが上限
        assert_eq!(menu_max_height(300.0, 34.0), 258.0);
        // メニューが下の方で開く場合も下端を超えない
        assert_eq!(menu_max_height(700.0, 600.0), 92.0);
        // 極端な値でも潰れない
        assert_eq!(menu_max_height(100.0, 34.0), 58.0);
        assert_eq!(menu_max_height(0.0, 34.0), 48.0);
        assert_eq!(menu_max_height(f32::NAN, 34.0), 48.0);
    }
}
