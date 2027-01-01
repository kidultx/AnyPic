//! Structural similarity (SSIM) between two images, ported from the old Go version's
//! `quality.go` so the auto-quality decision measures what v1 measured.
//!
//! SSIM follows Wang, Bovik, Sheikh and Simoncelli (2004): grayscale planes, an 11×11 Gaussian
//! window (σ = 1.5), local means/variances/covariance, and C1 = (0.01·L)², C2 = (0.03·L)² for an
//! 8-bit L = 255. The score is the mean over every pixel; the window reaches past the edge by
//! mirroring it, so no pixel is left unmeasured. Large images are first scaled down with Lanczos
//! so the longer edge is at most 1024 px, which bounds the cost of the metric.

use std::sync::OnceLock;

use image::RgbImage;

const RADIUS: i32 = 5;
const TAPS: usize = 11;
const SIGMA: f64 = 1.5;
const MAX_SIDE: u32 = 1024;
const L: f64 = 255.0;
const C1: f64 = (0.01 * L) * (0.01 * L);
const C2: f64 = (0.03 * L) * (0.03 * L);

/// One image prepared for SSIM: its luma plane at the working size plus the blurred local mean
/// and variance, so several candidates can be compared against it without redoing that work.
pub struct Prepared {
    w: u32,
    h: u32,
    plane: Vec<f64>,
    mean: Vec<f64>,
    /// Blurred square of `plane` (variance is `mean_sq - mean²`).
    mean_sq: Vec<f64>,
}

/// Borrowed rectangular RGB view. Row slices retain the original image stride: quality probes
/// never allocate a full-sized cropped bitmap just to ignore the decorative background.
#[derive(Clone, Copy)]
struct View<'a> {
    image: &'a RgbImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl<'a> View<'a> {
    fn full(image: &'a RgbImage) -> Self {
        Self {
            image,
            x: 0,
            y: 0,
            width: image.width(),
            height: image.height(),
        }
    }

    fn region(image: &'a RgbImage, x: u32, y: u32, width: u32, height: u32) -> Option<Self> {
        if width == 0
            || height == 0
            || x.checked_add(width)? > image.width()
            || y.checked_add(height)? > image.height()
        {
            return None;
        }
        Some(Self {
            image,
            x,
            y,
            width,
            height,
        })
    }

    fn row(self, y: u32) -> &'a [u8] {
        let start = ((self.y + y) as usize * self.image.width() as usize + self.x as usize) * 3;
        &self.image.as_raw()[start..start + self.width as usize * 3]
    }
}

impl Prepared {
    /// Prepares `img` at the SSIM working size (long edge capped at 1024 px). `None` for an
    /// empty image.
    pub fn new(img: &RgbImage) -> Option<Self> {
        if img.width() == 0 || img.height() == 0 {
            return None;
        }
        let (w, h) = cap_size(img.width(), img.height());
        Some(Self::from_size(View::full(img), w, h))
    }

    /// Prepares only the encoder's content rectangle, excluding any frame background.
    /// Invalid / empty rectangles are rejected before sampling.
    pub fn new_region(img: &RgbImage, x: u32, y: u32, width: u32, height: u32) -> Option<Self> {
        let view = View::region(img, x, y, width, height)?;
        let (w, h) = cap_size(width, height);
        Some(Self::from_size(view, w, h))
    }

    fn from_size(img: View<'_>, w: u32, h: u32) -> Self {
        let plane = gray_at(img, w, h);
        let (wu, hu) = (w as usize, h as usize);
        let mean = blur_plane(&plane, wu, hu);
        let squares: Vec<f64> = plane.iter().map(|v| v * v).collect();
        let mean_sq = blur_plane(&squares, wu, hu);
        Self {
            w,
            h,
            plane,
            mean,
            mean_sq,
        }
    }

    /// SSIM of this image against `other`, measured at this image's working size. `None` when
    /// `other` is empty.
    pub fn compare(&self, other: &RgbImage) -> Option<f64> {
        if other.width() == 0 || other.height() == 0 {
            return None;
        }
        Some(self.compare_view(View::full(other)))
    }

    /// Compares the same content rectangle in a decoded JPEG without cloning a crop.
    pub fn compare_region(
        &self,
        other: &RgbImage,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Option<f64> {
        Some(self.compare_view(View::region(other, x, y, width, height)?))
    }

    fn compare_view(&self, other: View<'_>) -> f64 {
        let (wu, hu) = (self.w as usize, self.h as usize);
        let plane_b = gray_at(other, self.w, self.h);
        let mean_b = blur_plane(&plane_b, wu, hu);
        let squares_b: Vec<f64> = plane_b.iter().map(|v| v * v).collect();
        let products: Vec<f64> = self
            .plane
            .iter()
            .zip(&plane_b)
            .map(|(a, b)| a * b)
            .collect();
        let mean_sq_b = blur_plane(&squares_b, wu, hu);
        let mean_ab = blur_plane(&products, wu, hu);

        let mut total = 0.0;
        for i in 0..plane_b.len() {
            let (ma, mb) = (self.mean[i], mean_b[i]);
            // Rounding can push a constant patch a hair below zero.
            let va = (self.mean_sq[i] - ma * ma).max(0.0);
            let vb = (mean_sq_b[i] - mb * mb).max(0.0);
            let c = mean_ab[i] - ma * mb;
            let numerator = (2.0 * ma * mb + C1) * (2.0 * c + C2);
            let denominator = (ma * ma + mb * mb + C1) * (va + vb + C2);
            total += numerator / denominator;
        }
        (total / plane_b.len() as f64).clamp(0.0, 1.0)
    }
}

/// Structural similarity of two RGB images in `[0, 1]`; 1 means identical. `None` only when one
/// of the images is empty. Both are compared at the smaller image's dimensions.
///
/// One-shot form for tests; production code prepares the encoder input once with [`Prepared`]
/// and calls [`Prepared::compare`] for each candidate encode.
#[cfg(test)]
pub fn ssim(a: &RgbImage, b: &RgbImage) -> Option<f64> {
    if a.width() == 0 || a.height() == 0 || b.width() == 0 || b.height() == 0 {
        return None;
    }
    let (aw, ah, bw, bh) = (a.width(), a.height(), b.width(), b.height());
    let (w, h) = if u64::from(bw) * u64::from(bh) < u64::from(aw) * u64::from(ah) {
        (bw, bh)
    } else {
        (aw, ah)
    };
    let (w, h) = cap_size(w, h);
    Prepared::from_size(View::full(a), w, h).compare(b)
}

/// Working size for an image: long edge capped at `MAX_SIDE`, aspect kept (integer division,
/// never zero).
fn cap_size(w: u32, h: u32) -> (u32, u32) {
    let long = w.max(h);
    if long > MAX_SIDE {
        (
            ((u64::from(w) * u64::from(MAX_SIDE) / u64::from(long)) as u32).max(1),
            ((u64::from(h) * u64::from(MAX_SIDE) / u64::from(long)) as u32).max(1),
        )
    } else {
        (w, h)
    }
}

/// Rec. 709 luma, one float per pixel.
fn gray_plane(img: View<'_>) -> Vec<f64> {
    (0..img.height)
        .flat_map(|y| img.row(y).as_chunks::<3>().0.iter().map(|p| luma(*p)))
        .collect()
}

fn luma(p: [u8; 3]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

/// Luma of one source row, one float per pixel.
fn gray_row(img: View<'_>, y: u32) -> Vec<f64> {
    img.row(y)
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| luma(*c))
        .collect()
}

/// The luma plane of `img` resampled to `w × h` with Lanczos-3 (no-op when already that size).
fn gray_at(img: View<'_>, w: u32, h: u32) -> Vec<f64> {
    if img.width == w && img.height == h {
        return gray_plane(img);
    }
    resample_gray(img, w as usize, h as usize)
}

/// Separable Lanczos-3 resample of the luma plane to `dw × dh`: vertical pass first, then
/// horizontal. Source rows are turned into luma only while the vertical window still needs
/// them, so a 12 MP photo never materialises a full-resolution float plane (that alone would be
/// ~100 MB); the rows in flight are a few dozen at most.
fn resample_gray(img: View<'_>, dw: usize, dh: usize) -> Vec<f64> {
    let (sw, sh) = (img.width as usize, img.height as usize);
    let x_taps = lanczos_taps(sw, dw);
    let y_taps = lanczos_taps(sh, dh);

    let mut tmp = vec![0.0; dh * sw];
    // Luma rows currently held: `rows[0]` is source row `base`.
    let mut base = 0usize;
    let mut rows: Vec<Vec<f64>> = Vec::new();
    for (y, taps) in y_taps.iter().enumerate() {
        let first = taps.start;
        let last = taps.start + taps.weights.len(); // exclusive
        // Tap windows only move forward (their start is non-decreasing), so rows before `first`
        // will never be asked for again.
        if first < base {
            rows.clear();
            base = first;
        } else if first > base {
            rows.drain(..first - base);
            base = first;
        }
        while base + rows.len() < last {
            let row = base + rows.len();
            rows.push(gray_row(img, row as u32));
        }
        let out = &mut tmp[y * sw..(y + 1) * sw];
        for (k, &weight) in taps.weights.iter().enumerate() {
            let row = &rows[taps.start + k - base];
            for (o, v) in out.iter_mut().zip(row) {
                *o += weight * v;
            }
        }
    }

    let mut dst = vec![0.0; dh * dw];
    for y in 0..dh {
        let row = &tmp[y * sw..(y + 1) * sw];
        let out = &mut dst[y * dw..(y + 1) * dw];
        for (x, taps) in x_taps.iter().enumerate() {
            let mut acc = 0.0;
            for (k, &weight) in taps.weights.iter().enumerate() {
                acc += weight * row[taps.start + k];
            }
            out[x] = acc;
        }
    }
    dst
}

/// Source indices and normalized weights for one output position.
struct Taps {
    start: usize,
    weights: Vec<f64>,
}

/// Lanczos-3 resampling weights from `src_len` samples to `dst_len` samples, following the same
/// anti-aliased scheme as `image::imageops::resize`: the kernel is widened by the scale factor
/// when shrinking, taps outside the image are dropped and the remaining weights renormalized.
fn lanczos_taps(src_len: usize, dst_len: usize) -> Vec<Taps> {
    const SUPPORT: f64 = 3.0;
    let ratio = src_len as f64 / dst_len as f64;
    let scale = ratio.max(1.0);
    let support = SUPPORT * scale;
    let mut all = Vec::with_capacity(dst_len);
    for out in 0..dst_len {
        let center = (out as f64 + 0.5) * ratio;
        let left = ((center - support).floor() as i64).clamp(0, src_len as i64 - 1) as usize;
        let right =
            ((center + support).ceil() as i64).clamp(left as i64 + 1, src_len as i64) as usize;
        let center = center - 0.5;
        let mut weights: Vec<f64> = (left..right)
            .map(|i| lanczos3((i as f64 - center) / scale))
            .collect();
        let sum: f64 = weights.iter().sum();
        for weight in &mut weights {
            *weight /= sum;
        }
        all.push(Taps {
            start: left,
            weights,
        });
    }
    all
}

fn lanczos3(x: f64) -> f64 {
    fn sinc(t: f64) -> f64 {
        if t == 0.0 {
            1.0
        } else {
            let a = t * std::f64::consts::PI;
            a.sin() / a
        }
    }
    if x.abs() < 3.0 {
        sinc(x) * sinc(x / 3.0)
    } else {
        0.0
    }
}

/// Separable Lanczos-3 resample of a single-channel plane: vertical pass first, then horizontal.
/// Reference form for tests; production code streams luma rows instead (see [`resample_gray`]).
#[cfg(test)]
fn resample_lanczos(src: &[f64], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f64> {
    let x_taps = lanczos_taps(sw, dw);
    let y_taps = lanczos_taps(sh, dh);

    let mut tmp = vec![0.0; dh * sw];
    for (y, taps) in y_taps.iter().enumerate() {
        let out = &mut tmp[y * sw..(y + 1) * sw];
        for (k, &weight) in taps.weights.iter().enumerate() {
            let row = &src[(taps.start + k) * sw..(taps.start + k + 1) * sw];
            for (o, v) in out.iter_mut().zip(row) {
                *o += weight * v;
            }
        }
    }

    let mut dst = vec![0.0; dh * dw];
    for y in 0..dh {
        let row = &tmp[y * sw..(y + 1) * sw];
        let out = &mut dst[y * dw..(y + 1) * dw];
        for (x, taps) in x_taps.iter().enumerate() {
            let mut acc = 0.0;
            for (k, &weight) in taps.weights.iter().enumerate() {
                acc += weight * row[taps.start + k];
            }
            out[x] = acc;
        }
    }
    dst
}

/// The normalized 1-D Gaussian half of the 11×11 window.
fn weights() -> &'static [f64; TAPS] {
    static WEIGHTS: OnceLock<[f64; TAPS]> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        let mut weights = [0.0; TAPS];
        let mut sum = 0.0;
        for (i, weight) in weights.iter_mut().enumerate() {
            let x = (i as i32 - RADIUS) as f64;
            *weight = (-(x * x) / (2.0 * SIGMA * SIGMA)).exp();
            sum += *weight;
        }
        for weight in weights.iter_mut() {
            *weight /= sum;
        }
        weights
    })
}

/// Applies the Gaussian separably: one horizontal pass, one vertical. The weights are symmetric
/// around the center tap, so each pass pairs tap `k` with tap `10 - k`.
fn blur_plane(src: &[f64], w: usize, h: usize) -> Vec<f64> {
    let weights = weights();
    let mut tmp = vec![0.0; src.len()];
    let mut dst = vec![0.0; src.len()];
    // Mirrored tap indices per position; only border pixels actually wrap around.
    let x_taps: Vec<[usize; TAPS]> = (0..w).map(|x| tap_indices(x, w)).collect();
    let y_taps: Vec<[usize; TAPS]> = (0..h).map(|y| tap_indices(y, h)).collect();
    let center = RADIUS as usize;

    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut tmp[y * w..(y + 1) * w];
        for (x, o) in out.iter_mut().enumerate() {
            let taps = &x_taps[x];
            let mut acc = weights[center] * row[taps[center]];
            for k in 0..center {
                acc += weights[k] * (row[taps[k]] + row[taps[TAPS - 1 - k]]);
            }
            *o = acc;
        }
    }
    for y in 0..h {
        let out = &mut dst[y * w..(y + 1) * w];
        let taps = &y_taps[y];
        let mid_row = &tmp[taps[center] * w..(taps[center] + 1) * w];
        for (o, v) in out.iter_mut().zip(mid_row) {
            *o = weights[center] * v;
        }
        for k in 0..center {
            let up = &tmp[taps[k] * w..(taps[k] + 1) * w];
            let down = &tmp[taps[TAPS - 1 - k] * w..(taps[TAPS - 1 - k] + 1) * w];
            let weight = weights[k];
            for i in 0..w {
                out[i] += weight * (up[i] + down[i]);
            }
        }
    }
    dst
}

fn tap_indices(pos: usize, n: usize) -> [usize; TAPS] {
    let mut taps = [0usize; TAPS];
    for (k, tap) in taps.iter_mut().enumerate() {
        *tap = mirror_index(pos as i32 + k as i32 - RADIUS, n);
    }
    taps
}

/// Maps an out-of-range index back into `[0, n)` by mirroring the edge without repeating it:
/// -1 → 0, n → n-1, -2 → 1, n+1 → n-2.
fn mirror_index(mut i: i32, n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let n = n as i32;
    while i < 0 || i >= n {
        if i < 0 {
            i = -i - 1;
        } else {
            i = 2 * n - 1 - i;
        }
    }
    i as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    use image::imageops::FilterType;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb(f(x, y));
        }
        img
    }

    /// Smooth gradient with a little deterministic texture, so patches are not constant.
    fn textured(w: u32, h: u32) -> RgbImage {
        image(w, h, |x, y| {
            let r = (x * 255 / w.max(1)) as u8;
            let g = (y * 255 / h.max(1)) as u8;
            let b = (((x * 7 + y * 13) % 64) * 4) as u8;
            [r, g, b]
        })
    }

    #[test]
    fn identical_images_score_one() {
        let img = textured(96, 64);
        let score = ssim(&img, &img).unwrap();
        assert!((score - 1.0).abs() < 1e-9, "score {score}");
    }

    #[test]
    fn score_drops_with_distortion_and_stays_in_range() {
        let img = textured(96, 64);
        let slight = image(96, 64, |x, y| {
            let [r, g, b] = img.get_pixel(x, y).0;
            [r.saturating_add(4), g, b]
        });
        let inverted = image(96, 64, |x, y| {
            let [r, g, b] = img.get_pixel(x, y).0;
            [255 - r, 255 - g, 255 - b]
        });
        let a = ssim(&img, &slight).unwrap();
        let b = ssim(&img, &inverted).unwrap();
        assert!(a > 0.9 && a < 1.0, "slight distortion scored {a}");
        assert!(b < 0.2, "inverted scored {b}");
        assert!((0.0..=1.0).contains(&b));
        // Symmetric.
        assert_eq!(ssim(&img, &slight), ssim(&slight, &img));
    }

    #[test]
    fn prepared_compare_matches_ssim() {
        let a = textured(160, 120);
        let b = image(160, 120, |x, y| {
            let [r, g, bl] = a.get_pixel(x, y).0;
            [r.saturating_add(6), g.saturating_sub(3), bl]
        });
        let prepared = Prepared::new(&a).unwrap();
        let direct = ssim(&a, &b).unwrap();
        let via_prepared = prepared.compare(&b).unwrap();
        assert!(
            (direct - via_prepared).abs() < 1e-12,
            "{direct} vs {via_prepared}"
        );
    }

    #[test]
    fn large_images_are_compared_at_the_capped_size() {
        let big = textured(1600, 1200);
        let prepared = Prepared::new(&big).unwrap();
        assert_eq!((prepared.w, prepared.h), (1024, 768));
        let same_scaled = image::imageops::resize(&big, 1600, 1200, FilterType::Lanczos3);
        let score = ssim(&big, &same_scaled).unwrap();
        assert!((score - 1.0).abs() < 1e-9, "score {score}");
    }

    #[test]
    fn streamed_luma_resample_matches_the_full_plane_reference() {
        // Downscale and upscale, so both branches of the tap weights are exercised.
        for (sw, sh, dw, dh) in [
            (200u32, 150, 100, 75),
            (64, 48, 96, 72),
            (1600, 1200, 1024, 768),
        ] {
            let img = textured(sw, sh);
            let streamed = gray_at(View::full(&img), dw, dh);
            let reference = resample_lanczos(
                &gray_plane(View::full(&img)),
                sw as usize,
                sh as usize,
                dw as usize,
                dh as usize,
            );
            assert_eq!(streamed.len(), reference.len());
            let worst = streamed
                .iter()
                .zip(&reference)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert!(worst < 1e-9, "{sw}x{sh} -> {dw}x{dh}: max diff {worst}");
        }
    }

    #[test]
    fn region_views_match_explicit_crops_including_capped_and_narrow_images() {
        for (cw, ch, x, y, w, h) in [
            (200, 150, 50, 20, 80, 60),
            (1500, 160, 75, 10, 1300, 120),
            (37, 79, 3, 4, 1, 63),
        ] {
            let a = textured(cw, ch);
            let mut b = a.clone();
            for cy in y..y + h {
                for cx in x..x + w {
                    let pixel = b.get_pixel_mut(cx, cy);
                    pixel.0[1] = pixel.0[1].saturating_add(7);
                }
            }
            let crop_a = image::imageops::crop_imm(&a, x, y, w, h).to_image();
            let crop_b = image::imageops::crop_imm(&b, x, y, w, h).to_image();
            let expected = Prepared::new(&crop_a).unwrap().compare(&crop_b).unwrap();
            let prepared = Prepared::new_region(&a, x, y, w, h).unwrap();
            let actual = prepared.compare_region(&b, x, y, w, h).unwrap();
            assert!(
                (actual - expected).abs() < 1e-12,
                "{w}x{h}: {actual} vs {expected}"
            );
        }
    }

    #[test]
    fn uniform_background_cannot_inflate_content_region_score() {
        let content = textured(64, 48);
        let mut a = RgbImage::from_pixel(256, 192, Rgb([238, 242, 255]));
        let mut b = a.clone();
        for y in 0..48 {
            for x in 0..64 {
                let pixel = content.get_pixel(x, y);
                a.put_pixel(x + 96, y + 72, *pixel);
                b.put_pixel(x + 96, y + 72, Rgb(pixel.0.map(|v| 255 - v)));
            }
        }
        let region = Prepared::new_region(&a, 96, 72, 64, 48)
            .unwrap()
            .compare_region(&b, 96, 72, 64, 48)
            .unwrap();
        let whole = Prepared::new(&a).unwrap().compare(&b).unwrap();
        assert!(whole > region + 0.2, "whole {whole}, content {region}");
        let distorted = image::imageops::crop_imm(&b, 96, 72, 64, 48).to_image();
        let direct = Prepared::new(&content)
            .unwrap()
            .compare(&distorted)
            .unwrap();
        assert!((region - direct).abs() < 1e-12);
    }

    #[test]
    fn empty_overflowing_or_out_of_bounds_regions_have_no_score() {
        let img = textured(32, 24);
        let prepared = Prepared::new(&img).unwrap();
        for (x, y, w, h) in [
            (0, 0, 0, 1),
            (0, 0, 1, 0),
            (32, 0, 1, 1),
            (0, 24, 1, 1),
            (30, 20, 3, 4),
            (u32::MAX, 0, 1, 1),
            (0, u32::MAX, 1, 1),
        ] {
            assert!(Prepared::new_region(&img, x, y, w, h).is_none());
            assert!(prepared.compare_region(&img, x, y, w, h).is_none());
        }
    }

    #[test]
    fn empty_image_has_no_score() {
        assert_eq!(ssim(&RgbImage::new(0, 0), &RgbImage::new(4, 4)), None);
        assert!(Prepared::new(&RgbImage::new(0, 0)).is_none());
        assert!(
            Prepared::new(&RgbImage::new(4, 4))
                .unwrap()
                .compare(&RgbImage::new(0, 4))
                .is_none()
        );
    }

    #[test]
    fn mirror_index_maps_edges_without_repeating_them() {
        assert_eq!(mirror_index(0, 5), 0);
        assert_eq!(mirror_index(-1, 5), 0);
        assert_eq!(mirror_index(-2, 5), 1);
        assert_eq!(mirror_index(5, 5), 4);
        assert_eq!(mirror_index(6, 5), 3);
        assert_eq!(mirror_index(3, 1), 0);
    }

    #[test]
    fn gaussian_weights_are_normalized_and_symmetric() {
        let w = weights();
        let sum: f64 = w.iter().sum();
        assert!((sum - 1.0).abs() < 1e-12);
        for i in 0..TAPS {
            assert!((w[i] - w[TAPS - 1 - i]).abs() < 1e-15);
        }
        assert!(w[5] > w[4] && w[4] > w[0]);
    }
}
