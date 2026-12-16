//! Markdownプレビューの描画（src/markdown.rs のパース結果を表示する）。
//!
//! 編集内容をリアルタイム反映する。パース結果はタブの版番号で
//! キャッシュし、カーソル点滅などの再描画で再パースしない。

use crate::scrollbar::{self, ScrollTarget};
use crate::translations::{t, tf};
use crate::{NoteApp, Palette, editor_font, icon_colored};
use gpui::{
    Context, ElementId, FontStyle, FontWeight, Image, ImageFormat, InteractiveText, IntoElement,
    ObjectFit, ParentElement, StrikethroughStyle, Styled, StyledText, TextRun, UnderlineStyle, div,
    img, prelude::*, px, relative, rgb,
};
use sagamicode_md::{AlertKind, Align, Block, Dim, ListItem, Span};
use std::sync::Arc;

/// リモート画像（https URL）の取得状態。NoteApp 側でURLごとにキャッシュする。
pub enum MdImageState {
    Loading,
    Loaded(Arc<Image>),
    Failed,
}
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// プレビュー本体（スクロール可能）。
pub fn render_preview(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let tab = app.tab();
    let blocks = cached_blocks(app);
    let base_dir = tab
        .path
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    // スクロール領域の構造:
    //   relativeなラッパー（flex_1 / min_h_0 で高さを確定）
    //     └ スクロール専用div（absolute inset_0、overflow_y_scroll）
    //         └ 内側flex列（body。高さは内容で決まり、子はshrink禁止）
    //     └ スクロールバー（オーバーレイ）
    // スクロールdiv自体をflex列にしたり、子要素のshrinkを許すと、
    // 大きなREADMEで後半ブロックが高さ0に潰れて真っ黒になる。
    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .px_8()
        .py_4()
        .w_full()
        .flex_shrink_0();
    if blocks.is_empty() {
        body = body.child(
            div()
                .flex_shrink_0()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(t("preview.empty_document")),
        );
    }
    for block in blocks.iter() {
        body = body.child(div().w_full().min_w_0().flex_shrink_0().child(render_block(
            app,
            block,
            palette,
            light,
            base_dir.as_deref(),
            Align::None,
            cx,
        )));
    }
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(palette.editor))
        .child(
            div()
                .id("md-preview")
                .absolute()
                .inset_0()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .track_scroll(&app.md_scroll)
                .child(body),
        )
        .child(scrollbar::render_bar(
            app,
            ScrollTarget::MdPreview,
            scrollbar::handle_geom(&app.md_scroll),
            palette,
            cx,
        ))
}

/// パース結果を版番号＋パスでキャッシュする。
/// 打鍵ごとに全文再パースしないよう、同一バッファの連続編集では
/// 150msデバウンスする（古い表示を返し、次の再描画で追いつく）。
fn cached_blocks(app: &NoteApp) -> Rc<Vec<Block>> {
    let tab = app.tab();
    let key = (
        tab.buffer.id(),
        tab.buffer.version(),
        tab.path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        tab.title.clone(),
    );
    if let Some((cached_key, blocks, parsed_at)) = &*app.md_cache.borrow() {
        if *cached_key == key {
            return blocks.clone();
        }
        if cached_key.0 == key.0 && parsed_at.elapsed() < std::time::Duration::from_millis(150) {
            return blocks.clone();
        }
    }
    // 巨大文書は先頭だけパースする（全文コピー＋要素爆発の防止）
    const MAX_PREVIEW_CHARS: usize = 1_000_000;
    let text = tab.buffer.text();
    let text = if text.chars().count() > MAX_PREVIEW_CHARS {
        text.chars().take(MAX_PREVIEW_CHARS).collect::<String>()
    } else {
        text
    };
    let blocks = Rc::new(sagamicode_md::parse(&text));
    *app.md_cache.borrow_mut() = Some((key, blocks.clone(), std::time::Instant::now()));
    blocks
}

/// %XX をデコードする（不正な列はそのまま残す）。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 見出しテキストからGitHub風スラッグを作る。
fn heading_slug(text: &str) -> String {
    let mut slug = String::new();
    for ch in text.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            slug.push(ch);
        } else if ch.is_whitespace() {
            slug.push('-');
        }
    }
    slug
}

fn span_plain_text(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

#[allow(clippy::too_many_arguments)]
fn render_block(
    app: &NoteApp,
    block: &Block,
    palette: Palette,
    light: bool,
    base_dir: Option<&Path>,
    align: Align,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    match block {
        Block::Heading { level, spans } => {
            let (size, top_margin) = match level {
                1 => (28.0, 12.0),
                2 => (23.0, 10.0),
                3 => (19.0, 8.0),
                4 => (16.0, 6.0),
                5 => (14.0, 4.0),
                _ => (13.0, 4.0),
            };
            let mut el = div()
                .w_full()
                .min_w_0()
                .mt(px(top_margin))
                .pb_1()
                .text_size(px(size))
                .line_height(px(size * 1.35))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(palette.text))
                .when(align == Align::Center, |el| el.text_center())
                .when(align == Align::Right, |el| el.text_right())
                .child(render_spans(
                    app,
                    spans,
                    palette,
                    FontWeight::BOLD,
                    base_dir,
                    align,
                    cx,
                ));
            if *level <= 2 {
                el = el.border_b_1().border_color(rgb(palette.border));
            }
            el.into_any_element()
        }
        Block::Paragraph(spans) => div()
            .w_full()
            .min_w_0()
            .text_size(px(15.0))
            .line_height(px(24.0))
            .text_color(rgb(palette.text))
            .when(align == Align::Center, |el| el.text_center())
            .when(align == Align::Right, |el| el.text_right())
            .child(render_spans(
                app,
                spans,
                palette,
                FontWeight::NORMAL,
                base_dir,
                align,
                cx,
            ))
            .into_any_element(),
        Block::List {
            ordered,
            start,
            items,
        } => render_list(app, *ordered, *start, items, palette, light, base_dir, cx),
        Block::Quote(inner) => {
            let mut el = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .pl_4()
                .border_l_2()
                .border_color(rgb(palette.border))
                .text_color(rgb(palette.muted));
            for block in inner {
                el = el.child(div().w_full().min_w_0().flex_shrink_0().child(render_block(
                    app,
                    block,
                    palette,
                    light,
                    base_dir,
                    Align::None,
                    cx,
                )));
            }
            el.into_any_element()
        }
        Block::Code { lang, text } => {
            let mut el = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded_lg()
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.panel))
                .overflow_hidden();
            if let Some(lang) = lang {
                if !lang.is_empty() {
                    el = el.child(
                        div()
                            .flex_shrink_0()
                            .px_3()
                            .pt_2()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(lang.clone()),
                    );
                }
            }
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .font(editor_font())
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .text_color(rgb(palette.text))
                    .child(text.clone()),
            )
            .into_any_element()
        }
        Block::Table {
            header,
            aligns,
            rows,
        } => render_table(app, header, aligns, rows, palette, base_dir, cx),
        Block::Alert { kind, blocks } => {
            render_alert(app, *kind, blocks, palette, light, base_dir, cx)
        }
        Block::Rule => div()
            .my_2()
            .h(px(1.0))
            .w_full()
            .bg(rgb(palette.border))
            .into_any_element(),
        Block::Image {
            alt,
            src,
            width,
            height,
        } => render_image_block(app, alt, src, *width, *height, palette, base_dir, align, cx),
        Block::Aligned {
            align: inner_align,
            blocks,
        } => {
            let mut el = div().w_full().min_w_0().flex().flex_col().gap_2();
            for block in blocks {
                el = el.child(div().w_full().min_w_0().flex_shrink_0().child(render_block(
                    app,
                    block,
                    palette,
                    light,
                    base_dir,
                    *inner_align,
                    cx,
                )));
            }
            el.into_any_element()
        }
    }
}

/// GitHubアラート（> [!NOTE] 等）。左ボーダー＋アイコン＋タイトル＋本文。
/// 色はGitHubのダーク／ライト配色に合わせる。
fn render_alert(
    app: &NoteApp,
    kind: AlertKind,
    blocks: &[Block],
    palette: Palette,
    light: bool,
    base_dir: Option<&Path>,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let title = match kind {
        AlertKind::Note => t("preview.alert_note"),
        AlertKind::Tip => t("preview.alert_tip"),
        AlertKind::Important => t("preview.alert_important"),
        AlertKind::Warning => t("preview.alert_warning"),
        AlertKind::Caution => t("preview.alert_caution"),
    };
    let (icon_name, color) = match (kind, light) {
        (AlertKind::Note, false) => ("info", 0x4493f8),
        (AlertKind::Note, true) => ("info", 0x0969da),
        (AlertKind::Tip, false) => ("lightbulb", 0x3fb950),
        (AlertKind::Tip, true) => ("lightbulb", 0x1a7f37),
        (AlertKind::Important, false) => ("chat_alert", 0xab7df8),
        (AlertKind::Important, true) => ("chat_alert", 0x8250df),
        (AlertKind::Warning, false) => ("warning", 0xd29922),
        (AlertKind::Warning, true) => ("warning", 0x9a6700),
        (AlertKind::Caution, false) => ("octagon_alert", 0xf85149),
        (AlertKind::Caution, true) => ("octagon_alert", 0xd1242f),
    };
    let mut content = div().flex_1().min_w_0().flex().flex_col().gap_2().child(
        div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(icon_colored(icon_name, color, 18.0))
            .child(
                div()
                    .text_size(px(15.0))
                    .line_height(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(title),
            ),
    );
    for block in blocks {
        // 本文ブロックもshrink禁止（スクロール構造を壊さない）
        content = content.child(div().w_full().min_w_0().flex_shrink_0().child(render_block(
            app,
            block,
            palette,
            light,
            base_dir,
            Align::None,
            cx,
        )));
    }
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        // 薄い色付き背景（ダーク／ライト共通で色にアルファを付ける）
        .bg(gpui::rgba((color << 8) | 0x14))
        .child(
            div()
                .w(px(4.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(rgb(color)),
        )
        .child(content)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_list(
    app: &NoteApp,
    ordered: bool,
    start: u64,
    items: &[ListItem],
    palette: Palette,
    light: bool,
    base_dir: Option<&Path>,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let mut list = div().w_full().min_w_0().flex().flex_col().gap_1();
    for (index, item) in items.iter().enumerate() {
        let marker = if let Some(checked) = item.checked {
            if checked {
                "☑".to_string()
            } else {
                "☐".to_string()
            }
        } else if ordered {
            format!("{}.", start + index as u64)
        } else {
            "•".to_string()
        };
        let mut row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .w(px(28.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(px(15.0))
                    .line_height(px(24.0))
                    .text_color(rgb(palette.muted))
                    .child(marker),
            )
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap_1().child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .text_size(px(15.0))
                        .line_height(px(24.0))
                        .text_color(rgb(palette.text))
                        .child(render_spans(
                            app,
                            &item.spans,
                            palette,
                            FontWeight::NORMAL,
                            base_dir,
                            Align::None,
                            cx,
                        )),
                ),
            );
        if !item.children.is_empty() {
            // ネストしたブロック（子リスト等）は本文の下にインデントして表示
            let mut children_el = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .pl(px(36.0));
            for child in &item.children {
                children_el = children_el.child(div().w_full().min_w_0().flex_shrink_0().child(
                    render_block(app, child, palette, light, base_dir, Align::None, cx),
                ));
            }
            row = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().w_full().min_w_0().flex_shrink_0().child(row))
                .child(div().w_full().min_w_0().flex_shrink_0().child(children_el));
        }
        list = list.child(div().w_full().min_w_0().flex_shrink_0().child(row));
    }
    list.into_any_element()
}

fn render_table(
    app: &NoteApp,
    header: &[Vec<Span>],
    aligns: &[Align],
    rows: &[Vec<Vec<Span>>],
    palette: Palette,
    base_dir: Option<&Path>,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let cell =
        |spans: &[Span], align: Align, bold: bool, palette: Palette, cx: &mut Context<NoteApp>| {
            div()
                .flex_1()
                .flex_basis(px(0.0))
                .min_w_0()
                .overflow_hidden()
                .px_3()
                .py_2()
                .text_size(px(14.0))
                .line_height(px(20.0))
                .text_color(rgb(palette.text))
                .when(bold, |el| el.font_weight(FontWeight::BOLD))
                .when(align == Align::Center, |el| el.text_center())
                .when(align == Align::Right, |el| el.text_right())
                .child(render_spans(
                    app,
                    spans,
                    palette,
                    if bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    base_dir,
                    align,
                    cx,
                ))
        };
    let align_of = |i: usize| aligns.get(i).copied().unwrap_or_default();
    let mut table = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(rgb(palette.border))
        .overflow_hidden();
    let mut header_row = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .bg(rgb(palette.panel))
        .border_b_1()
        .border_color(rgb(palette.border));
    for (i, spans) in header.iter().enumerate() {
        header_row = header_row.child(cell(spans, align_of(i), true, palette, cx));
    }
    table = table.child(div().w_full().min_w_0().flex_shrink_0().child(header_row));
    for (row_index, row) in rows.iter().enumerate() {
        let mut row_el = div().w_full().min_w_0().flex().flex_row();
        if row_index + 1 < rows.len() {
            row_el = row_el.border_b_1().border_color(rgb(palette.border));
        }
        for (i, spans) in row.iter().enumerate() {
            row_el = row_el.child(cell(spans, align_of(i), false, palette, cx));
        }
        // セル不足の行は空セルで埋める
        for _ in row.len()..header.len() {
            row_el = row_el.child(div().flex_1().min_w_0());
        }
        table = table.child(div().w_full().min_w_0().flex_shrink_0().child(row_el));
    }
    table.into_any_element()
}

/// ブロック画像（段落が画像1枚だけのとき）。alt はキャプション表示。
#[allow(clippy::too_many_arguments)]
fn render_image_block(
    app: &NoteApp,
    alt: &str,
    src: &str,
    width: Option<Dim>,
    height: Option<Dim>,
    palette: Palette,
    base_dir: Option<&Path>,
    align: Align,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let image = image_element(app, alt, src, width, height, palette, base_dir, true, cx);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .when(align == Align::Center, |el| el.items_center())
        .when(align == Align::Right, |el| el.items_end())
        .child(div().flex_shrink_0().max_w_full().child(image))
        .when(!alt.is_empty(), |el| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(alt.to_string()),
            )
        })
        .into_any_element()
}

/// 画像1枚分の要素。ローカルファイルは直接、http/https は
/// バックグラウンド取得＋キャッシュ（取得中／失敗は alt 表示）。
#[allow(clippy::too_many_arguments)]
fn image_element(
    app: &NoteApp,
    alt: &str,
    src: &str,
    width: Option<Dim>,
    height: Option<Dim>,
    palette: Palette,
    base_dir: Option<&Path>,
    block: bool,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let decoded_src = percent_decode(src);
    if decoded_src.starts_with("http://") || decoded_src.starts_with("https://") {
        return remote_image_element(app, alt, &decoded_src, width, height, palette, block, cx);
    }
    let resolved: Option<PathBuf> = if decoded_src.starts_with("\\\\")
        || decoded_src.starts_with("//")
        || decoded_src.starts_with("data:")
        || decoded_src.contains("://")
    {
        // UNC／data URI／未知スキームは自動読み込みしない
        None
    } else {
        let path_part = decoded_src.split(['#', '?']).next().unwrap_or(&decoded_src);
        let path = PathBuf::from(path_part);
        let path = if path.is_absolute() {
            path
        } else {
            base_dir.map(|dir| dir.join(&path)).unwrap_or(path)
        };
        let allowed_ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico"
                )
            });
        let size_ok = std::fs::metadata(&path)
            .map(|meta| meta.is_file() && meta.len() <= 20 * 1024 * 1024)
            .unwrap_or(false);
        (allowed_ext && size_ok).then_some(path)
    };
    match resolved {
        Some(path) => sized_img(img(path), width, height).into_any_element(),
        None => image_placeholder(alt, src, palette, block),
    }
}

/// img 要素に width / height 指定を適用する。
fn sized_img(element: gpui::Img, width: Option<Dim>, height: Option<Dim>) -> gpui::Img {
    let mut element = element.max_w_full().object_fit(ObjectFit::Contain);
    match width {
        Some(Dim::Percent(percent)) => {
            element = element.w(relative(percent as f32 / 100.0));
        }
        Some(Dim::Px(px_value)) => {
            element = element.w(px(px_value as f32));
        }
        None => {}
    }
    if let Some(Dim::Px(px_value)) = height {
        element = element.h(px(px_value as f32));
    }
    element
}

/// 取得できない画像の代替表示（alt テキスト）。
fn image_placeholder(alt: &str, src: &str, palette: Palette, block: bool) -> gpui::AnyElement {
    let label = tf(
        "preview.image",
        &[("alt", if alt.is_empty() { src } else { alt })],
    );
    if block {
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border))
            .text_sm()
            .text_color(rgb(palette.muted))
            .child(label)
            .into_any_element()
    } else {
        div()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border))
            .text_xs()
            .text_color(rgb(palette.muted))
            .child(label)
            .into_any_element()
    }
}

/// リモート画像。キャッシュに無ければバックグラウンド取得を開始し、
/// 取得中は alt を表示する（プレビューをブロックしない）。
#[allow(clippy::too_many_arguments)]
fn remote_image_element(
    app: &NoteApp,
    alt: &str,
    url: &str,
    width: Option<Dim>,
    height: Option<Dim>,
    palette: Palette,
    block: bool,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    {
        let mut cache = app.md_image_cache.borrow_mut();
        match cache.get(url) {
            Some(MdImageState::Loaded(image)) => {
                return sized_img(img(image.clone()), width, height).into_any_element();
            }
            Some(MdImageState::Loading) => {
                return image_placeholder(alt, url, palette, block);
            }
            Some(MdImageState::Failed) => {
                return image_placeholder(alt, url, palette, block);
            }
            None => {
                if cache.len() > 128 {
                    cache.clear();
                }
                cache.insert(url.to_string(), MdImageState::Loading);
            }
        }
    }
    let fetch_url = url.to_string();
    let cache_key = url.to_string();
    cx.spawn(async move |this, cx| {
        let image = cx
            .background_executor()
            .spawn(async move {
                sagamicode_github::download_image(&fetch_url, 5 * 1024 * 1024)
                    .ok()
                    .and_then(|bytes| image_from_bytes(bytes))
                    .map(|(image, _)| image)
            })
            .await;
        let _ = this.update(cx, |this, cx| {
            let state = match image {
                Some(image) => MdImageState::Loaded(image),
                None => MdImageState::Failed,
            };
            this.md_image_cache.borrow_mut().insert(cache_key, state);
            cx.notify();
        });
    })
    .detach();
    image_placeholder(alt, url, palette, block)
}

/// 画像バイト列の形式を判定して GPUI 画像にする（SVGバッジ含む）。
fn image_from_bytes(bytes: Vec<u8>) -> Option<(Arc<Image>, ImageFormat)> {
    let format = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        ImageFormat::Jpeg
    } else if bytes.starts_with(b"GIF8") {
        ImageFormat::Gif
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else if is_svg_bytes(&bytes) {
        ImageFormat::Svg
    } else {
        return None;
    };
    Some((Arc::new(Image::from_bytes(format, bytes)), format))
}

/// SVG らしいバイト列か（先頭付近に `<svg` がある）。
fn is_svg_bytes(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(2048)];
    let text = String::from_utf8_lossy(head);
    text.contains("<svg")
}

/// スパン列を1文字列＋スタイルラン＋リンク範囲に変換する。
fn build_span_text(
    spans: &[Span],
    palette: Palette,
    base_weight: FontWeight,
) -> (
    String,
    Vec<TextRun>,
    Vec<std::ops::Range<usize>>,
    Vec<String>,
) {
    let mut text = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    let mut link_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut link_urls: Vec<String> = Vec::new();
    for span in spans {
        let (span_text, is_image) = if let Some(src) = &span.image {
            (
                tf(
                    "preview.image",
                    &[(
                        "alt",
                        if span.text.is_empty() {
                            src
                        } else {
                            &span.text
                        },
                    )],
                ),
                true,
            )
        } else {
            (span.text.clone(), false)
        };
        if span_text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&span_text);
        let mut font = if (span.code || span.kbd) && !is_image {
            editor_font()
        } else {
            gpui::font(".SystemUIFont")
        };
        font.weight = if span.bold {
            FontWeight::BOLD
        } else {
            base_weight
        };
        if span.italic {
            font.style = FontStyle::Italic;
        }
        let color = if is_image {
            rgb(palette.muted)
        } else if span.code || span.link.is_some() {
            rgb(palette.accent)
        } else {
            rgb(palette.text)
        };
        runs.push(TextRun {
            len: span_text.len(),
            font,
            color: color.into(),
            background_color: (span.code || span.kbd || is_image)
                .then(|| rgb(palette.panel).into()),
            underline: (span.link.is_some() || span.underline).then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(
                    if span.link.is_some() {
                        rgb(palette.accent)
                    } else {
                        rgb(palette.text)
                    }
                    .into(),
                ),
                wavy: false,
            }),
            strikethrough: span.strike.then(|| StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            }),
        });
        if let Some(url) = &span.link {
            if !is_image {
                link_ranges.push(start..text.len());
                link_urls.push(url.clone());
            }
        }
    }
    (text, runs, link_ranges, link_urls)
}

/// インラインスパン列を、折り返し可能な1つのテキストとして描く。
///
/// スパンごとにflexアイテムにすると、各アイテムが内容幅（＝折り返し前の
/// 全文幅）で配置され、長い段落・表セル・アラート本文が横にはみ出す。
/// そのため全スパンを1文字列＋スタイルラン（TextRun）にまとめ、
/// GPUIのテキストレイアウトに利用可能幅で折り返させる（長いURL等の
/// 空白なし文字列も文字単位で折れる）。リンクはInteractiveTextの
/// クリック可能範囲で拾う。
#[allow(clippy::too_many_arguments)]
fn render_spans(
    app: &NoteApp,
    spans: &[Span],
    palette: Palette,
    base_weight: FontWeight,
    base_dir: Option<&Path>,
    align: Align,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    // 画像を含む段落（バッジ列等）は、テキストと画像を横に並べるフロー描画
    if spans.iter().any(|span| span.image.is_some()) {
        return render_spans_flow(app, spans, palette, base_weight, base_dir, align, cx);
    }
    render_spans_text(spans, palette, base_weight, true, cx)
}

/// 画像混じりのスパン列を flex 行（折り返し可）で描く。
/// `<a href><img></a>` のバッジはクリックでブラウザを開く。
#[allow(clippy::too_many_arguments)]
fn render_spans_flow(
    app: &NoteApp,
    spans: &[Span],
    palette: Palette,
    base_weight: FontWeight,
    base_dir: Option<&Path>,
    align: Align,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let mut row = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .when(align == Align::Center, |el| el.justify_center())
        .when(align == Align::Right, |el| el.justify_end());
    let mut text_chunk: Vec<Span> = Vec::new();
    let flush_chunk = |row: gpui::Div, chunk: &mut Vec<Span>, cx: &mut Context<NoteApp>| {
        let chunk = std::mem::take(chunk);
        // バッジ間の改行・空白だけの断片は捨てる（gap で間隔を取る）
        if chunk.iter().all(|span| span.text.trim().is_empty()) {
            return row;
        }
        row.child(div().min_w_0().max_w_full().child(render_spans_text(
            &chunk,
            palette,
            base_weight,
            false,
            cx,
        )))
    };
    for span in spans {
        if let Some(src) = &span.image {
            row = flush_chunk(row, &mut text_chunk, cx);
            let image = image_element(
                app,
                &span.text,
                src,
                span.image_width,
                span.image_height,
                palette,
                base_dir,
                false,
                cx,
            );
            let wrapped = match &span.link {
                Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    url.hash(&mut hasher);
                    src.hash(&mut hasher);
                    let id = ElementId::named_usize("md-img-link", hasher.finish() as usize);
                    let url = url.clone();
                    div()
                        .id(id)
                        .flex_shrink_0()
                        .max_w_full()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .child(image)
                        .into_any_element()
                }
                _ => div()
                    .flex_shrink_0()
                    .max_w_full()
                    .child(image)
                    .into_any_element(),
            };
            row = row.child(wrapped);
        } else {
            text_chunk.push(span.clone());
        }
    }
    row = flush_chunk(row, &mut text_chunk, cx);
    row.into_any_element()
}

fn render_spans_text(
    spans: &[Span],
    palette: Palette,
    base_weight: FontWeight,
    full_width: bool,
    cx: &mut Context<NoteApp>,
) -> gpui::AnyElement {
    let (text, runs, link_ranges, link_urls) = build_span_text(spans, palette, base_weight);
    let styled = StyledText::new(text.clone()).with_runs(runs);
    let text_el: gpui::AnyElement = if link_ranges.is_empty() {
        styled.into_any_element()
    } else {
        // 要素IDは内容ハッシュで安定させる（点滅等の再描画で変わると
        // マウスダウン〜アップの間で状態が切れてクリックが拾えない）
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        link_urls.hash(&mut hasher);
        let id = ElementId::named_usize("md-link", hasher.finish() as usize);
        let entity = cx.entity();
        let urls = Rc::new(link_urls);
        InteractiveText::new(id, styled)
            .on_click(link_ranges, move |ix, _window, cx| {
                let Some(url) = urls.get(ix).cloned() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    if url.starts_with("http://")
                        || url.starts_with("https://")
                        || url.starts_with("mailto:")
                        || url.starts_with("tel:")
                    {
                        cx.open_url(&url);
                    } else if let Some(anchor) = url.strip_prefix('#') {
                        // 文書内見出しへ移動（概算スクロール）
                        let wanted = heading_slug(&percent_decode(anchor));
                        let blocks = cached_blocks(this);
                        let found = blocks.iter().position(|block| {
                            matches!(block, Block::Heading { spans, .. }
                                if heading_slug(&span_plain_text(spans)) == wanted)
                        });
                        match found {
                            Some(index) => {
                                this.md_scroll
                                    .set_offset(gpui::point(px(0.0), px(-(index as f32) * 48.0)));
                            }
                            None => {
                                this.status = tf("preview.anchor_not_found", &[("url", &url)]);
                            }
                        }
                    } else if url.contains("://")
                        || url.starts_with("\\\\")
                        || url.starts_with("//")
                    {
                        // 未知スキーム／UNCは開かない
                        this.status = tf("preview.link_not_found", &[("url", &url)]);
                    } else {
                        // 相対リンクはファイルとして開く（%20・#見出し・?query対応）
                        let decoded = percent_decode(&url);
                        let path_part = decoded
                            .split(['#', '?'])
                            .next()
                            .unwrap_or(&decoded)
                            .to_string();
                        let base = this
                            .tab()
                            .path
                            .as_ref()
                            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
                        let path = PathBuf::from(&path_part);
                        let path = if path.is_absolute() {
                            path
                        } else {
                            base.map(|dir| dir.join(&path)).unwrap_or(path)
                        };
                        if path.is_file() {
                            this.open_path(path, cx);
                        } else {
                            this.status = tf("preview.link_not_found", &[("url", &url)]);
                        }
                    }
                    cx.notify();
                });
            })
            .into_any_element()
    };
    if full_width {
        div().w_full().min_w_0().child(text_el).into_any_element()
    } else {
        div()
            .min_w_0()
            .max_w_full()
            .child(text_el)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span {
        Span::plain(text)
    }

    #[test]
    fn span_text_runs_cover_full_text() {
        // 長い表セル相当：プレーン＋コード＋リンク混じりでも
        // 1文字列にまとまり、ラン長の合計が全文長と一致すること
        // （StyledText::with_runs の前提。これが崩れると描画が壊れる）
        let mut code = span("Ctrl+F");
        code.code = true;
        let mut link = span("実装状況");
        link.link = Some("#実装状況".to_string());
        let spans = vec![
            span("楽曲一覧(タイトル・ジャンル・BPM)、コース選択(Easy〜Ura / Tower / Dan)、検索("),
            code,
            span("、日本語 IME 対応)・ソート。"),
            link,
            span("を参照。"),
        ];
        let (text, runs, ranges, urls) =
            build_span_text(&spans, Palette::for_dark(true), FontWeight::NORMAL);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].clone()], "実装状況");
        assert_eq!(urls, vec!["#実装状況".to_string()]);
    }

    #[test]
    fn image_format_detection() {
        // shields.io バッジ相当の SVG
        let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="100" height="28"></svg>"#;
        assert_eq!(
            image_from_bytes(svg.to_vec()).map(|(_, format)| format),
            Some(ImageFormat::Svg)
        );
        assert_eq!(
            image_from_bytes(vec![0x89, b'P', b'N', b'G', 0, 0]).map(|(_, f)| f),
            Some(ImageFormat::Png)
        );
        assert!(image_from_bytes(b"<html>not image</html>".to_vec()).is_none());
        assert!(image_from_bytes(Vec::new()).is_none());
    }

    #[test]
    fn percent_decode_and_slug() {
        assert_eq!(percent_decode("my%20file.md"), "my file.md");
        assert_eq!(percent_decode("%E8%A6%8B%E5%87%BA%E3%81%97"), "見出し");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(heading_slug("Hello World!"), "hello-world");
        assert_eq!(heading_slug("実装 状況"), "実装-状況");
    }

    #[test]
    fn span_text_empty_and_image() {
        let mut image = span("");
        image.image = Some("img.png".to_string());
        let (text, runs, ranges, _) = build_span_text(
            &[span(""), image],
            Palette::for_dark(false),
            FontWeight::NORMAL,
        );
        // 画像ラベルは表示言語で変わる（「画像: 」/ "Image: " 等）ので、
        // 言語に依存しない形で確認する: 空スパンは何も足さず、
        // 画像スパンは「ラベル + src」の1ランになる
        assert!(text.ends_with("img.png"), "text={text}");
        assert!(text.len() > "img.png".len(), "text={text}");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        assert!(ranges.is_empty());
    }
}
