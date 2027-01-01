//! Pure screenshot-card rendering. Geometry and a conservative working-buffer budget are checked
//! before allocating; decoding, compression/SSIM, files and application state belong to callers.

use image::{DynamicImage, GenericImageView, ImageBuffer, Pixel, RgbImage, Rgba, RgbaImage};

/// Rendering buffers only, not a limit on the decoded source or the whole process.
pub const DEFAULT_BUDGET: u64 = 256 * 1024 * 1024;
const SIZE_ERROR: &str = "美化尺寸过大或溢出；请设置更小的缩放长边后重试。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Background {
    Mist,
    Ink,
    #[default]
    Lavender,
    Blue,
}

impl Background {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mist => "mist",
            Self::Ink => "ink",
            Self::Lavender => "lavender",
            Self::Blue => "blue",
        }
    }

    // Persistence deliberately uses Option, not the Result-based std::str::FromStr contract.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "mist" => Some(Self::Mist),
            "ink" => Some(Self::Ink),
            "lavender" => Some(Self::Lavender),
            "blue" => Some(Self::Blue),
            _ => None,
        }
    }

    fn rgba(self) -> Rgba<u8> {
        let rgb = match self {
            Self::Mist => [0xF3, 0xF4, 0xF6],
            Self::Ink => [0x1F, 0x29, 0x37],
            Self::Lavender => [0xEE, 0xF2, 0xFF],
            Self::Blue => [0xDB, 0xEA, 0xFE],
        };
        Rgba([rgb[0], rgb[1], rgb[2], 255])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Padding {
    Compact,
    #[default]
    Standard,
    Wide,
}

impl Padding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Wide => "wide",
        }
    }

    // Persistence deliberately uses Option, not the Result-based std::str::FromStr contract.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "compact" => Some(Self::Compact),
            "standard" => Some(Self::Standard),
            "wide" => Some(Self::Wide),
            _ => None,
        }
    }

    fn pixels(self, short_edge: u32) -> u32 {
        let percent = match self {
            Self::Compact => 4,
            Self::Standard => 8,
            Self::Wide => 12,
        };
        // A u32 edge times at most 12, plus 50, fits in u64.
        ((u64::from(short_edge) * percent + 50) / 100).clamp(12, 256) as u32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corners {
    Off,
    Small,
    #[default]
    Medium,
}

impl Corners {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Small => "small",
            Self::Medium => "medium",
        }
    }

    // Persistence deliberately uses Option, not the Result-based std::str::FromStr contract.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "small" => Some(Self::Small),
            "medium" => Some(Self::Medium),
            _ => None,
        }
    }

    fn radius(self, short_edge: u32) -> f32 {
        let short = short_edge as f32;
        match self {
            Self::Off => 0.0,
            Self::Small => (short * 0.015).min(16.0).min(short / 2.0),
            Self::Medium => (short * 0.03).min(32.0).min(short / 2.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub background: Background,
    pub padding: Padding,
    pub corners: Corners,
    pub stroke: bool,
    pub shadow: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            background: Background::Lavender,
            padding: Padding::Standard,
            corners: Corners::Medium,
            stroke: true,
            shadow: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
pub struct Framed {
    /// Opaque RGB8: the original source's alpha/codec policy remains the caller's responsibility.
    pub image: DynamicImage,
    pub content_rect: Rect,
    /// Whether the content, not merely the added canvas, was reduced.
    pub resized: bool,
}

/// Allocation-free layout, also usable to reject huge dimensions without constructing an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub content_rect: Rect,
    pub resized: bool,
    pub working_bytes: u64,
    resize: Option<ResizePlan>,
}

/// Find the largest proportional content that fits the *final canvas* long-edge limit. A budget
/// failure is an error, not an undocumented extra resize. All sizes are validated before buffers.
pub fn layout(
    width: u32,
    height: u32,
    options: Options,
    resize_long_edge: Option<u32>,
    budget: u64,
) -> Result<Layout, String> {
    if width == 0 || height == 0 {
        return Err("无法美化空图像。".to_owned());
    }
    let source_long = width.max(height);
    let content_long = if let Some(limit) = resize_long_edge {
        if limit < 25 {
            return Err("缩放长边过小，无法容纳内容及留白（最小画布为 25×25）。".to_owned());
        }
        let (mut low, mut high) = (1, source_long.min(limit));
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            let (w, h) = scaled_dimensions(width, height, mid)?;
            if geometry(w, h, options.padding).is_ok_and(|(cw, ch, _)| cw.max(ch) <= limit) {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    } else {
        source_long
    };
    let (w, h) = scaled_dimensions(width, height, content_long)?;
    let (canvas_width, canvas_height, content_rect) = geometry(w, h, options.padding)?;
    let resized = (w, h) != (width, height);
    let resize = if resized {
        Some(ResizePlan::new(width, height, w, h)?)
    } else {
        None
    };

    // Count all new buffers together, even though the resize scratch, shadow scratch and RGB
    // conversion do not all coexist. In particular, returning RGB is not a free conversion.
    let mut working_bytes = 0u64;
    for bytes in [
        checked_len(w, h, 4)?,
        checked_len(canvas_width, canvas_height, 4)?,
        checked_len(canvas_width, canvas_height, 3)?,
    ] {
        working_bytes = working_bytes.checked_add(bytes as u64).ok_or(SIZE_ERROR)?;
    }
    if options.shadow {
        working_bytes = working_bytes
            .checked_add(checked_len(canvas_width, canvas_height, 8)? as u64)
            .ok_or(SIZE_ERROR)?;
    }
    if let Some(plan) = resize {
        for bytes in [
            checked_len(plan.width, plan.height, 16)?,
            checked_len(plan.weights, 1, 8)?,
        ] {
            working_bytes = working_bytes.checked_add(bytes as u64).ok_or(SIZE_ERROR)?;
        }
    }
    if working_bytes > budget {
        return Err(format!(
            "美化工作缓冲超过预算（需要 {working_bytes} 字节，预算 {budget} 字节）；请缩小长边后重试。"
        ));
    }
    Ok(Layout {
        canvas_width,
        canvas_height,
        content_rect,
        resized,
        working_bytes,
        resize,
    })
}

pub fn apply(
    image: DynamicImage,
    options: Options,
    resize_long_edge: Option<u32>,
) -> Result<Framed, String> {
    apply_with_budget(image, options, resize_long_edge, DEFAULT_BUDGET)
}

pub fn apply_with_budget(
    image: DynamicImage,
    options: Options,
    resize_long_edge: Option<u32>,
    budget: u64,
) -> Result<Framed, String> {
    let layout = layout(
        image.width(),
        image.height(),
        options,
        resize_long_edge,
        budget,
    )?;
    debug_assert!(layout.working_bytes <= budget);
    let rect = layout.content_rect;
    let radius = options.corners.radius(rect.width.min(rect.height));
    let mut content = content_rgba(image, &layout)?;
    round_corners(content.as_mut(), rect.width, rect.height, radius);

    let mut canvas_bytes = zeroed::<u8>(
        checked_len(layout.canvas_width, layout.canvas_height, 4)?,
        "画布",
    )?;
    for pixel in canvas_bytes.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&options.background.rgba().0);
    }
    let mut canvas: RgbaImage =
        ImageBuffer::from_raw(layout.canvas_width, layout.canvas_height, canvas_bytes)
            .ok_or(SIZE_ERROR)?;
    if options.shadow {
        draw_shadow(&mut canvas, rect, radius)?;
    }
    // Both overlay and the other layers use straight-RGBA source-over. Corner masking has only
    // changed alpha: multiplying RGB as well would darken every antialiased/transparent edge.
    image::imageops::overlay(&mut canvas, &content, i64::from(rect.x), i64::from(rect.y));
    if options.stroke {
        draw_stroke(&mut canvas, rect, radius, options.background);
    }
    drop(content);

    let mut rgb = zeroed::<u8>(
        checked_len(layout.canvas_width, layout.canvas_height, 3)?,
        "颜色转换",
    )?;
    for (rgba, rgb) in canvas
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgb.as_chunks_mut::<3>().0)
    {
        rgb.copy_from_slice(&rgba[..3]);
    }
    let image: RgbImage =
        ImageBuffer::from_raw(layout.canvas_width, layout.canvas_height, rgb).ok_or(SIZE_ERROR)?;
    Ok(Framed {
        image: DynamicImage::ImageRgb8(image),
        content_rect: rect,
        resized: layout.resized,
    })
}

fn scaled_dimensions(width: u32, height: u32, long_edge: u32) -> Result<(u32, u32), String> {
    let long = width.max(height);
    let short = u64::from(width.min(height))
        .checked_mul(u64::from(long_edge))
        .and_then(|n| n.checked_add(u64::from(long / 2)))
        .ok_or(SIZE_ERROR)?
        / u64::from(long);
    let short = u32::try_from(short.max(1)).map_err(|_| SIZE_ERROR)?;
    Ok(if width >= height {
        (long_edge, short)
    } else {
        (short, long_edge)
    })
}

fn geometry(width: u32, height: u32, padding: Padding) -> Result<(u32, u32, Rect), String> {
    let padding = padding.pixels(width.min(height));
    let both = padding.checked_mul(2).ok_or(SIZE_ERROR)?;
    Ok((
        width.checked_add(both).ok_or(SIZE_ERROR)?,
        height.checked_add(both).ok_or(SIZE_ERROR)?,
        Rect {
            x: padding,
            y: padding,
            width,
            height,
        },
    ))
}

/// Validate byte counts against both integer overflow and Vec's isize-sized allocation limit.
fn checked_len(width: u32, height: u32, bytes_per_pixel: u64) -> Result<usize, String> {
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(bytes_per_pixel))
        .ok_or(SIZE_ERROR)?;
    let len = usize::try_from(bytes).map_err(|_| SIZE_ERROR)?;
    if len > isize::MAX as usize {
        return Err(SIZE_ERROR.to_owned());
    }
    Ok(len)
}

fn zeroed<T: Default + Clone>(len: usize, label: &str) -> Result<Vec<T>, String> {
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| format!("美化{label}缓冲分配失败；请缩小长边后重试。"))?;
    data.resize(len, T::default());
    Ok(data)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResizePlan {
    vertical_first: bool,
    width: u32,
    height: u32,
    weights: u32,
}

impl ResizePlan {
    fn new(sw: u32, sh: u32, dw: u32, dh: u32) -> Result<Self, String> {
        // Choose the smaller intermediate instead of always allocating source_width × dst_height.
        let vertical_first = u64::from(sw) * u64::from(dh) <= u64::from(dw) * u64::from(sh);
        let (width, height) = if vertical_first { (sw, dh) } else { (dw, sh) };
        checked_len(width, height, 16)?;
        // floor/ceil endpoints can add two taps to the support diameter. Never exceed the source.
        let taps = |source: u32, target: u32| {
            (6 * u64::from(source))
                .div_ceil(u64::from(target))
                .saturating_add(2)
                .min(u64::from(source)) as u32
        };
        let weights = taps(sw, dw).max(taps(sh, dh));
        checked_len(weights, 1, 8)?;
        Ok(Self {
            vertical_first,
            width,
            height,
            weights,
        })
    }
}

fn content_rgba(image: DynamicImage, layout: &Layout) -> Result<RgbaImage, String> {
    let rect = layout.content_rect;
    if let Some(plan) = layout.resize {
        return resize_rgba(&image, rect.width, rect.height, plan);
    }
    let len = checked_len(rect.width, rect.height, 4)?;
    let bytes = if let DynamicImage::ImageRgba8(rgba) = image {
        let mut bytes = rgba.into_raw();
        // ImageBuffer permits an overlong backing Vec; keep the shared corner-mask contract exact.
        bytes.truncate(len);
        bytes
    } else {
        let mut bytes = zeroed::<u8>(len, "内容")?;
        for y in 0..rect.height {
            for x in 0..rect.width {
                let index = (y as usize * rect.width as usize + x as usize) * 4;
                bytes[index..index + 4].copy_from_slice(&image.get_pixel(x, y).0);
            }
        }
        bytes
    };
    ImageBuffer::from_raw(rect.width, rect.height, bytes).ok_or_else(|| SIZE_ERROR.to_owned())
}

/// One separable Lanczos reduction. `image::resize` uses the same kernel but infallibly allocates
/// its intermediate/weights; caller-allocated buffers keep this renderer's failure path fallible.
fn resize_rgba(
    image: &DynamicImage,
    width: u32,
    height: u32,
    plan: ResizePlan,
) -> Result<RgbaImage, String> {
    let mut intermediate =
        zeroed::<[f32; 4]>(checked_len(plan.width, plan.height, 16)? / 16, "重采样")?;
    let mut weights = zeroed::<f64>(checked_len(plan.weights, 1, 8)? / 8, "重采样权重")?;
    let mut bytes = zeroed::<u8>(checked_len(width, height, 4)?, "内容")?;
    resample_axis(
        (image.width(), image.height()),
        (plan.width, plan.height),
        plan.vertical_first,
        &mut weights,
        |x, y| {
            // Filtering straight RGB would let invisible colors bleed across transparent edges.
            // The resampler works premultiplied; the returned pixels below are straight again.
            let pixel = image.get_pixel(x, y).0.map(f32::from);
            let alpha = pixel[3] / 255.0;
            [
                pixel[0] * alpha,
                pixel[1] * alpha,
                pixel[2] * alpha,
                pixel[3],
            ]
        },
        |x, y, pixel| intermediate[y as usize * plan.width as usize + x as usize] = pixel,
    );
    resample_axis(
        (plan.width, plan.height),
        (width, height),
        !plan.vertical_first,
        &mut weights,
        |x, y| intermediate[y as usize * plan.width as usize + x as usize],
        |x, y, pixel| {
            let index = (y as usize * width as usize + x as usize) * 4;
            let alpha = pixel[3];
            let straight = if alpha > 0.0 {
                [
                    pixel[0] * 255.0 / alpha,
                    pixel[1] * 255.0 / alpha,
                    pixel[2] * 255.0 / alpha,
                    alpha,
                ]
            } else {
                [0.0; 4]
            };
            for (out, channel) in bytes[index..index + 4].iter_mut().zip(straight) {
                *out = channel.clamp(0.0, 255.0).round() as u8;
            }
        },
    );
    ImageBuffer::from_raw(width, height, bytes).ok_or_else(|| SIZE_ERROR.to_owned())
}

fn resample_axis(
    source: (u32, u32),
    target: (u32, u32),
    vertical: bool,
    weights: &mut [f64],
    read: impl Fn(u32, u32) -> [f32; 4],
    mut write: impl FnMut(u32, u32, [f32; 4]),
) {
    let (source_len, target_len, lines) = if vertical {
        (source.1, target.1, source.0)
    } else {
        (source.0, target.0, source.1)
    };
    if source_len == target_len {
        for y in 0..source.1 {
            for x in 0..source.0 {
                write(x, y, read(x, y));
            }
        }
        return;
    }
    let scale = f64::from(source_len) / f64::from(target_len);
    for out in 0..target_len {
        let center = (f64::from(out) + 0.5) * scale;
        let first = (center - 3.0 * scale)
            .floor()
            .clamp(0.0, f64::from(source_len - 1)) as u32;
        let end = (center + 3.0 * scale)
            .ceil()
            .clamp(f64::from(first) + 1.0, f64::from(source_len)) as u32;
        let weights = &mut weights[..(end - first) as usize];
        let mut sum = 0.0;
        for (i, weight) in weights.iter_mut().enumerate() {
            let distance = (f64::from(first) + i as f64 - (center - 0.5)) / scale;
            *weight = if distance == 0.0 {
                1.0
            } else if distance.abs() < 3.0 {
                let angle = std::f64::consts::PI * distance;
                (angle.sin() / angle) * ((angle / 3.0).sin() / (angle / 3.0))
            } else {
                0.0
            };
            sum += *weight;
        }
        for weight in weights.iter_mut() {
            *weight /= sum;
        }
        for line in 0..lines {
            let mut pixel = [0.0f64; 4];
            for (i, &weight) in weights.iter().enumerate() {
                let position = first + i as u32;
                let sample = if vertical {
                    read(line, position)
                } else {
                    read(position, line)
                };
                for (out, channel) in pixel.iter_mut().zip(sample) {
                    *out += f64::from(channel) * weight;
                }
            }
            let pixel = pixel.map(|channel| channel as f32);
            if vertical {
                write(line, out, pixel);
            } else {
                write(out, line, pixel);
            }
        }
    }
}

/// Multiplies alpha by the thumbnail's original pixel-centre, one-pixel-AA rounded mask. RGB is
/// untouched. Empty/mismatched buffers or a NaN radius are ignored; finite radii clamp to half the
/// short edge. Kept public so `thumb::round_corners` can remain a thin compatibility wrapper.
pub fn round_corners(rgba: &mut [u8], w: u32, h: u32, radius: f32) {
    if w == 0 || h == 0 || radius.is_nan() {
        return;
    }
    let Ok(len) = checked_len(w, h, 4) else {
        return;
    };
    if rgba.len() != len {
        return;
    }
    let r = radius.clamp(0.0, w.min(h) as f32 / 2.0);
    if r <= 0.0 {
        return;
    }
    for y in 0..h {
        for x in 0..w {
            let coverage = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, w, h, r);
            if coverage < 1.0 {
                let alpha = &mut rgba[(y as usize * w as usize + x as usize) * 4 + 3];
                *alpha = (f32::from(*alpha) * coverage).round() as u8;
            }
        }
    }
}

fn rounded_coverage(px: f32, py: f32, width: u32, height: u32, radius: f32) -> f32 {
    let cx = px.clamp(radius, width as f32 - radius);
    let cy = py.clamp(radius, height as f32 - radius);
    let (dx, dy) = (px - cx, py - cy);
    if dx == 0.0 && dy == 0.0 {
        return 1.0;
    }
    (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
}

fn content_coverage(x: u32, y: u32, rect: Rect, radius: f32) -> f32 {
    if x < rect.x || y < rect.y || x >= rect.x + rect.width || y >= rect.y + rect.height {
        return 0.0;
    }
    rounded_coverage(
        (x - rect.x) as f32 + 0.5,
        (y - rect.y) as f32 + 0.5,
        rect.width,
        rect.height,
        radius,
    )
}

fn draw_shadow(canvas: &mut RgbaImage, rect: Rect, radius: f32) -> Result<(), String> {
    let (width, height) = canvas.dimensions();
    let len = checked_len(width, height, 4)? / 4;
    let mut mask = zeroed::<f32>(len, "阴影")?;
    let mut scratch = zeroed::<f32>(len, "阴影")?;
    let blur_radius = (rect.x / 4).clamp(2, 12);
    let support = blur_radius * 2;
    let offset = (rect.y / 6).clamp(1, 8);
    // Two boxes per axis give a soft separable tent blur with finite support 2r. Support + offset
    // always leaves at least one pure-background pixel inside the minimum 12px padding.
    debug_assert!(support + offset < rect.x);
    for y in 0..rect.height {
        for x in 0..rect.width {
            let index = (rect.y + offset + y) as usize * width as usize + (rect.x + x) as usize;
            mask[index] = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                rect.width,
                rect.height,
                radius,
            );
        }
    }
    blur_axis(&mask, &mut scratch, width, height, blur_radius, true);
    blur_axis(&scratch, &mut mask, width, height, blur_radius, true);
    blur_axis(&mask, &mut scratch, width, height, blur_radius, false);
    blur_axis(&scratch, &mut mask, width, height, blur_radius, false);

    // Clip against the *unshifted geometry*, not the source alpha: holes and translucent source
    // pixels inside the card reveal clean background, never a dark rectangular backing layer.
    for y in rect.y + offset - support..rect.y + offset + rect.height + support {
        for x in rect.x - support..rect.x + rect.width + support {
            let outside = 1.0 - content_coverage(x, y, rect, radius);
            let alpha = (48.0 * mask[y as usize * width as usize + x as usize] * outside)
                .round()
                .clamp(0.0, 48.0) as u8;
            if alpha != 0 {
                canvas.get_pixel_mut(x, y).blend(&Rgba([0, 0, 0, alpha]));
            }
        }
    }
    Ok(())
}

fn blur_axis(source: &[f32], target: &mut [f32], w: u32, h: u32, radius: u32, horizontal: bool) {
    let (w, h, radius) = (w as usize, h as usize, radius as usize);
    let (lines, length, line_step, pixel_step) = if horizontal {
        (h, w, w, 1)
    } else {
        (w, h, 1, w)
    };
    let divisor = (radius * 2 + 1) as f64;
    for line in 0..lines {
        let base = line * line_step;
        let mut sum = 0.0f64;
        for position in 0..=radius.min(length - 1) {
            sum += f64::from(source[base + position * pixel_step]);
        }
        for position in 0..length {
            target[base + position * pixel_step] = (sum / divisor) as f32;
            if position >= radius {
                sum -= f64::from(source[base + (position - radius) * pixel_step]);
            }
            let next = position + radius + 1;
            if next < length {
                sum += f64::from(source[base + next * pixel_step]);
            }
        }
    }
}

fn stroke_width(short_edge: u32) -> u32 {
    if short_edge >= 800 { 2 } else { 1 }
}

fn draw_stroke(canvas: &mut RgbaImage, rect: Rect, radius: f32, background: Background) {
    let width = stroke_width(rect.width.min(rect.height));
    let (left, top) = (rect.x - width, rect.y - width);
    let (outer_w, outer_h) = (rect.width + width * 2, rect.height + width * 2);
    let color = match background {
        Background::Ink => Rgba([243, 244, 246, 72]),
        _ => Rgba([31, 41, 55, 40]),
    };
    for y in top..top + outer_h {
        for x in left..left + outer_w {
            let inner = content_coverage(x, y, rect, radius);
            if inner == 1.0 {
                continue;
            }
            let outer = rounded_coverage(
                (x - left) as f32 + 0.5,
                (y - top) as f32 + 0.5,
                outer_w,
                outer_h,
                radius + width as f32,
            );
            // Difference of nested silhouettes, not an inset line over screenshot edge pixels.
            let alpha = (f32::from(color.0[3]) * (outer - inner).clamp(0.0, 1.0)).round() as u8;
            if alpha != 0 {
                canvas
                    .get_pixel_mut(x, y)
                    .blend(&Rgba([color.0[0], color.0[1], color.0[2], alpha]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Options {
        Options {
            corners: Corners::Off,
            stroke: false,
            shadow: false,
            ..Options::default()
        }
    }

    fn source(w: u32, h: u32, color: [u8; 4]) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba(color)))
    }

    fn pixel(frame: &Framed, x: u32, y: u32) -> [u8; 4] {
        frame.image.get_pixel(x, y).0
    }

    fn assert_boundary(frame: &Framed, background: Background) {
        let (w, h) = frame.image.dimensions();
        let want = background.rgba().0;
        for x in 0..w {
            assert_eq!(pixel(frame, x, 0), want, "top x={x}");
            assert_eq!(pixel(frame, x, h - 1), want, "bottom x={x}");
        }
        for y in 0..h {
            assert_eq!(pixel(frame, 0, y), want, "left y={y}");
            assert_eq!(pixel(frame, w - 1, y), want, "right y={y}");
        }
    }

    #[test]
    fn defaults_and_semantic_values_are_stable() {
        fn traits<T: Clone + Copy + std::fmt::Debug + PartialEq + Eq>(_: T) {}
        traits(Options::default());
        traits(Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        });
        traits(Background::default());
        traits(Padding::default());
        traits(Corners::default());
        assert_eq!(
            Options::default(),
            Options {
                background: Background::Lavender,
                padding: Padding::Standard,
                corners: Corners::Medium,
                stroke: true,
                shadow: false,
            }
        );
        assert_eq!(Background::default(), Background::Lavender);
        assert_eq!(Padding::default(), Padding::Standard);
        assert_eq!(Corners::default(), Corners::Medium);
        for (value, name) in [
            (Background::Mist, "mist"),
            (Background::Ink, "ink"),
            (Background::Lavender, "lavender"),
            (Background::Blue, "blue"),
        ] {
            assert_eq!(value.as_str(), name);
            assert_eq!(Background::from_str(name), Some(value));
        }
        for (value, name) in [
            (Padding::Compact, "compact"),
            (Padding::Standard, "standard"),
            (Padding::Wide, "wide"),
        ] {
            assert_eq!(value.as_str(), name);
            assert_eq!(Padding::from_str(name), Some(value));
        }
        for (value, name) in [
            (Corners::Off, "off"),
            (Corners::Small, "small"),
            (Corners::Medium, "medium"),
        ] {
            assert_eq!(value.as_str(), name);
            assert_eq!(Corners::from_str(name), Some(value));
        }
        for bad in ["", "0", "unknown", "Lavender", " standard", "medium "] {
            assert_eq!(Background::from_str(bad), None);
            assert_eq!(Padding::from_str(bad), None);
            assert_eq!(Corners::from_str(bad), None);
        }
    }

    #[test]
    fn backgrounds_are_exact_and_output_is_opaque_rgb() {
        for (background, rgb) in [
            (Background::Mist, [243, 244, 246]),
            (Background::Ink, [31, 41, 55]),
            (Background::Lavender, [238, 242, 255]),
            (Background::Blue, [219, 234, 254]),
        ] {
            let frame = apply(
                source(1, 1, [170, 20, 90, 0]),
                Options {
                    background,
                    ..plain()
                },
                None,
            )
            .unwrap();
            assert!(matches!(&frame.image, DynamicImage::ImageRgb8(_)));
            for p in frame.image.to_rgb8().pixels() {
                assert_eq!(p.0, rgb);
            }
            assert_boundary(&frame, background);
        }
    }

    #[test]
    fn padding_rounds_and_clamps_and_corner_presets_are_proportional() {
        for (padding, expected) in [
            (Padding::Compact, 12),
            (Padding::Standard, 20),
            (Padding::Wide, 30),
        ] {
            let got = layout(
                400,
                250,
                Options { padding, ..plain() },
                None,
                DEFAULT_BUDGET,
            )
            .unwrap();
            assert_eq!(
                got.content_rect,
                Rect {
                    x: expected,
                    y: expected,
                    width: 400,
                    height: 250
                }
            );
            assert_eq!(
                (got.canvas_width, got.canvas_height),
                (400 + 2 * expected, 250 + 2 * expected)
            );
        }
        assert_eq!(Padding::Standard.pixels(319), 26);
        assert_eq!(Padding::Standard.pixels(313), 25);
        assert_eq!(Padding::Wide.pixels(1), 12);
        assert_eq!(Padding::Wide.pixels(u32::MAX), 256);
        assert_eq!(Corners::Off.radius(100), 0.0);
        assert!((Corners::Small.radius(100) - 1.5).abs() < 0.0001);
        assert!((Corners::Medium.radius(100) - 3.0).abs() < 0.0001);
        assert_eq!(Corners::Small.radius(3000), 16.0);
        assert_eq!(Corners::Medium.radius(3000), 32.0);
        for short in [1, 2, 7, 100, u32::MAX] {
            assert!(Corners::Small.radius(short) <= short as f32 / 2.0);
            assert!(Corners::Medium.radius(short) <= short as f32 / 2.0);
        }
        assert_eq!(stroke_width(1), 1);
        assert_eq!(stroke_width(799), 1);
        assert_eq!(stroke_width(800), 2);
        assert_eq!(stroke_width(u32::MAX), 2);
    }

    #[test]
    fn tiny_and_narrow_images_keep_content_size_and_a_clean_boundary() {
        for (w, h) in [(1, 1), (1, 200), (200, 1), (2, 3), (3, 2), (7, 9)] {
            for corners in [Corners::Off, Corners::Small, Corners::Medium] {
                let options = Options {
                    corners,
                    shadow: true,
                    ..Options::default()
                };
                let frame = apply(source(w, h, [200, 60, 30, 255]), options, None).unwrap();
                assert_eq!(
                    (frame.content_rect.width, frame.content_rect.height),
                    (w, h)
                );
                assert_eq!(frame.image.dimensions(), (w + 24, h + 24));
                assert!(!frame.resized);
                assert_boundary(&frame, options.background);
            }
        }
    }

    #[test]
    fn integer_search_finds_the_largest_fitting_content_without_upscaling() {
        for (w, h) in [
            (1, 1),
            (1000, 500),
            (500, 1000),
            (100, 100),
            (1000, 1),
            (1, 1000),
        ] {
            for cap in [25, 26, 31, 64, 128, 250, 512, 2048] {
                for padding in [Padding::Compact, Padding::Standard, Padding::Wide] {
                    let options = Options { padding, ..plain() };
                    let got = layout(w, h, options, Some(cap), DEFAULT_BUDGET).unwrap();
                    assert!(got.canvas_width.max(got.canvas_height) <= cap);
                    assert!(got.content_rect.width <= w && got.content_rect.height <= h);
                    let chosen = got.content_rect.width.max(got.content_rect.height);
                    if chosen < w.max(h) {
                        let (nw, nh) = scaled_dimensions(w, h, chosen + 1).unwrap();
                        let (cw, ch, _) = geometry(nw, nh, padding).unwrap();
                        assert!(cw.max(ch) > cap, "{w}×{h}, cap={cap}, chosen={chosen}");
                        assert!(got.resized);
                    } else {
                        assert!(!got.resized);
                    }
                }
            }
        }
        let landscape = layout(4000, 2000, plain(), Some(1000), DEFAULT_BUDGET).unwrap();
        let portrait = layout(2000, 4000, plain(), Some(1000), DEFAULT_BUDGET).unwrap();
        assert_eq!(landscape.canvas_width, 1000);
        assert_eq!(portrait.canvas_height, 1000);
        assert_eq!(landscape.content_rect.width, portrait.content_rect.height);
        assert_eq!(landscape.content_rect.height, portrait.content_rect.width);
    }

    #[test]
    fn actual_canvas_obeys_cap_and_large_caps_do_not_upscale() {
        let frame = apply(source(120, 60, [80, 130, 210, 255]), plain(), Some(100)).unwrap();
        assert!(frame.resized);
        assert!(frame.image.width().max(frame.image.height()) <= 100);
        let no_upscale = apply(source(9, 5, [80, 130, 210, 255]), plain(), Some(1000)).unwrap();
        assert!(!no_upscale.resized);
        assert_eq!(
            (
                no_upscale.content_rect.width,
                no_upscale.content_rect.height
            ),
            (9, 5)
        );
        assert_eq!(
            pixel(
                &no_upscale,
                no_upscale.content_rect.x,
                no_upscale.content_rect.y
            ),
            [80, 130, 210, 255]
        );
    }

    #[test]
    fn impossible_empty_overflow_and_budget_layouts_fail_without_large_allocations() {
        assert!(layout(0, 1, plain(), None, DEFAULT_BUDGET).is_err());
        assert!(layout(1, 0, plain(), None, DEFAULT_BUDGET).is_err());
        for cap in [0, 1, 24] {
            assert!(layout(1, 1, plain(), Some(cap), DEFAULT_BUDGET).is_err());
        }
        assert_eq!(
            layout(1, 1, plain(), Some(25), DEFAULT_BUDGET)
                .unwrap()
                .canvas_width,
            25
        );
        assert!(layout(u32::MAX, 1, plain(), None, u64::MAX).is_err());
        assert!(layout(u32::MAX - 512, u32::MAX - 512, plain(), None, u64::MAX).is_err());
        assert!(checked_len(u32::MAX, u32::MAX, 4).is_err());
        assert!(layout(100_000, 100_000, plain(), None, DEFAULT_BUDGET).is_err());
        assert!(zeroed::<u8>(usize::MAX, "测试").is_err());
        assert!(apply(source(0, 0, [0; 4]), plain(), None).is_err());
        assert!(
            apply_with_budget(source(2, 2, [255; 4]), plain(), None, 1)
                .unwrap_err()
                .contains("预算")
        );
    }

    #[test]
    fn budget_counts_content_canvas_rgb_conversion_shadow_and_resize_scratch() {
        let options = Options {
            shadow: true,
            ..Options::default()
        };
        let got = layout(400, 250, options, None, DEFAULT_BUDGET).unwrap();
        let without_shadow = layout(
            400,
            250,
            Options {
                shadow: false,
                ..options
            },
            None,
            DEFAULT_BUDGET,
        )
        .unwrap();
        let canvas_area = u64::from(got.canvas_width) * u64::from(got.canvas_height);
        assert_eq!(
            without_shadow.working_bytes,
            400 * 250 * 4 + canvas_area * 7
        );
        assert_eq!(
            got.working_bytes - without_shadow.working_bytes,
            canvas_area * 8
        );
        assert!(layout(400, 250, options, None, got.working_bytes).is_ok());
        assert!(
            layout(400, 250, options, None, got.working_bytes - 1)
                .unwrap_err()
                .contains("预算")
        );
        let small = layout(400, 250, options, Some(200), DEFAULT_BUDGET).unwrap();
        let rect = small.content_rect;
        let plan = small.resize.unwrap();
        assert_eq!(
            small.working_bytes,
            u64::from(rect.width) * u64::from(rect.height) * 4
                + u64::from(small.canvas_width) * u64::from(small.canvas_height) * 15
                + u64::from(plan.width) * u64::from(plan.height) * 16
                + u64::from(plan.weights) * 8
        );
    }

    #[test]
    fn shared_corner_mask_preserves_rgb_and_existing_partial_alpha() {
        let mut rgba = [170, 70, 30, 128].repeat(128 * 96);
        round_corners(&mut rgba, 128, 96, 12.0);
        for p in rgba.as_chunks::<4>().0 {
            assert_eq!(&p[..3], &[170, 70, 30]);
            assert!(p[3] <= 128);
        }
        let alpha = |x: usize, y: usize| rgba[(y * 128 + x) * 4 + 3];
        for (x, y) in [(0, 0), (127, 0), (0, 95), (127, 95)] {
            assert_eq!(alpha(x, y), 0);
        }
        assert_eq!(alpha(64, 0), 128);
        assert_eq!(alpha(64, 48), 128);
        assert!(alpha(3, 3) > 0 && alpha(3, 3) < 128);
        assert_eq!(alpha(3, 3), alpha(124, 92));
        let mut bad = vec![7; 16];
        round_corners(&mut bad, u32::MAX, u32::MAX, 12.0);
        round_corners(&mut bad, 3, 3, 1.0);
        round_corners(&mut bad, 2, 2, f32::NAN);
        round_corners(&mut bad, 2, 2, 0.0);
        assert_eq!(bad, vec![7; 16]);
        let mut circle = [170, 70, 30, 128].repeat(10 * 10);
        round_corners(&mut circle, 10, 10, 100.0);
        assert_eq!(circle[3], 0);
        assert_eq!(circle[(4 * 10 + 4) * 4 + 3], 128);
    }

    #[test]
    fn framed_corners_blend_antialiasing_without_premultiplying_rgb() {
        let color = [210, 40, 20, 255];
        let options = Options {
            corners: Corners::Medium,
            ..plain()
        };
        let frame = apply(source(100, 100, color), options, None).unwrap();
        let r = frame.content_rect;
        assert_eq!(pixel(&frame, r.x, r.y), options.background.rgba().0);
        let alpha = (255.0 * rounded_coverage(1.5, 0.5, 100, 100, 3.0)).round() as u8;
        assert!(alpha > 0 && alpha < 255);
        let mut expected = options.background.rgba();
        expected.blend(&Rgba([color[0], color[1], color[2], alpha]));
        assert_eq!(pixel(&frame, r.x + 1, r.y), expected.0);
        assert_eq!(pixel(&frame, r.x + 50, r.y), color);
    }

    #[test]
    fn partial_alpha_uses_straight_source_over_on_every_background() {
        let color = [200, 40, 10, 128];
        for background in [
            Background::Mist,
            Background::Ink,
            Background::Lavender,
            Background::Blue,
        ] {
            let options = Options {
                background,
                stroke: true,
                shadow: true,
                ..plain()
            };
            let frame = apply(source(1, 1, color), options, None).unwrap();
            let got = pixel(&frame, frame.content_rect.x, frame.content_rect.y);
            for ((&got_channel, foreground), bg) in
                got[..3].iter().zip(color).zip(background.rgba().0)
            {
                let want = ((u32::from(foreground) * 128 + u32::from(bg) * 127) / 255) as u8;
                assert!(got_channel.abs_diff(want) <= 1, "{background:?}: {got:?}");
            }
            assert_eq!(got[3], 255);
        }
    }

    #[test]
    fn outside_stroke_preserves_all_source_edge_pixels_even_with_partial_alpha() {
        let rgba = RgbaImage::from_fn(60, 40, |x, y| {
            Rgba([
                x as u8 * 3,
                y as u8 * 5,
                90,
                if x & 1 == 0 { 128 } else { 255 },
            ])
        });
        let base = apply(DynamicImage::ImageRgba8(rgba.clone()), plain(), None).unwrap();
        let options = Options {
            stroke: true,
            ..plain()
        };
        let stroked = apply(DynamicImage::ImageRgba8(rgba), options, None).unwrap();
        let r = base.content_rect;
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                assert_eq!(pixel(&stroked, x, y), pixel(&base, x, y));
            }
        }
        assert_ne!(
            pixel(&stroked, r.x - 1, r.y + 20),
            options.background.rgba().0
        );
        assert_eq!(
            pixel(&stroked, r.x - 2, r.y + 20),
            options.background.rgba().0
        );
        assert_boundary(&stroked, options.background);
    }

    #[test]
    fn rounded_stroke_does_not_touch_fully_covered_content() {
        let options = Options {
            corners: Corners::Medium,
            stroke: true,
            ..plain()
        };
        let base = apply(
            source(100, 100, [240, 90, 10, 255]),
            Options {
                stroke: false,
                ..options
            },
            None,
        )
        .unwrap();
        let stroked = apply(source(100, 100, [240, 90, 10, 255]), options, None).unwrap();
        let rect = base.content_rect;
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                if content_coverage(x, y, rect, 3.0) == 1.0 {
                    assert_eq!(pixel(&stroked, x, y), pixel(&base, x, y));
                }
            }
        }
    }

    #[test]
    fn transparent_holes_and_translucent_interior_are_not_backed_by_shadow() {
        let rgba = RgbaImage::from_fn(80, 60, |x, y| {
            Rgba(if (20..60).contains(&x) && (15..45).contains(&y) {
                [170, 20, 80, if x < 40 { 0 } else { 128 }]
            } else {
                [210, 80, 30, 255]
            })
        });
        let options = Options {
            shadow: true,
            ..Options::default()
        };
        let base = apply(
            DynamicImage::ImageRgba8(rgba.clone()),
            Options {
                shadow: false,
                ..options
            },
            None,
        )
        .unwrap();
        let shaded = apply(DynamicImage::ImageRgba8(rgba), options, None).unwrap();
        let r = shaded.content_rect;
        for y in 15..45 {
            for x in 20..60 {
                assert_eq!(
                    pixel(&shaded, r.x + x, r.y + y),
                    pixel(&base, r.x + x, r.y + y)
                );
                if x < 40 {
                    assert_eq!(
                        pixel(&shaded, r.x + x, r.y + y),
                        options.background.rgba().0
                    );
                }
            }
        }
        assert_ne!(
            pixel(&shaded, r.x + 40, r.y + r.height + 2),
            pixel(&base, r.x + 40, r.y + r.height + 2)
        );
    }

    #[test]
    fn shadow_is_soft_finite_offset_and_leaves_the_canvas_boundary_pure() {
        for background in [
            Background::Mist,
            Background::Ink,
            Background::Lavender,
            Background::Blue,
        ] {
            let options = Options {
                background,
                shadow: true,
                ..plain()
            };
            let frame = apply(source(120, 60, [180, 50, 20, 0]), options, None).unwrap();
            let r = frame.content_rect;
            for y in r.y..r.y + r.height {
                for x in r.x..r.x + r.width {
                    assert_eq!(pixel(&frame, x, y), background.rgba().0);
                }
            }
            let below = pixel(&frame, r.x + 60, r.y + r.height + 1);
            let above = pixel(&frame, r.x + 60, r.y - 1);
            assert_ne!(below, background.rgba().0);
            assert!(below[1] < above[1], "downward offset: {below:?}, {above:?}");
            assert_boundary(&frame, background);
        }
    }

    #[test]
    fn shrinking_transparent_input_does_not_leak_invisible_blue_into_red_edges() {
        let rgba = RgbaImage::from_fn(80, 40, |x, _| {
            if x < 40 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 0])
            }
        });
        let frame = apply(DynamicImage::ImageRgba8(rgba), plain(), Some(60)).unwrap();
        assert!(frame.resized);
        let rect = frame.content_rect;
        let mut partial = false;
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                let p = pixel(&frame, x, y);
                assert!(
                    p[0] >= 238,
                    "red or lavender background, never an invisible blue fringe: {p:?}"
                );
                partial |= p[1] > 0 && p[1] < 242;
            }
        }
        assert!(
            partial,
            "exercise partially transparent Lanczos edge pixels"
        );
    }

    #[test]
    fn fallible_lanczos_matches_the_premultiplied_image_resampler() {
        for (sw, sh, dw, dh) in [
            (17, 11, 9, 6),
            (11, 17, 6, 9),
            (1, 31, 1, 7),
            (31, 1, 7, 1),
            (3, 2, 1, 1),
        ] {
            let rgba = RgbaImage::from_fn(sw, sh, |x, y| {
                Rgba([
                    (x * 13 + y * 7) as u8,
                    (x * 3 + y * 17) as u8,
                    (x * 19 + y * 11) as u8,
                    (x * 23 + y * 31) as u8,
                ])
            });
            // image::resize explicitly requires premultiplied alpha. Use float channels to
            // avoid quantizing the reference before filtering, then restore straight RGBA.
            let premultiplied = ImageBuffer::<Rgba<f32>, Vec<f32>>::from_fn(sw, sh, |x, y| {
                let p = rgba.get_pixel(x, y).0.map(|v| f32::from(v) / 255.0);
                Rgba([p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
            });
            let expected = image::imageops::resize(
                &premultiplied,
                dw,
                dh,
                image::imageops::FilterType::Lanczos3,
            );
            let plan = ResizePlan::new(sw, sh, dw, dh).unwrap();
            let got = resize_rgba(&DynamicImage::ImageRgba8(rgba), dw, dh, plan).unwrap();
            for (got, expected) in got.pixels().zip(expected.pixels()) {
                let p = expected.0;
                let straight = if p[3] > 0.0 {
                    [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
                } else {
                    [0.0; 4]
                };
                let expected_channels =
                    straight.map(|v| (v * 255.0).clamp(0.0, 255.0).round() as u8);
                for (got_channel, expected_channel) in got.0.into_iter().zip(expected_channels) {
                    assert!(
                        got_channel.abs_diff(expected_channel) <= 1,
                        "{sw}×{sh} → {dw}×{dh}: {got:?}, {expected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn rgb_and_overlong_rgba_sources_are_supported_without_changing_corner_geometry() {
        let rgb = RgbImage::from_pixel(100, 100, image::Rgb([90, 170, 210]));
        let options = Options {
            corners: Corners::Medium,
            ..plain()
        };
        let frame = apply(DynamicImage::ImageRgb8(rgb), options, None).unwrap();
        assert_eq!(
            pixel(&frame, frame.content_rect.x + 50, frame.content_rect.y + 50),
            [90, 170, 210, 255]
        );
        let mut raw = [90, 170, 210, 255].repeat(100 * 100);
        raw.extend_from_slice(&[0; 16]);
        let overlong = RgbaImage::from_raw(100, 100, raw).unwrap();
        let other = apply(DynamicImage::ImageRgba8(overlong), options, None).unwrap();
        assert_eq!(frame.image, other.image);
    }

    #[test]
    fn every_400_by_250_style_preview_fits_the_four_mib_renderer_budget() {
        const PREVIEW_BUDGET: u64 = 4 * 1024 * 1024;
        for padding in [Padding::Compact, Padding::Standard, Padding::Wide] {
            let options = Options {
                padding,
                shadow: true,
                ..Options::default()
            };
            let got = layout(400, 250, options, None, PREVIEW_BUDGET).unwrap();
            assert!(got.working_bytes <= PREVIEW_BUDGET);
            let frame = apply_with_budget(
                source(400, 250, [240, 240, 245, 255]),
                options,
                None,
                PREVIEW_BUDGET,
            )
            .unwrap();
            assert_eq!(
                (frame.content_rect.width, frame.content_rect.height),
                (400, 250)
            );
            assert!(!frame.resized);
            assert_boundary(&frame, options.background);
        }
    }
}
