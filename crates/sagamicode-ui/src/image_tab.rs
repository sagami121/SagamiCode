//! 画像プレビュータブ（読み取り専用）。
//!
//! 画像拡張子のファイルは、テキストとして開かずこのタブで表示する。
//! 許可条件は「画像拡張子＋マジックバイト一致」で、どちらか欠ければ
//! 従来どおりバイナリとして拒否する（中身がテキストの `.png` 等を
//! 編集可能タブで開いて壊す経路を作らない）。
//!
//! 読み込み・デコード検証・縮小はすべてバックグラウンドで行い、
//! UIスレッドでは表示サイズの計算だけをする。アニメーションGIFは
//! 先頭フレームだけをPNG化して静止表示する（GPUIにGIFをそのまま
//! 渡すと全フレームをデコードしてメモリを食うため）。

use crate::preview;
use crate::tooltip;
use crate::translations::{t, tf};
use crate::{FocusTarget, NoteApp, Palette, content_hash, file_stamp, icon};
use gpui::{
    Bounds, Context, Image, ImageFormat, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, ParentElement, Pixels, ScrollDelta, ScrollWheelEvent, Styled, canvas, div, img,
    point, prelude::*, px, rgb, size,
};
use std::cell::Cell;
use std::io::Cursor;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// 画像ファイルのサイズ上限（テキストと同じ64MiB）。
const MAX_IMAGE_BYTES: u64 = crate::MAX_OPEN_BYTES;
/// デコードを許す総画素数の上限（展開爆弾・OOM防止）。
/// 8000万画素 ≒ RGBAで320MBが一時的に必要になるため、これ以上は拒否する。
const MAX_IMAGE_PIXELS: u64 = 80_000_000;
/// 1辺の上限（画素数上限と併せて異常な寸法を弾く）。
const MAX_IMAGE_EDGE: u32 = 32_768;
/// 表示用テクスチャの上限。超える画像はこの範囲へ縮小してから渡す
/// （原寸の寸法表示・ズーム率は元の寸法基準のまま）。
const MAX_TEXTURE_EDGE: u32 = 4096;
const MAX_TEXTURE_PIXELS: u64 = 16_777_216;
/// ズーム率の範囲（1.0 = 100%）。
const MIN_ZOOM: f32 = 0.01;
const MAX_ZOOM: f32 = 32.0;

/// 対応する画像形式（拡張子で決まる）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Svg,
    Ico,
}

impl ImageKind {
    /// 情報表示用の形式名。
    pub fn label(self) -> &'static str {
        match self {
            ImageKind::Png => "PNG",
            ImageKind::Jpeg => "JPEG",
            ImageKind::Gif => "GIF",
            ImageKind::Webp => "WebP",
            ImageKind::Bmp => "BMP",
            ImageKind::Svg => "SVG",
            ImageKind::Ico => "ICO",
        }
    }

    fn gpui_format(self) -> Option<ImageFormat> {
        match self {
            ImageKind::Png => Some(ImageFormat::Png),
            ImageKind::Jpeg => Some(ImageFormat::Jpeg),
            ImageKind::Gif => Some(ImageFormat::Gif),
            ImageKind::Webp => Some(ImageFormat::Webp),
            ImageKind::Bmp => Some(ImageFormat::Bmp),
            // SVGはresvgでPNG化、ICOはデコードしてPNG化する
            ImageKind::Svg | ImageKind::Ico => None,
        }
    }

    fn decoder_format(self) -> Option<image::ImageFormat> {
        match self {
            ImageKind::Png => Some(image::ImageFormat::Png),
            ImageKind::Jpeg => Some(image::ImageFormat::Jpeg),
            ImageKind::Gif => Some(image::ImageFormat::Gif),
            ImageKind::Webp => Some(image::ImageFormat::WebP),
            ImageKind::Bmp => Some(image::ImageFormat::Bmp),
            ImageKind::Ico => Some(image::ImageFormat::Ico),
            ImageKind::Svg => None,
        }
    }
}

/// パスの拡張子から画像形式を決める。画像拡張子でなければ None。
pub fn kind_for_path(path: &Path) -> Option<ImageKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageKind::Png),
        "jpg" | "jpeg" => Some(ImageKind::Jpeg),
        "gif" => Some(ImageKind::Gif),
        "webp" => Some(ImageKind::Webp),
        "bmp" => Some(ImageKind::Bmp),
        "svg" => Some(ImageKind::Svg),
        "ico" => Some(ImageKind::Ico),
        _ => None,
    }
}

/// 先頭バイトが形式のマジックバイトと一致するか。
/// 拡張子だけを信じないための確認で、不一致は開かない。
pub fn magic_matches(kind: ImageKind, bytes: &[u8]) -> bool {
    match kind {
        ImageKind::Png => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
        ImageKind::Jpeg => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        ImageKind::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        ImageKind::Webp => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        ImageKind::Bmp => bytes.starts_with(b"BM") && bytes.len() >= 26,
        // ICO: 予約2バイト(0) + 種別1(アイコン) + 画像数(>=1)。
        // 種別2はカーソル(.cur)なので受け付けない。
        ImageKind::Ico => {
            bytes.len() >= 6
                && bytes[0..4] == [0x00, 0x00, 0x01, 0x00]
                && u16::from_le_bytes([bytes[4], bytes[5]]) >= 1
        }
        ImageKind::Svg => is_svg_document(bytes),
    }
}

/// SVG文書らしいか。BOM・空白・XML宣言・コメント・DOCTYPEを飛ばした
/// 先頭付近に `<svg` があること。バイナリ（NUL含む）は弾く。
fn is_svg_document(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    // XML宣言・処理命令・コメント・DOCTYPEを読み飛ばす
    loop {
        if let Some(stripped) = rest.strip_prefix("<?") {
            match stripped.find("?>") {
                Some(end) => rest = stripped[end + 2..].trim_start(),
                None => return false,
            }
        } else if let Some(stripped) = rest.strip_prefix("<!--") {
            match stripped.find("-->") {
                Some(end) => rest = stripped[end + 3..].trim_start(),
                None => return false,
            }
        } else if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case("<!doctype") {
            match rest.find('>') {
                Some(end) => rest = rest[end + 1..].trim_start(),
                None => return false,
            }
        } else {
            break;
        }
    }
    rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("<svg")
}

/// ズーム状態。Fitは表示領域に収まる倍率（100%を超えて拡大はしない）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ImageZoom {
    Fit,
    Scale(f32),
}

/// 画像タブの状態（読み取り専用。バッファは空のまま使う）。
pub struct ImageTabState {
    pub kind: ImageKind,
    /// 表示用画像（読み込み完了後に Some）。
    pub image: Option<Arc<Image>>,
    /// 元画像の寸法（px、SVGは固有サイズ）。
    pub width: f32,
    pub height: f32,
    pub file_size: u64,
    pub zoom: ImageZoom,
    /// 中央からの表示オフセット（px、パン用）。
    pub pan_x: f32,
    pub pan_y: f32,
    /// 非同期読み込みの世代番号（古い結果を捨てるため）。
    pub seq: u64,
    /// 再読込に失敗したときの理由（旧画像を表示したまま知らせる）。
    pub error: Option<String>,
    /// 表示領域のbounds（canvasで記録。ホイールズームの基準点計算用）。
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    /// ドラッグパン中（開始マウス位置, 開始パン）。
    pub drag: Option<(f32, f32, f32, f32)>,
}

impl ImageTabState {
    pub fn new(kind: ImageKind) -> Self {
        Self {
            kind,
            image: None,
            width: 0.0,
            height: 0.0,
            file_size: 0,
            zoom: ImageZoom::Fit,
            pan_x: 0.0,
            pan_y: 0.0,
            seq: 0,
            error: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            drag: None,
        }
    }

    /// フィット倍率（余白込みで表示領域に収める。拡大はしない）。
    pub fn fit_scale(&self, view_w: f32, view_h: f32) -> f32 {
        if self.width <= 0.0 || self.height <= 0.0 {
            return 1.0;
        }
        let avail_w = (view_w - 32.0).max(40.0);
        let avail_h = (view_h - 32.0).max(40.0);
        (avail_w / self.width).min(avail_h / self.height).min(1.0)
    }

    /// 現在の実効倍率。
    pub fn effective_scale(&self, view_w: f32, view_h: f32) -> f32 {
        match self.zoom {
            ImageZoom::Fit => self.fit_scale(view_w, view_h),
            ImageZoom::Scale(scale) => scale.clamp(MIN_ZOOM, MAX_ZOOM),
        }
    }

    /// 表示可能な範囲へ収めたパン量（画像が領域より小さい軸は中央固定）。
    pub fn clamped_pan(&self, view_w: f32, view_h: f32) -> (f32, f32) {
        let scale = self.effective_scale(view_w, view_h);
        let max_x = ((self.width * scale - view_w) / 2.0).max(0.0);
        let max_y = ((self.height * scale - view_h) / 2.0).max(0.0);
        (
            self.pan_x.clamp(-max_x, max_x),
            self.pan_y.clamp(-max_y, max_y),
        )
    }

    /// パン量を表示可能な範囲へ収める。
    pub fn clamp_pan(&mut self, view_w: f32, view_h: f32) {
        let (pan_x, pan_y) = self.clamped_pan(view_w, view_h);
        self.pan_x = pan_x;
        self.pan_y = pan_y;
    }
}

/// バックグラウンド読み込みの結果。
pub struct LoadedImage {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
    pub file_size: u64,
    pub stamp: Option<(std::time::SystemTime, u64)>,
    pub hash: u64,
}

/// 画像ファイルを安全に読む（サイズ・画素数上限、マジックバイト確認、
/// デコード検証、必要なら縮小）。バックグラウンドスレッドで呼ぶこと。
pub fn read_image_file(path: &Path, kind: ImageKind) -> Result<LoadedImage, String> {
    let meta = std::fs::metadata(path).map_err(|e| {
        tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    if meta.is_dir() {
        return Err(tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", t("msg.dialog_failed")),
            ],
        ));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(tf(
            "msg.file_too_large",
            &[
                ("path", &path.display().to_string()),
                ("limit", &(MAX_IMAGE_BYTES / 1024 / 1024).to_string()),
            ],
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| {
        tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(tf(
            "msg.file_too_large",
            &[
                ("path", &path.display().to_string()),
                ("limit", &(MAX_IMAGE_BYTES / 1024 / 1024).to_string()),
            ],
        ));
    }
    if !magic_matches(kind, &bytes) {
        return Err(tf(
            "msg.image_invalid",
            &[("path", &path.display().to_string())],
        ));
    }
    let hash = content_hash(&bytes);
    let stamp = file_stamp(path);
    let file_size = bytes.len() as u64;

    if kind == ImageKind::Svg {
        // Markdownプレビューと同じresvg方式だが、ズームに耐えるよう
        // より高解像度（辺4096px・800万画素まで）でラスタライズする。
        let (png, (width, height)) =
            preview::rasterize_svg_limited(&bytes, 16.0, 4096.0, 8_000_000.0).ok_or_else(|| {
                tf(
                    "msg.image_invalid",
                    &[("path", &path.display().to_string())],
                )
            })?;
        return Ok(LoadedImage {
            image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
            width,
            height,
            file_size,
            stamp,
            hash,
        });
    }

    let format = kind.decoder_format().expect("raster kind");
    // まず寸法だけ読んで画素数上限を判定する（巨大画像をデコードしない）。
    let mut reader = image::ImageReader::with_format(Cursor::new(&bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits.clone());
    let (width, height) = reader.into_dimensions().map_err(|_| {
        tf(
            "msg.image_invalid",
            &[("path", &path.display().to_string())],
        )
    })?;
    if width == 0 || height == 0 {
        return Err(tf(
            "msg.image_invalid",
            &[("path", &path.display().to_string())],
        ));
    }
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(tf(
            "msg.image_dimensions_too_large",
            &[("path", &path.display().to_string())],
        ));
    }

    // デコード検証（壊れた画像を空白タブにしない）。
    // GIFは先頭フレームだけ、ICOは最大エントリがデコードされる。
    let mut reader = image::ImageReader::with_format(Cursor::new(&bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| {
        tf(
            "msg.image_invalid",
            &[("path", &path.display().to_string())],
        )
    })?;
    // ICOはエントリ寸法、GIFは先頭フレーム寸法が実寸
    // （GIFの論理画面サイズとフレームがずれる場合の歪み防止）。
    let (width, height) = if matches!(kind, ImageKind::Ico | ImageKind::Gif) {
        (decoded.width(), decoded.height())
    } else {
        (width, height)
    };

    let needs_png = matches!(kind, ImageKind::Gif | ImageKind::Ico)
        || width > MAX_TEXTURE_EDGE
        || height > MAX_TEXTURE_EDGE
        || u64::from(width) * u64::from(height) > MAX_TEXTURE_PIXELS;
    let image = if needs_png {
        let thumb = if width > MAX_TEXTURE_EDGE
            || height > MAX_TEXTURE_EDGE
            || u64::from(width) * u64::from(height) > MAX_TEXTURE_PIXELS
        {
            decoded.thumbnail(MAX_TEXTURE_EDGE, MAX_TEXTURE_EDGE)
        } else {
            decoded
        };
        let mut png = Vec::new();
        thumb
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|_| {
                tf(
                    "msg.image_invalid",
                    &[("path", &path.display().to_string())],
                )
            })?;
        Arc::new(Image::from_bytes(ImageFormat::Png, png))
    } else {
        // 原寸で収まる通常の画像は元のバイト列のまま渡す
        // （GPUI側が非同期にデコードする）。
        Arc::new(Image::from_bytes(
            kind.gpui_format().expect("raster kind"),
            bytes,
        ))
    };
    Ok(LoadedImage {
        image,
        width: width as f32,
        height: height as f32,
        file_size,
        stamp,
        hash,
    })
}

/// ファイルサイズの表示（B / KB / MB）。
pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

impl NoteApp {
    /// 画像表示領域の概算サイズ（ウィンドウからパネル・バーを引く）。
    pub(crate) fn image_view_size(&self) -> (f32, f32) {
        let mut width = self.viewport_width;
        if self.show_explorer || self.show_scm {
            width -= self.left_panel_width() + 6.0;
        }
        if self.history.is_some() || self.history_closing.is_some() {
            width -= self.right_panel_width() + 6.0;
        }
        if self.is_split() {
            // 分割時はペイン幅（タブバーはペイン内なので高さも少し減る）
            width = self.pane_width_px(self.tab().pane);
        }
        // タイトル36 + タブ36 + ツールバー36 + ステータス28
        let mut height = self.viewport_height - 136.0 - self.terminal_panel_height();
        if self.find_open && !self.tab().is_image() {
            height -= 76.0;
        }
        (width.max(80.0), height.max(80.0))
    }

    /// 画像タブのズームを相対倍率で変える（基準点は表示領域の中心）。
    pub(crate) fn image_zoom_by(&mut self, factor: f32) {
        let (view_w, view_h) = self.image_view_size();
        if let Some(state) = &mut self.tab_mut().image_tab
            && state.image.is_some()
        {
            let current = state.effective_scale(view_w, view_h);
            state.zoom = ImageZoom::Scale((current * factor).clamp(MIN_ZOOM, MAX_ZOOM));
            state.clamp_pan(view_w, view_h);
        }
    }

    /// 画像タブをフィット表示に戻す。
    pub(crate) fn image_zoom_fit(&mut self) {
        if let Some(state) = &mut self.tab_mut().image_tab {
            state.zoom = ImageZoom::Fit;
            state.pan_x = 0.0;
            state.pan_y = 0.0;
        }
    }

    /// 画像タブを100%表示にする。
    pub(crate) fn image_zoom_actual(&mut self) {
        let (view_w, view_h) = self.image_view_size();
        if let Some(state) = &mut self.tab_mut().image_tab
            && state.image.is_some()
        {
            state.zoom = ImageZoom::Scale(1.0);
            state.clamp_pan(view_w, view_h);
        }
    }

    /// 画像タブを矢印キー等でパンする。
    pub(crate) fn image_pan_by(&mut self, dx: f32, dy: f32) {
        let (view_w, view_h) = self.image_view_size();
        if let Some(state) = &mut self.tab_mut().image_tab {
            state.pan_x += dx;
            state.pan_y += dy;
            state.clamp_pan(view_w, view_h);
        }
    }

    fn on_image_wheel(&mut self, event: &ScrollWheelEvent) {
        if self.modal_open() {
            return;
        }
        let (view_w, view_h) = self.image_view_size();
        let Some(state) = &mut self.tab_mut().image_tab else {
            return;
        };
        if state.image.is_none() {
            return;
        }
        // ホイール上（delta正）で拡大。トラックパッドのピクセル量にも対応。
        let steps = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 60.0,
        };
        if steps == 0.0 {
            return;
        }
        let before = state.effective_scale(view_w, view_h);
        let after = (before * 1.15f32.powf(steps)).clamp(MIN_ZOOM, MAX_ZOOM);
        if (after - before).abs() < f32::EPSILON {
            return;
        }
        // カーソル位置を基準にズームする（見ていた点がずれない）。
        let bounds = state.bounds.get();
        let (cx, cy) = if f32::from(bounds.size.width) > 0.0 {
            (
                f32::from(event.position.x - bounds.origin.x) - view_w / 2.0,
                f32::from(event.position.y - bounds.origin.y) - view_h / 2.0,
            )
        } else {
            (0.0, 0.0)
        };
        let ratio = after / before;
        state.pan_x = cx - (cx - state.pan_x) * ratio;
        state.pan_y = cy - (cy - state.pan_y) * ratio;
        state.zoom = ImageZoom::Scale(after);
        state.clamp_pan(view_w, view_h);
    }

    fn on_image_mouse_down(&mut self, event: &MouseDownEvent) {
        if self.modal_open() {
            return;
        }
        self.target = FocusTarget::Editor;
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        if let Some(state) = &mut self.tab_mut().image_tab {
            if event.click_count >= 2 {
                // ダブルクリックでフィット⇔100%を切り替える
                match state.zoom {
                    ImageZoom::Fit => {
                        state.zoom = ImageZoom::Scale(1.0);
                    }
                    ImageZoom::Scale(_) => {
                        state.zoom = ImageZoom::Fit;
                        state.pan_x = 0.0;
                        state.pan_y = 0.0;
                    }
                }
                let (view_w, view_h) = self.image_view_size();
                if let Some(state) = &mut self.tab_mut().image_tab {
                    state.clamp_pan(view_w, view_h);
                }
                return;
            }
            state.drag = Some((x, y, state.pan_x, state.pan_y));
        }
    }

    fn on_image_mouse_move(&mut self, event: &MouseMoveEvent) {
        let (view_w, view_h) = self.image_view_size();
        if let Some(state) = &mut self.tab_mut().image_tab {
            let Some((start_x, start_y, pan_x, pan_y)) = state.drag else {
                return;
            };
            if event.pressed_button != Some(MouseButton::Left) {
                state.drag = None;
                return;
            }
            state.pan_x = pan_x + (f32::from(event.position.x) - start_x);
            state.pan_y = pan_y + (f32::from(event.position.y) - start_y);
            state.clamp_pan(view_w, view_h);
        }
    }
}

/// ツールバーの小さなテキストボタン。
// 描画・計算に必要な値が多く、構造体にまとめるより引数の方が読みやすいため許容する。
#[allow(clippy::too_many_arguments)]
fn toolbar_button(
    app: &NoteApp,
    id: &str,
    label: String,
    tip: &'static str,
    active: bool,
    palette: Palette,
    action: impl Fn(&mut NoteApp, &mut Context<NoteApp>) + 'static,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let id = id.to_string();
    let hover_id = id.clone();
    div()
        .id(gpui::SharedString::from(id.clone()))
        .tooltip(tooltip::text_tooltip(tip, palette))
        .px_2()
        .py_1()
        .rounded_md()
        .text_xs()
        .cursor_pointer()
        .flex_shrink_0()
        .bg(if active {
            rgb(palette.button)
        } else {
            app.hover_bg(&id, None, palette.hover)
        })
        .text_color(rgb(if active { 0xffffff } else { palette.text }))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.set_hover(&hover_id, *hovered);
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
}

/// 画像プレビュータブ本体（ツールバー＋表示領域）。
pub fn render_image_tab(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let tab = app.tab();
    let pane = tab.pane;
    let state = tab.image_tab.as_ref().expect("image tab");
    let (view_w, view_h) = app.image_view_size();
    let scale = state.effective_scale(view_w, view_h);
    let percent = (scale * 100.0).round() as i64;
    let info = if state.image.is_some() {
        format!(
            "{} · {} × {} · {}",
            state.kind.label(),
            state.width.round() as i64,
            state.height.round() as i64,
            format_file_size(state.file_size)
        )
    } else {
        state.kind.label().to_string()
    };

    let toolbar = div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_3()
        .h(px(36.0))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(icon("visibility", light, 15.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(rgb(palette.text))
                .child(info),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(t("image.readonly")),
        )
        .child(toolbar_button(
            app,
            &format!("image-zoom-fit-{pane}"),
            t("image.fit").to_string(),
            t("image.fit_tip"),
            state.zoom == ImageZoom::Fit,
            palette,
            move |this, cx| {
                this.focus_pane(pane, cx);
                this.image_zoom_fit();
            },
            cx,
        ))
        .child(toolbar_button(
            app,
            &format!("image-zoom-actual-{pane}"),
            "100%".to_string(),
            t("image.actual_tip"),
            state.zoom == ImageZoom::Scale(1.0),
            palette,
            move |this, cx| {
                this.focus_pane(pane, cx);
                this.image_zoom_actual();
            },
            cx,
        ))
        .child(toolbar_button(
            app,
            &format!("image-zoom-out-{pane}"),
            "−".to_string(),
            t("image.zoom_out_tip"),
            false,
            palette,
            move |this, cx| {
                this.focus_pane(pane, cx);
                this.image_zoom_by(1.0 / 1.25);
            },
            cx,
        ))
        .child(
            div()
                .flex_shrink_0()
                .w(px(52.0))
                .text_center()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(format!("{percent}%")),
        )
        .child(toolbar_button(
            app,
            &format!("image-zoom-in-{pane}"),
            "+".to_string(),
            t("image.zoom_in_tip"),
            false,
            palette,
            move |this, cx| {
                this.focus_pane(pane, cx);
                this.image_zoom_by(1.25);
            },
            cx,
        ));

    // 表示領域: 中央＋パン位置に、透明部分が分かる市松模様と画像を置く。
    let display_w = (state.width * scale).max(1.0);
    let display_h = (state.height * scale).max(1.0);
    let (pan_x, pan_y) = state.clamped_pan(view_w, view_h);
    let left = (view_w - display_w) / 2.0 + pan_x;
    let top = (view_h - display_h) / 2.0 + pan_y;
    let bounds_cell = state.bounds.clone();
    let (checker_a, checker_b) = if light {
        (0xffffff, 0xdcdcdc)
    } else {
        (0x3a3a3a, 0x2b2b2b)
    };
    let mut area = div()
        .id(gpui::SharedString::from(format!("image-area-{pane}")))
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(rgb(palette.editor))
        .cursor_move()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.open_menu = None;
                this.show_recent = false;
                this.focus_pane(pane, cx);
                this.on_image_mouse_down(event);
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            this.on_image_mouse_move(event);
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if let Some(state) = &mut this.tab_mut().image_tab {
                    state.drag = None;
                }
                cx.notify();
            }),
        )
        .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
            this.with_pane_active(pane, |this| this.on_image_wheel(event));
            cx.notify();
        }))
        // bounds記録用（ホイールズームのカーソル基準計算に使う）
        .child(
            canvas(
                move |bounds, _, _| {
                    bounds_cell.set(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
    if tab.loading && state.image.is_none() {
        area = area.child(
            div()
                .absolute()
                .left(px(16.0))
                .top(px(12.0))
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("common.loading")),
        );
    } else if let Some(image) = &state.image {
        area = area
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        // 市松模様（透明部分の視認用）。セルは基本12pxだが、
                        // 巨大表示でも描画数が爆発しないよう表示サイズに
                        // 応じて大きくし、可視範囲（ウィンドウ内）だけ描く。
                        let origin_x = f32::from(bounds.origin.x);
                        let origin_y = f32::from(bounds.origin.y);
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let cell = 12.0f32.max(width / 160.0).max(height / 160.0);
                        window.paint_quad(gpui::fill(bounds, rgb(checker_a)));
                        let viewport = window.viewport_size();
                        let clip_left = origin_x.max(0.0);
                        let clip_top = origin_y.max(0.0);
                        let clip_right = (origin_x + width).min(f32::from(viewport.width));
                        let clip_bottom = (origin_y + height).min(f32::from(viewport.height));
                        if clip_right <= clip_left || clip_bottom <= clip_top {
                            return;
                        }
                        let col_start = ((clip_left - origin_x) / cell).floor() as i32;
                        let col_end = ((clip_right - origin_x) / cell).ceil() as i32;
                        let row_start = ((clip_top - origin_y) / cell).floor() as i32;
                        let row_end = ((clip_bottom - origin_y) / cell).ceil() as i32;
                        for row in row_start..row_end {
                            for col in col_start..col_end {
                                if (row + col) % 2 == 0 {
                                    continue;
                                }
                                let x = origin_x + col as f32 * cell;
                                let y = origin_y + row as f32 * cell;
                                let w = cell.min(origin_x + width - x);
                                let h = cell.min(origin_y + height - y);
                                if w <= 0.0 || h <= 0.0 {
                                    continue;
                                }
                                window.paint_quad(gpui::fill(
                                    Bounds {
                                        origin: point(px(x), px(y)),
                                        size: size(px(w), px(h)),
                                    },
                                    rgb(checker_b),
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(display_w))
                .h(px(display_h)),
            )
            .child(
                img(image.clone())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(display_w))
                    .h(px(display_h))
                    .object_fit(ObjectFit::Contain),
            );
    }
    if let Some(error) = &state.error {
        area = area.child(
            div()
                .absolute()
                .left(px(12.0))
                .bottom(px(12.0))
                .max_w(px((view_w - 24.0).max(80.0)))
                .px_3()
                .py_2()
                .rounded_md()
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(rgb(palette.border))
                .text_xs()
                .text_color(rgb(palette.text))
                .child(error.clone()),
        );
    }

    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(toolbar)
        .child(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_from_extension() {
        assert_eq!(kind_for_path(Path::new("a.PNG")), Some(ImageKind::Png));
        assert_eq!(kind_for_path(Path::new("a.jpg")), Some(ImageKind::Jpeg));
        assert_eq!(kind_for_path(Path::new("a.jpeg")), Some(ImageKind::Jpeg));
        assert_eq!(kind_for_path(Path::new("a.svg")), Some(ImageKind::Svg));
        assert_eq!(kind_for_path(Path::new("a.ico")), Some(ImageKind::Ico));
        assert_eq!(kind_for_path(Path::new("a.txt")), None);
        assert_eq!(kind_for_path(Path::new("noext")), None);
    }

    #[test]
    fn magic_bytes_must_match() {
        assert!(magic_matches(
            ImageKind::Png,
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]
        ));
        // 中身がテキストの .png は許可しない
        assert!(!magic_matches(ImageKind::Png, b"hello world"));
        assert!(magic_matches(ImageKind::Jpeg, &[0xff, 0xd8, 0xff, 0xe0]));
        assert!(!magic_matches(ImageKind::Jpeg, &[0xff, 0xd8, 0x00]));
        assert!(magic_matches(ImageKind::Gif, b"GIF89a...."));
        assert!(magic_matches(ImageKind::Webp, b"RIFF\0\0\0\0WEBP"));
        assert!(!magic_matches(ImageKind::Webp, b"RIFF\0\0\0\0WAVE"));
        assert!(magic_matches(ImageKind::Ico, &[0, 0, 1, 0, 1, 0, 32, 32]));
        // カーソル(.cur)は弾く
        assert!(!magic_matches(ImageKind::Ico, &[0, 0, 2, 0, 1, 0, 32, 32]));
    }

    #[test]
    fn svg_magic_allows_xml_prolog() {
        assert!(magic_matches(
            ImageKind::Svg,
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"
        ));
        assert!(magic_matches(
            ImageKind::Svg,
            b"<?xml version=\"1.0\"?>\n<!-- c -->\n<svg></svg>"
        ));
        assert!(magic_matches(
            ImageKind::Svg,
            "\u{feff}<svg></svg>".as_bytes()
        ));
        assert!(!magic_matches(ImageKind::Svg, b"<html><svg></svg></html>"));
        assert!(!magic_matches(ImageKind::Svg, b"plain text"));
        assert!(!magic_matches(ImageKind::Svg, &[0x89, b'P', 0, 1]));
    }

    #[test]
    fn fit_scale_never_upscales() {
        let mut state = ImageTabState::new(ImageKind::Png);
        state.width = 4000.0;
        state.height = 2000.0;
        assert!((state.fit_scale(1032.0, 1032.0) - 0.25).abs() < 0.001);
        state.width = 100.0;
        state.height = 50.0;
        assert_eq!(state.fit_scale(1032.0, 1032.0), 1.0);
    }

    #[test]
    fn pan_is_clamped() {
        let mut state = ImageTabState::new(ImageKind::Png);
        state.width = 2000.0;
        state.height = 1000.0;
        state.zoom = ImageZoom::Scale(1.0);
        state.pan_x = 9999.0;
        state.pan_y = -9999.0;
        state.clamp_pan(1000.0, 500.0);
        assert_eq!(state.pan_x, 500.0);
        assert_eq!(state.pan_y, -250.0);
        // 領域より小さい画像は中央固定
        state.zoom = ImageZoom::Fit;
        state.clamp_pan(1000.0, 500.0);
        assert_eq!(state.pan_x, 0.0);
        assert_eq!(state.pan_y, 0.0);
    }

    #[test]
    fn file_size_format() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024), "3.0 MB");
    }

    /// 最小のPNG（1x1）を生成して読み込み経路を通す。
    #[test]
    fn read_png_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("sagamicode-image-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("one.png");
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(3, 2)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, &png).unwrap();
        let loaded = read_image_file(&path, ImageKind::Png).unwrap();
        assert_eq!(loaded.width, 3.0);
        assert_eq!(loaded.height, 2.0);
        assert_eq!(loaded.file_size, png.len() as u64);

        // マジックバイト不一致は拒否
        std::fs::write(&path, b"not a png at all").unwrap();
        assert!(read_image_file(&path, ImageKind::Png).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 各ラスター形式を生成して読み込み経路を通す
    /// （GIF/ICOはPNG化されることも確認する）。
    #[test]
    fn read_raster_formats() {
        let dir =
            std::env::temp_dir().join(format!("sagamicode-image-formats-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cases = [
            (ImageKind::Jpeg, "a.jpg", image::ImageFormat::Jpeg),
            (ImageKind::Gif, "a.gif", image::ImageFormat::Gif),
            (ImageKind::Bmp, "a.bmp", image::ImageFormat::Bmp),
            (ImageKind::Webp, "a.webp", image::ImageFormat::WebP),
            (ImageKind::Ico, "a.ico", image::ImageFormat::Ico),
        ];
        for (kind, name, format) in cases {
            let mut bytes = Vec::new();
            image::DynamicImage::new_rgba8(4, 4)
                .write_to(&mut Cursor::new(&mut bytes), format)
                .unwrap_or_else(|e| panic!("encode {name}: {e}"));
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            let loaded =
                read_image_file(&path, kind).unwrap_or_else(|e| panic!("read {name}: {e}"));
            assert_eq!(loaded.width, 4.0, "{name}");
            assert_eq!(loaded.height, 4.0, "{name}");
            if matches!(kind, ImageKind::Gif | ImageKind::Ico) {
                assert_eq!(loaded.image.format, ImageFormat::Png, "{name}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 大きい画像は表示用に縮小される（寸法表示は原寸のまま）。
    #[test]
    fn large_image_is_downscaled_for_display() {
        let dir =
            std::env::temp_dir().join(format!("sagamicode-image-large-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.png");
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(5000, 100)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, &png).unwrap();
        let loaded = read_image_file(&path, ImageKind::Png).unwrap();
        assert_eq!(loaded.width, 5000.0);
        assert_eq!(loaded.height, 100.0);
        let shown = image::load_from_memory(&loaded.image.bytes).unwrap();
        assert!(shown.width() <= MAX_TEXTURE_EDGE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_svg_round_trip() {
        let dir = std::env::temp_dir().join(format!("sagamicode-image-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("box.svg");
        std::fs::write(
            &path,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
             <rect width=\"40\" height=\"20\" fill=\"red\"/></svg>",
        )
        .unwrap();
        let loaded = read_image_file(&path, ImageKind::Svg).unwrap();
        assert_eq!(loaded.width, 40.0);
        assert_eq!(loaded.height, 20.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
