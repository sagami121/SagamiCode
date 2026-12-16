//! Markdown パーサ（外部クレートなしの自前実装）。
//!
//! プレビュー描画に必要な範囲を対象にした素朴な行走査パーサ。
//! 対応: ATX / Setext 見出し、段落、箇条書き・番号リスト・チェックリスト
//! （インデントによるネスト）、引用（再帰）、フェンス／インデントコード、
//! 表、水平線、単独画像。インラインは太字・斜体・打ち消し・コード・
//! リンク・画像・自動リンク・エスケープ・基本的な HTML 実体参照。
//! README でよくある生 HTML のサブセット（`<p align="center">`、
//! `<img width>`、バッジの `<a><img></a>`、`<b>` 等）にも対応する。
//!
//! 参照リンク（`[text][id]`）や脚注には対応しない。
//! script 等の危険なタグは中身ごと取り除く。

/// 表の列の寄せ。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// 画像の寸法指定（HTML の width / height 属性）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dim {
    /// パーセント（60 なら 60%）。
    Percent(u32),
    /// ピクセル。
    Px(u32),
}

/// インラインの装飾付きテキスト断片。
/// 画像の場合は `text` が alt テキスト、`image` が画像 URL になる。
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub underline: bool,
    /// `<sub>`（下付き）。
    pub sub: bool,
    /// `<sup>`（上付き）。
    pub sup: bool,
    /// `<kbd>`（キー表示）。
    pub kbd: bool,
    pub link: Option<String>,
    pub image: Option<String>,
    /// HTML `<img width>` の指定。
    pub image_width: Option<Dim>,
    /// HTML `<img height>` の指定。
    pub image_height: Option<Dim>,
}

impl Span {
    /// 装飾なしのスパン。
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// リスト項目。`children` にはネストしたリストや後続段落などの
/// ブロックが入る（通常は `Block::List`）。
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ListItem {
    pub spans: Vec<Span>,
    /// チェックリストのとき `Some(true/false)`、通常項目は `None`。
    pub checked: Option<bool>,
    pub children: Vec<Block>,
}

/// GitHubアラートの種類（`> [!NOTE]` 記法）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    /// 表示タイトル（GitHub表記）。
    pub fn title(self) -> &'static str {
        match self {
            AlertKind::Note => "Note",
            AlertKind::Tip => "Tip",
            AlertKind::Important => "Important",
            AlertKind::Warning => "Warning",
            AlertKind::Caution => "Caution",
        }
    }
}

/// ブロック要素。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Block {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph(Vec<Span>),
    List {
        ordered: bool,
        /// 番号リストの開始番号（箇条書きでは 0）。
        start: u64,
        items: Vec<ListItem>,
    },
    Quote(Vec<Block>),
    /// GitHubアラート（`> [!NOTE]` 等）。本文は通常ブロック列。
    Alert {
        kind: AlertKind,
        blocks: Vec<Block>,
    },
    Code {
        lang: Option<String>,
        text: String,
    },
    Table {
        header: Vec<Vec<Span>>,
        aligns: Vec<Align>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
    /// 段落が画像 1 枚だけのときのブロック画像。
    Image {
        alt: String,
        src: String,
        width: Option<Dim>,
        height: Option<Dim>,
    },
    /// `<p align="center">` 等の寄せ指定付きブロック列。
    Aligned {
        align: Align,
        blocks: Vec<Block>,
    },
}

/// Markdown テキストをブロック列にパースする。
pub fn parse(text: &str) -> Vec<Block> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized: std::borrow::Cow<'_, str> = if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let lines: Vec<&str> = normalized.split('\n').collect();
    parse_blocks(&lines, 0)
}

/// インライン記法だけをパースする（見出しや表セルなどの部品用）。
pub fn parse_inline(text: &str) -> Vec<Span> {
    let mut budget = InlineBudget::for_text(text);
    parse_inline_with(text, &Style::default(), 0, &mut budget)
}

/// インライン解析の探索作業量の上限。
///
/// `[[[[...` や `*a *a *a ...` のような入力では、閉じ記号の探索が
/// 開始位置ごとに末尾まで走って二乗時間になる。探索で走査した
/// 文字数を数え、入力長に比例する上限を超えたら残りを素のテキスト
/// として扱うことで、全体を線形時間に抑える（通常の文書では
/// 上限に達しない）。
struct InlineBudget {
    remaining: usize,
}

impl InlineBudget {
    fn for_text(text: &str) -> Self {
        Self {
            remaining: text.len().saturating_mul(32).saturating_add(8192),
        }
    }

    /// `n` 文字分の探索を消費する。予算切れなら false。
    fn charge(&mut self, n: usize) -> bool {
        if self.remaining < n {
            self.remaining = 0;
            false
        } else {
            self.remaining -= n;
            true
        }
    }

    fn exhausted(&self) -> bool {
        self.remaining == 0
    }
}

// ---------------------------------------------------------------------------
// ブロックパース
// ---------------------------------------------------------------------------

const MAX_DEPTH: usize = 32;

fn parse_blocks(lines: &[&str], depth: usize) -> Vec<Block> {
    if depth > MAX_DEPTH {
        // 引用やリストの異常なネストでは段落として扱う。
        let joined = lines.join("\n");
        let spans = parse_inline(joined.trim());
        return if spans.is_empty() {
            Vec::new()
        } else {
            vec![Block::Paragraph(spans)]
        };
    }
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(fence) = parse_fence_start(line) {
            i += 1;
            let mut body: Vec<&str> = Vec::new();
            while i < lines.len() && !is_fence_end(lines[i], fence.ch, fence.len) {
                body.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1; // 閉じフェンス
            }
            blocks.push(Block::Code {
                lang: fence.lang,
                text: body.join("\n"),
            });
            continue;
        }
        if let Some((level, content)) = parse_atx_heading(line) {
            blocks.push(Block::Heading {
                level,
                spans: parse_inline(&content),
            });
            i += 1;
            continue;
        }
        if strip_quote(line).is_some() {
            blocks.push(parse_quote(lines, &mut i, depth));
            continue;
        }
        if is_rule(line) {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if let Some((header, aligns)) = table_start(lines, i) {
            blocks.push(parse_table(lines, &mut i, header, aligns));
            continue;
        }
        if let Some(marker) = parse_list_marker(line) {
            // インデントの深い項目もリストとして拾う（ネストの書き方に幅があるため）。
            // ただし深すぎるものはインデントコードに譲る。
            if marker.indent <= 9 {
                blocks.push(parse_list(lines, &mut i, depth));
                continue;
            }
        }
        if leading_indent_cols(line) >= 4 {
            blocks.push(parse_indented_code(lines, &mut i));
            continue;
        }
        if let Some(html_blocks) = parse_html_block(lines, &mut i, depth) {
            blocks.extend(html_blocks);
            continue;
        }
        blocks.push(parse_paragraph(lines, &mut i));
    }
    blocks
}

fn parse_paragraph(lines: &[&str], i: &mut usize) -> Block {
    let mut para: Vec<&str> = Vec::new();
    while *i < lines.len() {
        let line = lines[*i];
        if line.trim().is_empty() {
            break;
        }
        if !para.is_empty() {
            if let Some(level) = setext_level(line) {
                *i += 1;
                return Block::Heading {
                    level,
                    spans: parse_inline(&join_lines(&para)),
                };
            }
            if interrupts_paragraph(lines, *i) {
                break;
            }
        }
        para.push(line);
        *i += 1;
    }
    let spans = parse_inline(&join_lines(&para));
    // 画像 1 枚だけの段落はブロック画像にする（リンク付きは除く）。
    if spans.len() == 1 && spans[0].link.is_none() {
        if let Some(src) = &spans[0].image {
            return Block::Image {
                alt: spans[0].text.clone(),
                src: src.clone(),
                width: spans[0].image_width,
                height: spans[0].image_height,
            };
        }
    }
    Block::Paragraph(spans)
}

/// 段落の行を結合する。行末 2 スペース／`\` は改行（ハードブレーク）、
/// それ以外は空白 1 つでつなぐ（日本語同士の行は空白なし）。
fn join_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut prev_hard_break = false;
    // 蓄積した出力の末尾文字を保持する（行ごとに out.chars().last() で
    // 先頭から数え直すと段落全体で二乗になるため）。
    let mut prev_char: Option<char> = None;
    for (idx, line) in lines.iter().enumerate() {
        let content = line.trim();
        if idx > 0 {
            if prev_hard_break {
                out.push('\n');
            } else {
                let next = content.chars().next();
                let both_cjk =
                    matches!((prev_char, next), (Some(a), Some(b)) if is_cjk(a) && is_cjk(b));
                if !both_cjk {
                    out.push(' ');
                }
            }
        }
        out.push_str(content);
        if let Some(last) = content.chars().next_back() {
            prev_char = Some(last);
        }
        let trailing_spaces = line.len() - line.trim_end_matches(' ').len();
        let trailing_backslashes = line
            .trim_end()
            .chars()
            .rev()
            .take_while(|c| *c == '\\')
            .count();
        prev_hard_break = trailing_spaces >= 2 || trailing_backslashes % 2 == 1;
        if prev_hard_break && trailing_backslashes % 2 == 1 && out.ends_with('\\') {
            // ハードブレークの `\` 自体は表示しない（結合時の `\n` で表す）。
            out.pop();
        }
    }
    out
}

fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{30ff}'   // CJK 記号・ひらがな・カタカナ
        | '\u{3400}'..='\u{9fff}' // 漢字
        | '\u{f900}'..='\u{faff}' // 互換漢字
        | '\u{ff00}'..='\u{ffef}' // 全角形
    )
}

/// 段落を中断して新しいブロックを始める行かどうか。
fn interrupts_paragraph(lines: &[&str], i: usize) -> bool {
    let line = lines[i];
    if parse_fence_start(line).is_some()
        || parse_atx_heading(line).is_some()
        || strip_quote(line).is_some()
        || is_rule(line)
        || table_start(lines, i).is_some()
        || html_block_tag(line).is_some()
    {
        return true;
    }
    if let Some(marker) = parse_list_marker(line) {
        // 番号リストは 1. から始まるものだけが段落を中断できる。
        // 空項目も中断できない（CommonMark 準拠）。
        if marker.indent <= 3
            && !marker.content.trim().is_empty()
            && (!marker.ordered || marker.start == 1)
        {
            return true;
        }
    }
    false
}

/// 引用・リストの遅延継続（lazy continuation）を止めるブロック開始行かどうか。
fn is_block_start(line: &str) -> bool {
    parse_fence_start(line).is_some()
        || parse_atx_heading(line).is_some()
        || strip_quote(line).is_some()
        || is_rule(line)
        || html_block_tag(line).is_some()
        || parse_list_marker(line).is_some_and(|m| m.indent <= 3)
}

// --- HTML ブロック ----------------------------------------------------------

/// ブロックとして扱う HTML タグ名。
const HTML_BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "center",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "br",
    "blockquote",
    "details",
    "summary",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "figure",
    "figcaption",
    "ul",
    "ol",
    "li",
    "pre",
];

/// 行頭の HTML ブロック開始タグを返す。
fn html_block_tag(line: &str) -> Option<HtmlTag> {
    if leading_indent_cols(line) > 3 {
        return None;
    }
    let trimmed = line.trim_start();
    if !trimmed.starts_with('<') {
        return None;
    }
    let mut budget = InlineBudget::for_text(trimmed);
    let tag = parse_html_tag(trimmed, 0, &mut budget)?;
    if tag.closing {
        return None;
    }
    if HTML_BLOCK_TAGS.contains(&tag.name.as_str()) || is_dangerous_tag(&tag.name) {
        Some(tag)
    } else {
        None
    }
}

/// align 属性 / style="text-align: ..." から寄せを取り出す。
fn html_align(tag: &HtmlTag) -> Align {
    if tag.name == "center" {
        return Align::Center;
    }
    let value = tag.attr("align").or_else(|| {
        tag.attr("style").and_then(|style| {
            style.split(';').find_map(|decl| {
                let (key, value) = decl.split_once(':')?;
                (key.trim() == "text-align").then(|| value.trim().to_string())
            })
        })
    });
    match value.as_deref().map(str::trim) {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        Some("left") => Align::Left,
        _ => Align::None,
    }
}

/// HTML ブロックをパースする。HTML ブロックでなければ `None`。
fn parse_html_block(lines: &[&str], i: &mut usize, depth: usize) -> Option<Vec<Block>> {
    let first = html_block_tag(lines[*i])?;
    let name = first.name.clone();
    let align = html_align(&first);
    // 対応する閉じタグまで（無ければ空行まで）行を集める
    let mut collected: Vec<&str> = Vec::new();
    let mut tag_depth = 0usize;
    let mut closed = first.self_closing || matches!(name.as_str(), "hr" | "br");
    while *i < lines.len() {
        let line = lines[*i];
        if !collected.is_empty() && line.trim().is_empty() && !closed {
            break;
        }
        collected.push(line);
        *i += 1;
        if closed {
            break;
        }
        // この行内の同名タグで深さを数える
        let mut budget = InlineBudget::for_text(line);
        let mut pos = 0usize;
        while pos < line.len() {
            let Some(offset) = line[pos..].find('<') else {
                break;
            };
            pos += offset;
            match parse_html_tag(line, pos, &mut budget) {
                Some(tag) => {
                    if tag.name == name {
                        if tag.closing {
                            tag_depth = tag_depth.saturating_sub(1);
                            if tag_depth == 0 {
                                closed = true;
                            }
                        } else if !tag.self_closing {
                            tag_depth += 1;
                        }
                    }
                    pos = tag.end;
                }
                None => pos += 1,
            }
        }
        if closed {
            break;
        }
    }
    if is_dangerous_tag(&name) {
        return Some(Vec::new());
    }
    match name.as_str() {
        "hr" => return Some(vec![Block::Rule]),
        "br" => {
            return Some(vec![Block::Paragraph(vec![Span::plain("\n")])]);
        }
        _ => {}
    }
    // 外側の開き／閉じタグを取り除いた中身
    let joined = collected.join("\n");
    let trimmed = joined.trim_start();
    let mut budget = InlineBudget::for_text(trimmed);
    let open_end = parse_html_tag(trimmed, 0, &mut budget).map_or(0, |tag| tag.end);
    let mut inner = &trimmed[open_end..];
    // 末尾の対応閉じタグを取り除く
    if let Some(close_start) = inner.rfind("</") {
        let mut budget = InlineBudget::for_text(&inner[close_start..]);
        if let Some(tag) = parse_html_tag(&inner[close_start..], 0, &mut budget) {
            if tag.closing && tag.name == name && inner[close_start + tag.end..].trim().is_empty() {
                inner = &inner[..close_start];
            }
        }
    }
    let inner = inner.trim_matches('\n');
    let blocks = if let Some(level) = name
        .strip_prefix('h')
        .and_then(|digit| digit.parse::<u8>().ok())
        .filter(|level| (1..=6).contains(level))
    {
        vec![Block::Heading {
            level,
            spans: parse_inline(inner.trim()),
        }]
    } else if name == "pre" {
        vec![Block::Code {
            lang: None,
            text: inner.to_string(),
        }]
    } else if name == "summary" {
        let mut spans = parse_inline(inner.trim());
        for span in &mut spans {
            span.bold = true;
        }
        vec![Block::Paragraph(spans)]
    } else {
        // ul / ol / li は Markdown リストに寄せてから再帰パースする
        let transformed;
        let inner_text = if matches!(name.as_str(), "ul" | "ol" | "li") {
            transformed = inner
                .replace("<li>", "\n- ")
                .replace("</li>", "")
                .replace("<ul>", "")
                .replace("</ul>", "")
                .replace("<ol>", "")
                .replace("</ol>", "");
            transformed.as_str()
        } else {
            inner
        };
        let inner_lines: Vec<&str> = inner_text.split('\n').collect();
        parse_blocks(&inner_lines, depth + 1)
    };
    let blocks: Vec<Block> = blocks
        .into_iter()
        .filter(|block| !matches!(block, Block::Paragraph(spans) if spans.is_empty()))
        .collect();
    if name == "blockquote" {
        Some(vec![Block::Quote(blocks)])
    } else if align == Align::None {
        Some(blocks)
    } else {
        Some(vec![Block::Aligned { align, blocks }])
    }
}

/// `[!NOTE]` 形式のアラートマーカーを判定する。
/// マーカー後ろに本文が続く場合はその残りを返す。
fn parse_alert_marker(line: &str) -> Option<(AlertKind, &str)> {
    let rest = line.trim_start().strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = match rest[..close].to_ascii_uppercase().as_str() {
        "NOTE" => AlertKind::Note,
        "TIP" => AlertKind::Tip,
        "IMPORTANT" => AlertKind::Important,
        "WARNING" => AlertKind::Warning,
        "CAUTION" => AlertKind::Caution,
        _ => return None,
    };
    Some((kind, rest[close + 1..].trim_start()))
}

fn parse_quote(lines: &[&str], i: &mut usize, depth: usize) -> Block {
    let mut inner: Vec<String> = Vec::new();
    while *i < lines.len() {
        let line = lines[*i];
        if let Some(stripped) = strip_quote(line) {
            inner.push(stripped);
            *i += 1;
        } else if line.trim().is_empty() {
            // 空行の先に引用が続くなら引用内の段落区切りとして取り込む。
            let mut j = *i;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            if j < lines.len() && strip_quote(lines[j]).is_some() {
                inner.push(String::new());
                *i = j;
            } else {
                break;
            }
        } else if inner.last().is_some_and(|l| !l.trim().is_empty()) && !is_block_start(line) {
            // `>` のない継続行（遅延継続）。
            inner.push(line.to_string());
            *i += 1;
        } else {
            break;
        }
    }
    // GitHubアラート: 先頭行が [!NOTE] 等ならアラートブロックにする
    if let Some((kind, rest)) = inner.first().and_then(|l| parse_alert_marker(l)) {
        let mut body: Vec<String> = Vec::new();
        if !rest.trim().is_empty() {
            body.push(rest.to_string());
        }
        body.extend(inner.iter().skip(1).cloned());
        let refs: Vec<&str> = body.iter().map(String::as_str).collect();
        return Block::Alert {
            kind,
            blocks: parse_blocks(&refs, depth + 1),
        };
    }
    let refs: Vec<&str> = inner.iter().map(String::as_str).collect();
    Block::Quote(parse_blocks(&refs, depth + 1))
}

/// 引用マーカーを取り除いた行を返す。引用行でなければ `None`。
fn strip_quote(line: &str) -> Option<String> {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return None;
    }
    let expanded = strip_columns(line, indent)?;
    let rest = expanded.strip_prefix('>')?;
    let rest = rest
        .strip_prefix(' ')
        .or_else(|| rest.strip_prefix('\t'))
        .unwrap_or(rest);
    Some(rest.to_string())
}

fn parse_indented_code(lines: &[&str], i: &mut usize) -> Block {
    let mut body: Vec<String> = Vec::new();
    while *i < lines.len() {
        let line = lines[*i];
        if line.trim().is_empty() {
            // 後ろにインデント行が続く場合だけ空行を取り込む。
            let mut j = *i;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            if j < lines.len() && leading_indent_cols(lines[j]) >= 4 {
                body.resize(body.len() + (j - *i), String::new());
                *i = j;
                continue;
            }
            break;
        }
        if leading_indent_cols(line) < 4 {
            break;
        }
        body.push(strip_columns(line, 4).unwrap_or_default().into_owned());
        *i += 1;
    }
    Block::Code {
        lang: None,
        text: body.join("\n"),
    }
}

// --- 見出し・フェンス・水平線・Setext ---------------------------------------

fn parse_atx_heading(line: &str) -> Option<(u8, String)> {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return None;
    }
    let expanded = strip_columns(line, indent)?;
    let hashes = expanded.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &expanded[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut content = rest.trim().to_string();
    // 末尾の閉じ `#` 列を取り除く（空白で区切られている場合のみ）。
    let trailing = content.chars().rev().take_while(|c| *c == '#').count();
    if trailing > 0 {
        let before = &content[..content.len() - trailing];
        if before.is_empty() || before.ends_with([' ', '\t']) {
            content = before.trim_end().to_string();
        }
    }
    Some((hashes as u8, content))
}

struct Fence {
    ch: char,
    len: usize,
    lang: Option<String>,
}

fn parse_fence_start(line: &str) -> Option<Fence> {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return None;
    }
    let expanded = strip_columns(line, indent)?;
    let ch = expanded.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = expanded.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    let info = expanded[len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    let lang = info.split_whitespace().next().map(str::to_string);
    Some(Fence { ch, len, lang })
}

fn is_fence_end(line: &str, ch: char, len: usize) -> bool {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return false;
    }
    let Some(expanded) = strip_columns(line, indent) else {
        return false;
    };
    let run = expanded.chars().take_while(|c| *c == ch).count();
    run >= len && expanded[run..].trim().is_empty()
}

fn is_rule(line: &str) -> bool {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return false;
    }
    let Some(expanded) = strip_columns(line, indent) else {
        return false;
    };
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for c in expanded.chars() {
        match c {
            ' ' | '\t' => {}
            '-' | '*' | '_' => {
                if marker.is_some_and(|m| m != c) {
                    return false;
                }
                marker = Some(c);
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

/// Setext 見出しの下線ならレベルを返す（`===` は 1、`---` は 2）。
fn setext_level(line: &str) -> Option<u8> {
    let indent = leading_indent_cols(line);
    if indent > 3 {
        return None;
    }
    let expanded = strip_columns(line, indent)?;
    let trimmed = expanded.trim_end();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c == '=') {
        Some(1)
    } else if !trimmed.is_empty() && trimmed.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

// --- 表 ---------------------------------------------------------------------

/// `lines[i]` が表のヘッダ行で次行が区切り行なら、ヘッダセルと寄せを返す。
fn table_start(lines: &[&str], i: usize) -> Option<(Vec<String>, Vec<Align>)> {
    if i + 1 >= lines.len() {
        return None;
    }
    let header_line = lines[i];
    if leading_indent_cols(header_line) > 3
        || !header_line.contains('|')
        || parse_atx_heading(header_line).is_some()
        || parse_fence_start(header_line).is_some()
        || strip_quote(header_line).is_some()
    {
        return None;
    }
    let aligns = parse_table_aligns(lines[i + 1])?;
    let header = split_table_row(header_line);
    if header.len() != aligns.len() || header.iter().all(|c| c.is_empty()) {
        return None;
    }
    Some((header, aligns))
}

fn parse_table(lines: &[&str], i: &mut usize, header: Vec<String>, aligns: Vec<Align>) -> Block {
    let width = header.len();
    *i += 2; // ヘッダ行と区切り行
    let mut rows = Vec::new();
    while *i < lines.len() {
        let line = lines[*i];
        if line.trim().is_empty()
            || !line.contains('|')
            || parse_atx_heading(line).is_some()
            || parse_fence_start(line).is_some()
            || strip_quote(line).is_some()
        {
            break;
        }
        let mut cells = split_table_row(line);
        cells.resize(width, String::new());
        cells.truncate(width);
        rows.push(cells.iter().map(|c| parse_inline(c)).collect());
        *i += 1;
    }
    Block::Table {
        header: header.iter().map(|c| parse_inline(c)).collect(),
        aligns,
        rows,
    }
}

fn parse_table_aligns(line: &str) -> Option<Vec<Align>> {
    if leading_indent_cols(line) > 3 || !line.contains('|') || !line.contains('-') {
        return None;
    }
    let cells = split_table_row(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in &cells {
        let cell = cell.trim();
        if cell.is_empty() || !cell.chars().all(|c| matches!(c, '-' | ':')) || !cell.contains('-') {
            return None;
        }
        aligns.push(match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::None,
        });
    }
    Some(aligns)
}

/// 表の行をセルに分割する。`\|` とコードスパン内の `|` は区切りにしない。
fn split_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut chars = trimmed.chars().peekable();
    if trimmed.starts_with('|') {
        chars.next();
    }
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                cur.push('|');
            }
            '`' => {
                in_code = !in_code;
                cur.push(c);
            }
            '|' if !in_code => {
                cells.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    let ends_with_pipe = trimmed.ends_with('|') && !trimmed.ends_with("\\|");
    if !(ends_with_pipe && cur.trim().is_empty()) {
        cells.push(cur.trim().to_string());
    }
    cells
}

// --- リスト -----------------------------------------------------------------

struct ListMarker {
    indent: usize,
    ordered: bool,
    start: u64,
    /// 箇条書き記号（`-`/`*`/`+`）または番号の区切り（`.`/`)`）。
    /// 記号が変わると別リストになる（CommonMark 準拠）。
    signature: char,
    /// 項目本文が始まる列。継続行はこの列までインデントされている必要がある。
    content_col: usize,
    content: String,
}

fn parse_list_marker(line: &str) -> Option<ListMarker> {
    let indent = leading_indent_cols(line);
    let expanded = strip_columns(line, indent)?;
    let first = expanded.chars().next()?;
    let (ordered, start, signature, marker_width) = match first {
        '-' | '*' | '+' => (false, 0, first, 1),
        '0'..='9' => {
            let digits = expanded.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 9 {
                return None;
            }
            let delim = expanded[digits..].chars().next()?;
            if delim != '.' && delim != ')' {
                return None;
            }
            let start: u64 = expanded[..digits].parse().ok()?;
            (true, start, delim, digits + 1)
        }
        _ => return None,
    };
    let rest = &expanded[marker_width..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let spaces: usize = rest
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    let blank = rest.trim().is_empty();
    let (content, content_col) = if blank || spaces >= 5 {
        // 空項目・空白が多すぎる場合はマーカー直後 1 列が本文開始位置。
        let content = if blank {
            String::new()
        } else {
            let first_ws = rest.chars().next().map_or(0, char::len_utf8);
            rest[first_ws..].to_string()
        };
        (content, indent + marker_width + 1)
    } else {
        (
            rest.trim_start_matches([' ', '\t']).to_string(),
            indent + marker_width + spaces,
        )
    };
    Some(ListMarker {
        indent,
        ordered,
        start,
        signature,
        content_col,
        content,
    })
}

fn parse_list(lines: &[&str], i: &mut usize, depth: usize) -> Block {
    let first = parse_list_marker(lines[*i]).expect("呼び出し側で確認済み");
    let (ordered, start, signature, base_indent) =
        (first.ordered, first.start, first.signature, first.indent);
    let mut items = Vec::new();
    while *i < lines.len() {
        let Some(marker) = parse_list_marker(lines[*i]) else {
            break;
        };
        if marker.ordered != ordered
            || marker.signature != signature
            || marker.indent < base_indent
            || marker.indent > base_indent + 1
        {
            break;
        }
        let content_col = marker.content_col;
        let mut item_lines: Vec<String> = vec![marker.content];
        *i += 1;
        // 項目に属する行を集める。
        while *i < lines.len() {
            let line = lines[*i];
            if line.trim().is_empty() {
                let mut j = *i;
                while j < lines.len() && lines[j].trim().is_empty() {
                    j += 1;
                }
                if j < lines.len() && leading_indent_cols(lines[j]) >= content_col {
                    // 空行の先にインデントされた継続（ネストや後続段落）。
                    item_lines.push(String::new());
                    *i = j;
                    continue;
                }
                // 次の項目か、リストの終わり。空行は読み飛ばす。
                *i = j;
                break;
            }
            if leading_indent_cols(line) >= content_col {
                item_lines.push(
                    strip_columns(line, content_col)
                        .unwrap_or_default()
                        .into_owned(),
                );
                *i += 1;
                continue;
            }
            if is_block_start(line) {
                break;
            }
            // インデントのない継続行（遅延継続）。
            item_lines.push(line.to_string());
            *i += 1;
        }
        items.push(make_list_item(item_lines, depth));
    }
    Block::List {
        ordered,
        start,
        items,
    }
}

fn make_list_item(mut item_lines: Vec<String>, depth: usize) -> ListItem {
    let mut checked = None;
    if let Some(first) = item_lines.first_mut() {
        let trimmed = first.trim_start().to_string();
        for (prefix, value) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                if rest.is_empty() || rest.starts_with([' ', '\t']) {
                    checked = Some(value);
                    *first = rest.trim_start_matches([' ', '\t']).to_string();
                    break;
                }
            }
        }
    }
    let refs: Vec<&str> = item_lines.iter().map(String::as_str).collect();
    let mut blocks = parse_blocks(&refs, depth + 1).into_iter();
    let (spans, children) = match blocks.next() {
        Some(Block::Paragraph(spans)) => (spans, blocks.collect()),
        Some(other) => {
            let mut children = vec![other];
            children.extend(blocks);
            (Vec::new(), children)
        }
        None => (Vec::new(), Vec::new()),
    };
    ListItem {
        spans,
        checked,
        children,
    }
}

// --- インデント -------------------------------------------------------------

/// 行頭の空白の列数（タブは 4 列タブストップで数える）。
fn leading_indent_cols(line: &str) -> usize {
    let mut col = 0usize;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col += 4 - (col % 4),
            _ => break,
        }
    }
    col
}

/// 行頭から `cols` 列分のインデントを取り除く。
/// タブが途中で切れる場合は残りをスペースで補う。
/// インデントが足りなければ `None`。
/// 判定だけの呼び出しで長大行をコピーしないよう、可能な場合は借用を返す。
fn strip_columns<'a>(line: &'a str, cols: usize) -> Option<std::borrow::Cow<'a, str>> {
    if cols == 0 {
        return Some(std::borrow::Cow::Borrowed(line));
    }
    let mut col = 0usize;
    for (byte, c) in line.char_indices() {
        match c {
            ' ' => {
                col += 1;
                if col >= cols {
                    return Some(std::borrow::Cow::Borrowed(&line[byte + 1..]));
                }
            }
            '\t' => {
                let width = 4 - (col % 4);
                if col + width >= cols {
                    let rest = &line[byte + 1..];
                    let leftover = col + width - cols;
                    return Some(std::borrow::Cow::Owned(format!(
                        "{}{rest}",
                        " ".repeat(leftover)
                    )));
                }
                col += width;
            }
            _ => return None,
        }
    }
    // 空白だけの行でちょうど／余分に消費した場合。
    if col >= cols {
        Some(std::borrow::Cow::Borrowed(""))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// インラインパース
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    underline: bool,
    sub: bool,
    sup: bool,
    kbd: bool,
    link: Option<String>,
}

fn span_from(style: &Style, text: String, image: Option<String>) -> Span {
    let mut span = Span::plain(text);
    span.bold = style.bold;
    span.italic = style.italic;
    span.strike = style.strike;
    span.code = style.code;
    span.underline = style.underline;
    span.sub = style.sub;
    span.sup = style.sup;
    span.kbd = style.kbd;
    span.link = style.link.clone();
    span.image = image;
    span
}

/// スパンを追加する。同じ装飾の隣接スパンは結合し、空スパンは捨てる
/// （alt の空な画像だけは残す）。
fn push_span(spans: &mut Vec<Span>, span: Span) {
    if span.text.is_empty() && span.image.is_none() {
        return;
    }
    if span.image.is_none() {
        if let Some(last) = spans.last_mut() {
            if last.image.is_none()
                && last.bold == span.bold
                && last.italic == span.italic
                && last.strike == span.strike
                && last.code == span.code
                && last.underline == span.underline
                && last.sub == span.sub
                && last.sup == span.sup
                && last.kbd == span.kbd
                && last.link == span.link
            {
                last.text.push_str(&span.text);
                return;
            }
        }
    }
    spans.push(span);
}

fn flush_plain(spans: &mut Vec<Span>, plain: &mut String, style: &Style) {
    if !plain.is_empty() {
        let text = std::mem::take(plain);
        push_span(spans, span_from(style, text, None));
    }
}

fn parse_inline_with(
    text: &str,
    style: &Style,
    depth: usize,
    budget: &mut InlineBudget,
) -> Vec<Span> {
    if depth > MAX_DEPTH {
        return vec![span_from(style, text.to_string(), None)];
    }
    let mut spans: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let mut i = 0usize;
    let mut prev_char: Option<char> = None;
    // リンクにならない `[` が大量にある入力でも二乗にならないよう、
    // 次の `](` の位置を覚えておく。
    let mut cached_link_paren: Option<usize> = None;
    let mut link_dead = false;

    while i < text.len() {
        if budget.exhausted() {
            // 探索予算切れ: 残りは素のテキストとして扱い、二乗時間を避ける。
            plain.push_str(&text[i..]);
            break;
        }
        let rest = &text[i..];
        let ch = rest.chars().next().expect("i は文字境界");
        if ch == '\\' {
            match rest[1..].chars().next() {
                Some('\n') => {
                    plain.push('\n');
                    i += 2;
                    prev_char = Some('\n');
                }
                Some(next) if next.is_ascii_punctuation() => {
                    plain.push(next);
                    i += 1 + next.len_utf8();
                    prev_char = Some(next);
                }
                _ => {
                    plain.push('\\');
                    i += 1;
                    prev_char = Some('\\');
                }
            }
        } else if ch == '&' {
            if let Some((decoded, consumed)) = decode_entity(rest) {
                plain.push(decoded);
                i += consumed;
                prev_char = Some(decoded);
            } else {
                plain.push('&');
                i += 1;
                prev_char = Some('&');
            }
        } else if ch == '`' {
            let run = count_run(rest, '`');
            if let Some((content_start, content_end, end)) = find_code_span(text, i, run, budget) {
                flush_plain(&mut spans, &mut plain, style);
                let mut code_style = style.clone();
                code_style.code = true;
                let content = normalize_code_span(&text[content_start..content_end]);
                push_span(&mut spans, span_from(&code_style, content, None));
                i = end;
            } else {
                for _ in 0..run {
                    plain.push('`');
                }
                i += run;
            }
            prev_char = Some('`');
        } else if ch == '[' || (ch == '!' && rest.starts_with("![")) {
            let bracket = if ch == '!' { i + 1 } else { i };
            let possible = if link_dead {
                false
            } else if cached_link_paren.is_some_and(|p| p >= bracket) {
                true
            } else {
                cached_link_paren = text[bracket..].find("](").map(|p| bracket + p);
                if cached_link_paren.is_none() {
                    link_dead = true;
                }
                cached_link_paren.is_some()
            };
            let parsed = if possible {
                parse_link_like(text, i, budget)
            } else {
                None
            };
            match parsed {
                Some((label, dest, true, end)) => {
                    flush_plain(&mut spans, &mut plain, style);
                    // alt は装飾を取り除いた素のテキストにする。
                    let alt: String =
                        parse_inline_with(&label, &Style::default(), depth + 1, budget)
                            .iter()
                            .map(|s| s.text.as_str())
                            .collect();
                    push_span(&mut spans, span_from(style, alt, Some(dest)));
                    i = end;
                    prev_char = Some(')');
                }
                Some((label, dest, false, end)) => {
                    flush_plain(&mut spans, &mut plain, style);
                    let mut link_style = style.clone();
                    link_style.link = Some(dest.clone());
                    if label.is_empty() {
                        push_span(&mut spans, span_from(&link_style, dest, None));
                    } else {
                        for span in parse_inline_with(&label, &link_style, depth + 1, budget) {
                            push_span(&mut spans, span);
                        }
                    }
                    i = end;
                    prev_char = Some(')');
                }
                None => {
                    plain.push(ch);
                    i += ch.len_utf8();
                    prev_char = Some(ch);
                }
            }
        } else if ch == '<' {
            if let Some((label, dest, end)) = parse_autolink(text, i, budget) {
                flush_plain(&mut spans, &mut plain, style);
                let mut link_style = style.clone();
                link_style.link = Some(dest);
                push_span(&mut spans, span_from(&link_style, label, None));
                i = end;
                prev_char = Some('>');
            } else if let Some(tag) = parse_html_tag(text, i, budget) {
                let end = tag.end;
                if tag.closing {
                    // 対応する開きタグ側で処理済み（単独の閉じタグは捨てる）
                    i = end;
                } else if is_dangerous_tag(&tag.name) {
                    // script 等は中身ごと取り除く
                    i = skip_html_element(text, &tag, budget);
                } else if tag.name == "br" {
                    plain.push('\n');
                    i = end;
                } else if tag.name == "img" {
                    if let Some(src) = tag.attr("src").filter(|src| !src.trim().is_empty()) {
                        flush_plain(&mut spans, &mut plain, style);
                        let mut span = span_from(
                            style,
                            tag.attr("alt").unwrap_or_default(),
                            Some(src.trim().to_string()),
                        );
                        span.image_width = tag.attr("width").and_then(|v| parse_dim(&v));
                        span.image_height = tag.attr("height").and_then(|v| parse_dim(&v));
                        push_span(&mut spans, span);
                    }
                    i = end;
                } else if tag.self_closing {
                    i = end;
                } else if let Some(inner_style) = html_inline_style(&tag, style) {
                    // <b>...</b> 等。閉じタグがあれば中身を装飾付きで再帰解析、
                    // なければタグだけ捨てて続きを通常解析する
                    match find_html_close(text, end, &tag.name, budget) {
                        Some((inner_end, after_close)) => {
                            flush_plain(&mut spans, &mut plain, style);
                            for span in parse_inline_with(
                                &text[end..inner_end],
                                &inner_style,
                                depth + 1,
                                budget,
                            ) {
                                push_span(&mut spans, span);
                            }
                            i = after_close;
                        }
                        None => i = end,
                    }
                } else {
                    // span / font 等の未知・透明タグはタグだけ捨てる
                    i = end;
                }
                prev_char = Some('>');
            } else {
                plain.push('<');
                i += 1;
                prev_char = Some('<');
            }
        } else if ch == '~' && rest.starts_with("~~") && !rest.starts_with("~~~") {
            let content_start = i + 2;
            let opens = text[content_start..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace());
            let closing = if opens {
                find_closing_strike(text, content_start, budget)
            } else {
                None
            };
            match closing {
                Some(close_start) => {
                    flush_plain(&mut spans, &mut plain, style);
                    let mut strike_style = style.clone();
                    strike_style.strike = true;
                    for span in parse_inline_with(
                        &text[content_start..close_start],
                        &strike_style,
                        depth + 1,
                        budget,
                    ) {
                        push_span(&mut spans, span);
                    }
                    i = close_start + 2;
                    prev_char = Some('~');
                }
                None => {
                    plain.push_str("~~");
                    i += 2;
                    prev_char = Some('~');
                }
            }
        } else if ch == '*' || ch == '_' {
            let run = count_run(rest, ch);
            // `_` は単語の途中では強調にしない（snake_case 対策）。
            let boundary_ok =
                ch == '*' || !prev_char.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let content_start = i + run;
            let first = text[content_start..].chars().next();
            let mut handled = false;
            if boundary_ok && first.is_some_and(|c| !c.is_whitespace()) {
                let candidates: &[usize] = match run {
                    1 => &[1],
                    2 => &[2, 1],
                    _ => &[3, 2, 1],
                };
                for &len in candidates {
                    let Some((close_start, close_run)) =
                        find_closing_emphasis(text, content_start, ch, len, 0, budget)
                    else {
                        continue;
                    };
                    // 閉じ記号が余る分は中身の末尾に含める
                    // （`**太字 *斜体***` の最後の `*` が斜体を閉じる形）。
                    let extra = close_run - len;
                    let content = &text[content_start..close_start + extra];
                    if content.trim().is_empty() {
                        continue;
                    }
                    // 開き記号が余る分（`***a**` の先頭 `*` など）は素の文字。
                    for _ in len..run {
                        plain.push(ch);
                    }
                    flush_plain(&mut spans, &mut plain, style);
                    let mut emph_style = style.clone();
                    match len {
                        1 => emph_style.italic = true,
                        2 => emph_style.bold = true,
                        _ => {
                            emph_style.bold = true;
                            emph_style.italic = true;
                        }
                    }
                    for span in parse_inline_with(content, &emph_style, depth + 1, budget) {
                        push_span(&mut spans, span);
                    }
                    i = close_start + close_run;
                    prev_char = Some(ch);
                    handled = true;
                    break;
                }
            }
            if !handled {
                for _ in 0..run {
                    plain.push(ch);
                }
                i += run;
                prev_char = Some(ch);
            }
        } else {
            plain.push(ch);
            i += ch.len_utf8();
            prev_char = Some(ch);
        }
    }
    flush_plain(&mut spans, &mut plain, style);
    spans
}

fn count_run(s: &str, ch: char) -> usize {
    s.chars().take_while(|c| *c == ch).count()
}

/// コードスパンの閉じを探す。戻り値は (中身の開始, 中身の終了, 全体の終了)。
fn find_code_span(
    text: &str,
    start: usize,
    run: usize,
    budget: &mut InlineBudget,
) -> Option<(usize, usize, usize)> {
    let content_start = start + run;
    let mut i = content_start;
    while i < text.len() {
        if !budget.charge(1) {
            return None;
        }
        if text[i..].starts_with('`') {
            let closing_run = count_run(&text[i..], '`');
            if closing_run == run {
                return Some((content_start, i, i + closing_run));
            }
            i += closing_run;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

fn normalize_code_span(content: &str) -> String {
    let mut s = content.replace(['\n', '\r'], " ");
    if s.len() >= 2 && s.starts_with(' ') && s.ends_with(' ') && !s.trim().is_empty() {
        s.remove(0);
        s.pop();
    }
    s
}

/// 強調の閉じ記号を探す。戻り値は (閉じ記号列の開始, その長さ)。
/// コードスパンとエスケープの中は読み飛ばす。
fn find_closing_emphasis(
    text: &str,
    from: usize,
    ch: char,
    len: usize,
    depth: usize,
    budget: &mut InlineBudget,
) -> Option<(usize, usize)> {
    let mut i = from;
    let mut prev: Option<char> = None;
    while i < text.len() {
        if !budget.charge(1) {
            return None;
        }
        let rest = &text[i..];
        let c = rest.chars().next().expect("i は文字境界");
        if c == '\\' {
            i += 1;
            if let Some(next) = text[i..].chars().next() {
                prev = Some(next);
                i += next.len_utf8();
            }
            continue;
        }
        if c == '`' {
            let run = count_run(rest, '`');
            match find_code_span(text, i, run, budget) {
                Some((_, _, end)) => i = end,
                None => i += run,
            }
            prev = Some('`');
            continue;
        }
        if c == ch {
            let run = count_run(rest, ch);
            // 斜体の中の太字（`*斜体 **太字** 続き*`）は丸ごと読み飛ばす。
            if len == 1 && run >= 2 && depth < 8 {
                let nested_len = run.min(3);
                let after = text[i + run..].chars().next();
                if after.is_some_and(|n| !n.is_whitespace()) {
                    if let Some((close_start, _)) =
                        find_closing_emphasis(text, i + run, ch, nested_len, depth + 1, budget)
                    {
                        // 閉じ列のうち nested_len 分だけ消費し、余りは外側に残す。
                        i = close_start + nested_len;
                        prev = Some(ch);
                        continue;
                    }
                }
            }
            if run >= len && i > from && prev.is_some_and(|p| !p.is_whitespace()) {
                if ch == '_' {
                    // `_` は単語の途中では閉じない。
                    let next = text[i + run..].chars().next();
                    if next.is_some_and(|n| n.is_alphanumeric() || n == '_') {
                        i += run;
                        prev = Some(ch);
                        continue;
                    }
                }
                return Some((i, run));
            }
            i += run;
            prev = Some(ch);
            continue;
        }
        prev = Some(c);
        i += c.len_utf8();
    }
    None
}

fn find_closing_strike(text: &str, from: usize, budget: &mut InlineBudget) -> Option<usize> {
    let mut i = from;
    let mut prev: Option<char> = None;
    while i < text.len() {
        if !budget.charge(1) {
            return None;
        }
        let rest = &text[i..];
        let c = rest.chars().next().expect("i は文字境界");
        if c == '\\' {
            i += 1;
            if let Some(next) = text[i..].chars().next() {
                prev = Some(next);
                i += next.len_utf8();
            }
            continue;
        }
        if c == '`' {
            let run = count_run(rest, '`');
            match find_code_span(text, i, run, budget) {
                Some((_, _, end)) => i = end,
                None => i += run,
            }
            prev = Some('`');
            continue;
        }
        if rest.starts_with("~~") && i > from && prev.is_some_and(|p| !p.is_whitespace()) {
            return Some(i);
        }
        prev = Some(c);
        i += c.len_utf8();
    }
    None
}

/// `[label](dest)` / `![label](dest)` をパースする。
/// 戻り値は (ラベル, 宛先, 画像かどうか, 全体の終了位置)。
fn parse_link_like(
    text: &str,
    start: usize,
    budget: &mut InlineBudget,
) -> Option<(String, String, bool, usize)> {
    let image = text[start..].starts_with("![");
    let label_start = start + if image { 2 } else { 1 };
    // 対応する `]` を探す（角括弧のネスト・コード・エスケープを考慮）。
    let mut depth = 1usize;
    let mut i = label_start;
    while i < text.len() {
        if !budget.charge(1) {
            return None;
        }
        let rest = &text[i..];
        let c = rest.chars().next().expect("i は文字境界");
        match c {
            '\\' => {
                i += 1;
                if let Some(next) = text[i..].chars().next() {
                    i += next.len_utf8();
                }
            }
            '`' => {
                let run = count_run(rest, '`');
                match find_code_span(text, i, run, budget) {
                    Some((_, _, end)) => i = end,
                    None => i += run,
                }
            }
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            _ => i += c.len_utf8(),
        }
    }
    if depth != 0 {
        return None;
    }
    let label = text[label_start..i].to_string();
    let mut pos = i + 1;
    if !text[pos..].starts_with('(') {
        return None;
    }
    pos = skip_whitespace(text, pos + 1, budget);
    let dest = if text[pos..].starts_with('<') {
        let close = match text[pos..].find('>') {
            Some(close) => {
                if !budget.charge(close) {
                    return None;
                }
                close
            }
            None => {
                budget.charge(text.len() - pos);
                return None;
            }
        };
        let dest = &text[pos + 1..pos + close];
        if dest.contains('\n') {
            return None;
        }
        let dest = dest.to_string();
        pos += close + 1;
        dest
    } else {
        let mut dest = String::new();
        let mut paren_depth = 0usize;
        while pos < text.len() {
            if !budget.charge(1) {
                return None;
            }
            let c = text[pos..].chars().next().expect("pos は文字境界");
            if c.is_whitespace() {
                break;
            }
            if c == '\\' {
                if let Some(next) = text[pos + 1..].chars().next() {
                    if next.is_ascii_punctuation() {
                        dest.push(next);
                        pos += 1 + next.len_utf8();
                        continue;
                    }
                }
            }
            if c == '(' {
                paren_depth += 1;
            } else if c == ')' {
                if paren_depth == 0 {
                    break;
                }
                paren_depth -= 1;
            }
            dest.push(c);
            pos += c.len_utf8();
        }
        dest
    };
    let after_dest = pos;
    pos = skip_whitespace(text, pos, budget);
    // タイトル（`"..."` / `'...'`）があれば読み飛ばす。
    if pos > after_dest {
        if let Some(quote) = text[pos..]
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
        {
            let title_start = pos + 1;
            let close = match text[title_start..].find(quote) {
                Some(close) => {
                    if !budget.charge(close) {
                        return None;
                    }
                    close
                }
                None => {
                    budget.charge(text.len() - title_start);
                    return None;
                }
            };
            pos = skip_whitespace(text, title_start + close + 1, budget);
        }
    }
    if !text[pos..].starts_with(')') {
        return None;
    }
    Some((label, decode_entities(&dest), image, pos + 1))
}

fn skip_whitespace(text: &str, mut pos: usize, budget: &mut InlineBudget) -> usize {
    while pos < text.len() {
        let c = text[pos..].chars().next().expect("pos は文字境界");
        if !c.is_whitespace() {
            break;
        }
        if !budget.charge(1) {
            break;
        }
        pos += c.len_utf8();
    }
    pos
}

/// `<https://...>` 形式の自動リンク。戻り値は (表示テキスト, 宛先, 終了位置)。
fn parse_autolink(
    text: &str,
    start: usize,
    budget: &mut InlineBudget,
) -> Option<(String, String, usize)> {
    let close = match text[start..].find('>') {
        Some(close) => {
            if !budget.charge(close) {
                return None;
            }
            close
        }
        None => {
            budget.charge(text.len() - start);
            return None;
        }
    };
    let inner = &text[start + 1..start + close];
    if inner.is_empty() || inner.chars().any(|c| c.is_whitespace() || c == '<') {
        return None;
    }
    let is_url = inner.split_once("://").is_some_and(|(scheme, rest)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !rest.is_empty()
    }) || inner.starts_with("mailto:");
    if is_url {
        return Some((inner.to_string(), inner.to_string(), start + close + 1));
    }
    // メールアドレス
    if let Some((local, domain)) = inner.split_once('@') {
        if !local.is_empty()
            && domain.contains('.')
            && !inner.contains('/')
            && inner.chars().all(|c| !c.is_whitespace())
        {
            return Some((
                inner.to_string(),
                format!("mailto:{inner}"),
                start + close + 1,
            ));
        }
    }
    None
}

/// パースした HTML タグ。
struct HtmlTag {
    /// 小文字のタグ名（コメントは `!--`）。
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(String, String)>,
    /// タグ全体の終了位置（`>` の次）。
    end: usize,
}

impl HtmlTag {
    fn attr(&self, name: &str) -> Option<String> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }
}

/// script 等、中身ごと取り除くタグ。
fn is_dangerous_tag(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "iframe"
            | "object"
            | "embed"
            | "form"
            | "noscript"
            | "template"
            | "svg"
            | "math"
            | "link"
            | "meta"
            | "base"
            | "title"
            | "head"
    )
}

/// HTML タグを検出する。タグでなければ `None`。
fn parse_html_tag(text: &str, start: usize, budget: &mut InlineBudget) -> Option<HtmlTag> {
    let rest = &text[start..];
    if let Some(comment) = rest.strip_prefix("<!--") {
        let end = match comment.find("-->") {
            Some(end) => {
                if !budget.charge(end) {
                    return None;
                }
                end
            }
            None => {
                budget.charge(comment.len());
                return None;
            }
        };
        return Some(HtmlTag {
            name: "!--".to_string(),
            closing: false,
            self_closing: true,
            attrs: Vec::new(),
            end: start + 4 + end + 3,
        });
    }
    let mut chars = rest[1..].char_indices();
    let (_, first) = chars.next()?;
    let closing = first == '/';
    let name_start = if closing || first == '!' || first == '?' {
        2
    } else {
        1
    };
    if !closing && first != '!' && first != '?' && !first.is_ascii_alphabetic() {
        return None;
    }
    let after = &rest[name_start..];
    let name_len = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .count();
    if name_len == 0 && first != '!' && first != '?' {
        return None;
    }
    let name = after[..name_len].to_ascii_lowercase();
    let tail = &after[name_len..];
    // タグ名の直後は空白・`/`・`>` のいずれか。
    if !tail.starts_with([' ', '\t', '\n', '/', '>']) {
        return None;
    }
    // 属性値の引用符の中の `>` で切らないよう、引用符を考慮して探す
    let close = find_tag_close(tail, budget)?;
    let inner = &tail[..close];
    if inner.contains('<') {
        return None;
    }
    let self_closing = inner.trim_end().ends_with('/');
    Some(HtmlTag {
        attrs: parse_html_attrs(inner),
        name,
        closing,
        self_closing,
        end: start + name_start + name_len + close + 1,
    })
}

/// タグ内の `>` の位置（引用符の中は除く）を返す。
fn find_tag_close(tail: &str, budget: &mut InlineBudget) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (index, c) in tail.char_indices() {
        if !budget.charge(1) {
            return None;
        }
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '>' => return Some(index),
                _ => {}
            },
        }
    }
    None
}

/// 属性列（` src="a.png" width=60% alt='x'` 等）をパースする。
fn parse_html_attrs(inner: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !matches!(bytes[i], b'=' | b'/' | b'>')
            && !(bytes[i] as char).is_whitespace()
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = inner[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && (bytes[i] as char).is_whitespace() {
                i += 1;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let value = inner[value_start..i].to_string();
                i = (i + 1).min(bytes.len());
                value
            } else {
                let value_start = i;
                while i < bytes.len() && !(bytes[i] as char).is_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                inner[value_start..i].trim_end_matches('/').to_string()
            }
        } else {
            String::new()
        };
        attrs.push((name, decode_entities(&value)));
    }
    attrs
}

/// `60%` / `200` / `200px` 形式の寸法をパースする。
fn parse_dim(value: &str) -> Option<Dim> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        let percent: f32 = percent.trim().parse().ok()?;
        if percent > 0.0 {
            return Some(Dim::Percent(percent.round().min(1000.0) as u32));
        }
        return None;
    }
    let number = value
        .strip_suffix("px")
        .or_else(|| value.strip_suffix("PX"))
        .unwrap_or(value);
    let px: f32 = number.trim().parse().ok()?;
    if px > 0.0 {
        Some(Dim::Px(px.round().min(10000.0) as u32))
    } else {
        None
    }
}

/// インライン装飾タグなら、適用後のスタイルを返す。
/// 透明タグ（span 等）は `None`。
fn html_inline_style(tag: &HtmlTag, style: &Style) -> Option<Style> {
    let mut next = style.clone();
    match tag.name.as_str() {
        "b" | "strong" => next.bold = true,
        "i" | "em" => next.italic = true,
        "s" | "del" | "strike" => next.strike = true,
        "u" | "ins" => next.underline = true,
        "code" | "tt" | "samp" => next.code = true,
        "kbd" => next.kbd = true,
        "sub" => next.sub = true,
        "sup" => next.sup = true,
        "a" => {
            // href は http / https のみリンクにする（javascript: 等を弾く）
            if let Some(href) = tag.attr("href") {
                let href = href.trim();
                if href.starts_with("http://") || href.starts_with("https://") {
                    next.link = Some(href.to_string());
                }
            }
        }
        _ => return None,
    }
    Some(next)
}

/// 対応する閉じタグを探す。戻り値は (中身の終了, 閉じタグの終了)。
fn find_html_close(
    text: &str,
    from: usize,
    name: &str,
    budget: &mut InlineBudget,
) -> Option<(usize, usize)> {
    let mut depth = 1usize;
    let mut i = from;
    while i < text.len() {
        let Some(offset) = text[i..].find('<') else {
            budget.charge(text.len() - i);
            return None;
        };
        if !budget.charge(offset) {
            return None;
        }
        i += offset;
        match parse_html_tag(text, i, budget) {
            Some(tag) if tag.name == name => {
                if tag.closing {
                    depth -= 1;
                    if depth == 0 {
                        return Some((i, tag.end));
                    }
                } else if !tag.self_closing {
                    depth += 1;
                }
                i = tag.end;
            }
            Some(tag) => i = tag.end,
            None => i += 1,
        }
    }
    None
}

/// 危険タグの要素全体（閉じタグまで）を読み飛ばした終了位置。
fn skip_html_element(text: &str, tag: &HtmlTag, budget: &mut InlineBudget) -> usize {
    if tag.self_closing {
        return tag.end;
    }
    match find_html_close(text, tag.end, &tag.name, budget) {
        Some((_, after_close)) => after_close,
        None => text.len(),
    }
}

/// `&amp;` などの実体参照を 1 文字に復号する。
/// 戻り値は (文字, `&` から `;` までのバイト数)。
fn decode_entity(s: &str) -> Option<(char, usize)> {
    // バイト列で探す（マルチバイト文字の途中で切らないため）。
    let head = &s.as_bytes()[..s.len().min(12)];
    let semi = head.iter().position(|b| *b == b';')?;
    let body = &s[1..semi];
    let decoded = match body {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "laquo" => '«',
        "raquo" => '»',
        _ => {
            let num = body.strip_prefix('#')?;
            let value = if let Some(hex) = num.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                num.parse::<u32>().ok()?
            };
            if value == 0 {
                return None;
            }
            char::from_u32(value)?
        }
    };
    Some((decoded, semi + 1))
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        if s[i..].starts_with('&') {
            if let Some((decoded, consumed)) = decode_entity(&s[i..]) {
                out.push(decoded);
                i += consumed;
                continue;
            }
        }
        let c = s[i..].chars().next().expect("i は文字境界");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn paragraph_spans(block: &Block) -> &[Span] {
        match block {
            Block::Paragraph(spans) => spans,
            other => panic!("段落ではない: {other:?}"),
        }
    }

    #[test]
    fn empty_and_blank_input() {
        assert_eq!(parse(""), Vec::new());
        assert_eq!(parse("\n\n  \n"), Vec::new());
    }

    #[test]
    fn atx_headings() {
        let blocks =
            parse("# 見出し1\n\n### 見出し3 ###\n\n###### 深い\n\n####### 多すぎ\n\n#空白なし");
        assert_eq!(blocks.len(), 5);
        match &blocks[0] {
            Block::Heading { level, spans } => {
                assert_eq!(*level, 1);
                assert_eq!(texts(spans), "見出し1");
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            Block::Heading { level, spans } => {
                assert_eq!(*level, 3);
                assert_eq!(texts(spans), "見出し3"); // 末尾の ### は除去
            }
            other => panic!("{other:?}"),
        }
        match &blocks[2] {
            Block::Heading { level, .. } => assert_eq!(*level, 6),
            other => panic!("{other:?}"),
        }
        // # が 7 個・空白なしは段落
        assert_eq!(texts(paragraph_spans(&blocks[3])), "####### 多すぎ");
        assert_eq!(texts(paragraph_spans(&blocks[4])), "#空白なし");
    }

    #[test]
    fn heading_inline_styles() {
        let blocks = parse("## **太字**と`コード`");
        match &blocks[0] {
            Block::Heading { spans, .. } => {
                assert_eq!(spans.len(), 3);
                assert!(spans[0].bold);
                assert_eq!(spans[1].text, "と");
                assert!(spans[2].code);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn setext_headings() {
        let blocks = parse("タイトル\n===\n\n副題\n---\n\n本文");
        assert_eq!(blocks.len(), 3);
        match &blocks[0] {
            Block::Heading { level, spans } => {
                assert_eq!(*level, 1);
                assert_eq!(texts(spans), "タイトル");
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            Block::Heading { level, spans } => {
                assert_eq!(*level, 2);
                assert_eq!(texts(spans), "副題");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(texts(paragraph_spans(&blocks[2])), "本文");
    }

    #[test]
    fn paragraph_line_joining() {
        // 英語は空白で、日本語同士は空白なしでつなぐ
        let blocks = parse("hello\nworld\n\nこんにちは\n世界");
        assert_eq!(texts(paragraph_spans(&blocks[0])), "hello world");
        assert_eq!(texts(paragraph_spans(&blocks[1])), "こんにちは世界");
        // 行末 2 スペースはハードブレーク
        let blocks = parse("一行目  \n二行目");
        assert_eq!(texts(paragraph_spans(&blocks[0])), "一行目\n二行目");
    }

    #[test]
    fn inline_styles() {
        let spans = parse_inline("通常 **太字** *斜体* _斜体2_ ~~消し~~ `code` 終わり");
        assert_eq!(texts(&spans), "通常 太字 斜体 斜体2 消し code 終わり");
        assert!(
            spans
                .iter()
                .any(|s| s.text == "太字" && s.bold && !s.italic)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.text == "斜体" && s.italic && !s.bold)
        );
        assert!(spans.iter().any(|s| s.text == "斜体2" && s.italic));
        assert!(spans.iter().any(|s| s.text == "消し" && s.strike));
        assert!(spans.iter().any(|s| s.text == "code" && s.code));
    }

    #[test]
    fn inline_nested_emphasis() {
        let spans = parse_inline("**太字 *斜体* 戻る**");
        assert_eq!(texts(&spans), "太字 斜体 戻る");
        assert!(spans.iter().all(|s| s.bold));
        assert!(spans.iter().any(|s| s.text == "斜体" && s.italic));

        let spans = parse_inline("*斜体 **太字** 戻る*");
        assert_eq!(texts(&spans), "斜体 太字 戻る");
        assert!(spans.iter().all(|s| s.italic));
        assert!(spans.iter().any(|s| s.text == "太字" && s.bold));

        let spans = parse_inline("***両方***");
        assert_eq!(spans.len(), 1);
        assert!(spans[0].bold && spans[0].italic);

        // 末尾で重なる形
        let spans = parse_inline("**太字 *斜体***");
        assert_eq!(texts(&spans), "太字 斜体");
        assert!(spans.iter().any(|s| s.text == "斜体" && s.bold && s.italic));
    }

    #[test]
    fn inline_code_is_literal() {
        let spans = parse_inline("`**太字ではない**` と `` `バッククォート` ``");
        assert_eq!(texts(&spans), "**太字ではない** と `バッククォート`");
        assert!(spans[0].code);
        assert!(!spans[0].bold);
    }

    #[test]
    fn inline_escapes_and_underscores() {
        let spans = parse_inline(r"\*強調ではない\* と snake_case_name");
        assert_eq!(texts(&spans), "*強調ではない* と snake_case_name");
        assert!(spans.iter().all(|s| !s.italic));
        // 閉じのない記号はそのまま
        let spans = parse_inline("**閉じていない");
        assert_eq!(texts(&spans), "**閉じていない");
        // 計算式の * は強調にしない
        let spans = parse_inline("2 * 3 * 4");
        assert_eq!(texts(&spans), "2 * 3 * 4");
        assert!(spans.iter().all(|s| !s.italic));
    }

    #[test]
    fn inline_links_and_images() {
        let spans =
            parse_inline("[公式](https://example.com) と [題](https://example.com \"タイトル\")");
        assert_eq!(texts(&spans), "公式 と 題");
        assert_eq!(spans[0].link.as_deref(), Some("https://example.com"));

        // リンクテキスト内の装飾
        let spans = parse_inline("[**太字リンク**](https://example.com)");
        assert_eq!(spans.len(), 1);
        assert!(spans[0].bold);
        assert_eq!(spans[0].link.as_deref(), Some("https://example.com"));

        // 段落内の画像はスパン
        let spans = parse_inline("前 ![代替](img.png) 後");
        assert_eq!(texts(&spans), "前 代替 後");
        assert_eq!(spans[1].image.as_deref(), Some("img.png"));

        // 自動リンク
        let spans = parse_inline("<https://example.com/path> と <a@example.com>");
        assert_eq!(spans[0].link.as_deref(), Some("https://example.com/path"));
        assert_eq!(spans[2].link.as_deref(), Some("mailto:a@example.com"));

        // リンクにならない括弧
        let spans = parse_inline("[ただの角括弧] と [未完](https://example.com");
        assert_eq!(
            texts(&spans),
            "[ただの角括弧] と [未完](https://example.com"
        );
        assert!(spans.iter().all(|s| s.link.is_none()));
    }

    #[test]
    fn inline_entities_and_html_tags() {
        let spans = parse_inline("A &amp; B &lt;tag&gt; &#x3042; <b>太字タグ</b><br>次");
        assert_eq!(texts(&spans), "A & B <tag> あ 太字タグ\n次");
        // 不等号はタグ扱いしない
        let spans = parse_inline("a < b > c");
        assert_eq!(texts(&spans), "a < b > c");
        // 実体参照でない `&` の後に日本語が続いても壊れない
        let spans = parse_inline("&ああああああ; と &unknown;");
        assert_eq!(texts(&spans), "&ああああああ; と &unknown;");
    }

    #[test]
    fn bullet_and_ordered_lists() {
        let blocks = parse("- りんご\n- みかん\n\n3. 三番\n4. 四番");
        assert_eq!(blocks.len(), 2);
        match &blocks[0] {
            Block::List { ordered, items, .. } => {
                assert!(!ordered);
                assert_eq!(items.len(), 2);
                assert_eq!(texts(&items[0].spans), "りんご");
                assert_eq!(items[0].checked, None);
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            Block::List {
                ordered,
                start,
                items,
            } => {
                assert!(ordered);
                assert_eq!(*start, 3);
                assert_eq!(items.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        // 記号が変わると別リスト
        let blocks = parse("- a\n+ b");
        assert_eq!(blocks.len(), 2);
        // `1)` 形式
        let blocks = parse("1) 一\n2) 二");
        match &blocks[0] {
            Block::List { ordered, items, .. } => {
                assert!(ordered);
                assert_eq!(items.len(), 2);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn checklist() {
        let blocks = parse("- [ ] 未完了\n- [x] 完了\n- [X] 完了2\n- 通常");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items[0].checked, Some(false));
                assert_eq!(texts(&items[0].spans), "未完了");
                assert_eq!(items[1].checked, Some(true));
                assert_eq!(items[2].checked, Some(true));
                assert_eq!(items[3].checked, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nested_lists() {
        let blocks = parse("- 親1\n  - 子1\n  - 子2\n    - 孫\n- 親2");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert_eq!(texts(&items[0].spans), "親1");
                match &items[0].children[0] {
                    Block::List {
                        items: children, ..
                    } => {
                        assert_eq!(children.len(), 2);
                        assert_eq!(texts(&children[0].spans), "子1");
                        match &children[1].children[0] {
                            Block::List { items: grand, .. } => {
                                assert_eq!(texts(&grand[0].spans), "孫");
                            }
                            other => panic!("{other:?}"),
                        }
                    }
                    other => panic!("{other:?}"),
                }
                assert_eq!(texts(&items[1].spans), "親2");
            }
            other => panic!("{other:?}"),
        }
        // 4 スペースインデントのネストも拾う
        let blocks = parse("- 親\n    - 子");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert!(matches!(
                    items[0].children.first(),
                    Some(Block::List { .. })
                ));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn list_continuation_lines() {
        // 遅延継続とインデント継続
        let blocks = parse("- 一行目\n  続き\n- 次");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert_eq!(texts(&items[0].spans), "一行目続き");
            }
            other => panic!("{other:?}"),
        }
        // 空行を挟んだ後続段落は children へ
        let blocks = parse("- 項目\n\n  後続段落\n\n- 次");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert_eq!(texts(&items[0].spans), "項目");
                assert_eq!(texts(paragraph_spans(&items[0].children[0])), "後続段落");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn quote_recursive() {
        let blocks = parse("> 引用文\n> 続き\n\n本文");
        assert_eq!(blocks.len(), 2);
        match &blocks[0] {
            Block::Quote(inner) => {
                assert_eq!(inner.len(), 1);
                assert_eq!(texts(paragraph_spans(&inner[0])), "引用文続き");
            }
            other => panic!("{other:?}"),
        }
        // 引用の中の見出し・リスト・入れ子引用
        let blocks = parse("> # 見出し\n> - 項目\n>\n> > 入れ子");
        match &blocks[0] {
            Block::Quote(inner) => {
                assert!(matches!(inner[0], Block::Heading { level: 1, .. }));
                assert!(matches!(inner[1], Block::List { .. }));
                assert!(matches!(inner[2], Block::Quote(_)));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fenced_code() {
        let blocks = parse("```rust\nfn main() {}\n// # 見出しではない\n```\n\n~~~\n言語なし\n~~~");
        assert_eq!(blocks.len(), 2);
        match &blocks[0] {
            Block::Code { lang, text } => {
                assert_eq!(lang.as_deref(), Some("rust"));
                assert_eq!(text, "fn main() {}\n// # 見出しではない");
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            Block::Code { lang, text } => {
                assert_eq!(*lang, None);
                assert_eq!(text, "言語なし");
            }
            other => panic!("{other:?}"),
        }
        // 閉じフェンスがなければ末尾までコード
        let blocks = parse("```\n未完");
        match &blocks[0] {
            Block::Code { text, .. } => assert_eq!(text, "未完"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn indented_code() {
        let blocks = parse("本文\n\n    let x = 1;\n    let y = 2;\n\n次");
        assert_eq!(blocks.len(), 3);
        match &blocks[1] {
            Block::Code { lang, text } => {
                assert_eq!(*lang, None);
                assert_eq!(text, "let x = 1;\nlet y = 2;");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn table_with_aligns_and_inline() {
        let blocks = parse(
            "| 名前 | 値 | 備考 |\n| :--- | ---: | :---: |\n| **太字** | 42 | a \\| b |\n| 短い | 1 |",
        );
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            Block::Table {
                header,
                aligns,
                rows,
            } => {
                assert_eq!(header.len(), 3);
                assert_eq!(texts(&header[0]), "名前");
                assert_eq!(*aligns, vec![Align::Left, Align::Right, Align::Center]);
                assert_eq!(rows.len(), 2);
                assert!(rows[0][0][0].bold);
                assert_eq!(texts(&rows[0][2]), "a | b");
                // セル不足は空セルで補う
                assert_eq!(rows[1].len(), 3);
                assert!(rows[1][2].is_empty());
            }
            other => panic!("{other:?}"),
        }
        // 区切り行の列数が合わなければ表ではない
        let blocks = parse("| a | b |\n| --- |");
        assert!(matches!(blocks[0], Block::Paragraph(_)));
    }

    #[test]
    fn rules() {
        let blocks = parse("前\n\n---\n\n***\n\n_ _ _\n\n後");
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[1], Block::Rule);
        assert_eq!(blocks[2], Block::Rule);
        assert_eq!(blocks[3], Block::Rule);
    }

    #[test]
    fn standalone_image_block() {
        let blocks = parse("![代替テキスト](photo.jpg)\n\n前 ![inline](a.png) 後");
        match &blocks[0] {
            Block::Image { alt, src, .. } => {
                assert_eq!(alt, "代替テキスト");
                assert_eq!(src, "photo.jpg");
            }
            other => panic!("{other:?}"),
        }
        // 文中の画像は段落のまま
        assert!(matches!(blocks[1], Block::Paragraph(_)));
        // リンク付き画像は段落のまま（リンクを落とさない）
        let blocks = parse("[![alt](a.png)](https://example.com)");
        match &blocks[0] {
            Block::Paragraph(spans) => {
                assert_eq!(spans[0].image.as_deref(), Some("a.png"));
                assert_eq!(spans[0].link.as_deref(), Some("https://example.com"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn blocks_interrupt_paragraph() {
        let blocks = parse("本文\n# 見出し\n続き\n- 項目\n2. 番号は中断しない\n\n1. 番号リスト");
        assert!(matches!(blocks[0], Block::Paragraph(_)));
        assert!(matches!(blocks[1], Block::Heading { .. }));
        // 「続き」の段落はリストで中断される
        assert!(matches!(blocks[2], Block::Paragraph(_)));
        assert!(matches!(blocks[3], Block::List { ordered: false, .. }));
        // 2. は項目の継続行として取り込まれる
        match &blocks[3] {
            Block::List { items, .. } => assert_eq!(items.len(), 1),
            other => panic!("{other:?}"),
        }
        assert!(matches!(blocks[4], Block::List { ordered: true, .. }));
    }

    #[test]
    fn crlf_and_bom() {
        let blocks = parse("\u{feff}# 見出し\r\n\r\n本文\r\n");
        assert_eq!(blocks.len(), 2);
        assert!(matches!(blocks[0], Block::Heading { level: 1, .. }));
        assert_eq!(texts(paragraph_spans(&blocks[1])), "本文");
    }

    #[test]
    fn large_input_parses() {
        let mut src = String::new();
        for n in 0..2000 {
            src.push_str(&format!("## 見出し{n}\n\n段落 **太字{n}** と [リンク](https://example.com/{n})。\n\n- 項目{n}\n  - 子{n}\n\n"));
        }
        let blocks = parse(&src);
        assert_eq!(blocks.len(), 2000 * 3);
        // リンクにならない `[` の大量入力でも破綻しない
        let src = "[".repeat(50_000);
        let blocks = parse(&src);
        assert_eq!(blocks.len(), 1);
        // 深い引用でもスタックを溢れさせない
        let src = format!("{}深い", "> ".repeat(500));
        let blocks = parse(&src);
        assert_eq!(blocks.len(), 1);
    }

    #[test]
    fn readme_like_document_parses_to_the_end() {
        // 表・コード・リスト混じりの大きなREADME相当でも
        // 最後のセクションまでブロックが欠けないこと
        let mut src = String::from("# タイトル\n\n> [!WARNING]\n> **開発中**です。\n\n");
        for n in 0..20 {
            src.push_str(&format!(
                "## セクション{n}\n\n段落 `CODE{n}:` と **太字**。長い日本語の文章が続きます。\n\n| 機能 | 内容 |\n|---|---|\n| 項目{n} | 説明{n}、キー `F{n}` / `Ctrl+F` |\n| 別項目 | 長い説明文がここに入ります。折り返し確認用です。 |\n\n```bash\ncargo run -p app{n}\n```\n\n- 箇条書き{n}\n- 二つ目\n\n"
            ));
        }
        src.push_str("## ライセンス\n\nMIT ライセンスです。\n");
        let blocks = parse(&src);
        // 先頭: 見出し+引用、各セクション: 見出し+段落+表+コード+リスト、末尾: 見出し+段落
        assert_eq!(blocks.len(), 2 + 20 * 5 + 2);
        match blocks.last().unwrap() {
            Block::Paragraph(spans) => assert_eq!(texts(spans), "MIT ライセンスです。"),
            other => panic!("{other:?}"),
        }
        // 表が全部残っていること
        let tables = blocks
            .iter()
            .filter(|b| matches!(b, Block::Table { .. }))
            .count();
        assert_eq!(tables, 20);
    }

    #[test]
    fn github_alerts() {
        for (marker, kind) in [
            ("NOTE", AlertKind::Note),
            ("TIP", AlertKind::Tip),
            ("IMPORTANT", AlertKind::Important),
            ("WARNING", AlertKind::Warning),
            ("CAUTION", AlertKind::Caution),
        ] {
            let blocks = parse(&format!("> [!{marker}]\n> 本文 **太字**\n"));
            match &blocks[0] {
                Block::Alert { kind: k, blocks } => {
                    assert_eq!(*k, kind);
                    assert_eq!(blocks.len(), 1);
                    assert!(matches!(blocks[0], Block::Paragraph(_)));
                }
                other => panic!("{other:?}"),
            }
        }
        // マーカーと同じ行に本文が続く形・小文字も許容
        let blocks = parse("> [!note] テスト\n> 続き\n");
        match &blocks[0] {
            Block::Alert { kind, blocks } => {
                assert_eq!(*kind, AlertKind::Note);
                assert_eq!(blocks.len(), 1);
            }
            other => panic!("{other:?}"),
        }
        // 通常の引用はアラートにならない
        let blocks = parse("> [!UNKNOWN]\n> 本文\n");
        assert!(matches!(blocks[0], Block::Quote(_)));
        let blocks = parse("> ただの引用\n");
        assert!(matches!(blocks[0], Block::Quote(_)));
    }
    #[test]
    fn html_centered_image_block() {
        let src = "<p align=\"center\">\n  <img src=\"img/header.png\" width=\"60%\"/>\n  <br>\n</p>\n\n本文";
        let blocks = parse(src);
        assert_eq!(blocks.len(), 2);
        match &blocks[0] {
            Block::Aligned { align, blocks } => {
                assert_eq!(*align, Align::Center);
                // 画像段落（+ <br> の空行相当）が入る
                let image_span = blocks.iter().find_map(|block| match block {
                    Block::Paragraph(spans) => {
                        spans.iter().find(|span| span.image.is_some()).cloned()
                    }
                    Block::Image {
                        alt, src, width, ..
                    } => Some(Span {
                        text: alt.clone(),
                        image: Some(src.clone()),
                        image_width: *width,
                        ..Span::default()
                    }),
                    _ => None,
                });
                let span = image_span.expect("画像スパンがある");
                assert_eq!(span.image.as_deref(), Some("img/header.png"));
                assert_eq!(span.image_width, Some(Dim::Percent(60)));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(texts(paragraph_spans(&blocks[1])), "本文");
    }

    #[test]
    fn html_badge_links() {
        let src = "<p align=\"center\">\n  <a href=\"https://github.com/x/y/releases/latest\" style=\"text-decoration: none;\">\n    <img src=\"https://img.shields.io/github/release/x/y.svg?style=for-the-badge&logo=github\" alt=\"Release\" />\n  </a>\n  <a href=\"https://example.com\"><img src=\"https://img.shields.io/badge/a-b.svg\" alt=\"B\" /></a>\n</p>";
        let blocks = parse(src);
        assert_eq!(blocks.len(), 1);
        let Block::Aligned { align, blocks } = &blocks[0] else {
            panic!("{:?}", blocks[0]);
        };
        assert_eq!(*align, Align::Center);
        let spans: Vec<Span> = blocks
            .iter()
            .flat_map(|block| match block {
                Block::Paragraph(spans) => spans.clone(),
                _ => Vec::new(),
            })
            .collect();
        let images: Vec<&Span> = spans.iter().filter(|span| span.image.is_some()).collect();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].text, "Release");
        assert_eq!(
            images[0].link.as_deref(),
            Some("https://github.com/x/y/releases/latest")
        );
        assert!(
            images[0]
                .image
                .as_deref()
                .is_some_and(|src| src.starts_with("https://img.shields.io/"))
        );
        assert_eq!(images[1].link.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn html_inline_styles() {
        let spans = parse_inline(
            "<b>太</b><strong>強</strong> <i>斜</i><em>調</em> <code>code</code> <kbd>Ctrl</kbd> H<sub>2</sub>O x<sup>2</sup> <u>下線</u>",
        );
        assert_eq!(texts(&spans), "太強 斜調 code Ctrl H2O x2 下線");
        assert!(spans.iter().any(|s| s.text == "太強" && s.bold));
        assert!(spans.iter().any(|s| s.text == "斜調" && s.italic));
        assert!(spans.iter().any(|s| s.text == "code" && s.code));
        assert!(spans.iter().any(|s| s.text == "Ctrl" && s.kbd));
        assert!(spans.iter().any(|s| s.text == "2" && s.sub));
        assert!(spans.iter().any(|s| s.text == "2" && s.sup));
        assert!(spans.iter().any(|s| s.text == "下線" && s.underline));
    }

    #[test]
    fn html_dangerous_tags_removed() {
        let blocks = parse("前\n\n<script>alert(1)</script>\n\n後 <script>x</script> 続き");
        let all: String = blocks
            .iter()
            .map(|block| match block {
                Block::Paragraph(spans) => texts(spans),
                _ => String::new(),
            })
            .collect();
        assert!(!all.contains("alert"), "{all}");
        assert!(all.contains("前") && all.contains("後") && all.contains("続き"));
        // javascript: リンクはリンクにしない
        let spans = parse_inline("<a href=\"javascript:alert(1)\">押すな</a>");
        assert_eq!(texts(&spans), "押すな");
        assert!(spans.iter().all(|s| s.link.is_none()));
    }

    #[test]
    fn html_block_variants() {
        // 見出しタグ + align、hr、div内のMarkdown
        let blocks = parse(
            "<h2 align=\"center\">タイトル</h2>\n\n<hr>\n\n<div>\n\n**太字**の段落\n\n</div>",
        );
        assert!(
            matches!(&blocks[0], Block::Aligned { align: Align::Center, blocks }
            if matches!(&blocks[0], Block::Heading { level: 2, .. }))
        );
        assert_eq!(blocks[1], Block::Rule);
        assert!(matches!(&blocks[2], Block::Paragraph(spans) if spans.iter().any(|s| s.bold)));
        // width の px 指定と引用符なし属性
        let spans = parse_inline("<img src=a.png width=200 height='100px' alt=代替>");
        assert_eq!(spans[0].image.as_deref(), Some("a.png"));
        assert_eq!(spans[0].image_width, Some(Dim::Px(200)));
        assert_eq!(spans[0].image_height, Some(Dim::Px(100)));
        assert_eq!(spans[0].text, "代替");
    }

    #[test]
    fn adversarial_inline_input_is_linear_enough() {
        // 閉じ記号のない開始記号が大量にある入力でも二乗時間にならない
        let cases = [
            "[".repeat(16_384),
            "![".repeat(8_192),
            "*a ".repeat(8_192),
            "<".repeat(16_384),
            "~~a ".repeat(8_192),
            "`a ``b ```c ".repeat(2_048),
            "[a](".repeat(8_192),
        ];
        for case in cases {
            let start = std::time::Instant::now();
            let spans = parse_inline(&case);
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "遅すぎる: {:?}",
                &case[..16]
            );
            assert!(!spans.is_empty());
        }
        // [[[[ はリンクにならず素のテキストとして残る
        let brackets = "[".repeat(16_384);
        assert_eq!(texts(&parse_inline(&brackets)), brackets);
    }

    #[test]
    fn long_emphasis_still_parses_within_budget() {
        let inner = "あ".repeat(5_000);
        let spans = parse_inline(&format!("**{inner}**"));
        assert_eq!(spans.len(), 1);
        assert!(spans[0].bold);
        assert_eq!(spans[0].text, inner);
    }

    #[test]
    fn many_line_paragraph_joining() {
        // 行結合が段落全体で二乗にならない（内容の正しさで確認）
        let text = (0..2_000)
            .map(|i| format!("行{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let blocks = parse(&text);
        assert_eq!(blocks.len(), 1);
        let joined = texts(paragraph_spans(&blocks[0]));
        assert!(joined.starts_with("行0 行1 行2"));
        assert!(joined.ends_with("行1999"));
    }
}
