//! 表示幅（半角=1、全角≈1.82）の計算。
//
// クリック位置→列変換、IME候補ウィンドウ位置、横スクロール判定は
// すべてこの「表示幅」単位で計算する。1単位は半角1文字の幅。
// Consolasの送り幅は約0.55em、メイリオの全角は1.0emなので、全角は
// 半角のちょうど2倍ではなく約1.82倍になる。実機でずれるようなら
// 下の2つの係数だけ調整すればよい。外部クレートは足さず、東アジアの
// Wide / Fullwidth の主な範囲だけを自前で判定する（Ambiguous は半角扱い）。

/// 半角1文字の幅（font_sizeに対する比）。Consolasの送り幅は約0.55em。
pub const HALF_CHAR_WIDTH_RATIO: f32 = 0.55;

/// 全角1文字の幅（font_sizeに対する比）。メイリオの全角は1.0em。
pub const FULL_CHAR_WIDTH_RATIO: f32 = 1.0;

/// 全角1文字の表示幅（半角=1の単位で約1.82）。
pub const FULL_CHAR_UNITS: f32 = FULL_CHAR_WIDTH_RATIO / HALF_CHAR_WIDTH_RATIO;

/// 半角1文字分のピクセル幅（表示幅1単位）。
pub fn char_width_px(font_size: f32) -> f32 {
    (font_size * HALF_CHAR_WIDTH_RATIO).max(4.0)
}

/// タブストップ幅（表示幅単位）。
pub const TAB_WIDTH: f32 = 4.0;

/// 横スクロールで見えているとみなす表示幅（半角80文字分）。
pub const VISIBLE_WIDTH: f32 = 80.0;

/// 1文字の表示幅。`width_so_far` は行頭からその文字の直前までの表示幅で、
/// タブは次のタブストップ（4の倍数）まで進む幅を返す。
pub fn char_display_width(ch: char, width_so_far: f32) -> f32 {
    if ch == '\t' {
        return TAB_WIDTH - (width_so_far % TAB_WIDTH);
    }
    let cp = ch as u32;
    // ASCII印字可能文字は常に半角1（コードの走査で大半を占めるため
    // 範囲判定の列を回さずに返す）
    if (0x20..0x7f).contains(&cp) {
        return 1.0;
    }
    // 制御文字・結合文字・異体字セレクタ・ZWJ・肌色修飾子等は幅を持たない
    if cp < 0x20
        || (0x7f..0xa0).contains(&cp)
        || (0x0300..=0x036f).contains(&cp)
        || (0x1ab0..=0x1aff).contains(&cp)
        || (0x1dc0..=0x1dff).contains(&cp)
        || (0x20d0..=0x20f0).contains(&cp)
        || (0xfe00..=0xfe0f).contains(&cp)
        || (0xfe20..=0xfe2f).contains(&cp)
        || (0xe0100..=0xe01ef).contains(&cp)
        || (0xe0020..=0xe007f).contains(&cp) // タグ文字（国旗の細分旗等）
        || (0x1f3fb..=0x1f3ff).contains(&cp) // 絵文字の肌色修飾子
        || matches!(cp, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0xfeff)
    {
        return 0.0;
    }
    // 東アジア Wide / Fullwidth の主な範囲（半角カタカナ U+FF61.. は含まない）
    let wide = matches!(cp,
        0x1100..=0x115f     // ハングル字母
        | 0x2e80..=0x303e   // CJK部首・漢字構成要素・CJK記号（、。等）
        | 0x3041..=0x33ff   // ひらがな・カタカナ・漢字・囲み文字
        | 0x3400..=0x4dbf   // CJK統合漢字拡張A
        | 0x4e00..=0x9fff   // CJK統合漢字
        | 0xa000..=0xa4cf   // イ文字
        | 0xac00..=0xd7a3   // ハングル音節
        | 0xf900..=0xfaff   // CJK互換漢字
        | 0xfe10..=0xfe19   // 縦書き用形式
        | 0xfe30..=0xfe6f   // CJK互換形式・小形式
        | 0xff00..=0xff60   // 全角英数字・記号
        | 0xffe0..=0xffe6   // 全角通貨記号等
        | 0x16fe0..=0x16fe4
        | 0x17000..=0x187f7 // 西夏文字
        | 0x18800..=0x18cd5
        | 0x1b000..=0x1b152 // 仮名拡張
        | 0x1f000..=0x1faff // 絵文字全般（麻雀・囲み・国旗の地域指示子・交通・補助等）
        | 0x20000..=0x2fffd // CJK統合漢字拡張B以降
        | 0x30000..=0x3fffd
    );
    if wide { FULL_CHAR_UNITS } else { 1.0 }
}

/// ZWJ 結合・国旗（地域指示子ペア）のような複数文字で 1 グリフに
/// なる列を考慮した幅計算の状態。
#[derive(Clone, Copy, Default)]
struct WidthState {
    /// 直前が ZWJ（次の文字は結合されて幅を持たない）。
    after_zwj: bool,
    /// 地域指示子が 1 つだけ来ている（次の地域指示子とペアで国旗になる）。
    regional_indicator_pending: bool,
}

impl WidthState {
    /// `ch` の表示幅を返し、状態を進める。`width_so_far` はタブ計算用。
    fn next_width(&mut self, ch: char, width_so_far: f32) -> f32 {
        let cp = ch as u32;
        if cp == 0x200d {
            self.after_zwj = true;
            return 0.0;
        }
        if self.after_zwj {
            // ZWJ の次の文字は前のグリフに結合する（家族絵文字等）。
            self.after_zwj = false;
            self.regional_indicator_pending = false;
            return 0.0;
        }
        if (0x1f1e6..=0x1f1ff).contains(&cp) {
            if self.regional_indicator_pending {
                self.regional_indicator_pending = false;
                return 0.0;
            }
            self.regional_indicator_pending = true;
            return FULL_CHAR_UNITS;
        }
        // 異体字セレクタや修飾子では国旗ペアの待ち状態を壊さない。
        if char_display_width(ch, width_so_far) != 0.0 {
            self.regional_indicator_pending = false;
        }
        char_display_width(ch, width_so_far)
    }
}

/// 行頭から `col` 文字目（その文字を含まない）までの表示幅。
/// `col` が行の文字数を超えたら行全体の幅を返す。
pub fn display_width_up_to(text: &str, col: usize) -> f32 {
    let mut width = 0.0;
    let mut state = WidthState::default();
    for ch in text.chars().take(col) {
        width += state.next_width(ch, width);
    }
    width
}

/// 行全体の表示幅。
pub fn display_width(text: &str) -> f32 {
    display_width_up_to(text, usize::MAX)
}

/// 表示幅 `target`（行頭からの単位、小数可）に対応する列を返す。
/// 文字の前半を指していればその文字の前、後半（中央含む）なら後ろに丸める。
pub fn col_for_display_width(text: &str, target: f32) -> usize {
    if target <= 0.0 {
        return 0;
    }
    let mut width = 0.0f32;
    let mut state = WidthState::default();
    for (col, ch) in text.chars().enumerate() {
        let w = state.next_width(ch, width);
        if w == 0.0 {
            // 結合文字等は単独では止まらず、直前の文字と一緒に扱う
            continue;
        }
        if target < width + w / 2.0 {
            return col;
        }
        width += w;
    }
    text.chars().count()
}

/// 実測した送り幅（半角 `half_px`・全角 `full_px`）での1文字の幅px。
/// `width_so_far_px` は行頭からその文字の直前までの幅pxで、
/// タブは半角4文字分のタブストップまで進む。
/// フォントの実際の送り幅が想定比率（半角0.55em・全角1.0em）と
/// ずれる環境でも、描画・クリック・カーソル位置を一致させるために使う。
pub fn char_width_px_measured(ch: char, width_so_far_px: f32, half_px: f32, full_px: f32) -> f32 {
    units_to_px(
        char_display_width(ch, 0.0),
        ch,
        width_so_far_px,
        half_px,
        full_px,
    )
}

/// 表示幅単位を実測 px に換算する（タブだけは位置依存）。
fn units_to_px(units: f32, ch: char, width_so_far_px: f32, half_px: f32, full_px: f32) -> f32 {
    if ch == '\t' {
        let tab_px = TAB_WIDTH * half_px;
        if tab_px <= 0.0 {
            return 0.0;
        }
        return tab_px - (width_so_far_px % tab_px);
    }
    if units == 0.0 {
        0.0
    } else if units == FULL_CHAR_UNITS {
        full_px
    } else {
        half_px
    }
}

/// 行頭から `col` 文字目（その文字を含まない）までの幅px（実測送り幅）。
pub fn text_width_px_up_to(text: &str, col: usize, half_px: f32, full_px: f32) -> f32 {
    let mut width = 0.0;
    let mut state = WidthState::default();
    for ch in text.chars().take(col) {
        let units = state.next_width(ch, 0.0);
        width += units_to_px(units, ch, width, half_px, full_px);
    }
    width
}

/// 行頭からの幅px `target_px` に対応する列を返す（実測送り幅）。
/// 文字の前半を指していればその文字の前、後半（中央含む）なら後ろに丸める。
pub fn col_for_text_width_px(text: &str, target_px: f32, half_px: f32, full_px: f32) -> usize {
    if target_px <= 0.0 {
        return 0;
    }
    let mut width = 0.0f32;
    let mut state = WidthState::default();
    for (col, ch) in text.chars().enumerate() {
        let units = state.next_width(ch, 0.0);
        let w = units_to_px(units, ch, width, half_px, full_px);
        if w == 0.0 {
            continue;
        }
        if target_px < width + w / 2.0 {
            return col;
        }
        width += w;
    }
    text.chars().count()
}

/// カーソルが見えるよう横スクロール位置（表示幅単位）を調整する。
/// `scroll_col` は文字数ではなく表示幅単位（半角=1、全角≈1.82）で、
/// 全行が同じ量だけ動くピクセルスクロールになる。
pub fn adjusted_scroll_col(text: &str, scroll_col: usize, cursor_col: usize) -> usize {
    let cursor_width = display_width_up_to(text, cursor_col);
    if cursor_width < scroll_col as f32 {
        return cursor_width.floor().max(0.0) as usize;
    }
    if cursor_width > scroll_col as f32 + VISIBLE_WIDTH {
        return (cursor_width - VISIBLE_WIDTH).ceil().max(0.0) as usize;
    }
    scroll_col
}

/// インデントガイド計算で走査する行頭空白の上限（文字数）。
/// 空白だけの長大行でも描画が重くならないよう打ち切る。
const INDENT_SCAN_MAX_CHARS: usize = 512;
/// ガイドを描くインデント幅の上限（表示幅単位）。
const INDENT_MAX_UNITS: f32 = 256.0;

/// 行頭インデントの表示幅。空白だけの行（空行）は `None`。
/// スペース=1、タブは次のタブストップ（4の倍数）まで、全角スペース等の
/// その他の空白は表示幅どおり数えるので、タブ/スペース混在でも破綻しない。
pub fn leading_indent_units(line: &str) -> Option<f32> {
    let mut width = 0.0f32;
    for ch in line.chars().take(INDENT_SCAN_MAX_CHARS) {
        match ch {
            ' ' => width += 1.0,
            '\t' => width += TAB_WIDTH - (width % TAB_WIDTH),
            c if c.is_whitespace() => width += char_display_width(c, width),
            _ => return Some(width.min(INDENT_MAX_UNITS)),
        }
        if width >= INDENT_MAX_UNITS {
            return Some(INDENT_MAX_UNITS);
        }
    }
    // 空白だけ、または走査上限まで空白が続く行は空行扱い
    None
}

/// インデント幅の列からインデント単位（1レベル分の幅）を推定する。
/// 連続する非空行のインデント差の最頻値を採用し、判定できなければ
/// タブ幅（4）を返す。2スペース／4スペース／タブのどれでも合う。
pub fn detect_indent_unit(indents: &[Option<f32>]) -> f32 {
    // 候補 1..=8 の出現数（差が整数でないものは数えない）
    let mut counts = [0usize; 9];
    let mut prev: Option<f32> = None;
    for indent in indents.iter().flatten() {
        if let Some(prev) = prev {
            let diff = (indent - prev).abs();
            if (1.0..=8.0).contains(&diff) && (diff - diff.round()).abs() < 0.01 {
                counts[diff.round() as usize] += 1;
            }
        }
        prev = Some(*indent);
    }
    let mut best = TAB_WIDTH;
    let mut best_count = 0;
    for (unit, count) in counts.iter().enumerate().skip(1) {
        if *count > best_count {
            best_count = *count;
            best = unit as f32;
        }
    }
    best
}

/// インデント幅 `indent_units` の行に描くガイドの x 位置（表示幅単位）。
/// VSCode と同じく、行頭（0）から単位ごとに、インデント幅未満の位置へ引く。
/// 例: 単位4・インデント8なら [0, 4]、インデント6なら [0, 4]。
pub fn indent_guide_positions(indent_units: f32, unit: f32) -> Vec<f32> {
    if unit <= 0.0 || indent_units <= 0.0 {
        return Vec::new();
    }
    let mut positions = Vec::new();
    let mut x = 0.0;
    while x < indent_units - 0.01 && positions.len() < 64 {
        positions.push(x);
        x += unit;
    }
    positions
}

/// カーソル行のインデントに対するアクティブガイドの x 位置。
/// その行が属するブロックのガイド（最も内側）を返す。
/// インデント0の行では `None`。
pub fn active_indent_guide(indent_units: f32, unit: f32) -> Option<f32> {
    indent_guide_positions(indent_units, unit).pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表示幅の近似比較（全角は約1.82単位の小数になる）。
    fn assert_width(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }

    #[test]
    fn display_width_half_and_full() {
        let f = FULL_CHAR_UNITS; // 全角1文字 ≈ 1.82（メイリオ1.0em / Consolas0.55em）
        // 英数字・記号は半角=1
        assert_width(display_width("abc XYZ 123 !?"), 14.0);
        // 日本語（ひらがな・カタカナ・漢字・句読点）は全角
        assert_width(display_width("あいうえお"), 5.0 * f);
        assert_width(display_width("カタカナ"), 4.0 * f);
        assert_width(display_width("日本語、。"), 5.0 * f);
        // 全角英数字は全角、半角カタカナは半角
        assert_width(display_width("ＡＢ１２"), 4.0 * f);
        assert_width(display_width("ｱｲｳ"), 3.0);
        // 混在
        assert_width(display_width("aあbいc"), 3.0 + 2.0 * f);
        assert_width(display_width("Rustで作る"), 4.0 + 3.0 * f);
        assert_width(display_width(""), 0.0);
    }

    #[test]
    fn display_width_tab_and_combining() {
        // タブは4幅のタブストップまで進む
        assert_width(char_display_width('\t', 0.0), 4.0);
        assert_width(char_display_width('\t', 1.0), 3.0);
        assert_width(char_display_width('\t', 4.0), 4.0);
        assert_width(display_width("\tab"), 6.0);
        assert_width(display_width("a\tb"), 5.0);
        // 全角の後でもタブストップ（4の倍数）に揃う
        assert_width(display_width("あ\tb"), 5.0);
        // 結合文字は幅0
        assert_width(display_width("e\u{301}"), 1.0);
    }

    #[test]
    fn display_width_up_to_col() {
        let f = FULL_CHAR_UNITS;
        assert_width(display_width_up_to("aあbい", 0), 0.0);
        assert_width(display_width_up_to("aあbい", 1), 1.0);
        assert_width(display_width_up_to("aあbい", 2), 1.0 + f);
        assert_width(display_width_up_to("aあbい", 4), 2.0 + 2.0 * f);
        // 行の文字数を超えたら行全体の幅
        assert_width(display_width_up_to("aあ", 99), 1.0 + f);
    }

    #[test]
    fn col_for_display_width_rounds_at_char_midpoint() {
        // 全角のみ: 各文字は幅約1.82、中央は約0.91 / 2.73 / 4.55
        assert_eq!(col_for_display_width("あいう", 0.0), 0);
        assert_eq!(col_for_display_width("あいう", 0.9), 0);
        assert_eq!(col_for_display_width("あいう", 1.0), 1);
        assert_eq!(col_for_display_width("あいう", 2.7), 1);
        assert_eq!(col_for_display_width("あいう", 2.8), 2);
        assert_eq!(col_for_display_width("あいう", 99.0), 3);
        assert_eq!(col_for_display_width("あいう", -1.0), 0);
        // 半角のみ: 従来の round() と同じ丸め
        assert_eq!(col_for_display_width("abcd", 0.4), 0);
        assert_eq!(col_for_display_width("abcd", 0.5), 1);
        assert_eq!(col_for_display_width("abcd", 2.5), 3);
        // 混在 "aあb": a=[0,1) あ=[1,2.82) b=[2.82,3.82)、中央は0.5 / 1.91 / 3.32
        assert_eq!(col_for_display_width("aあb", 0.4), 0);
        assert_eq!(col_for_display_width("aあb", 0.5), 1);
        assert_eq!(col_for_display_width("aあb", 1.9), 1);
        assert_eq!(col_for_display_width("aあb", 2.0), 2);
        assert_eq!(col_for_display_width("aあb", 3.3), 2);
        assert_eq!(col_for_display_width("aあb", 3.4), 3);
        // タブ入り "\ta": タブ=[0,4) a=[4,5)
        assert_eq!(col_for_display_width("\ta", 1.9), 0);
        assert_eq!(col_for_display_width("\ta", 2.0), 1);
        assert_eq!(col_for_display_width("\ta", 4.5), 2);
        assert_eq!(col_for_display_width("", 3.0), 0);
    }

    #[test]
    fn measured_px_widths_follow_actual_advance() {
        // 想定比率と違うフォント（半角0.6em・全角1.0em、14px）でも
        // 描画位置とクリック列が一致すること
        let half = 8.4;
        let full = 14.0;
        assert_width(text_width_px_up_to("abcd", 4, half, full), 4.0 * half);
        assert_width(text_width_px_up_to("あいう", 3, half, full), 3.0 * full);
        assert_width(
            text_width_px_up_to("aあb", 3, half, full),
            2.0 * half + full,
        );
        // タブは半角4文字分のストップまで
        assert_width(text_width_px_up_to("\ta", 2, half, full), 5.0 * half);
        assert_width(text_width_px_up_to("a\tb", 3, half, full), 5.0 * half);
        // 往復: 各列の左端pxをクリックしたらその列に戻る
        let text = "abあいcd\tえ";
        for col in 0..=text.chars().count() {
            let x = text_width_px_up_to(text, col, half, full);
            assert_eq!(col_for_text_width_px(text, x, half, full), col, "col={col}");
        }
        // 文字の中央より右は次の列
        assert_eq!(col_for_text_width_px("abcd", half * 0.6, half, full), 1);
        assert_eq!(col_for_text_width_px("あい", full * 0.6, half, full), 1);
        assert_eq!(col_for_text_width_px("abcd", -1.0, half, full), 0);
        assert_eq!(col_for_text_width_px("abcd", 9999.0, half, full), 4);
    }

    #[test]
    fn adjusted_scroll_col_uses_display_width() {
        // 半角100文字・カーソル末尾: 幅100-80=20
        let half = "a".repeat(100);
        assert_eq!(adjusted_scroll_col(&half, 0, 100), 20);
        // 全角100文字（幅約181.8）・カーソル末尾: 181.8-80=101.8→102
        let full = "あ".repeat(100);
        assert_eq!(adjusted_scroll_col(&full, 0, 100), 102);
        // 見えている範囲内なら動かさない
        assert_eq!(adjusted_scroll_col(&full, 102, 100), 102);
        assert_eq!(adjusted_scroll_col(&half, 0, 80), 0);
        assert_eq!(adjusted_scroll_col(&full, 0, 40), 0);
        // カーソルが左に戻ったらそこまで戻す（全角10文字=幅約18.2→18）
        assert_eq!(adjusted_scroll_col(&full, 102, 10), 18);
        // 長大行（16万文字）でカーソル末尾でも正しく送れる
        let huge = "a".repeat(160_000);
        assert_eq!(adjusted_scroll_col(&huge, 0, 160_000), 160_000 - 80);
    }
    #[test]
    fn wrap_segments_basic() {
        // 半角10px・予算50px → 5文字ずつ
        let segs = wrap_segments("abcdefghijklm", 50.0, 10.0, 18.0);
        assert_eq!(
            segs.iter()
                .map(|s| (s.index, s.start_col, s.end_col))
                .collect::<Vec<_>>(),
            vec![(0, 0, 5), (1, 5, 10), (2, 10, 13)]
        );
        // 空行・予算内は1セグメント
        assert_eq!(wrap_segments("", 50.0, 10.0, 18.0).len(), 1);
        assert_eq!(wrap_segments("abc", 50.0, 10.0, 18.0)[0].end_col, 3);
        // ちょうど予算ぴったりは折り返さない
        assert_eq!(wrap_segments("abcde", 50.0, 10.0, 18.0).len(), 1);
        assert_eq!(wrap_segments("abcdef", 50.0, 10.0, 18.0).len(), 2);
    }

    #[test]
    fn wrap_segments_full_width_and_tab() {
        // 全角18px・予算50px → 2文字（36px）まで、3文字目（54px）で折り返し
        let segs = wrap_segments("あいうえお", 50.0, 10.0, 18.0);
        assert_eq!(
            segs.iter()
                .map(|s| (s.start_col, s.end_col))
                .collect::<Vec<_>>(),
            vec![(0, 2), (2, 4), (4, 5)]
        );
        // タブはセグメント内位置でストップ計算（半角4文字=40px）
        let segs = wrap_segments("\tabcdef", 50.0, 10.0, 18.0);
        assert_eq!(segs[0].end_col, 2); // タブ(40) + a(10) = 50
        // 結合文字は直前と同じセグメント
        let segs = wrap_segments("abcde\u{301}f", 50.0, 10.0, 18.0);
        assert_eq!(segs[0].end_col, 6);
        assert_eq!(segs[1].start_col, 6);
        // 予算より広い1文字は単独セグメント（無限ループしない）
        let segs = wrap_segments("ああ", 10.0, 10.0, 18.0);
        assert_eq!(segs.len(), 2);
    }

    #[test]
    fn wrap_segment_for_col_and_range() {
        let text = "abcdefghijklm"; // 5文字ずつ
        assert_eq!(wrap_segment_for_col(text, 50.0, 10.0, 18.0, 0).index, 0);
        assert_eq!(wrap_segment_for_col(text, 50.0, 10.0, 18.0, 4).index, 0);
        // 境界の列は次セグメント先頭
        let seg = wrap_segment_for_col(text, 50.0, 10.0, 18.0, 5);
        assert_eq!((seg.index, seg.start_col), (1, 5));
        // 行末は最終セグメント
        assert_eq!(wrap_segment_for_col(text, 50.0, 10.0, 18.0, 13).index, 2);
        assert_eq!(wrap_segment_count(text, 50.0, 10.0, 18.0), 3);
        // 部分取得
        let segs = wrap_segments_from(text, 50.0, 10.0, 18.0, 1, 1);
        assert_eq!(segs.len(), 1);
        assert_eq!((segs[0].index, segs[0].start_col), (1, 5));
        assert!(wrap_segments_from(text, 50.0, 10.0, 18.0, 9, 2).is_empty());
        // 長大行でも部分取得は表示分だけ
        let huge = "a".repeat(160_000);
        let segs = wrap_segments_from(&huge, 500.0, 10.0, 18.0, 3000, 40);
        assert_eq!(segs.len(), 40);
        assert_eq!(segs[0].start_col, 150_000);
    }

    #[test]
    fn emoji_zwj_skin_tone_and_flag_widths() {
        let f = FULL_CHAR_UNITS;
        // 交通系絵文字（従来は半角扱いだった範囲）も全角
        assert_width(display_width("🚀"), f);
        assert_width(display_width("🪐"), f);
        // 肌色修飾子は幅を持たない
        assert_width(display_width("👍🏽"), f);
        // ZWJ 結合（家族絵文字）は 1 グリフ分
        assert_width(display_width("👨\u{200d}👩\u{200d}👧"), f);
        assert_width(display_width("a👨\u{200d}👩b"), 2.0 + f);
        // 国旗（地域指示子ペア）は 1 グリフ分、2 つ並べば 2 グリフ分
        assert_width(display_width("🇯🇵"), f);
        assert_width(display_width("🇯🇵🇺🇸"), 2.0 * f);
        // 異体字セレクタ付き
        assert_width(display_width("❤️"), 1.0); // U+2764 は半角扱いのまま + VS16 は幅0
        // クリック列変換でも結合列の途中に止まらない
        let text = "a👨\u{200d}👩b";
        assert_eq!(col_for_display_width(text, 1.0 + f * 0.6), 4);
        assert_eq!(text_width_px_up_to("👨\u{200d}👩", 3, 7.0, 14.0), 14.0);
        assert_eq!(col_for_text_width_px("🇯🇵x", 14.0 * 0.6, 7.0, 14.0), 2);
    }

    #[test]
    fn indent_units_spaces_tabs_and_blank() {
        assert_eq!(leading_indent_units("code"), Some(0.0));
        assert_eq!(leading_indent_units("    code"), Some(4.0));
        assert_eq!(leading_indent_units("\t\tcode"), Some(8.0));
        // タブ/スペース混在: 2スペース+タブは次のタブストップ(4)まで
        assert_eq!(leading_indent_units("  \tcode"), Some(4.0));
        assert_eq!(leading_indent_units("\t  code"), Some(6.0));
        // 空行は None
        assert_eq!(leading_indent_units(""), None);
        assert_eq!(leading_indent_units("    "), None);
        assert_eq!(leading_indent_units("\t"), None);
    }

    #[test]
    fn indent_unit_detection() {
        // 4スペース
        let indents = [Some(0.0), Some(4.0), Some(8.0), Some(4.0), Some(0.0)];
        assert_eq!(detect_indent_unit(&indents), 4.0);
        // 2スペース
        let indents = [Some(0.0), Some(2.0), Some(4.0), Some(6.0), Some(2.0)];
        assert_eq!(detect_indent_unit(&indents), 2.0);
        // 空行を挟んでも判定できる
        let indents = [Some(0.0), None, Some(2.0), None, Some(4.0)];
        assert_eq!(detect_indent_unit(&indents), 2.0);
        // 判定材料がなければタブ幅
        assert_eq!(detect_indent_unit(&[Some(0.0), Some(0.0)]), TAB_WIDTH);
        assert_eq!(detect_indent_unit(&[]), TAB_WIDTH);
    }

    #[test]
    fn indent_guide_positions_and_active() {
        assert_eq!(indent_guide_positions(0.0, 4.0), Vec::<f32>::new());
        assert_eq!(indent_guide_positions(4.0, 4.0), vec![0.0]);
        assert_eq!(indent_guide_positions(8.0, 4.0), vec![0.0, 4.0]);
        // 単位の倍数でないインデントでも内側まで引く
        assert_eq!(indent_guide_positions(6.0, 4.0), vec![0.0, 4.0]);
        assert_eq!(indent_guide_positions(6.0, 2.0), vec![0.0, 2.0, 4.0]);
        assert_eq!(active_indent_guide(8.0, 4.0), Some(4.0));
        assert_eq!(active_indent_guide(4.0, 4.0), Some(0.0));
        assert_eq!(active_indent_guide(0.0, 4.0), None);
    }
}

/// 折り返しの1視覚行（セグメント）。列は文字単位で `[start, end)`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrapSegment {
    /// 行内でのセグメント番号（0始まり）。
    pub index: usize,
    pub start_col: usize,
    pub end_col: usize,
    /// 行テキスト内のバイト範囲（切り出し用。長大行で文字数分の
    /// 走査を繰り返さないため）。
    pub start_byte: usize,
    pub end_byte: usize,
}

/// 折り返しセグメントを先頭から走査するイテレータ。
/// 幅予算 `budget_px`（実測送り幅ベース）を超える直前で区切る
/// 文字単位の折り返し（単語境界は見ない。日本語・コード混在でも
/// カーソル列と1対1で対応させるため）。幅0の文字（結合文字等）は
/// 直前の文字と同じセグメントに残る。1文字だけで予算を超える場合は
/// その文字だけのセグメントになる（無限ループ防止）。
struct WrapIter<'a> {
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    col: usize,
    byte: usize,
    index: usize,
    budget_px: f32,
    half_px: f32,
    full_px: f32,
    done: bool,
}

impl Iterator for WrapIter<'_> {
    type Item = WrapSegment;

    fn next(&mut self) -> Option<WrapSegment> {
        if self.done {
            return None;
        }
        let start_col = self.col;
        let start_byte = self.byte;
        let mut width_px = 0.0f32;
        let mut state = WidthState::default();
        let mut any = false;
        while let Some(&(_, ch)) = self.chars.peek() {
            let mut probe = state;
            let units = probe.next_width(ch, 0.0);
            let w = units_to_px(units, ch, width_px, self.half_px, self.full_px);
            // 予算を超える文字は次セグメントへ。ただしセグメント先頭の
            // 1文字（とそれに付く幅0文字）は必ず入れる。
            if any && w > 0.0 && width_px + w > self.budget_px {
                break;
            }
            state = probe;
            width_px += w;
            self.chars.next();
            self.col += 1;
            self.byte += ch.len_utf8();
            if w > 0.0 {
                any = true;
            }
        }
        if self.chars.peek().is_none() {
            self.done = true;
        }
        // 空行でもセグメント1つを返す
        let segment = WrapSegment {
            index: self.index,
            start_col,
            end_col: self.col,
            start_byte,
            end_byte: self.byte,
        };
        self.index += 1;
        Some(segment)
    }
}

fn wrap_iter<'a>(text: &'a str, budget_px: f32, half_px: f32, full_px: f32) -> WrapIter<'a> {
    WrapIter {
        chars: text.char_indices().peekable(),
        col: 0,
        byte: 0,
        index: 0,
        budget_px: budget_px.max(half_px.max(1.0)),
        half_px,
        full_px,
        done: false,
    }
}

/// 行を折り返した全セグメント。長大行では全走査になるので、
/// 表示用途では [`wrap_segments_from`] を使うこと。
pub fn wrap_segments(text: &str, budget_px: f32, half_px: f32, full_px: f32) -> Vec<WrapSegment> {
    wrap_iter(text, budget_px, half_px, full_px).collect()
}

/// `start_index` 番目のセグメントから最大 `max_count` 件だけ返す。
/// 先頭からの走査はするが、`max_count` 件集めた時点で止めるので
/// 長大行（16万文字1行）でも表示分だけの走査で済む。
pub fn wrap_segments_from(
    text: &str,
    budget_px: f32,
    half_px: f32,
    full_px: f32,
    start_index: usize,
    max_count: usize,
) -> Vec<WrapSegment> {
    wrap_iter(text, budget_px, half_px, full_px)
        .skip(start_index)
        .take(max_count)
        .collect()
}

/// 行のセグメント総数（全走査）。
pub fn wrap_segment_count(text: &str, budget_px: f32, half_px: f32, full_px: f32) -> usize {
    wrap_iter(text, budget_px, half_px, full_px).count()
}

/// 列 `col` が属するセグメント。セグメント境界の列は次セグメントの
/// 先頭として扱う（行末の列だけは最終セグメント）。
pub fn wrap_segment_for_col(
    text: &str,
    budget_px: f32,
    half_px: f32,
    full_px: f32,
    col: usize,
) -> WrapSegment {
    let mut last = WrapSegment {
        index: 0,
        start_col: 0,
        end_col: 0,
        start_byte: 0,
        end_byte: 0,
    };
    for segment in wrap_iter(text, budget_px, half_px, full_px) {
        if col < segment.end_col {
            return segment;
        }
        last = segment;
    }
    last
}
