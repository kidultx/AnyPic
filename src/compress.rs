//! Core compression: decode JPEG / PNG, optional Lanczos downscale, re-encode at an
//! automatically chosen JPEG quality (or to fit a target size), and keep the original when
//! re-encoding did not make the file smaller.
//!
//! Everything here is pure Rust: `image` (with `default-features = false`, features `jpeg` +
//! `png`, which pulls in the pure-Rust zune-jpeg and png/flate2/miniz_oxide codecs) for decoding,
//! resizing and PNG encoding, and `jpeg-encoder` for JPEG encoding. UI-independent, so it can be
//! unit tested on its own.

use std::fmt;
use std::fs;
use std::path::Path;

use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, RgbImage};

use crate::{frame, ssim};

/// Lowest JPEG quality the auto-quality and target-size searches may go down to.
pub const MIN_QUALITY: u8 = 30;
/// Highest JPEG quality the auto-quality search may pick.
pub const MAX_QUALITY: u8 = 92;
/// Auto quality keeps SSIM(encoder input, decoded output) at or above this ("几乎无差别").
pub const TARGET_SSIM: f64 = 0.98;

/// What the user picked for the output format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    /// JPEG stays JPEG, PNG stays PNG.
    Auto,
    /// JPEG, except that images with transparency are written as PNG instead.
    Jpg,
    /// Lossless PNG re-encode (JPEG quality does not apply).
    Png,
    /// Shown as disabled in the UI; `compress_bytes` returns an error for it.
    Webp,
}

/// Compression settings for one batch. There is no quality knob: JPEG quality is chosen per
/// image (see [`compress_bytes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub format: OutputFormat,
    /// Downscale so the longer edge is at most this many pixels (never upscales).
    pub resize_long_edge: Option<u32>,
    /// Upper bound in bytes (JPEG only; PNG is lossless and can only report a miss).
    pub target_bytes: Option<u64>,
    /// Active pixel editing; `None` preserves the compression-only contracts.
    pub frame: Option<frame::Options>,
}

/// Output codec of a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Jpeg,
    Png,
}

impl Codec {
    /// File extension for exported files.
    pub fn extension(self) -> &'static str {
        match self {
            Codec::Jpeg => "jpg",
            Codec::Png => "png",
        }
    }
}

/// The input formats AnyPic understands, identified by file content (magic bytes), not extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Jpeg,
    Png,
}

impl InputKind {
    fn codec(self) -> Codec {
        match self {
            InputKind::Jpeg => Codec::Jpeg,
            InputKind::Png => Codec::Png,
        }
    }

    fn image_format(self) -> ImageFormat {
        match self {
            InputKind::Jpeg => ImageFormat::Jpeg,
            InputKind::Png => ImageFormat::Png,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompressError {
    Io(String),
    /// Content is neither JPEG nor PNG.
    NotJpegOrPng,
    /// APNG (animated PNG): refused rather than silently keeping only the first frame.
    Apng,
    /// WebP is out of scope (M2 handles JPEG / PNG only).
    WebpNotSupported,
    Decode(String),
    Encode(String),
}

impl fmt::Display for CompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompressError::Io(e) => write!(f, "读取失败：{e}"),
            CompressError::NotJpegOrPng => write!(f, "不是 JPEG / PNG（只支持这两种）"),
            CompressError::Apng => write!(f, "APNG 动图暂不支持"),
            CompressError::WebpNotSupported => write!(f, "WebP 暂不支持（只做 JPEG / PNG）"),
            CompressError::Decode(e) => write!(f, "解码失败：{e}"),
            CompressError::Encode(e) => write!(f, "编码失败：{e}"),
        }
    }
}

impl std::error::Error for CompressError {}

/// Result of compressing one image (or keeping its original bytes).
#[derive(Debug, Clone)]
pub struct Output {
    /// Bytes to export: either the re-encoded file or the untouched original.
    pub bytes: Vec<u8>,
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// Effective JPEG quality: the auto-selected one, or lower when the target-size search had to
    /// shrink further; `None` for PNG or a kept original.
    pub quality: Option<u8>,
    /// Quality the auto-quality search picked on its own. Equal to `quality` unless a target
    /// size forced it down; `None` for PNG or a kept original.
    pub auto_quality: Option<u8>,
    /// SSIM between encoder input and decoded JPEG (content region only for a framed result).
    /// `None` for PNG or a kept original. Auto quality searches for [`TARGET_SSIM`]; the quality
    /// ceiling or a binding byte target can still leave the measured score below it.
    pub ssim: Option<f64>,
    /// Re-encoding was not smaller, so `bytes` is the original file. UI marks 「未压小」.
    pub kept_original: bool,
    /// A target size was set, but the result is still larger than it.
    pub target_missed: bool,
    /// JPG was requested, but the source has transparency, so PNG was produced instead.
    pub alpha_to_png: bool,
    /// Content pixels were downscaled (with framing, the cap applies to the final canvas).
    pub resized: bool,
    /// A real card was rendered; its result is kept even when larger than the source.
    pub frame_applied: bool,
}

/// Reads the file and compresses it. Thin wrapper over [`compress_bytes`].
pub fn compress_file(path: &Path, settings: &Settings) -> Result<Output, CompressError> {
    let original = fs::read(path).map_err(|e| CompressError::Io(e.to_string()))?;
    compress_bytes(&original, settings)
}

/// Compresses one encoded image held in memory.
///
/// JPEG quality is picked per image: the lowest quality in `[MIN_QUALITY, MAX_QUALITY]` whose
/// output still measures SSIM >= [`TARGET_SSIM`] against the encoder input. When a target size is
/// set it acts as an upper bound only: if the auto-quality result is already within it, nothing
/// changes; otherwise the quality is lowered to the highest one that fits.
pub fn compress_bytes(original: &[u8], settings: &Settings) -> Result<Output, CompressError> {
    let kind = sniff(original).ok_or(CompressError::NotJpegOrPng)?;
    if kind == InputKind::Png && is_apng(original) {
        return Err(CompressError::Apng);
    }
    if settings.format == OutputFormat::Webp {
        return Err(CompressError::WebpNotSupported);
    }

    let decoded = image::load_from_memory_with_format(original, kind.image_format())
        .map_err(|e| CompressError::Decode(e.to_string()))?;

    let (source_width, source_height) = (decoded.width(), decoded.height());

    let alpha = has_transparency(&decoded);
    let codec = match settings.format {
        OutputFormat::Auto => kind.codec(),
        OutputFormat::Png => Codec::Png,
        OutputFormat::Jpg if alpha => Codec::Png,
        OutputFormat::Jpg => Codec::Jpeg,
        OutputFormat::Webp => unreachable!("rejected above"),
    };
    let alpha_to_png = settings.format == OutputFormat::Jpg && alpha;

    // Editing is deliberately separate: resize fits the whole card and the original-byte
    // fallback below must not erase a requested frame. Compression-only behavior is unchanged.
    let (decoded, resized, content_rect) = if let Some(options) = settings.frame {
        let framed = frame::apply(decoded, options, settings.resize_long_edge)
            .map_err(|error| CompressError::Encode(format!("美化失败：{error}")))?;
        (framed.image, framed.resized, Some(framed.content_rect))
    } else {
        let longest = decoded.width().max(decoded.height());
        let (decoded, resized) = match settings.resize_long_edge {
            Some(edge) if edge >= 1 && longest > edge => {
                let (nw, nh) = scaled_dims(decoded.width(), decoded.height(), edge);
                (decoded.resize_exact(nw, nh, FilterType::Lanczos3), true)
            }
            _ => (decoded, false),
        };
        (decoded, resized, None)
    };
    let (width, height) = (decoded.width(), decoded.height());

    let (bytes, auto_quality, quality, ssim, target_missed) = match codec {
        Codec::Jpeg => {
            let picked = encode_jpeg_auto(&decoded, settings.target_bytes, content_rect)?;
            (
                picked.bytes,
                Some(picked.auto_quality),
                Some(picked.quality),
                Some(picked.ssim),
                picked.target_missed,
            )
        }
        Codec::Png => {
            let bytes = encode_png(&decoded)?;
            let missed = settings
                .target_bytes
                .is_some_and(|t| bytes.len() as u64 > t);
            (bytes, None, None, None, missed)
        }
    };

    // Compression-only keeps the untouched original if it is smaller. Active card editing may
    // legitimately grow the file and must never silently discard the requested effect.
    if content_rect.is_none() && bytes.len() >= original.len() {
        let target_missed = settings
            .target_bytes
            .is_some_and(|t| original.len() as u64 > t);
        return Ok(Output {
            bytes: original.to_vec(),
            codec: kind.codec(),
            width: source_width,
            height: source_height,
            quality: None,
            auto_quality: None,
            ssim: None,
            kept_original: true,
            target_missed,
            alpha_to_png: false,
            resized: false,
            frame_applied: false,
        });
    }

    Ok(Output {
        bytes,
        codec,
        width,
        height,
        quality,
        auto_quality,
        ssim,
        kept_original: false,
        target_missed,
        alpha_to_png,
        resized,
        frame_applied: content_rect.is_some(),
    })
}

/// A JPEG encoding chosen by [`encode_jpeg_auto`].
struct JpegResult {
    bytes: Vec<u8>,
    /// Quality actually used (auto, or lower when the target size forced it).
    quality: u8,
    /// Quality the auto-quality search picked before any target-size cap.
    auto_quality: u8,
    /// SSIM of `bytes` against the encoder input.
    ssim: f64,
    /// A target size was set and even the floor quality did not fit.
    target_missed: bool,
}

/// Encodes `img` as JPEG at an automatically chosen quality and applies the target-size cap.
///
/// Auto quality: the lowest quality in `[MIN_QUALITY, MAX_QUALITY]` whose output still measures
/// SSIM(encoder input, decoded output) >= [`TARGET_SSIM`]. SSIM falls roughly monotonically with
/// quality, so binary search: if Q30 already passes, use 30; if Q92 still fails, use 92.
///
/// Target size is an upper bound only, not a compression-degree knob: the auto-quality result is
/// used whenever it fits. Only when it exceeds the cap does a second, SSIM-independent binary
/// search look for the highest quality in `[MIN_QUALITY, auto]` that fits. If even Q30 does not
/// fit, the Q30 result is returned with `target_missed = true`.
fn encode_jpeg_auto(
    img: &DynamicImage,
    target_bytes: Option<u64>,
    content_rect: Option<frame::Rect>,
) -> Result<JpegResult, CompressError> {
    // Borrow the RGB pixels when the decoded image already is RGB8 (JPEG and opaque PNG always
    // are); converting would clone the whole bitmap, which matters for 6+ MP photos.
    let converted;
    let rgb: &RgbImage = match img.as_rgb8() {
        Some(rgb) => rgb,
        None => {
            converted = img.to_rgb8();
            &converted
        }
    };
    let prepared = match content_rect {
        Some(rect) => ssim::Prepared::new_region(rgb, rect.x, rect.y, rect.width, rect.height),
        None => ssim::Prepared::new(rgb),
    }
    .ok_or_else(|| CompressError::Encode("图像为空或内容区域无效，无法计算 SSIM".to_owned()))?;
    let (bytes, auto_quality, auto_score) = auto_quality(rgb, &prepared, content_rect)?;
    let picked = |bytes, quality, ssim, target_missed| JpegResult {
        bytes,
        quality,
        auto_quality,
        ssim,
        target_missed,
    };
    let Some(target) = target_bytes else {
        return Ok(picked(bytes, auto_quality, auto_score, false));
    };
    if bytes.len() as u64 <= target {
        return Ok(picked(bytes, auto_quality, auto_score, false));
    }
    if auto_quality == MIN_QUALITY {
        // Already at the floor and still over the cap.
        return Ok(picked(bytes, auto_quality, auto_score, true));
    }

    // The cap binds: find the highest quality in [MIN_QUALITY, auto_quality] whose output fits.
    let (mut lo, mut hi) = (MIN_QUALITY, auto_quality);
    let mut lo_bytes = encode_jpeg(rgb, MIN_QUALITY)?;
    if lo_bytes.len() as u64 > target {
        let score = ssim_of(&prepared, &lo_bytes, content_rect)?;
        return Ok(picked(lo_bytes, MIN_QUALITY, score, true));
    }
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let candidate = encode_jpeg(rgb, mid)?;
        if candidate.len() as u64 <= target {
            lo = mid;
            lo_bytes = candidate;
        } else {
            hi = mid;
        }
    }
    let score = ssim_of(&prepared, &lo_bytes, content_rect)?;
    Ok(picked(lo_bytes, lo, score, false))
}

/// Lowest quality in `[MIN_QUALITY, MAX_QUALITY]` whose output keeps SSIM(input, decoded) at or
/// above [`TARGET_SSIM`]. Returns the encoded bytes, that quality and the measured SSIM.
///
/// SSIM falls roughly monotonically with quality, so binary search: if Q30 already passes, use
/// 30 (one probe); if Q92 still fails, use 92; otherwise narrow `[lo, hi]` until `hi` is the
/// lowest passing quality (at most 6 further probes).
fn auto_quality(
    rgb: &RgbImage,
    prepared: &ssim::Prepared,
    content_rect: Option<frame::Rect>,
) -> Result<(Vec<u8>, u8, f64), CompressError> {
    let probe = |q: u8| -> Result<(Vec<u8>, f64), CompressError> {
        let bytes = encode_jpeg(rgb, q)?;
        let score = ssim_of(prepared, &bytes, content_rect)?;
        Ok((bytes, score))
    };

    let (lowest_bytes, lowest_score) = probe(MIN_QUALITY)?;
    if lowest_score >= TARGET_SSIM {
        return Ok((lowest_bytes, MIN_QUALITY, lowest_score));
    }
    let (mut best_bytes, mut best_score) = probe(MAX_QUALITY)?;
    if best_score < TARGET_SSIM {
        return Ok((best_bytes, MAX_QUALITY, best_score));
    }

    // Invariant: `lo` is below the threshold, `hi` passes, and `best_bytes` is the encoding at
    // `hi`. Narrow until the two neighbours meet: `hi` is then the lowest passing quality.
    let (mut lo, mut hi) = (MIN_QUALITY, MAX_QUALITY);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let (bytes, score) = probe(mid)?;
        if score >= TARGET_SSIM {
            hi = mid;
            best_bytes = bytes;
            best_score = score;
        } else {
            lo = mid;
        }
    }
    Ok((best_bytes, hi, best_score))
}

/// SSIM between the pixels handed to the encoder and the decoded JPEG output.
fn ssim_of(
    prepared: &ssim::Prepared,
    jpeg: &[u8],
    content_rect: Option<frame::Rect>,
) -> Result<f64, CompressError> {
    let decoded = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)
        .map_err(|e| CompressError::Decode(e.to_string()))?;
    // JPEG decodes to RGB8 already; avoid `to_rgb8()`'s full-buffer clone when we can.
    let converted;
    let rgb: &RgbImage = match decoded.as_rgb8() {
        Some(rgb) => rgb,
        None => {
            converted = decoded.to_rgb8();
            &converted
        }
    };
    match content_rect {
        Some(rect) => prepared.compare_region(rgb, rect.x, rect.y, rect.width, rect.height),
        None => prepared.compare(rgb),
    }
    .ok_or_else(|| CompressError::Encode("图像为空或内容区域无效，无法计算 SSIM".to_owned()))
}

/// JPEG encode with optimized Huffman tables and 4:2:0 chroma subsampling — the usual trade-off
/// for photos, and what libjpeg's own default does. (`image`'s built-in encoder writes 4:4:4
/// baseline tables and comes out ~20–40 % larger for the same quality setting.)
fn encode_jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>, CompressError> {
    let (Ok(width), Ok(height)) = (u16::try_from(rgb.width()), u16::try_from(rgb.height())) else {
        return Err(CompressError::Encode("图像边长超过 65535 像素".to_owned()));
    };
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder.set_optimized_huffman_tables(true);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
    encoder
        .encode(rgb.as_raw(), width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| CompressError::Encode(e.to_string()))?;
    Ok(out)
}

/// Lossless PNG re-encode. The best PNG row filter varies a lot per image (a screenshot may be
/// smallest with Up, a photo with None), so encode with each candidate filter at best compression
/// and keep the smallest result. Images over 4 MP only try three filters to bound the time spent
/// (each attempt runs the full DEFLATE pass).
fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, CompressError> {
    let (raw, color) = if img.color().has_alpha() {
        (img.to_rgba8().into_raw(), ExtendedColorType::Rgba8)
    } else {
        (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
    };
    let (width, height) = (img.width(), img.height());
    let filters: &[PngFilter] = if u64::from(width) * u64::from(height) <= 4_000_000 {
        &[
            PngFilter::NoFilter,
            PngFilter::Sub,
            PngFilter::Up,
            PngFilter::Avg,
            PngFilter::Paeth,
            PngFilter::Adaptive,
        ]
    } else {
        &[PngFilter::NoFilter, PngFilter::Sub, PngFilter::Adaptive]
    };
    let mut best: Option<Vec<u8>> = None;
    for filter in filters {
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, *filter)
            .write_image(&raw, width, height, color)
            .map_err(|e| CompressError::Encode(e.to_string()))?;
        if best.as_ref().is_none_or(|b| out.len() < b.len()) {
            best = Some(out);
        }
    }
    Ok(best.expect("at least one filter"))
}

/// Dimensions after scaling so the longer edge becomes exactly `edge`, aspect ratio kept.
pub fn scaled_dims(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let (w, h) = (width as f64, height as f64);
    if width >= height {
        let nh = (h * edge as f64 / w).round().max(1.0) as u32;
        (edge.max(1), nh.min(height.max(1)))
    } else {
        let nw = (w * edge as f64 / h).round().max(1.0) as u32;
        (nw.min(width.max(1)), edge.max(1))
    }
}

/// True when any pixel is not fully opaque. Images without an alpha channel are opaque.
pub fn has_transparency(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    img.to_rgba8().pixels().any(|p| p.0[3] < 255)
}

/// Identifies JPEG / PNG by magic bytes, ignoring the file extension.
pub fn sniff(bytes: &[u8]) -> Option<InputKind> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some(InputKind::Jpeg)
    } else if bytes.starts_with(&PNG_SIGNATURE) {
        Some(InputKind::Png)
    } else {
        None
    }
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// True for an APNG (PNG with an `acTL` chunk before the first `IDAT`). The `image` crate would
/// silently decode only the first frame, so AnyPic refuses these instead.
pub fn is_apng(bytes: &[u8]) -> bool {
    if !bytes.starts_with(&PNG_SIGNATURE) {
        return false;
    }
    let mut offset = PNG_SIGNATURE.len();
    while offset + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        match &bytes[offset + 4..offset + 8] {
            b"acTL" => return true,
            b"IDAT" | b"IEND" => return false,
            _ => {}
        }
        // Each chunk is 4 (length) + 4 (type) + len (data) + 4 (CRC).
        match offset.checked_add(12).and_then(|n| n.checked_add(len)) {
            Some(next) if next > offset => offset = next,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(format: OutputFormat) -> Settings {
        Settings {
            format,
            resize_long_edge: None,
            target_bytes: None,
            frame: None,
        }
    }

    /// Smooth gradient plus deterministic noise: compresses well in JPEG, and the size clearly
    /// tracks the quality setting.
    fn synthetic_photo(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbImage::new(w, h);
        let mut state: u32 = 0x1234_5678;
        for (x, y, px) in img.enumerate_pixels_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let n = (state & 0x1F) as i32 - 16;
            let r = (x as i32 * 255 / w.max(1) as i32 + n).clamp(0, 255) as u8;
            let g = (y as i32 * 255 / h.max(1) as i32 + n).clamp(0, 255) as u8;
            let b = ((x + y) as i32 * 255 / (w + h).max(1) as i32 + n * 2).clamp(0, 255) as u8;
            *px = image::Rgb([r, g, b]);
        }
        DynamicImage::ImageRgb8(img)
    }

    /// Smooth sine scene plus deterministic noise of amplitude `amp` (0..=amp added to each
    /// channel). amp = 1: SSIM crosses 0.98 in the middle of the quality range (auto lands near
    /// Q44); amp = 2: even Q92 stays just under 0.98, so auto has to cap at 92.
    fn sine_noise(w: u32, h: u32, amp: u32) -> DynamicImage {
        let mut img = RgbImage::new(w, h);
        let mut state: u32 = 0x1234_5678;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        let span = 2 * amp + 1;
        for (x, y, px) in img.enumerate_pixels_mut() {
            let n = (next() % span) as i32 - amp as i32;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let r = (127.0 + 100.0 * (fx * std::f32::consts::TAU + 1.0).sin() + n as f32)
                .clamp(0.0, 255.0) as u8;
            let g = (127.0 + 90.0 * (fy * std::f32::consts::TAU + 0.5).sin() + n as f32)
                .clamp(0.0, 255.0) as u8;
            let b = (127.0 + 80.0 * ((fx + fy) * std::f32::consts::TAU).sin() + n as f32)
                .clamp(0.0, 255.0) as u8;
            *px = image::Rgb([r, g, b]);
        }
        DynamicImage::ImageRgb8(img)
    }

    /// 2×2 block checkerboard: JPEG keeps it almost intact even at Q30 (SSIM ≈ 0.99).
    fn block_pattern(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let v = if (x / 2 + y / 2) % 2 == 0 { 20 } else { 235 };
            *px = image::Rgb([v, v, v]);
        }
        DynamicImage::ImageRgb8(img)
    }

    fn jpeg_bytes(img: &DynamicImage, quality: u8) -> Vec<u8> {
        encode_jpeg(&img.to_rgb8(), quality).unwrap()
    }

    fn png_bytes(img: &DynamicImage) -> Vec<u8> {
        encode_png(img).unwrap()
    }

    /// PNG saved with fast compression and no filtering, i.e. deliberately fat, so that a
    /// lossless re-encode is guaranteed to be smaller.
    fn fat_png_bytes(img: &DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        let encoder =
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilter::NoFilter);
        let rgba = img.to_rgba8();
        encoder
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        out
    }

    /// Noisy RGBA image (like a photo, so PNG is fat and JPEG is much smaller). Left half
    /// transparent.
    fn transparent_image(w: u32, h: u32) -> DynamicImage {
        let mut img = synthetic_photo(w, h).to_rgba8();
        for (x, _, px) in img.enumerate_pixels_mut() {
            if x < w / 2 {
                px.0[3] = 0;
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    /// Noisy RGBA image whose alpha channel is present but every pixel is opaque.
    fn opaque_image(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(synthetic_photo(w, h).to_rgba8())
    }

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0, 0, 0, 0]); // CRC: not validated by is_apng
        out
    }

    #[test]
    fn sniff_uses_magic_bytes() {
        assert_eq!(
            sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some(InputKind::Jpeg)
        );
        assert_eq!(sniff(&PNG_SIGNATURE), Some(InputKind::Png));
        assert_eq!(sniff(b"GIF89a......"), None);
        assert_eq!(sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 "), None);
        assert_eq!(sniff(b""), None);
        assert_eq!(sniff(&[0xFF, 0xD8]), None, "truncated JPEG header");
    }

    #[test]
    fn is_apng_finds_actl_before_idat() {
        let mut apng = PNG_SIGNATURE.to_vec();
        apng.extend(png_chunk(b"IHDR", &[0; 13]));
        apng.extend(png_chunk(b"acTL", &[0; 8]));
        assert!(is_apng(&apng));

        let mut plain = PNG_SIGNATURE.to_vec();
        plain.extend(png_chunk(b"IHDR", &[0; 13]));
        plain.extend(png_chunk(b"IDAT", &[0; 4]));
        plain.extend(png_chunk(b"acTL", &[0; 8])); // after IDAT does not count
        assert!(!is_apng(&plain));

        assert!(!is_apng(b"not a png"));
    }

    #[test]
    fn scaled_dims_keeps_aspect_and_caps_long_edge() {
        assert_eq!(scaled_dims(4000, 3000, 1920), (1920, 1440));
        assert_eq!(scaled_dims(3000, 4000, 1920), (1440, 1920));
        assert_eq!(scaled_dims(1001, 500, 800), (800, 400)); // 399.6 rounds to 400
        assert_eq!(scaled_dims(10000, 1, 800), (800, 1)); // never zero
        assert_eq!(scaled_dims(1920, 1080, 1920), (1920, 1080));
    }

    #[test]
    fn lower_jpeg_quality_gives_smaller_output() {
        let rgb = synthetic_photo(320, 240).to_rgb8();
        let high = encode_jpeg(&rgb, 90).unwrap();
        let low = encode_jpeg(&rgb, 40).unwrap();
        assert!(low.len() < high.len());
        // Both are real JPEGs of the same dimensions.
        let decoded = image::load_from_memory(&high).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 240));
    }

    #[test]
    fn auto_quality_picks_lowest_quality_with_ssim_at_least_target() {
        // Sine scene with ±1 noise: Q30 scores below 0.98, the threshold is crossed mid-range.
        let source = jpeg_bytes(&sine_noise(320, 240, 1), 97);
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert!(!out.kept_original);
        assert_eq!(out.codec, Codec::Jpeg);
        assert!(out.bytes.len() < source.len());

        let q = out.quality.expect("JPEG result reports its quality");
        assert_eq!(
            out.auto_quality,
            Some(q),
            "no target size: effective quality is the auto one"
        );
        assert!(
            (MIN_QUALITY..=MAX_QUALITY).contains(&q),
            "quality {q} out of range"
        );
        assert!(
            q > MIN_QUALITY,
            "Q30 should not be enough for this image, got {q}"
        );
        assert!(
            q < MAX_QUALITY,
            "Q92 should be enough for this image, got {q}"
        );
        assert!(!out.target_missed);

        // Measure independently: the decoded source is what the encoder was fed (no resize here),
        // the decoded output is what the user gets back.
        let input = image::load_from_memory(&source).unwrap().to_rgb8();
        let decoded = image::load_from_memory(&out.bytes).unwrap().to_rgb8();
        let score = crate::ssim::ssim(&input, &decoded).unwrap();
        assert!(score >= TARGET_SSIM, "SSIM {score} < {TARGET_SSIM} at Q{q}");
        assert!((out.ssim.expect("JPEG result reports its SSIM") - score).abs() < 1e-9);

        // ...and it is the lowest such quality: one step lower misses the threshold.
        let lower = encode_jpeg(&input, q - 1).unwrap();
        let lower_decoded = image::load_from_memory(&lower).unwrap().to_rgb8();
        let lower_score = crate::ssim::ssim(&input, &lower_decoded).unwrap();
        assert!(
            lower_score < TARGET_SSIM,
            "Q{} already scores {lower_score}",
            q - 1
        );
    }

    #[test]
    fn auto_quality_uses_30_when_it_is_already_good_enough() {
        // A 2×2 block checkerboard: even Q30 keeps SSIM above 0.98, so the search stops at the floor.
        let source = jpeg_bytes(&block_pattern(320, 240), 97);
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert!(!out.kept_original);
        assert_eq!(out.quality, Some(MIN_QUALITY));
        let score = out.ssim.unwrap();
        assert!(score >= TARGET_SSIM, "SSIM {score}");
    }

    #[test]
    fn auto_quality_caps_at_92_when_even_that_is_not_enough() {
        // Sine scene with ±2 noise: even Q92 scores just under 0.98, so the search stops at
        // MAX_QUALITY and reports the measured SSIM honestly.
        let source = jpeg_bytes(&sine_noise(320, 240, 2), 97);
        let input = image::load_from_memory(&source).unwrap().to_rgb8();
        let at92 = encode_jpeg(&input, MAX_QUALITY).unwrap();
        let at92_score =
            crate::ssim::ssim(&input, &image::load_from_memory(&at92).unwrap().to_rgb8()).unwrap();
        assert!(
            at92_score < TARGET_SSIM,
            "premise: Q{MAX_QUALITY} scores {at92_score}"
        );

        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert!(!out.kept_original);
        assert_eq!(out.quality, Some(MAX_QUALITY));
        assert!(
            out.ssim.unwrap() < TARGET_SSIM,
            "SSIM {}",
            out.ssim.unwrap()
        );
        assert!((out.ssim.unwrap() - at92_score).abs() < 1e-9);
    }

    #[test]
    fn auto_keeps_source_format() {
        let jpg = jpeg_bytes(&synthetic_photo(160, 120), 95);
        let png = png_bytes(&synthetic_photo(160, 120));
        let from_jpg = compress_bytes(&jpg, &settings(OutputFormat::Auto)).unwrap();
        let from_png = compress_bytes(&png, &settings(OutputFormat::Auto)).unwrap();
        assert_eq!(from_jpg.codec, Codec::Jpeg);
        assert_eq!(from_png.codec, Codec::Png);
        assert_eq!(sniff(&from_jpg.bytes), Some(InputKind::Jpeg));
        assert_eq!(sniff(&from_png.bytes), Some(InputKind::Png));
    }

    #[test]
    fn png_to_jpg_converts_opaque_images() {
        let source = png_bytes(&opaque_image(240, 180));
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert_eq!(out.codec, Codec::Jpeg);
        assert!(!out.alpha_to_png);
        assert!(!out.kept_original);
        assert!(out.bytes.len() < source.len());
    }

    #[test]
    fn jpg_request_on_transparent_image_falls_back_to_png() {
        // Fat original so the lossless re-encode is smaller and the PNG path is observable.
        let source = fat_png_bytes(&transparent_image(240, 180));
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert_eq!(out.codec, Codec::Png);
        assert!(out.alpha_to_png);
        assert!(!out.kept_original);
        assert!(out.bytes.len() < source.len());
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert!(decoded.color().has_alpha());
        // Transparency survived: the left half is still fully transparent.
        assert_eq!(decoded.to_rgba8().get_pixel(10, 90).0[3], 0);
    }

    #[test]
    fn fully_opaque_alpha_channel_is_not_transparent() {
        let source = png_bytes(&opaque_image(240, 180));
        assert!(!has_transparency(&opaque_image(64, 48)));
        assert!(has_transparency(&transparent_image(64, 48)));
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert_eq!(
            out.codec,
            Codec::Jpeg,
            "all-opaque RGBA can safely become JPG"
        );
        assert!(!out.alpha_to_png);
    }

    #[test]
    fn resize_downscales_long_edge_with_lanczos() {
        let source = jpeg_bytes(&synthetic_photo(400, 200), 95);
        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: Some(200),
            target_bytes: None,
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(out.resized);
        assert_eq!((out.width, out.height), (200, 100));
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (200, 100));

        // Portrait: caps the long (vertical) edge too.
        let portrait = jpeg_bytes(&synthetic_photo(200, 400), 95);
        let out = compress_bytes(&portrait, &s).unwrap();
        assert_eq!((out.width, out.height), (100, 200));
    }

    #[test]
    fn resize_never_upscales() {
        let source = png_bytes(&synthetic_photo(200, 100));
        let s = Settings {
            format: OutputFormat::Png,
            resize_long_edge: Some(3840),
            target_bytes: None,
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(!out.resized);
        assert_eq!((out.width, out.height), (200, 100));
    }

    #[test]
    fn keeps_original_when_reencode_is_not_smaller() {
        // A tiny low-quality JPEG: whatever quality auto picks, re-encoding it is not smaller.
        let source = jpeg_bytes(&synthetic_photo(64, 48), 10);
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert!(out.kept_original);
        assert_eq!(out.bytes, source, "original bytes are kept untouched");
        assert_eq!(out.codec, Codec::Jpeg);
        assert_eq!(out.quality, None);
        assert_eq!(out.auto_quality, None);
        assert_eq!(out.ssim, None);
        assert_eq!((out.width, out.height), (64, 48));
    }

    #[test]
    fn resize_makes_a_big_photo_much_smaller() {
        let source = jpeg_bytes(&synthetic_photo(400, 300), 95);
        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: Some(100),
            target_bytes: None,
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(out.resized);
        assert!(!out.kept_original);
        assert_eq!((out.width, out.height), (100, 75));
        assert!(out.bytes.len() < source.len());
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (100, 75));
    }

    #[test]
    fn kept_original_reports_source_dimensions_not_resized_ones() {
        // A tiny low-quality 64x48 JPEG shrunk to 32x24: the re-encode is still bigger than the
        // original, so the untouched original is kept and must report its own size.
        let source = jpeg_bytes(&synthetic_photo(64, 48), 5);
        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: Some(32),
            target_bytes: None,
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(
            out.kept_original,
            "32x24 is still bigger than this q5 source"
        );
        assert_eq!(out.bytes, source);
        assert_eq!((out.width, out.height), (64, 48));
        assert!(!out.resized);
    }

    #[test]
    fn target_size_lowers_auto_quality_to_fit() {
        let source = jpeg_bytes(&synthetic_photo(320, 240), 97);
        let auto = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        let q_auto = auto.quality.unwrap();
        let input = image::load_from_memory(&source).unwrap().to_rgb8();
        let at30 = encode_jpeg(&input, MIN_QUALITY).unwrap();
        assert!(
            q_auto > MIN_QUALITY,
            "need room below auto quality, auto picked {q_auto}"
        );
        assert!(at30.len() < auto.bytes.len());
        let target = ((at30.len() + auto.bytes.len()) / 2) as u64;

        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: None,
            target_bytes: Some(target),
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(!out.kept_original);
        assert!(!out.target_missed);
        assert!(out.bytes.len() as u64 <= target);
        let q = out
            .quality
            .expect("JPEG result reports its effective quality");
        assert!(
            (MIN_QUALITY..q_auto).contains(&q),
            "quality {q} (auto {q_auto}) out of range"
        );
        assert_eq!(
            out.auto_quality,
            Some(q_auto),
            "the auto pick is still reported separately"
        );
        // Highest that fits: one step up exceeds the target again.
        let higher = encode_jpeg(&input, q + 1).unwrap();
        assert!(
            higher.len() as u64 > target,
            "Q{} ({}) also fits {target}",
            q + 1,
            higher.len()
        );
        // The target search ignores SSIM: below auto quality the score is under the threshold.
        assert!(
            out.ssim.unwrap() < TARGET_SSIM,
            "SSIM {}",
            out.ssim.unwrap()
        );
    }

    #[test]
    fn target_size_keeps_auto_quality_when_it_already_fits() {
        let source = jpeg_bytes(&synthetic_photo(320, 240), 97);
        let auto = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: None,
            target_bytes: Some(auto.bytes.len() as u64),
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert_eq!(
            out.quality, auto.quality,
            "a cap that already fits must not change auto quality"
        );
        assert_eq!(out.auto_quality, auto.quality);
        assert_eq!(out.bytes, auto.bytes);
        assert_eq!(out.ssim, auto.ssim);
        assert!(!out.target_missed);
    }

    #[test]
    fn target_size_reports_miss_when_even_quality_30_is_too_big() {
        let source = jpeg_bytes(&synthetic_photo(320, 240), 97);
        let s = Settings {
            format: OutputFormat::Jpg,
            resize_long_edge: None,
            target_bytes: Some(10),
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(out.target_missed);
        assert_eq!(out.quality, Some(MIN_QUALITY));
        assert!(
            !out.kept_original,
            "quality-30 result is still smaller than the source"
        );

        // Same when auto quality itself is already at the floor (block pattern -> Q30).
        let at_floor = jpeg_bytes(&block_pattern(320, 240), 97);
        let out = compress_bytes(&at_floor, &s).unwrap();
        assert_eq!(out.quality, Some(MIN_QUALITY));
        assert!(out.target_missed);
        assert!(!out.kept_original);
    }

    #[test]
    fn target_size_on_png_only_reports_whether_it_fits() {
        let source = png_bytes(&synthetic_photo(160, 120));
        let s = Settings {
            format: OutputFormat::Png,
            resize_long_edge: None,
            target_bytes: Some(10),
            frame: None,
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert_eq!(out.codec, Codec::Png);
        assert!(out.target_missed);
        assert_eq!(out.quality, None, "PNG is lossless: quality does not apply");

        let s = Settings {
            target_bytes: None,
            ..s
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(!out.target_missed);
    }

    #[test]
    fn rejects_non_jpeg_png_content_and_apng() {
        let mut fake_png = PNG_SIGNATURE.to_vec();
        fake_png.extend(png_chunk(b"IHDR", &[0; 13]));
        fake_png.extend(png_chunk(b"acTL", &[0; 8]));
        assert_eq!(
            compress_bytes(&fake_png, &settings(OutputFormat::Auto)).unwrap_err(),
            CompressError::Apng
        );
        assert_eq!(
            compress_bytes(b"GIF89a not an image", &settings(OutputFormat::Auto)).unwrap_err(),
            CompressError::NotJpegOrPng
        );
    }

    #[test]
    fn webp_is_rejected() {
        let source = jpeg_bytes(&synthetic_photo(32, 32), 80);
        assert_eq!(
            compress_bytes(&source, &settings(OutputFormat::Webp)).unwrap_err(),
            CompressError::WebpNotSupported
        );
    }

    #[test]
    fn corrupt_jpeg_reports_decode_error() {
        // Valid SOI marker (passes sniffing) but cut off before the scan data.
        let mut broken = jpeg_bytes(&synthetic_photo(64, 64), 80);
        broken.truncate(60);
        let err = compress_bytes(&broken, &settings(OutputFormat::Auto)).unwrap_err();
        assert!(matches!(err, CompressError::Decode(_)), "got {err:?}");

        let fake_png = [&PNG_SIGNATURE[..], &[0u8; 24]].concat();
        let err = compress_bytes(&fake_png, &settings(OutputFormat::Auto)).unwrap_err();
        assert!(matches!(err, CompressError::Decode(_)), "got {err:?}");
    }

    #[test]
    fn compress_file_reads_from_disk() {
        let dir = std::env::temp_dir().join(format!("anypic-compress-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.jpg");
        let source = jpeg_bytes(&synthetic_photo(256, 192), 96);
        fs::write(&path, &source).unwrap();
        let out = compress_file(&path, &settings(OutputFormat::Jpg)).unwrap();
        assert!(!out.kept_original);
        assert!(out.bytes.len() < source.len());
        let missing = compress_file(&dir.join("nope.jpg"), &settings(OutputFormat::Auto));
        assert!(matches!(missing, Err(CompressError::Io(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Sampling factor byte (H<<4 | V) of each component in the JPEG's SOF segment.
    fn jpeg_sampling_factors(jpeg: &[u8]) -> Vec<u8> {
        let mut i = 2; // skip SOI
        while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
            let marker = jpeg[i + 1];
            let len = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
            if matches!(marker, 0xC0..=0xC2) {
                let n = usize::from(jpeg[i + 9]);
                return (0..n).map(|c| jpeg[i + 10 + 3 * c + 1]).collect();
            }
            i += 2 + len;
        }
        panic!("no SOF marker found");
    }

    #[test]
    fn jpeg_output_uses_420_subsampling() {
        let source = jpeg_bytes(&synthetic_photo(128, 96), 95);
        let out = compress_bytes(&source, &settings(OutputFormat::Jpg)).unwrap();
        assert!(!out.kept_original);
        assert_eq!(jpeg_sampling_factors(&out.bytes), [0x22, 0x11, 0x11]);
    }

    #[test]
    fn active_card_keeps_the_effect_even_when_the_result_grows() {
        let source = png_bytes(&DynamicImage::ImageRgb8(RgbImage::from_pixel(
            1,
            1,
            image::Rgb([80, 90, 100]),
        )));
        let s = Settings {
            frame: Some(frame::Options::default()),
            target_bytes: Some(1),
            ..settings(OutputFormat::Png)
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert!(out.frame_applied && !out.kept_original);
        assert!(
            out.bytes.len() > source.len(),
            "tiny PNG should grow: {} -> {}",
            source.len(),
            out.bytes.len()
        );
        assert!(out.width > 1 && out.height > 1);
        assert!(out.target_missed);
        assert_eq!(out.codec, Codec::Png);
    }

    #[test]
    fn framed_png_losslessly_encodes_the_rendered_pixels() {
        let original_image = transparent_image(80, 60);
        let source = png_bytes(&original_image);
        let options = frame::Options {
            shadow: true,
            ..frame::Options::default()
        };
        let expected =
            frame::apply(image::load_from_memory(&source).unwrap(), options, None).unwrap();
        let s = Settings {
            frame: Some(options),
            ..settings(OutputFormat::Png)
        };
        let out = compress_bytes(&source, &s).unwrap();
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert!(out.frame_applied && !out.kept_original);
        assert_eq!(
            (out.width, out.height),
            (expected.image.width(), expected.image.height())
        );
        assert_eq!(decoded.to_rgba8(), expected.image.to_rgba8());
        assert!(!out.resized);
    }

    #[test]
    fn framing_does_not_silently_remove_source_alpha_codec_safeguard() {
        let source = png_bytes(&transparent_image(80, 60));
        let s = Settings {
            frame: Some(frame::Options::default()),
            ..settings(OutputFormat::Jpg)
        };
        let out = compress_bytes(&source, &s).unwrap();
        assert_eq!(out.codec, Codec::Png);
        assert!(out.alpha_to_png && out.frame_applied && !out.kept_original);
        assert!(
            image::load_from_memory(&out.bytes)
                .unwrap()
                .to_rgba8()
                .pixels()
                .all(|pixel| pixel.0[3] == 255)
        );
    }

    #[test]
    fn framed_canvas_obeys_resize_cap_and_does_not_modify_source_file() {
        let dir =
            std::env::temp_dir().join(format!("anypic-frame-pipeline-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("source.png");
        let source = png_bytes(&synthetic_photo(400, 260));
        fs::write(&path, &source).unwrap();
        let s = Settings {
            resize_long_edge: Some(200),
            frame: Some(frame::Options::default()),
            ..settings(OutputFormat::Png)
        };
        let out = compress_file(&path, &s).unwrap();
        assert!(out.frame_applied && out.resized);
        assert!(out.width.max(out.height) <= 200);
        let decoded = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (out.width, out.height));
        assert_eq!(fs::read(&path).unwrap(), source);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn framed_jpeg_reports_content_region_ssim_not_background_average() {
        let source = jpeg_bytes(&sine_noise(160, 120, 1), 97);
        let options = frame::Options {
            padding: frame::Padding::Wide,
            ..frame::Options::default()
        };
        let expected =
            frame::apply(image::load_from_memory(&source).unwrap(), options, None).unwrap();
        let s = Settings {
            frame: Some(options),
            ..settings(OutputFormat::Jpg)
        };
        let out = compress_bytes(&source, &s).unwrap();
        let rect = expected.content_rect;
        let reference = expected.image.to_rgb8();
        let result = image::load_from_memory(&out.bytes).unwrap().to_rgb8();
        let measured =
            ssim::Prepared::new_region(&reference, rect.x, rect.y, rect.width, rect.height)
                .unwrap()
                .compare_region(&result, rect.x, rect.y, rect.width, rect.height)
                .unwrap();
        assert!((out.ssim.unwrap() - measured).abs() < 1e-12);
        assert!(out.frame_applied && !out.kept_original);
        assert_eq!(out.codec, Codec::Jpeg);
        assert!((MIN_QUALITY..=MAX_QUALITY).contains(&out.quality.unwrap()));
    }

    #[test]
    fn impossible_framed_size_returns_an_error_instead_of_original_bytes() {
        let source = png_bytes(&synthetic_photo(8, 8));
        let s = Settings {
            frame: Some(frame::Options::default()),
            resize_long_edge: Some(1),
            ..settings(OutputFormat::Png)
        };
        assert!(
            matches!(compress_bytes(&source, &s), Err(CompressError::Encode(message)) if message.contains("美化"))
        );
    }

    #[test]
    fn png_reencode_is_lossless_and_picks_a_small_filter() {
        // Noisy RGBA with transparency, stored with the fastest, unfiltered settings.
        let image = transparent_image(120, 90);
        let source = fat_png_bytes(&image);
        let out = compress_bytes(&source, &settings(OutputFormat::Png)).unwrap();
        assert_eq!(out.codec, Codec::Png);
        assert!(
            out.bytes.len() < source.len(),
            "{} vs {}",
            out.bytes.len(),
            source.len()
        );

        let decoded = image::load_from_memory_with_format(&out.bytes, ImageFormat::Png).unwrap();
        assert_eq!(decoded.to_rgba8().into_raw(), image.to_rgba8().into_raw());
    }
}
