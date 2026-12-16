//! ミニマップ（エディタ右端のファイル全体の縮小表示）のデータ生成と
//! ジオメトリ計算。GPUI には依存しない純粋ロジックだけを持ち、
//! 描画とマウス操作は main.rs 側で行う。
//!
//! 性能方針:
//! - 行は最大 [`MAX_ROWS`] 行まで間引いてサンプリングする
//!   （10万行でも 900 行分だけトークン化する）。
//! - 1行あたりのテキストは表示幅 [`MAX_TEXT_UNITS`] 単位までで切り詰める。
//!   改行なしの長大行（stations.json 等）でも走査量は一定に収まる。
//! - 描画は canvas 上で極小フォントの実文字を描く（VSCode風）。
//!   シェイプ結果は main.rs 側でキャッシュし、行ごとに GPUI 要素は作らない。
//! - データはバッファの版番号でキャッシュし、編集のたびに再生成しても
//!   上記の上限内で済む（実測はテスト／計測ハーネス参照）。

use sagamicode_core::editor::Buffer;
use sagamicode_core::width::char_display_width;
use sagamicode_syntax::{Language, State, TokenKind, highlight_line};
use std::rc::Rc;

/// ミニマップに描く最大行数。これを超えるファイルは間引く。
pub const MAX_ROWS: usize = 900;
/// 1行あたり保持するテキストの最大表示幅（半角=1単位）。
/// ミニマップ幅88pxからコード開始10pxと右端スクロールバー帯13pxを
/// 除いた約65pxを、長文時の最小フォント1.8px（半角送り約0.99px）でも
/// 幅いっぱいに使える量。フォントが大きい小さいファイルでは、
/// 描画側のクリップで右端（スクロールバー手前）で切れる。
pub const MAX_TEXT_UNITS: f32 = 64.0;
/// 1行あたりの最大ラン数（色の切り替わり）。超えた分は最後のランに吸収する。
pub const MAX_RUNS_PER_ROW: usize = 32;
/// トークン化する行の最大バイト数。これを超える行は単色の帯にする。
const MAX_TOKENIZE_BYTES: usize = 4_096;
/// 検索マーカーとして保持する最大件数（超えたら均等に間引く）。
const MAX_SEARCH_MARKERS: usize = 4_000;
/// 1行あたりの高さの上限（px）。小さいファイルで帯が太くなりすぎない。
pub const MAX_LINE_PX: f32 = 4.0;

/// テキストの色ラン1つ分。`len` はバイト数で、全ランの合計は
/// 行テキストのバイト長と一致する。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    pub len: u32,
    pub color: u32,
}

/// ミニマップの1行分。`line` はこの行が代表する範囲の先頭行番号。
/// `text` はタブを空白に展開し [`MAX_TEXT_UNITS`] 単位で切り詰めた実文字。
/// 空行・空白のみの行は空文字列になる。
#[derive(Clone, Debug)]
pub struct Row {
    pub line: usize,
    /// Rc共有で、行の複製（差分更新時のデータ複製）を安くする。
    pub text: Rc<str>,
    pub runs: Rc<[Run]>,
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
    /// 全ラン数（計測・テスト用）。
    #[cfg(test)]
    pub fn run_count(&self) -> usize {
        self.rows.iter().map(|row| row.runs.len()).sum()
    }

    /// おおよそのメモリ使用量（バイト、計測・テスト用）。
    #[cfg(test)]
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.rows.capacity() * std::mem::size_of::<Row>()
            + self
                .rows
                .iter()
                .map(|row| row.text.len() + row.runs.len() * std::mem::size_of::<Run>())
                .sum::<usize>()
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
        // 代表行は範囲の先頭行そのもの。空行を避けて非空行を選ぶと、
        // 長文で空白行の帯が消えて全体が詰まって見えるため、
        // 空行は空行のまま描く（空白の分布を忠実に残す）。
        let text = buffer.line(bucket_start);
        let (text, runs) = line_text(text, language, plain_color, color_of, &mut state, stride);
        rows.push(Row {
            line: bucket_start,
            text: Rc::from(text),
            runs: Rc::from(runs),
        });
        bucket_start = bucket_end;
    }
    MinimapData {
        rows,
        total_lines,
        stride,
    }
}

/// 間引き表示（stride > 1）の代表行1行分だけを作る。差分更新用。
/// 間引き時は行ごとに状態を通常から始める近似なので、1行だけ
/// 作り直しても全体を作り直した場合と一致する。
pub fn build_row(
    buffer: &Buffer,
    line: usize,
    language: Option<Language>,
    plain_color: u32,
    color_of: &dyn Fn(TokenKind) -> u32,
) -> Row {
    let mut state = State::normal();
    let (text, runs) = line_text(
        buffer.line(line),
        language,
        plain_color,
        color_of,
        &mut state,
        2,
    );
    Row {
        line,
        text: Rc::from(text),
        runs: Rc::from(runs),
    }
}

/// 1行分のテキストと色ランを作る。
///
/// タブは空白に展開し、制御文字は落とし、表示幅 [`MAX_TEXT_UNITS`]
/// 単位を超えた分は切り詰める。末尾の空白も落とす。
fn line_text(
    text: &str,
    language: Option<Language>,
    plain_color: u32,
    color_of: &dyn Fn(TokenKind) -> u32,
    state: &mut State,
    stride: usize,
) -> (String, Vec<Run>) {
    let mut out = String::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut width = 0.0f32;

    // 1文字（タブ展開時は複数空白）追加する。幅上限を超えたら false。
    let mut push_char = |out: &mut String, runs: &mut Vec<Run>, ch: char, color: u32| -> bool {
        if ch == '\t' {
            let spaces = (char_display_width(ch, width)).ceil() as usize;
            for _ in 0..spaces.max(1) {
                if width + 1.0 > MAX_TEXT_UNITS {
                    return false;
                }
                width += 1.0;
                push_run(out, runs, " ", color);
            }
            return true;
        }
        let char_width = char_display_width(ch, width);
        if char_width == 0.0 {
            // 制御文字・結合文字等は描かない（極小表示では潰れるだけ）
            return true;
        }
        if width + char_width > MAX_TEXT_UNITS {
            return false;
        }
        width += char_width;
        let mut buf = [0u8; 4];
        push_run(out, runs, ch.encode_utf8(&mut buf), color);
        true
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
            'outer: for token in tokens {
                let color = color_of(token.kind);
                for ch in text[token.range].chars() {
                    if !push_char(&mut out, &mut runs, ch, color) {
                        break 'outer;
                    }
                }
            }
        }
        _ => {
            for ch in text.chars() {
                if !push_char(&mut out, &mut runs, ch, plain_color) {
                    break;
                }
            }
        }
    }

    // 末尾の空白を落とし、ラン長も合わせる
    let trimmed_len = out.trim_end().len();
    out.truncate(trimmed_len);
    let mut remaining = trimmed_len as u32;
    runs.retain_mut(|run| {
        if remaining == 0 {
            return false;
        }
        run.len = run.len.min(remaining);
        remaining -= run.len;
        true
    });
    if out.trim().is_empty() {
        out.clear();
        runs.clear();
    }
    (out, runs)
}

/// 文字列片を追加し、同色ランはまとめる。ラン数が上限を超えた分は
/// 最後のランに吸収する（色は近似になるが描画量は一定に収まる）。
fn push_run(out: &mut String, runs: &mut Vec<Run>, piece: &str, color: u32) {
    out.push_str(piece);
    let merge = runs
        .last()
        .is_some_and(|last| last.color == color || runs.len() >= MAX_RUNS_PER_ROW);
    if merge {
        runs.last_mut().unwrap().len += piece.len() as u32;
        return;
    }
    runs.push(Run {
        len: piece.len() as u32,
        color,
    });
}

// ---------- ジオメトリ ----------

/// 1行あたりの高さ（px）。全体が収まるよう圧縮し、上限で頭打ちにする。
pub fn line_px(total_lines: usize, height: f32) -> f32 {
    if total_lines == 0 || !height.is_finite() || height <= 0.0 {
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

/// ミニマップ文字のフォントサイズ（px）。行間隔に比例させるが、
/// 下限は1.8px。長文で行間隔が1px未満に圧縮されても、文字の横幅が
/// 縮みすぎてミニマップ右側に大きな空きが残らないようにする
/// （半角送り約0.99px × [`MAX_TEXT_UNITS`] 単位でコード幅約65pxを埋める）。
/// グリフの縦のはみ出しは描画側が行スロットへクリップするので、
/// 隣の空白行を埋めることはない。
/// 小さいファイルでは最大3.0px（VSCodeのミニマップ相当）。
pub fn font_px(row_spacing: f32) -> f32 {
    if !row_spacing.is_finite() || row_spacing <= 0.0 {
        return 1.8;
    }
    (row_spacing * 1.8).clamp(1.8, 3.0)
}

/// 表示範囲の枠の高さ（px）。最小12pxを確保し、内容全体と
/// ミニマップ自体の高さを超えない。
fn frame_height(visible_lines: usize, total_lines: usize, height: f32) -> f32 {
    let px = line_px(total_lines, height);
    (visible_lines.max(1) as f32 * px)
        .max(12.0)
        .min(content_height(total_lines, height).max(12.0))
        .min(height.max(0.0))
}

/// 枠が動ける範囲（px）。枠の下端が内容（またはミニマップ）の
/// 下端にちょうど合う位置まで。最小高さで枠が比例より大きい
/// 大きなファイルでは、単純な `scroll_line * line_px` だと
/// 末尾で枠が下にはみ出して見切れるため、移動範囲で割り振る。
fn frame_travel(visible_lines: usize, total_lines: usize, height: f32) -> f32 {
    let content = content_height(total_lines, height).min(height.max(0.0));
    (content - frame_height(visible_lines, total_lines, height)).max(0.0)
}

fn max_scroll_line(visible_lines: usize, total_lines: usize) -> usize {
    total_lines.saturating_sub(visible_lines.max(1).min(total_lines))
}

/// 現在の表示範囲の枠（Y座標と高さ、px）。
pub fn viewport_frame(
    scroll_line: usize,
    visible_lines: usize,
    total_lines: usize,
    height: f32,
) -> (f32, f32) {
    let frame_height = frame_height(visible_lines, total_lines, height);
    let max_scroll = max_scroll_line(visible_lines, total_lines);
    if max_scroll == 0 {
        return (0.0, frame_height);
    }
    // ホイール等で最大スクロールを超えている場合は末尾に張り付ける
    let fraction = (scroll_line.min(max_scroll) as f32) / max_scroll as f32;
    (
        fraction * frame_travel(visible_lines, total_lines, height),
        frame_height,
    )
}

/// ポインタY座標からスクロール先の行を求める。
/// `grab_offset` は枠の先頭から掴んだ位置までの距離（px）。
/// クリック時は枠の高さの半分を渡すと、クリック位置が中央に来る。
/// [`viewport_frame`] の逆変換になるよう、枠の移動範囲で割り振る
/// （でないと末尾付近を掴んだ瞬間に表示が跳ねる）。
pub fn scroll_for_y(
    y: f32,
    grab_offset: f32,
    visible_lines: usize,
    total_lines: usize,
    height: f32,
) -> usize {
    let px = line_px(total_lines, height);
    if px <= 0.0 || !y.is_finite() || !grab_offset.is_finite() {
        return 0;
    }
    let max_scroll = max_scroll_line(visible_lines, total_lines);
    let travel = frame_travel(visible_lines, total_lines, height);
    if travel <= 0.0 {
        // 枠が内容全体を覆う等で移動範囲がない場合は比例換算に落とす
        let line = ((y - grab_offset) / px).round();
        return if line <= 0.0 {
            0
        } else {
            (line as usize).min(max_scroll)
        };
    }
    let fraction = ((y - grab_offset) / travel).clamp(0.0, 1.0);
    (fraction * max_scroll as f32).round() as usize
}

// ---------- 検索マーカー ----------

/// 検索語に一致する行番号の一覧（文書順、重複なし）。
/// 件数が上限を超えたら全体から均等に間引く。
pub fn search_marker_lines(buffer: &Buffer, query: &str, case_sensitive: bool) -> Vec<usize> {
    if query.is_empty() || query.contains(['\n', '\r']) {
        return Vec::new();
    }
    let query_lower = if case_sensitive {
        String::new()
    } else {
        query.to_lowercase()
    };
    let mut lines = Vec::new();
    buffer.for_each_line(0, buffer.line_count(), &mut |line, text| {
        // 長大行は先頭だけ走査する（打鍵ごとの全行全文字走査を避ける）
        let text = if text.len() > 8192 {
            let mut end = 8192;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            &text[..end]
        } else {
            text
        };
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
    line.to_lowercase().contains(query_lower)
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
    fn small_rust_file_text() {
        let buffer = Buffer::from_text("fn main() {\n    let s = \"hi\"; // comment\n}\n");
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert_eq!(data.stride, 1);
        assert_eq!(data.rows.len(), 4);
        // 実文字がそのまま入っている
        assert_eq!(&*data.rows[0].text, "fn main() {");
        // 1行目: キーワード fn のランが先頭にある
        assert_eq!(data.rows[0].runs.first().unwrap().color, 0xc586c0);
        assert_eq!(data.rows[0].runs.first().unwrap().len, 2);
        // 2行目: インデント保持、文字列とコメントの色がある
        let row = &data.rows[1];
        assert!(row.text.starts_with("    let s = "));
        assert!(row.runs.iter().any(|r| r.color == 0xce9178));
        assert!(row.runs.iter().any(|r| r.color == 0x6a9955));
        // ラン長の合計はテキスト長と一致する
        for row in &data.rows {
            assert_eq!(
                row.runs.iter().map(|r| r.len as usize).sum::<usize>(),
                row.text.len()
            );
            assert!(row.runs.len() <= MAX_RUNS_PER_ROW);
        }
        // 空行はテキストなし
        assert!(data.rows[3].text.is_empty());
        assert!(data.rows[3].runs.is_empty());
    }

    #[test]
    fn plain_text_and_tab_expansion() {
        let buffer = Buffer::from_text("hello world\n\tindented line here\n   \n");
        let data = build(&buffer, None, 0xaaaaaa, &color_of);
        assert_eq!(&*data.rows[0].text, "hello world");
        assert_eq!(data.rows[0].runs.len(), 1);
        // タブはタブストップ（4）まで空白に展開される
        assert_eq!(&*data.rows[1].text, "    indented line here");
        // 空白のみの行は空になる
        assert!(data.rows[2].text.is_empty());
        assert!(
            data.rows
                .iter()
                .all(|row| row.runs.iter().all(|r| r.color == 0xaaaaaa))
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
        assert!(data.run_count() <= MAX_ROWS * MAX_RUNS_PER_ROW);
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
        assert!(data.rows[0].runs.len() <= MAX_RUNS_PER_ROW);
        // テキストは表示幅上限で切り詰められる
        let width: f32 = data.rows[0]
            .text
            .chars()
            .map(|ch| char_display_width(ch, 0.0))
            .sum();
        assert!(width <= MAX_TEXT_UNITS, "width={width}");
        // 右側に空きが残らないよう、旧上限42単位より長く保持する
        assert!(width > 42.0, "width={width}");
        assert!(data.rows[0].text.starts_with("[{\"code\""));
    }

    #[test]
    fn sampled_rows_keep_indent_and_blank_lines() {
        // 長文（間引きあり）でも、インデントと空白行が保持されること。
        // 空行を避けて代表行を選ぶと空白の帯が消える回帰の防止。
        let mut lines = Vec::new();
        for i in 0..20_000 {
            match i % 4 {
                0 => lines.push(String::new()),
                1 => lines.push("    indented();".to_string()),
                2 => lines.push("\t\tdeep();".to_string()),
                _ => lines.push("top();".to_string()),
            }
        }
        let buffer = Buffer::from_text(&lines.join("\n"));
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert!(data.stride > 1);
        // 空行の行は空のまま（何も描かない）
        assert!(
            data.rows.iter().any(|row| row.text.is_empty()),
            "blank rows must stay blank"
        );
        // インデント行は先頭空白を保持する（タブ展開含む）
        assert!(
            data.rows
                .iter()
                .any(|row| row.text.starts_with("    ") && row.text.trim() == "indented();")
        );
        assert!(
            data.rows
                .iter()
                .any(|row| row.text.starts_with("        ") && row.text.trim() == "deep();")
        );
        // 行内の空白も保持される
        let buffer = Buffer::from_text("let  x   =   1;\n");
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert_eq!(&*data.rows[0].text, "let  x   =   1;");
    }

    #[test]
    fn build_row_matches_full_build_when_sampled() {
        // 差分更新（build_row）が全体構築と一致すること
        let text = (0..5_000)
            .map(|i| format!("let v{i} = f({i}); // c"))
            .collect::<Vec<_>>()
            .join("\n");
        let buffer = Buffer::from_string(text);
        let data = build(&buffer, Some(Language::Rust), 0xf0f0f0, &color_of);
        assert!(data.stride > 1);
        for row in data.rows.iter().step_by(37) {
            let single = build_row(&buffer, row.line, Some(Language::Rust), 0xf0f0f0, &color_of);
            assert_eq!(single.text, row.text);
            assert_eq!(single.runs, row.runs);
        }
    }

    #[test]
    fn font_px_shrinks_for_dense_rows() {
        // 小さいファイル（行間隔4px）は上限3.0px
        assert_eq!(font_px(4.0), 3.0);
        // 長文で行間隔が圧縮されても下限1.8pxで止まり、文字の横幅が
        // 縮みすぎて右側に空きが残らない（縦のはみ出しは描画側で
        // 行スロットへクリップするので空白行は埋まらない）
        assert_eq!(font_px(0.66), 1.8);
        assert_eq!(font_px(0.2), 1.8);
        // 最小フォントでも保持テキストがコード幅（約65px）を埋める
        let half_advance = font_px(0.66) * 0.55;
        assert!(MAX_TEXT_UNITS * half_advance >= 60.0);
    }

    #[test]
    fn geometry_roundtrip() {
        // 大きいファイル: 枠は最小高さ12pxで、移動範囲588pxに割り振る
        let (y, h) = viewport_frame(5_000, 50, 10_000, 600.0);
        assert_eq!(h, 12.0);
        assert!((y - 5_000.0 / 9_950.0 * 588.0).abs() < 0.01);
        // 枠を掴んで動かす変換は viewport_frame の逆変換
        assert_eq!(scroll_for_y(y, 0.0, 50, 10_000, 600.0), 5_000);
        // 中央クリックでは表示範囲の中央が文書の中央に来る
        assert_eq!(scroll_for_y(300.0, h / 2.0, 50, 10_000, 600.0), 4_975);
        // 末尾では枠の下端がミニマップの下端にちょうど合う（見切れない）
        let (y, h) = viewport_frame(9_950, 50, 10_000, 600.0);
        assert!((y + h - 600.0).abs() < 0.01);
        // ホイールで最大スクロールを超えても枠は末尾に張り付く
        let (y_over, _) = viewport_frame(9_999, 50, 10_000, 600.0);
        assert!((y_over - y).abs() < 0.01);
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
