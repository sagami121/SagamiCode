//! ミニマップ（エディタ右端のファイル全体の縮小表示）のデータ生成と
//! ジオメトリ計算。GPUI には依存しない純粋ロジックだけを持ち、
//! 描画とマウス操作は main.rs 側で行う。
//!
//! 性能方針:
//! - 行は最大 [`MAX_ROWS`] 行まで間引いてサンプリングする
//!   （10万行でも 900 行分だけトークン化する）。
//! - 1行あたりの走査は [`MAX_SCAN_CHARS`] 文字まで。改行なしの
//!   長大行（stations.json 等）でも走査量は一定に収まる。
//! - セグメント数は1行あたり [`MAX_SEGMENTS_PER_ROW`] 個まで。
//!   描画は canvas の paint_quad で行うので、行ごとに GPUI 要素は作らない。
//! - データはバッファの版番号でキャッシュし、編集のたびに再生成しても
//!   上記の上限内で済む（実測はテスト／計測ハーネス参照）。

use sagaminote_core::editor::Buffer;
use sagaminote_core::width::char_display_width;
use sagaminote_syntax::{Language, State, TokenKind, highlight_line};

/// ミニマップに描く最大行数。これを超えるファイルは間引く。
pub const MAX_ROWS: usize = 900;
/// 1行あたりの最大セグメント数（色帯の数）。
pub const MAX_SEGMENTS_PER_ROW: usize = 28;
/// 1行あたり走査する最大文字数（長大行対策）。
const MAX_SCAN_CHARS: usize = 240;
/// トークン化する行の最大バイト数。これを超える行は単色の帯にする。
const MAX_TOKENIZE_BYTES: usize = 4_096;
/// 検索マーカーとして保持する最大件数（超えたら均等に間引く）。
const MAX_SEARCH_MARKERS: usize = 4_000;
/// 1行あたりの高さの上限（px）。小さいファイルで帯が太くなりすぎない。
pub const MAX_LINE_PX: f32 = 4.0;

/// 色帯1つ分。`start` / `end` は表示幅単位（半角=1、全角≈1.82）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f32,
    pub end: f32,
    pub color: u32,
}

/// ミニマップの1行分。`line` はこの行が代表する範囲の先頭行番号。
#[derive(Clone, Debug)]
pub struct Row {
    pub line: usize,
    pub segments: Vec<Segment>,
}

/// ミニマップ描画用データ。
#[derive(Clone, Debug)]
pub struct MinimapData {
    pub rows: Vec<Row>,
    pub total_lines: usize,
    /// 何行ごとに1行を描くか（1なら全行）。
    pub stride: usize,
}

impl MinimapData {
    /// 全セグメント数（描画クアッド数の目安、計測・テスト用）。
    #[cfg(test)]
    pub fn segment_count(&self) -> usize {
        self.rows.iter().map(|row| row.segments.len()).sum()
    }

    /// おおよそのメモリ使用量（バイト、計測・テスト用）。
    #[cfg(test)]
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.rows.capacity() * std::mem::size_of::<Row>()
            + self.segment_count() * std::mem::size_of::<Segment>()
    }
}

/// バッファからミニマップデータを生成する。
///
/// `language` が `None`（ハイライトOFF・未対応拡張子）の場合は
/// 単語の塊ごとに `plain_color` の帯を作る。
/// `color_of` はトークン種別→色（0xRRGGBB）の変換。
pub fn build(
    buffer: &Buffer,
    language: Option<Language>,
    plain_color: u32,
    color_of: &dyn Fn(TokenKind) -> u32,
) -> MinimapData {
    let total_lines = buffer.line_count().max(1);
    let stride = total_lines.div_ceil(MAX_ROWS).max(1);
    let mut rows = Vec::with_capacity(total_lines.div_ceil(stride));
    // 全行描くときだけ複数行コメント等の状態を引き継ぐ。
    // 間引くときは行が連続しないので状態は通常から始める近似にする。
    let mut state = State::normal();
    let mut bucket_start = 0usize;
    while bucket_start < total_lines {
        let bucket_end = (bucket_start + stride).min(total_lines);
        // 代表行は範囲内の最初の非空行（最大4行まで探す）。
        // 空行ばかりの範囲は帯なしの行になる。
        let mut representative = bucket_start;
        for line in bucket_start..bucket_end.min(bucket_start + 4) {
            representative = line;
            if !buffer.line(line).trim().is_empty() {
                break;
            }
        }
        let text = buffer.line(representative);
        let segments = line_segments(text, language, plain_color, color_of, &mut state, stride);
        rows.push(Row {
            line: bucket_start,
            segments,
        });
        bucket_start = bucket_end;
    }
    MinimapData {
        rows,
        total_lines,
        stride,
    }
}

/// 1行分の色帯を作る。
fn line_segments(
    text: &str,
    language: Option<Language>,
    plain_color: u32,
    color_of: &dyn Fn(TokenKind) -> u32,
    state: &mut State,
    stride: usize,
) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let push = |segments: &mut Vec<Segment>, start: f32, end: f32, color: u32| {
        if end <= start {
            return;
        }
        // 同色で隙間が1文字分未満なら1つの帯にまとめる
        if let Some(last) = segments.last_mut() {
            if last.color == color && start - last.end < 1.0 {
                last.end = end;
                return;
            }
        }
        if segments.len() >= MAX_SEGMENTS_PER_ROW {
            // 上限を超えた分は最後の帯を伸ばして吸収する
            if let Some(last) = segments.last_mut() {
                last.end = end;
            }
            return;
        }
        segments.push(Segment { start, end, color });
    };

    match language {
        Some(lang) if lang != Language::PlainText && text.len() <= MAX_TOKENIZE_BYTES => {
            let start_state = if stride == 1 {
                state.clone()
            } else {
                State::normal()
            };
            let (tokens, next_state) = highlight_line(lang, text, &start_state);
            if stride == 1 {
                *state = next_state;
            }
            let mut width = 0.0f32;
            let mut scanned = 0usize;
            for token in tokens {
                if scanned >= MAX_SCAN_CHARS {
                    break;
                }
                let token_text = &text[token.range];
                let token_start = width;
                let mut has_visible = false;
                for ch in token_text.chars() {
                    if scanned >= MAX_SCAN_CHARS {
                        break;
                    }
                    scanned += 1;
                    if !ch.is_whitespace() {
                        has_visible = true;
                    }
                    width += char_display_width(ch, width);
                }
                if has_visible {
                    push(&mut segments, token_start, width, color_of(token.kind));
                }
            }
        }
        _ => {
            // 単色: 非空白の塊（単語）ごとに帯を作る
            let mut width = 0.0f32;
            let mut run_start: Option<f32> = None;
            for ch in text.chars().take(MAX_SCAN_CHARS) {
                let char_width = char_display_width(ch, width);
                if ch.is_whitespace() {
                    if let Some(start) = run_start.take() {
                        push(&mut segments, start, width, plain_color);
                    }
                } else if run_start.is_none() {
                    run_start = Some(width);
                }
                width += char_width;
            }
            if let Some(start) = run_start {
                push(&mut segments, start, width, plain_color);
            }
        }
    }
    segments
}

// ---------- ジオメトリ ----------

/// 1行あたりの高さ（px）。全体が収まるよう圧縮し、上限で頭打ちにする。
pub fn line_px(total_lines: usize, height: f32) -> f32 {
    if total_lines == 0 || height <= 0.0 {
        return 0.0;
    }
    (height / total_lines as f32).min(MAX_LINE_PX)
}

/// ミニマップ内容全体の高さ（px）。小さいファイルでは上部だけを占める。
pub fn content_height(total_lines: usize, height: f32) -> f32 {
    line_px(total_lines, height) * total_lines as f32
}

/// 行番号→ミニマップ内のY座標（px、内容の先頭基準）。
pub fn line_to_y(line: usize, total_lines: usize, height: f32) -> f32 {
    line as f32 * line_px(total_lines, height)
}

/// 現在の表示範囲の枠（Y座標と高さ、px）。
pub fn viewport_frame(
    scroll_line: usize,
    visible_lines: usize,
    total_lines: usize,
    height: f32,
) -> (f32, f32) {
    let px = line_px(total_lines, height);
    let y = scroll_line.min(total_lines) as f32 * px;
    let frame_height = (visible_lines.max(1) as f32 * px)
        .max(12.0)
        .min(content_height(total_lines, height).max(12.0));
    (y, frame_height)
}

/// ポインタY座標からスクロール先の行を求める。
/// `grab_offset` は枠の先頭から掴んだ位置までの距離（px）。
/// クリック時は枠の高さの半分を渡すと、クリック位置が中央に来る。
pub fn scroll_for_y(
    y: f32,
    grab_offset: f32,
    visible_lines: usize,
    total_lines: usize,
    height: f32,
) -> usize {
    let px = line_px(total_lines, height);
    if px <= 0.0 {
        return 0;
    }
    let max_scroll = total_lines.saturating_sub(visible_lines.max(1).min(total_lines));
    let line = ((y - grab_offset) / px).round();
    if line <= 0.0 {
        0
    } else {
        (line as usize).min(max_scroll)
    }
}

// ---------- 検索マーカー ----------

/// 検索語に一致する行番号の一覧（文書順、重複なし）。
/// 件数が上限を超えたら全体から均等に間引く。
pub fn search_marker_lines(buffer: &Buffer, query: &str, case_sensitive: bool) -> Vec<usize> {
    if query.is_empty() || query.contains(['\n', '\r']) {
        return Vec::new();
    }
    let query_lower = query.to_ascii_lowercase();
    let mut lines = Vec::new();
    buffer.for_each_line(0, buffer.line_count(), &mut |line, text| {
        if line_matches(text, query, &query_lower, case_sensitive) {
            lines.push(line);
        }
        true
    });
    if lines.len() > MAX_SEARCH_MARKERS {
        let step = lines.len() as f64 / MAX_SEARCH_MARKERS as f64;
        lines = (0..MAX_SEARCH_MARKERS)
            .map(|i| lines[(i as f64 * step) as usize])
            .collect();
        lines.dedup();
    }
    lines
}

fn line_matches(line: &str, query: &str, query_lower: &str, case_sensitive: bool) -> bool {
    if case_sensitive || line.contains(query) {
        return line.contains(query);
    }
    if query.is_ascii() {
        // ASCIIクエリは、先頭文字（大文字・小文字）の位置を
        // memchr系の検索で拾ってから残りを照合する。
        // 全位置で windows 照合すると10万行で十数msかかるため。
        let needle = query.as_bytes();
        if needle.len() > line.len() {
            return false;
        }
        // 大文字を含まない行は小文字化したクエリの単純検索で済む
        // （memchr系で速い）。含む行だけ位置照合に落とす。
        if !line.bytes().any(|b| b.is_ascii_uppercase()) {
            return line.contains(query_lower);
        }
        let first_lower = (needle[0] as char).to_ascii_lowercase();
        let first_upper = (needle[0] as char).to_ascii_uppercase();
        return line
            .match_indices([first_lower, first_upper])
            .any(|(index, _)| {
                line.as_bytes()
                    .get(index..index + needle.len())
                    .is_some_and(|window| window.eq_ignore_ascii_case(needle))
            });
    }
    line.to_lowercase().contains(&query.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color_of(kind: TokenKind) -> u32 {
        match kind {
            TokenKind::Keyword => 0xc586c0,
            TokenKind::String => 0xce9178,
            TokenKind::Comment => 0x6a9955,
            _ => 0xf0f0f0,
        }
    }

    #[test]
    fn small_rust_file_segments() {
        let buffer = Buffer::from_text("fn main() {\n    let s = \"hi\"; // comment\n}\n");
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert_eq!(data.stride, 1);
        assert_eq!(data.rows.len(), 4);
        // 1行目: キーワード fn の帯がある
        assert!(
            data.rows[0]
                .segments
                .iter()
                .any(|s| s.color == 0xc586c0 && s.start == 0.0)
        );
        // 2行目: インデント分だけ帯が右から始まり、文字列とコメントの色がある
        let row = &data.rows[1];
        assert!(row.segments.first().unwrap().start >= 4.0);
        assert!(row.segments.iter().any(|s| s.color == 0xce9178));
        assert!(row.segments.iter().any(|s| s.color == 0x6a9955));
        // 空行は帯なし
        assert!(data.rows[3].segments.is_empty());
    }

    #[test]
    fn plain_text_word_segments() {
        let buffer = Buffer::from_text("hello world\n  indented line here\n");
        let data = build(&buffer, None, 0xaaaaaa, &color_of);
        assert_eq!(data.rows[0].segments.len(), 2);
        assert_eq!(data.rows[1].segments.first().unwrap().start, 2.0);
        assert!(
            data.rows
                .iter()
                .all(|row| { row.segments.iter().all(|s| s.color == 0xaaaaaa) })
        );
    }

    #[test]
    fn huge_file_is_sampled() {
        let text = (0..100_000)
            .map(|i| format!("let value_{i} = compute({i});"))
            .collect::<Vec<_>>()
            .join("\n");
        let buffer = Buffer::from_text(&text);
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert_eq!(data.total_lines, 100_000);
        assert!(data.rows.len() <= MAX_ROWS, "rows={}", data.rows.len());
        assert!(data.stride >= 100);
        assert!(data.segment_count() <= MAX_ROWS * MAX_SEGMENTS_PER_ROW);
        // メモリは数百KB以内に収まる
        assert!(
            data.approx_bytes() < 512 * 1024,
            "bytes={}",
            data.approx_bytes()
        );
    }

    #[test]
    fn long_single_line_is_bounded() {
        // stations.json 相当: 改行なし16万文字
        let text = format!(
            "[{}]",
            "{\"code\":\"ABSH01\",\"name\":\"雄武\"},".repeat(5_000)
        );
        let buffer = Buffer::from_text(&text);
        let data = build(&buffer, Some(Language::Json), 0xf0f0f0, &color_of);
        assert_eq!(data.rows.len(), 1);
        assert!(data.rows[0].segments.len() <= MAX_SEGMENTS_PER_ROW);
        // 走査上限（240文字）を超えて帯が伸びない
        let max_end = data.rows[0]
            .segments
            .iter()
            .map(|s| s.end)
            .fold(0.0f32, f32::max);
        assert!(max_end <= MAX_SCAN_CHARS as f32 * 2.0, "max_end={max_end}");
    }

    #[test]
    fn geometry_roundtrip() {
        // 大きいファイル: 全体がちょうど収まる
        let (y, h) = viewport_frame(5_000, 50, 10_000, 600.0);
        assert!((y - 300.0).abs() < 0.01);
        assert!(h >= 12.0);
        assert_eq!(scroll_for_y(300.0, 0.0, 50, 10_000, 600.0), 5_000);
        // クリック位置が枠の中央に来る（枠は最小高さ12pxで頭打ち）
        let (_, frame_h) = viewport_frame(0, 50, 10_000, 600.0);
        assert_eq!(frame_h, 12.0);
        assert_eq!(scroll_for_y(300.0, frame_h / 2.0, 50, 10_000, 600.0), 4_900);
        // 末尾を超えない
        assert_eq!(scroll_for_y(10_000.0, 0.0, 50, 10_000, 600.0), 9_950);
        assert_eq!(scroll_for_y(-100.0, 0.0, 50, 10_000, 600.0), 0);
        // 小さいファイル: 1行4pxで頭打ち、内容は上部だけ
        assert_eq!(line_px(10, 600.0), MAX_LINE_PX);
        assert_eq!(content_height(10, 600.0), 40.0);
        assert_eq!(scroll_for_y(20.0, 0.0, 50, 10, 600.0), 0);
    }

    #[test]
    fn search_markers() {
        let buffer = Buffer::from_text("Hello\nworld\nHELLO again\nhello hello\n");
        assert_eq!(search_marker_lines(&buffer, "hello", false), vec![0, 2, 3]);
        assert_eq!(search_marker_lines(&buffer, "hello", true), vec![3]);
        assert!(search_marker_lines(&buffer, "", false).is_empty());
        assert!(search_marker_lines(&buffer, "xyz", false).is_empty());
    }
}
