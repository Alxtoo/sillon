//! Bounded, deterministic palette extraction from already decoded artwork.

pub fn artwork_accent(rgba: &[u8], width: u32, height: u32) -> Option<u32> {
    let (w, h) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    if w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    // At most 64 x 64 samples, even for unusually wide or tall inputs.
    let (sx, sy) = (w.div_ceil(64), h.div_ceil(64));
    let mut bins = [[0.0f64; 4]; 30];
    let (mut samples, mut qualifying) = (0, 0);
    for y in (0..h).step_by(sy) {
        for x in (0..w).step_by(sx) {
            samples += 1;
            let p = &rgba[(y * w + x) * 4..][..4];
            if p[3] < 128 {
                continue;
            }
            let rgb = [
                f64::from(p[0]) / 255.0,
                f64::from(p[1]) / 255.0,
                f64::from(p[2]) / 255.0,
            ];
            let (hue, saturation, lightness) = hsl(rgb);
            if saturation < 0.25 || !(0.2..=0.85).contains(&lightness) {
                continue;
            }
            qualifying += 1;
            let bin = &mut bins[((hue * 30.0) as usize).min(29)];
            bin[0] += saturation;
            for i in 0..3 {
                bin[i + 1] += rgb[i] * saturation;
            }
        }
    }
    if qualifying * 100 < samples * 3 {
        return None;
    }
    let bin = bins.iter().max_by(|a, b| a[0].total_cmp(&b[0]))?;
    let (h, s, l) = hsl([bin[1] / bin[0], bin[2] / bin[0], bin[3] / bin[0]]);
    let (s, l) = (s.min(0.65), l.clamp(0.55, 0.72));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let sector = h * 6.0;
    let x = c * (1.0 - (sector % 2.0 - 1.0).abs());
    let rgb = match sector as u8 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    let [r, g, b] = rgb.map(|v| ((v + l - c / 2.0) * 255.0).round() as u8);
    Some(u32::from_be_bytes([0, r, g, b]))
}

fn hsl([r, g, b]: [f64; 3]) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, d / (1.0 - (2.0 * l - 1.0).abs()), l)
}

/// FIFO cache of derived values only; never holds additional decoded images.
#[derive(Default)]
pub struct AccentCache(std::collections::VecDeque<((String, u32), Option<u32>)>);

impl AccentCache {
    pub fn get(&self, url: &str, px: u32) -> Option<Option<u32>> {
        self.0
            .iter()
            .find(|((key, size), _)| key == url && *size == px)
            .map(|(_, value)| *value)
    }

    pub fn resolve(
        &mut self,
        url: &str,
        px: u32,
        decoded: Option<&crate::images::Decoded>,
    ) -> Option<u32> {
        if let Some(value) = self.get(url, px) {
            tracing::debug!(derived = value.is_some(), "artwork accent cache hit");
            return value;
        }
        let value = decoded.and_then(|d| d.accent);
        tracing::debug!(
            decoded = decoded.is_some(),
            width = decoded.map_or(0, |d| d.width),
            height = decoded.map_or(0, |d| d.height),
            derived = value.is_some(),
            "artwork accent computed"
        );
        if self.0.len() == 128 {
            self.0.pop_front();
        }
        self.0.push_back(((url.to_owned(), px), value));
        value
    }
}

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn sparse_test_art(px: u32) -> crate::images::Decoded {
    let mut rgba = [8, 8, 8, 255].repeat((px * px) as usize);
    // Synthetic decodes model detail lost at 56 px and visible at 98 px.
    let rows = if px == 56 { 1 } else { 4 };
    for pixel in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .take((px * rows) as usize)
    {
        *pixel = [190, 145, 55, 255];
    }
    crate::images::Decoded::from_rgba(&rgba, px, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_small_decode_does_not_hide_larger_accent() {
        let small = sparse_test_art(56);
        let large = sparse_test_art(98);
        assert_eq!(artwork_accent(small.rgba.as_ref(), 56, 56), None);
        let expected = 0xcba14d;
        assert_eq!(artwork_accent(large.rgba.as_ref(), 98, 98), Some(expected));
        let mut cache = AccentCache::default();
        assert_eq!(cache.resolve("synthetic:sparse", 56, Some(&small)), None);
        assert_eq!(cache.get("synthetic:sparse", 56), Some(None));
        assert_eq!(cache.get("synthetic:sparse", 98), None);
        assert_eq!(
            cache.resolve("synthetic:sparse", 98, Some(&large)),
            Some(expected)
        );
        assert_eq!(cache.get("synthetic:sparse", 98), Some(Some(expected)));
        assert_eq!(cache.get("synthetic:sparse", 56), Some(None));
    }

    #[test]
    fn strong_colour_is_restrained_and_deterministic() {
        let rgba = [255, 0, 0, 255].repeat(112 * 112);
        let colour = artwork_accent(&rgba, 112, 112).expect("strong red qualifies");
        assert_eq!(colour, artwork_accent(&rgba, 112, 112).unwrap());
        let [_, r, g, b] = colour.to_be_bytes();
        assert!(r > g && g == b);
        assert!(r < 255 && g > 0);
        let (h, s, l) = hsl([
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        ]);
        assert!(h < 0.01 && s <= 0.66 && (0.55..=0.72).contains(&l));
    }

    #[test]
    fn rejects_empty_malformed_neutral_and_transparent_art() {
        for (bytes, w, h) in [
            (vec![], 0, 0),
            (vec![], u32::MAX, u32::MAX),
            (vec![0; 7], 2, 1),
        ] {
            assert_eq!(artwork_accent(&bytes, w, h), None);
        }
        for pixel in [
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [128, 128, 128, 255],
            [10, 5, 0, 255],
            [255, 250, 245, 255],
            [255, 0, 0, 127],
        ] {
            assert_eq!(artwork_accent(&pixel.repeat(100), 10, 10), None);
        }
    }

    #[test]
    fn sparse_accent_must_reach_three_percent_of_samples() {
        for (count, qualifies) in [(2, false), (3, true), (5, true)] {
            let mut rgba = [128, 128, 128, 255].repeat(100);
            for pixel in rgba.as_chunks_mut::<4>().0.iter_mut().take(count) {
                pixel.copy_from_slice(&[255, 0, 0, 255]);
            }
            assert_eq!(artwork_accent(&rgba, 10, 10).is_some(), qualifies);
        }
    }

    #[test]
    fn heaviest_hue_wins_and_transparency_does_not_supply_colour() {
        let mut rgba = [0, 0, 255, 255].repeat(60);
        rgba.extend([255, 0, 0, 255].repeat(40));
        let [_, r, _, b] = artwork_accent(&rgba, 10, 10).unwrap().to_be_bytes();
        assert!(b > r);
        let mut transparent = [255, 0, 0, 127].repeat(100);
        transparent[..4].copy_from_slice(&[255, 0, 0, 128]);
        assert_eq!(artwork_accent(&transparent, 10, 10), None);
        assert!(artwork_accent(&[255, 0, 0, 128], 1, 1).is_some());
        for (w, h) in [(1, 10_000), (10_000, 1)] {
            assert!(artwork_accent(&[255, 0, 0, 255].repeat(10_000), w, h).is_some());
        }
    }

    #[test]
    fn cache_caps_entries_and_reuses_positive_and_negative_results() {
        let mut cache = AccentCache::default();
        let decoded = crate::images::Decoded::from_rgba(&[255, 0, 0, 255], 1, 1);
        let red = cache.resolve("red", 1, Some(&decoded)).unwrap();
        assert_eq!(cache.resolve("red", 1, None), Some(red));
        assert_eq!(cache.resolve("grey", 1, None), None);
        assert_eq!(cache.resolve("grey", 1, Some(&decoded)), None);
        for i in 0..1000 {
            cache.resolve(&format!("synthetic-{i}"), 1, None);
        }
        assert_eq!(cache.0.len(), 128);
        assert!(!cache.0.iter().any(|((url, _), _)| url == "red"));
        let retained_bytes = cache.0.capacity()
            * std::mem::size_of::<((String, u32), Option<u32>)>()
            + cache
                .0
                .iter()
                .map(|((url, _), _)| url.capacity())
                .sum::<usize>();
        println!(
            "accent cache after 1000 URLs: {} entries, {retained_bytes} bytes of entry/key capacity (allocator overhead excluded)",
            cache.0.len()
        );
    }

    #[test]
    fn benchmark_synthetic_artwork() {
        for side in [112u32, 544] {
            let rgba: Vec<u8> = (0..side * side)
                .flat_map(|i| {
                    [
                        (i % 256) as u8,
                        (i / 7 % 256) as u8,
                        (i / 19 % 256) as u8,
                        255,
                    ]
                })
                .collect();
            let mut timings = Vec::new();
            for _ in 0..200 {
                let start = std::time::Instant::now();
                std::hint::black_box(artwork_accent(std::hint::black_box(&rgba), side, side));
                timings.push(start.elapsed());
            }
            timings.sort();
            let median = timings[100];
            println!(
                "artwork_accent {side}x{side}: median {median:?} over 200 runs (debug={})",
                cfg!(debug_assertions)
            );
            if !cfg!(debug_assertions) && side == 112 {
                assert!(median < std::time::Duration::from_millis(5));
            }
        }
    }
}
