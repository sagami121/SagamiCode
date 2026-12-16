//! UIアニメーションの共通部品。
//!
//! - 出現だけのアニメーション（メニュー・ダイアログ・パレット等）は
//!   GPUI標準の `with_animation` を使う。要素がマウントされた時点で
//!   開始し、終われば再描画も止まる（`request_animation_frame` 駆動）。
//! - 開閉の両方向や状態遷移（パネル幅・セグメント・タブ・トグル・
//!   ホバー）は、開始時刻と開始／終了値を持つ自前の [`Tween`] で補間し、
//!   NoteApp側のティッカーがアニメーション中だけ再描画する。
//!
//! 動きはWindows 11 / Fluent風に、ease-outで150〜250ms程度。
//! 設定の「アニメーション」がOFFのときは即時表示になる。

use gpui::{Animation, AnimationExt, AnyElement, ElementId, IntoElement, Styled, px};
use std::time::{Duration, Instant};

/// ホバー等の短い遷移。
pub const DUR_FAST: Duration = Duration::from_millis(140);
/// メニュー・ダイアログ等の出現。
pub const DUR: Duration = Duration::from_millis(190);
/// パネルの開閉。
pub const DUR_PANEL: Duration = Duration::from_millis(240);

/// ease-out cubic（最初速く、最後ゆっくり止まる。Fluentの基本）。
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    1.0 - (1.0 - t).powi(3)
}

/// ease-in-out cubic（トグル・インジケーター等の往復移動用）。
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// 0xRRGGBB同士を補間する。
pub fn blend_rgb(from: u32, to: u32, t: f32) -> u32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let channel = |shift: u32| {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        (a + (b - a) * t).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// 0xRRGGBBにアルファ（0.0〜1.0）を付けた0xRRGGBBAA（`gpui::rgba`用）。
pub fn rgba(rgb: u32, alpha: f32) -> u32 {
    (rgb << 8) | (alpha.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// 開始時刻＋開始／終了値の補間（自前アニメーション用）。
#[derive(Clone, Copy)]
pub struct Tween {
    start: Instant,
    from: f32,
    to: f32,
    duration: Duration,
    ease_in_out: bool,
}

impl Tween {
    pub fn new(from: f32, to: f32, duration: Duration) -> Self {
        Self {
            start: Instant::now(),
            from,
            to,
            duration,
            ease_in_out: false,
        }
    }

    pub fn ease_in_out(mut self) -> Self {
        self.ease_in_out = true;
        self
    }

    /// 進行度（イージング適用後、0.0〜1.0）。
    pub fn progress(&self) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        let elapsed = self.start.elapsed().as_secs_f32();
        let total = self.duration.as_secs_f32().max(f32::EPSILON);
        let t = (elapsed / total).clamp(0.0, 1.0);
        if self.ease_in_out {
            ease_in_out_cubic(t)
        } else {
            ease_out_cubic(t)
        }
    }

    /// 現在値。
    pub fn value(&self) -> f32 {
        lerp(self.from, self.to, self.progress())
    }

    pub fn done(&self) -> bool {
        self.start.elapsed() >= self.duration
    }
}

/// 出現アニメーション：フェード＋上マージンの移動（スライド）。
///
/// `mt_from`→`mt_to` は要素本来の上マージンを基準に指定する
/// （アニメーターが `mt` を上書きするため）。
/// ダイアログは下から上昇（12→0）、メニューは上から下降（-6→0）等。
/// `enabled` がfalseならそのまま返す。
pub fn fade_slide<E>(
    element: E,
    id: impl Into<ElementId>,
    enabled: bool,
    mt_from: f32,
    mt_to: f32,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !enabled {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(DUR).with_easing(ease_out_cubic),
            move |el, delta| el.opacity(delta).mt(px(lerp(mt_from, mt_to, delta))),
        )
        .into_any_element()
}

/// 出現アニメーション：フェードのみ（マージンを触らない）。
pub fn fade_in<E>(element: E, id: impl Into<ElementId>, enabled: bool) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !enabled {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(DUR).with_easing(ease_out_cubic),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
}

/// ダイアログ等の背景（半透明の黒）のフェードイン。
/// `alpha` は最終的な不透明度（0.0〜1.0）。
pub fn backdrop_fade<E>(
    element: E,
    id: impl Into<ElementId>,
    enabled: bool,
    alpha: f32,
) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !enabled {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(DUR).with_easing(ease_out_cubic),
            move |el, delta| el.bg(gpui::rgba(rgba(0x000000, alpha * delta))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_endpoints_and_monotonic() {
        for f in [ease_out_cubic, ease_in_out_cubic] {
            assert_eq!(f(0.0), 0.0);
            assert_eq!(f(1.0), 1.0);
            assert_eq!(f(-1.0), 0.0);
            assert_eq!(f(2.0), 1.0);
            let mut prev = 0.0;
            for i in 1..=10 {
                let v = f(i as f32 / 10.0);
                assert!(v >= prev, "単調増加でない: {prev} -> {v}");
                prev = v;
            }
        }
        // ease-outは中盤で半分を超えている
        assert!(ease_out_cubic(0.5) > 0.5);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 0.001);
    }

    #[test]
    fn blend_and_rgba() {
        assert_eq!(blend_rgb(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(blend_rgb(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(blend_rgb(0x102030, 0x405060, 0.5), 0x283848);
        assert_eq!(rgba(0x112233, 1.0), 0x112233ff);
        assert_eq!(rgba(0x112233, 0.0), 0x11223300);
    }

    #[test]
    fn tween_values() {
        let tween = Tween::new(10.0, 20.0, Duration::from_millis(200));
        assert!((tween.value() - 10.0).abs() < 1.0);
        assert!(!tween.done());
        let finished = Tween::new(0.0, 5.0, Duration::ZERO);
        assert_eq!(finished.value(), 5.0);
        assert!(finished.done());
    }
}

/// タブの出現アニメーション：フェード＋最小幅の成長。
pub fn grow_in<E>(element: E, id: impl Into<ElementId>, enabled: bool, min_width: f32) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !enabled {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(DUR).with_easing(ease_out_cubic),
            move |el, delta| el.opacity(delta).min_w(px(min_width * delta)),
        )
        .into_any_element()
}
