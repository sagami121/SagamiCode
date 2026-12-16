//! 文字のセル幅（0 / 1 / 2）判定。
//!
//! sagamicode-core の width はエディタ用に全角≈1.82単位の小数で返すため、
//! ターミナルのセル格子（全角=ちょうど2セル）にはそのまま使えない。
//! ここでは同じ東アジア Wide / Fullwidth の範囲表を使って 0/1/2 を返す
//! （Ambiguous は半角扱い。依存を増やさないための自前判定）。

/// 文字のセル幅。制御文字・結合文字等は 0、全角は 2、それ以外は 1。
pub fn char_cell_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp < 0x20
        || (0x7f..0xa0).contains(&cp)
        || (0x0300..=0x036f).contains(&cp) // 結合ダイアクリティカル
        || (0x0483..=0x0489).contains(&cp)
        || (0x0591..=0x05bd).contains(&cp)
        || (0x0610..=0x061a).contains(&cp)
        || (0x064b..=0x065f).contains(&cp)
        || cp == 0x0670
        || (0x06d6..=0x06dc).contains(&cp)
        || (0x0e31..=0x0e3a).contains(&cp) // タイ語結合文字
        || (0x0e47..=0x0e4e).contains(&cp)
        || (0x1ab0..=0x1aff).contains(&cp)
        || (0x1dc0..=0x1dff).contains(&cp)
        || (0x20d0..=0x20f0).contains(&cp)
        || (0xfe00..=0xfe0f).contains(&cp) // 異体字セレクタ
        || (0xfe20..=0xfe2f).contains(&cp)
        || (0xe0100..=0xe01ef).contains(&cp)
        || (0xe0020..=0xe007f).contains(&cp) // タグ文字
        || (0x1160..=0x11ff).contains(&cp) // ハングル中声・終声（結合）
        || (0x302e..=0x302f).contains(&cp)
        || (0x3099..=0x309a).contains(&cp) // 結合濁点・半濁点
        || (0x1f3fb..=0x1f3ff).contains(&cp) // 絵文字スキントーン修飾子
        || cp == 0x200b // ZWSP
        || cp == 0x200c // ZWNJ
        || cp == 0x200d // ZWJ
        || cp == 0xfeff
    // BOM / ZWNBSP
    {
        return 0;
    }
    let wide = matches!(cp,
        0x1100..=0x115f     // ハングル字母
        | 0x2329..=0x232a   // 山括弧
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
        | 0x1b164..=0x1b167
        | 0x1b170..=0x1b2fb
        | 0x1f200..=0x1f2ff // 囲み漢字
        | 0x1f300..=0x1f64f // 絵文字
        | 0x1f900..=0x1f9ff // 絵文字（補助）
        | 0x20000..=0x2fffd // CJK統合漢字拡張B以降
        | 0x30000..=0x3fffd
    );
    if wide { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(char_cell_width('a'), 1);
        assert_eq!(char_cell_width('ｱ'), 1); // 半角カタカナ
        assert_eq!(char_cell_width('あ'), 2);
        assert_eq!(char_cell_width('漢'), 2);
        assert_eq!(char_cell_width('Ａ'), 2);
        assert_eq!(char_cell_width('\u{301}'), 0); // 結合文字
        assert_eq!(char_cell_width('\x1b'), 0);
    }
}
