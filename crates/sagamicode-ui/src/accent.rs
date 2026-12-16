//! アクセント色（テーマ色）のプリセットとカスタム色の明度調整。
//!
//! 設定値（`config.accent_color`）はプリセットID
//! （blue / green / purple / pink / orange / teal）か
//! カスタム色 `#rrggbb`。ここではライト／ダークそれぞれで使う
//! 3色（accent = カーソル・リンク・チップ等の前景、
//! button = 主要ボタン・バッジ・トグル等の背景、button_hover）を決める。
//!
//! プリセットは目に優しい範囲で個別に調整した固定値。
//! カスタム色は色相を保ったまま HSL の明度・彩度を調整し、
//! - button / button_hover は白文字とのコントラスト比 4.5 以上
//! - accent はエディタ背景（ダーク 0x272727 / ライト白）との
//!   コントラスト比 4.5 以上
//! を満たすようにする（黄色のような明るい色はボタン用に暗く落とす）。

/// アクセント系3色（0xRRGGBB）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AccentColors {
    /// カーソル・リンク・フォーカス枠・チップ文字などの前景色
    pub accent: u32,
    /// 主要ボタン・バッジ・トグル・選択チップの背景（白文字）
    pub button: u32,
    /// 主要ボタンのホバー背景（少しだけ明るく、白文字コントラスト維持）
    pub button_hover: u32,
}

/// プリセット1色分（ライト／ダークで明度を変える）。
pub struct AccentPreset {
    pub id: &'static str,
    pub dark: AccentColors,
    pub light: AccentColors,
}

const fn colors(accent: u32, button: u32, button_hover: u32) -> AccentColors {
    AccentColors {
        accent,
        button,
        button_hover,
    }
}

/// プリセット一覧（設定画面・セットアップの表示順）。
/// blue は従来の配色そのまま（既定値で見た目が変わらない）。
pub const PRESETS: &[AccentPreset] = &[
    AccentPreset {
        id: "blue",
        dark: colors(0x4cc2ff, 0x2a72ac, 0x3583c2),
        light: colors(0x0067c0, 0x1f6fb8, 0x2a7cc4),
    },
    AccentPreset {
        id: "green",
        dark: colors(0x7bc47f, 0x2f7d3a, 0x33853f),
        light: colors(0x2e7d32, 0x2e7d32, 0x33853f),
    },
    AccentPreset {
        id: "purple",
        dark: colors(0xb79ced, 0x6d4fc2, 0x7a5cd0),
        light: colors(0x6d28d9, 0x6d28d9, 0x7c3aed),
    },
    AccentPreset {
        id: "pink",
        dark: colors(0xff8fab, 0xc2185b, 0xd81b60),
        light: colors(0xc2185b, 0xc2185b, 0xd81b60),
    },
    AccentPreset {
        id: "orange",
        dark: colors(0xf0a35e, 0xb45309, 0xbd580a),
        light: colors(0xc2410c, 0xb45309, 0xbd580a),
    },
    AccentPreset {
        id: "teal",
        dark: colors(0x4fd1c5, 0x0f766e, 0x117a70),
        light: colors(0x0f766e, 0x0f766e, 0x117a70),
    },
];

/// プリセットIDから引く。
pub fn preset(id: &str) -> Option<&'static AccentPreset> {
    PRESETS.iter().find(|preset| preset.id == id)
}

/// 設定値（プリセットID or `#rrggbb`）から現在のテーマ用の3色を決める。
/// 不正な値は既定の青にフォールバックする（config 側でも正規化済み）。
pub fn colors_for(value: &str, dark: bool) -> AccentColors {
    if let Some(preset) = preset(value) {
        return if dark { preset.dark } else { preset.light };
    }
    if let Some(base) = sagamicode_config::parse_accent_hex(value) {
        return derive_custom(base, dark);
    }
    let blue = &PRESETS[0];
    if dark { blue.dark } else { blue.light }
}

/// 選択UIのスウォッチ（色見本）に使う代表色。
pub fn swatch_color(value: &str, dark: bool) -> u32 {
    colors_for(value, dark).accent
}

/// カスタム色からテーマ用の3色を導く。
/// 色相は保ち、彩度は目に刺さらない範囲（最大0.80）に抑える。
fn derive_custom(base: u32, dark: bool) -> AccentColors {
    let (hue, saturation, lightness) = rgb_to_hsl(base);
    let saturation = saturation.min(0.80);
    // 前景（accent）: ダークでは明るく、ライトでは濃くして
    // エディタ背景とのコントラストを確保する
    let accent = if dark {
        adjust_lightness(
            hue,
            saturation,
            lightness.clamp(0.62, 0.78),
            |rgb| contrast_ratio(rgb, 0x272727) >= 4.5,
            1.0,
        )
    } else {
        adjust_lightness(
            hue,
            saturation,
            lightness.clamp(0.26, 0.42),
            |rgb| contrast_ratio(rgb, 0xffffff) >= 4.5,
            -1.0,
        )
    };
    // ボタン背景: 白文字が読める明度まで落とす。
    // ダークテーマでは少し明るめから始めてよいが、条件は同じ
    let button_start = if dark {
        lightness.clamp(0.30, 0.50)
    } else {
        lightness.clamp(0.26, 0.46)
    };
    let button = adjust_lightness(
        hue,
        saturation,
        button_start,
        |rgb| contrast_ratio(rgb, 0xffffff) >= 4.6,
        -1.0,
    );
    // ホバーは少し明るく。ただし白文字コントラスト 4.5 を割らない範囲で
    let (_, _, button_lightness) = rgb_to_hsl(button);
    let mut hover_lightness = button_lightness + 0.045;
    let mut button_hover = hsl_to_rgb(hue, saturation, hover_lightness);
    while contrast_ratio(button_hover, 0xffffff) < 4.5 && hover_lightness > button_lightness {
        hover_lightness -= 0.01;
        button_hover = hsl_to_rgb(hue, saturation, hover_lightness);
    }
    AccentColors {
        accent,
        button,
        button_hover,
    }
}

/// 明度を `direction` 方向（+1=明るく / -1=暗く）へ少しずつ動かし、
/// `ok` を満たす最初の色を返す。端まで行っても満たさなければ端の色。
fn adjust_lightness(
    hue: f32,
    saturation: f32,
    start: f32,
    ok: impl Fn(u32) -> bool,
    direction: f32,
) -> u32 {
    let mut lightness = start;
    loop {
        let rgb = hsl_to_rgb(hue, saturation, lightness);
        if ok(rgb) || !(0.02..=0.98).contains(&lightness) {
            return rgb;
        }
        lightness = (lightness + direction * 0.01).clamp(0.02, 0.98);
    }
}

/// WCAG のコントラスト比（1.0〜21.0）。
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn relative_luminance(rgb: u32) -> f32 {
    let channel = |shift: u32| {
        let value = ((rgb >> shift) & 0xff) as f32 / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

/// 0xRRGGBB → HSL（hue: 0〜360、saturation / lightness: 0〜1）。
fn rgb_to_hsl(rgb: u32) -> (f32, f32, f32) {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, lightness);
    }
    let delta = max - min;
    let saturation = if lightness > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let hue = if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (hue.rem_euclid(360.0), saturation, lightness)
}

/// HSL（hue: 0〜360、saturation / lightness: 0〜1）→ 0xRRGGBB。
fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> u32 {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let lightness = lightness.clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (r, g, b) = match hue {
        h if h < 60.0 => (chroma, x, 0.0),
        h if h < 120.0 => (x, chroma, 0.0),
        h if h < 180.0 => (0.0, chroma, x),
        h if h < 240.0 => (0.0, x, chroma),
        h if h < 300.0 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let channel = |value: f32| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_config_ids() {
        // config 側のプリセットID一覧と表示側がずれないこと
        let ids: Vec<&str> = PRESETS.iter().map(|preset| preset.id).collect();
        assert_eq!(ids, sagamicode_config::ACCENT_PRESET_IDS);
    }

    #[test]
    fn preset_contrast() {
        for preset in PRESETS {
            for (dark, colors) in [(true, preset.dark), (false, preset.light)] {
                // ボタン背景は白文字が読めること（blue のホバーは従来値のため除く）
                assert!(
                    contrast_ratio(colors.button, 0xffffff) >= 4.5,
                    "{} dark={dark} button {:06x}",
                    preset.id,
                    colors.button
                );
                if preset.id != "blue" {
                    assert!(
                        contrast_ratio(colors.button_hover, 0xffffff) >= 4.5,
                        "{} dark={dark} hover {:06x}",
                        preset.id,
                        colors.button_hover
                    );
                }
                // 前景はエディタ背景に対して読めること
                let editor_bg = if dark { 0x272727 } else { 0xffffff };
                assert!(
                    contrast_ratio(colors.accent, editor_bg) >= 4.5,
                    "{} dark={dark} accent {:06x}",
                    preset.id,
                    colors.accent
                );
            }
        }
    }

    #[test]
    fn custom_color_contrast() {
        // 黄色・白・黒・灰色・原色など極端な指定でも条件を満たすこと
        for base in [
            0xffff00, 0xffffff, 0x000000, 0x808080, 0xff0000, 0x00ff00, 0x0000ff, 0xff00ff,
            0x00ffff, 0x7c3aed, 0xf59e0b, 0x123456,
        ] {
            for dark in [true, false] {
                let colors = derive_custom(base, dark);
                assert!(
                    contrast_ratio(colors.button, 0xffffff) >= 4.5,
                    "base {base:06x} dark={dark} button {:06x}",
                    colors.button
                );
                assert!(
                    contrast_ratio(colors.button_hover, 0xffffff) >= 4.5,
                    "base {base:06x} dark={dark} hover {:06x}",
                    colors.button_hover
                );
                let editor_bg = if dark { 0x272727 } else { 0xffffff };
                assert!(
                    contrast_ratio(colors.accent, editor_bg) >= 4.5,
                    "base {base:06x} dark={dark} accent {:06x}",
                    colors.accent
                );
            }
        }
    }

    #[test]
    fn colors_for_fallback_and_custom() {
        // 不正値は青、プリセットはその色、カスタムは導出色
        assert_eq!(colors_for("not-a-color", true), PRESETS[0].dark);
        assert_eq!(colors_for("pink", false), preset("pink").unwrap().light);
        let custom = colors_for("#7c3aed", true);
        assert_ne!(custom, PRESETS[0].dark);
    }

    #[test]
    fn hsl_round_trip() {
        for rgb in [0x4cc2ff, 0x0067c0, 0xf0a35e, 0x808080, 0x123456] {
            let (hue, saturation, lightness) = rgb_to_hsl(rgb);
            let back = hsl_to_rgb(hue, saturation, lightness);
            for shift in [16, 8, 0] {
                let diff = ((rgb >> shift) & 0xff) as i32 - ((back >> shift) & 0xff) as i32;
                assert!(diff.abs() <= 1, "{rgb:06x} -> {back:06x}");
            }
        }
    }
}
