//! Full-image preview, not a comparison or a new compression pipeline.
//! Decode once off-thread; paint straight RGBA directly without a zoom-sized allocation.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use cpui::Waker;
use image::{ColorType, ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::compress::{self, Codec, InputKind, Output};

const MAX_ENCODED: u64 = 64 * 1024 * 1024;
const MAX_EDGE: u32 = 16_384;
const WORK_BUDGET: u64 = 256 * 1024 * 1024;
const CACHE_BUDGET: usize = 128 * 1024 * 1024;
const CACHE_ENTRIES: usize = 2;
const MIN_ZOOM: f64 = 0.05;
const MAX_ZOOM: f64 = 8.0;

#[derive(Clone, Debug)]
pub enum Source {
    Original(PathBuf),
    Output(Arc<Output>),
}

impl Source {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Original(a), Self::Original(b)) => a == b,
            (Self::Output(a), Self::Output(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub codec: Codec,
    pub encoded_bytes: u64,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

#[derive(Clone)]
pub enum LoadState {
    Loading,
    Ready(Arc<Image>),
    Failed(String),
}

#[derive(Clone)]
pub struct Current {
    pub id: u64,
    pub source: Source,
    pub state: LoadState,
    generation: u64,
}

#[derive(Clone)]
struct Request {
    id: u64,
    source: Source,
    generation: u64,
}

struct Task {
    request: Request,
    rx: Receiver<Result<Image, String>>,
}

/// A worker disconnect also wakes the UI (including unwinding), not just successful decoding.
struct WakeOnFinish(Waker);

impl Drop for WakeOnFinish {
    fn drop(&mut self) {
        self.0.wake();
    }
}

struct Cached {
    id: u64,
    source: Source,
    image: Arc<Image>,
}

/// At most one decode and one latest request, even when a modal is closed and reopened.
/// Cache entries are accepted current representations, never late background results.
pub struct Controller {
    current: Option<Current>,
    generation: u64,
    task: Option<Task>,
    queued: Option<Request>,
    cache: Vec<Cached>,
    cache_budget: usize,
    pub view: View,
    pub drag: Option<(f32, f32)>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            current: None,
            generation: 0,
            task: None,
            queued: None,
            cache: Vec::new(),
            cache_budget: CACHE_BUDGET,
            view: View::default(),
            drag: None,
        }
    }
}

impl Controller {
    pub fn current(&self) -> Option<&Current> {
        self.current.as_ref()
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Call only with the representation currently owned by the stable queue ID.
    pub fn select(&mut self, id: u64, source: Source) -> bool {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.id == id && current.source.same(&source))
        {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.view = View::default();
        self.drag = None;
        let cached = self
            .cache
            .iter()
            .position(|cached| cached.id == id && cached.source.same(&source));
        let state = if let Some(index) = cached {
            let cached = self.cache.remove(index);
            let image = Arc::clone(&cached.image);
            self.cache.push(cached);
            LoadState::Ready(image)
        } else {
            LoadState::Loading
        };
        self.queued = matches!(state, LoadState::Loading).then(|| Request {
            id,
            source: source.clone(),
            generation: self.generation,
        });
        self.current = Some(Current {
            id,
            source,
            state,
            generation: self.generation,
        });
        true
    }

    pub fn close(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.current = None;
        self.queued = None;
        self.cache.clear();
        self.view = View::default();
        self.drag = None;
        // Keep the in-flight receiver until completion: reopening must not add another worker.
    }

    pub fn forget(&mut self, id: u64) {
        self.cache.retain(|cached| cached.id != id);
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.id == id)
        {
            self.close();
        }
    }

    fn matches(&self, request: &Request) -> bool {
        self.current.as_ref().is_some_and(|current| {
            current.id == request.id
                && current.generation == request.generation
                && current.source.same(&request.source)
        })
    }

    fn accept(&mut self, request: &Request, result: Result<Image, String>) {
        if !self.matches(request) {
            return;
        }
        let state = match result {
            Ok(image) => {
                let image = Arc::new(image);
                let bytes = image.rgba.len();
                if bytes <= self.cache_budget {
                    while !self.cache.is_empty()
                        && (self.cache.len() >= CACHE_ENTRIES
                            || self
                                .cache
                                .iter()
                                .map(|entry| entry.image.rgba.len())
                                .sum::<usize>()
                                > self.cache_budget - bytes)
                    {
                        self.cache.remove(0);
                    }
                    self.cache.push(Cached {
                        id: request.id,
                        source: request.source.clone(),
                        image: Arc::clone(&image),
                    });
                }
                LoadState::Ready(image)
            }
            Err(error) => LoadState::Failed(error),
        };
        self.current
            .as_mut()
            .expect("validated current request")
            .state = state;
    }

    /// The application synchronizes queue status before this call, especially Original -> Done.
    pub fn poll(&mut self) {
        let Some(task) = &self.task else {
            return;
        };
        let result = match task.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("预览解码线程意外退出".to_owned()),
        };
        let task = self.task.take().expect("polled existing task");
        self.accept(&task.request, result);
    }

    pub fn pump(&mut self, waker: Waker) {
        if self.task.is_some() {
            return;
        }
        let Some(request) = self.queued.take() else {
            return;
        };
        if !self.matches(&request) {
            return;
        }
        let source = request.source.clone();
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("anypic-preview".to_owned())
            .spawn(move || {
                let _wake = WakeOnFinish(waker);
                let _ = tx.send(decode_source(&source));
            }) {
            Ok(_) => self.task = Some(Task { request, rx }),
            Err(error) => self.accept(&request, Err(format!("无法启动预览解码：{error}"))),
        }
    }

    #[cfg(test)]
    pub(crate) fn hold_decode(&mut self) -> mpsc::Sender<Result<Image, String>> {
        assert!(self.task.is_none());
        let request = self.queued.take().expect("queued preview request");
        let (tx, rx) = mpsc::channel();
        self.task = Some(Task { request, rx });
        tx
    }

    #[cfg(test)]
    pub(crate) fn set_ready(&mut self, image: Image) {
        assert!(self.task.is_none());
        let request = self.queued.take().expect("queued preview request");
        self.accept(&request, Ok(image));
    }
}

fn check_encoded(len: u64) -> Result<(), String> {
    if len > MAX_ENCODED {
        Err("图片超过 64 MiB 预览读取限制；仍可处理或导出已有结果".to_owned())
    } else {
        Ok(())
    }
}

fn decode_source(source: &Source) -> Result<Image, String> {
    match source {
        Source::Output(output) => decode(&output.bytes),
        Source::Original(path) => {
            let file = File::open(path).map_err(|error| format!("无法读取原图：{error}"))?;
            let len = file
                .metadata()
                .map_err(|error| format!("无法读取原图大小：{error}"))?
                .len();
            check_encoded(len)?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len as usize + 1)
                .map_err(|_| "无法分配原图读取缓冲".to_owned())?;
            file.take(MAX_ENCODED + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("无法读取原图：{error}"))?;
            decode(&bytes)
        }
    }
}

fn layout(
    width: u32,
    height: u32,
    color: ColorType,
    budget: u64,
) -> Result<(usize, usize), String> {
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return Err("图片尺寸无效或超过 16,384 px 预览单边限制".to_owned());
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| "预览像素尺寸溢出".to_owned())?;
    let native = pixels
        .checked_mul(u64::from(color.bytes_per_pixel()))
        .ok_or_else(|| "预览解码尺寸溢出".to_owned())?;
    let rgba = pixels
        .checked_mul(4)
        .ok_or_else(|| "预览 RGBA 尺寸溢出".to_owned())?;
    let working = native
        .checked_add(rgba)
        .ok_or_else(|| "预览缓冲尺寸溢出".to_owned())?;
    if working > budget || rgba > CACHE_BUDGET as u64 || native > isize::MAX as u64 {
        return Err("图片超过预览像素预算；请先缩放处理，或直接导出已有结果".to_owned());
    }
    Ok((native as usize, rgba as usize))
}

fn zeroed(len: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| "无法分配预览像素缓冲".to_owned())?;
    bytes.resize(len, 0);
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    check_encoded(bytes.len() as u64)?;
    let kind = compress::sniff(bytes).ok_or_else(|| "不是 JPEG / PNG 图片".to_owned())?;
    if kind == InputKind::Png && compress::is_apng(bytes) {
        return Err("APNG 动图暂不支持预览".to_owned());
    }
    let (format, codec) = match kind {
        InputKind::Jpeg => (ImageFormat::Jpeg, Codec::Jpeg),
        InputKind::Png => (ImageFormat::Png, Codec::Png),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(WORK_BUDGET);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|error| format!("预览解码失败：{error}"))?;
    let (width, height) = decoder.dimensions();
    let color = decoder.color_type();
    let (native_len, rgba_len) = layout(width, height, color, WORK_BUDGET)?;
    if decoder.total_bytes() != native_len as u64 {
        return Err("预览解码像素长度不符".to_owned());
    }
    let mut native = zeroed(native_len)?;
    decoder
        .read_image(&mut native)
        .map_err(|error| format!("预览解码失败：{error}"))?;
    let rgba = if color == ColorType::Rgba8 {
        native
    } else {
        let mut rgba = zeroed(rgba_len)?;
        convert_rgba(&native, color, &mut rgba)?;
        rgba
    };
    Ok(Image {
        width,
        height,
        codec,
        encoded_bytes: bytes.len() as u64,
        rgba,
    })
}

/// JPEG/PNG decoders produce integer channels. 16-bit `read_image` samples are native-endian;
/// conversion uses image's rounded u16 -> u8 rule without allocating another DynamicImage.
fn convert_rgba(native: &[u8], color: ColorType, rgba: &mut [u8]) -> Result<(), String> {
    let (channels, sixteen, alpha) = match color {
        ColorType::L8 => (1, false, false),
        ColorType::La8 => (2, false, true),
        ColorType::Rgb8 => (3, false, false),
        ColorType::La16 => (2, true, true),
        ColorType::L16 => (1, true, false),
        ColorType::Rgb16 => (3, true, false),
        ColorType::Rgba16 => (4, true, true),
        _ => return Err("预览不支持该像素类型".to_owned()),
    };
    let stride = channels * if sixteen { 2 } else { 1 };
    if !rgba.len().is_multiple_of(4)
        || native.len() / stride != rgba.len() / 4
        || !native.len().is_multiple_of(stride)
    {
        return Err("预览颜色转换长度不符".to_owned());
    }
    for (pixel, target) in native.chunks_exact(stride).zip(rgba.as_chunks_mut::<4>().0) {
        let sample = |index: usize| {
            if sixteen {
                let value = u16::from_ne_bytes([pixel[index * 2], pixel[index * 2 + 1]]);
                ((u32::from(value) + 128) / 257) as u8
            } else {
                pixel[index]
            }
        };
        let (red, green, blue) = if channels <= 2 {
            let gray = sample(0);
            (gray, gray, gray)
        } else {
            (sample(0), sample(1), sample(2))
        };
        *target = [
            red,
            green,
            blue,
            if alpha { sample(channels - 1) } else { 255 },
        ];
    }
    Ok(())
}

/// Window logical size and device pixels per logical pixel.
#[derive(Clone, Copy)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
    pub dpp: f64,
}

impl Viewport {
    fn valid(self, image: (u32, u32)) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.dpp.is_finite()
            && self.width > 0.0
            && self.height > 0.0
            && self.dpp > 0.0
            && image.0 > 0
            && image.1 > 0
    }

    fn fit(self, image: (u32, u32)) -> f64 {
        (self.width * self.dpp / f64::from(image.0))
            .min(self.height * self.dpp / f64::from(image.1))
            .min(1.0)
    }
}

/// Zoom is device pixels per image pixel. The normalized image-space center survives resizing.
#[derive(Clone, Copy)]
pub struct View {
    zoom: Option<f64>,
    center: (f64, f64),
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: None,
            center: (0.5, 0.5),
        }
    }
}

impl View {
    /// Stable custom-paint revision without hashing or copying the full image.
    pub fn revision(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        (
            self.zoom.map(f64::to_bits),
            self.center.0.to_bits(),
            self.center.1.to_bits(),
        )
            .hash(&mut hash);
        hash.finish()
    }

    pub fn fit(&mut self) {
        *self = Self::default();
    }

    pub fn actual(&mut self) {
        self.zoom = Some(1.0);
        self.center = (0.5, 0.5);
    }

    pub fn zoom(&self, image: (u32, u32), viewport: Viewport) -> Option<f64> {
        if !viewport.valid(image) {
            return None;
        }
        let fit = viewport.fit(image);
        let zoom = self.zoom.unwrap_or(fit).clamp(fit.min(MIN_ZOOM), MAX_ZOOM);
        (zoom.is_finite() && zoom > 0.0).then_some(zoom)
    }

    fn center(&self, image: (u32, u32), viewport: Viewport, zoom: f64) -> (f64, f64) {
        let bound = |center: f64, logical: f64, pixels: u32| {
            let radius = logical * viewport.dpp / (2.0 * f64::from(pixels) * zoom);
            if radius >= 0.5 {
                0.5
            } else {
                center.clamp(radius, 1.0 - radius)
            }
        };
        (
            bound(self.center.0, viewport.width, image.0),
            bound(self.center.1, viewport.height, image.1),
        )
    }

    /// Destination is local to the preview viewport. Painting is read-only, even on resize.
    pub fn destination(
        &self,
        image: (u32, u32),
        viewport: Viewport,
    ) -> Option<(f32, f32, f32, f32)> {
        let zoom = self.zoom(image, viewport)?;
        let center = self.center(image, viewport, zoom);
        let width = f64::from(image.0) * zoom / viewport.dpp;
        let height = f64::from(image.1) * zoom / viewport.dpp;
        let values = [
            viewport.width / 2.0 - center.0 * width,
            viewport.height / 2.0 - center.1 * height,
            width,
            height,
        ];
        if values
            .iter()
            .any(|value| !value.is_finite() || value.abs() > f64::from(f32::MAX))
        {
            return None;
        }
        Some((
            values[0] as f32,
            values[1] as f32,
            values[2] as f32,
            values[3] as f32,
        ))
    }

    pub fn wheel(
        &mut self,
        image: (u32, u32),
        viewport: Viewport,
        pointer: (f32, f32),
        scroll: f32,
    ) {
        if !pointer.0.is_finite() || !pointer.1.is_finite() || !scroll.is_finite() || scroll == 0.0
        {
            return;
        }
        let Some(old_zoom) = self.zoom(image, viewport) else {
            return;
        };
        let center = self.center(image, viewport, old_zoom);
        let old_scale = old_zoom / viewport.dpp;
        let source = (
            center.0 * f64::from(image.0)
                + (f64::from(pointer.0) - viewport.width / 2.0) / old_scale,
            center.1 * f64::from(image.1)
                + (f64::from(pointer.1) - viewport.height / 2.0) / old_scale,
        );
        let zoom = (old_zoom * (-f64::from(scroll) / 240.0).clamp(-2.0, 2.0).exp())
            .clamp(viewport.fit(image).min(MIN_ZOOM), MAX_ZOOM);
        let scale = zoom / viewport.dpp;
        self.zoom = Some(zoom);
        self.center = (
            (source.0 - (f64::from(pointer.0) - viewport.width / 2.0) / scale) / f64::from(image.0),
            (source.1 - (f64::from(pointer.1) - viewport.height / 2.0) / scale)
                / f64::from(image.1),
        );
        self.center = self.center(image, viewport, zoom);
    }

    pub fn pan(&mut self, image: (u32, u32), viewport: Viewport, delta: (f32, f32)) {
        if !delta.0.is_finite() || !delta.1.is_finite() {
            return;
        }
        let Some(zoom) = self.zoom(image, viewport) else {
            return;
        };
        let center = self.center(image, viewport, zoom);
        self.center = (
            center.0 - f64::from(delta.0) * viewport.dpp / (f64::from(image.0) * zoom),
            center.1 - f64::from(delta.1) * viewport.dpp / (f64::from(image.1) * zoom),
        );
        self.center = self.center(image, viewport, zoom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba, RgbaImage};

    fn png() -> Vec<u8> {
        let pixels = RgbaImage::from_fn(4, 3, |x, y| {
            Rgba([
                x as u8 * 40,
                y as u8 * 80,
                120,
                if x == 0 { 0 } else { 128 },
            ])
        });
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(pixels)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn source() -> Source {
        Source::Original(PathBuf::from("source.png"))
    }
    fn viewport(dpp: f64) -> Viewport {
        Viewport {
            width: 400.0,
            height: 300.0,
            dpp,
        }
    }
    fn small_image(value: u8) -> Image {
        Image {
            width: 2,
            height: 2,
            codec: Codec::Png,
            encoded_bytes: 10,
            rgba: vec![value; 16],
        }
    }

    #[test]
    fn preview_png_is_the_full_straight_rgba_not_a_thumbnail() {
        let bytes = png();
        let image = decode(&bytes).unwrap();
        assert_eq!(image.size(), (4, 3));
        assert_eq!(image.codec, Codec::Png);
        assert_eq!(image.encoded_bytes, bytes.len() as u64);
        assert_eq!(
            image.rgba,
            image::load_from_memory(&bytes)
                .unwrap()
                .to_rgba8()
                .into_raw()
        );
        assert_eq!(&image.rgba[0..4], &[0, 0, 120, 0]);
    }

    #[test]
    fn preview_jpeg_pixels_match_the_encoded_result() {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(15, 9, Rgba([31, 97, 231, 255])))
            .to_rgb8()
            .write_to(&mut out, ImageFormat::Jpeg)
            .unwrap();
        let bytes = out.into_inner();
        let image = decode(&bytes).unwrap();
        assert_eq!(image.codec, Codec::Jpeg);
        assert_eq!(
            image.rgba,
            image::load_from_memory(&bytes)
                .unwrap()
                .to_rgba8()
                .into_raw()
        );
    }

    #[test]
    fn sixteen_bit_png_matches_images_rounded_display_conversion() {
        let pixels = image::ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(4, 2, |x, y| {
            Rgba([x as u16 * 16_000, y as u16 * 40_000, 32_768, 12_345])
        });
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba16(pixels)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        let bytes = out.into_inner();
        assert_eq!(
            decode(&bytes).unwrap().rgba,
            image::load_from_memory(&bytes)
                .unwrap()
                .to_rgba8()
                .into_raw()
        );
    }

    #[test]
    fn grayscale_and_partial_alpha_conversion_is_not_premultiplied() {
        let mut rgba = [0; 8];
        convert_rgba(&[33, 0, 199, 128], ColorType::La8, &mut rgba).unwrap();
        assert_eq!(rgba, [33, 33, 33, 0, 199, 199, 199, 128]);
        assert!(convert_rgba(&[33], ColorType::La8, &mut rgba).is_err());
    }

    #[test]
    fn bad_and_animated_inputs_are_rejected_without_a_partial_preview() {
        for bytes in [
            b"".as_slice(),
            b"not an image",
            &[0xff, 0xd8, 0xff],
            b"\x89PNG\r\n\x1a\n",
        ] {
            assert!(decode(bytes).is_err());
        }
        let bytes = png();
        let mut animated = bytes[..33].to_vec();
        animated.extend_from_slice(&8u32.to_be_bytes());
        animated.extend_from_slice(b"acTL");
        animated.extend_from_slice(&[0; 12]);
        animated.extend_from_slice(&bytes[33..]);
        assert!(decode(&animated).unwrap_err().contains("APNG"));
    }

    #[test]
    fn pixel_and_read_limits_fail_before_any_full_allocation() {
        assert!(check_encoded(MAX_ENCODED + 1).is_err());
        assert!(layout(0, 10, ColorType::Rgba8, WORK_BUDGET).is_err());
        assert!(layout(u32::MAX, u32::MAX, ColorType::Rgba16, u64::MAX).is_err());
        assert!(layout(16_384, 16_384, ColorType::Rgba8, WORK_BUDGET).is_err());
        assert!(layout(4, 3, ColorType::Rgba16, 143).is_err());
        assert_eq!(layout(4, 3, ColorType::Rgba16, 144).unwrap(), (96, 48));
    }

    #[test]
    fn actual_size_uses_one_image_pixel_per_device_pixel() {
        for dpp in [1.0, 1.25, 1.5, 2.0] {
            let mut view = View::default();
            view.actual();
            let (_, _, width, height) = view.destination((600, 400), viewport(dpp)).unwrap();
            assert!((f64::from(width) * dpp - 600.0).abs() < 0.0001);
            assert!((f64::from(height) * dpp - 400.0).abs() < 0.0001);
            assert_eq!(view.zoom((600, 400), viewport(dpp)), Some(1.0));
        }
    }

    #[test]
    fn fit_centers_small_images_and_handles_thin_images() {
        let view = View::default();
        assert_eq!(
            view.destination((20, 10), viewport(1.0)),
            Some((190.0, 145.0, 20.0, 10.0))
        );
        for size in [(1, 16_384), (16_384, 1), (1, 1)] {
            let (_, _, w, h) = view.destination(size, viewport(2.0)).unwrap();
            assert!(w > 0.0 && h > 0.0 && w <= 400.0 && h <= 300.0);
        }
    }

    #[test]
    fn wheel_keeps_the_image_point_under_the_cursor_when_not_clamped() {
        let image = (1200, 900);
        let viewport = viewport(2.0);
        let mut view = View::default();
        view.actual();
        let pointer = (220.0, 140.0);
        let before = view.destination(image, viewport).unwrap();
        let pixel_before = (
            (pointer.0 - before.0) * image.0 as f32 / before.2,
            (pointer.1 - before.1) * image.1 as f32 / before.3,
        );
        view.wheel(image, viewport, pointer, -80.0);
        let after = view.destination(image, viewport).unwrap();
        let pixel_after = (
            (pointer.0 - after.0) * image.0 as f32 / after.2,
            (pointer.1 - after.1) * image.1 as f32 / after.3,
        );
        assert!((pixel_before.0 - pixel_after.0).abs() < 0.0001);
        assert!((pixel_before.1 - pixel_after.1).abs() < 0.0001);
    }

    #[test]
    fn pan_and_resizing_cannot_lose_the_image() {
        let mut view = View::default();
        view.actual();
        let image = (1200, 900);
        view.pan(image, viewport(1.0), (f32::MAX, -f32::MAX));
        let (x, y, w, h) = view.destination(image, viewport(1.0)).unwrap();
        assert!(x <= 0.0 && y <= 0.0 && x + w >= 400.0 && y + h >= 300.0);
        let larger = Viewport {
            width: 1800.0,
            height: 1200.0,
            dpp: 1.0,
        };
        assert_eq!(
            view.destination(image, larger),
            Some((300.0, 150.0, 1200.0, 900.0))
        );
        view.fit();
        assert_eq!(
            view.destination(image, viewport(1.0)),
            Some((0.0, 0.0, 400.0, 300.0))
        );
    }

    #[test]
    fn invalid_geometry_and_nonfinite_input_are_ignored() {
        let mut view = View::default();
        let before = view.destination((1200, 900), viewport(1.0));
        view.wheel((1200, 900), viewport(1.0), (f32::NAN, 1.0), 3.0);
        view.pan((1200, 900), viewport(1.0), (f32::INFINITY, 0.0));
        assert_eq!(view.destination((1200, 900), viewport(1.0)), before);
        for dpp in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(view.destination((1, 1), viewport(dpp)).is_none());
        }
        assert!(view.destination((0, 1), viewport(1.0)).is_none());
    }

    #[test]
    fn navigation_coalesces_and_late_decodes_are_not_cached() {
        let mut controller = Controller::default();
        controller.select(1, source());
        let tx = controller.hold_decode();
        controller.select(2, source());
        controller.select(3, source());
        assert_eq!(controller.queued.as_ref().unwrap().id, 3);
        controller.pump(Waker::new(|| {}));
        assert_eq!(controller.task.as_ref().unwrap().request.id, 1);
        tx.send(Ok(small_image(1))).unwrap();
        controller.poll();
        assert!(controller.task.is_none() && controller.cache.is_empty());
        assert!(matches!(
            controller.current().unwrap().state,
            LoadState::Loading
        ));
        assert_eq!(controller.current().unwrap().id, 3);
    }

    #[test]
    fn close_retains_the_worker_but_releases_every_cached_pixel() {
        let mut controller = Controller::default();
        controller.select(1, source());
        controller.set_ready(small_image(1));
        controller.select(2, source());
        let tx = controller.hold_decode();
        controller.close();
        assert!(!controller.is_open() && controller.cache.is_empty() && controller.task.is_some());
        controller.select(3, source());
        controller.pump(Waker::new(|| {}));
        assert_eq!(controller.task.as_ref().unwrap().request.id, 2);
        tx.send(Ok(small_image(2))).unwrap();
        controller.poll();
        assert!(controller.cache.is_empty());
        assert!(matches!(
            controller.current().unwrap().state,
            LoadState::Loading
        ));
    }

    #[test]
    fn cache_has_both_byte_and_entry_limits_and_is_lru() {
        let mut controller = Controller {
            cache_budget: 32,
            ..Controller::default()
        };
        for id in [1, 2] {
            controller.select(id, source());
            controller.set_ready(small_image(id as u8));
        }
        controller.select(1, source());
        assert!(matches!(
            controller.current().unwrap().state,
            LoadState::Ready(_)
        ));
        controller.select(3, source());
        controller.set_ready(small_image(3));
        assert_eq!(
            controller
                .cache
                .iter()
                .map(|cached| cached.id)
                .collect::<Vec<_>>(),
            [1, 3]
        );
        assert_eq!(
            controller
                .cache
                .iter()
                .map(|cached| cached.image.rgba.len())
                .sum::<usize>(),
            32
        );
        controller.forget(1);
        assert_eq!(controller.cache.len(), 1);
        controller.forget(3);
        assert!(!controller.is_open() && controller.cache.is_empty());
    }

    #[test]
    fn stale_output_and_original_to_output_transition_cannot_win() {
        let bytes = png();
        let output = Arc::new(
            compress::compress_bytes(
                &bytes,
                &compress::Settings {
                    format: compress::OutputFormat::Png,
                    resize_long_edge: None,
                    target_bytes: None,
                    frame: None,
                },
            )
            .unwrap(),
        );
        let mut controller = Controller::default();
        controller.select(1, source());
        let tx = controller.hold_decode();
        controller.select(1, Source::Output(Arc::clone(&output)));
        tx.send(Ok(small_image(9))).unwrap();
        controller.poll();
        assert!(matches!(
            controller.current().unwrap().state,
            LoadState::Loading
        ));
        controller.set_ready(decode(&output.bytes).unwrap());
        assert!(!controller.select(1, Source::Output(Arc::clone(&output))));
        assert!(controller.select(1, Source::Output(Arc::new((*output).clone()))));
        assert!(matches!(
            controller.current().unwrap().state,
            LoadState::Loading
        ));
    }

    #[test]
    fn real_worker_decodes_output_and_wakes_without_reading_any_original_path() {
        let bytes = png();
        let output = Arc::new(
            compress::compress_bytes(
                &bytes,
                &compress::Settings {
                    format: compress::OutputFormat::Png,
                    resize_long_edge: None,
                    target_bytes: None,
                    frame: None,
                },
            )
            .unwrap(),
        );
        let mut controller = Controller::default();
        controller.select(10, Source::Output(Arc::clone(&output)));
        let (tx, rx) = mpsc::channel();
        controller.pump(Waker::new(move || {
            let _ = tx.send(());
        }));
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("decode did not wake");
        controller.poll();
        let LoadState::Ready(image) = &controller.current().unwrap().state else {
            panic!("output decode failed")
        };
        assert_eq!(
            image.rgba,
            image::load_from_memory(&output.bytes)
                .unwrap()
                .to_rgba8()
                .into_raw()
        );
        assert!(controller.task.is_none() && controller.queued.is_none());
    }

    #[test]
    fn real_worker_read_failure_wakes_and_leaves_a_visible_preview_error() {
        let mut controller = Controller::default();
        controller.select(
            10,
            Source::Original(
                std::env::temp_dir()
                    .join(format!("anypic-nonexistent-preview-{}", std::process::id())),
            ),
        );
        let (tx, rx) = mpsc::channel();
        controller.pump(Waker::new(move || {
            let _ = tx.send(());
        }));
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("failed read did not wake");
        controller.poll();
        assert!(
            matches!(&controller.current().unwrap().state, LoadState::Failed(message) if message.contains("无法读取原图"))
        );
    }

    #[test]
    fn jpeg_exif_orientation_does_not_change_preview_geometry() {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(15, 9, Rgba([100, 150, 200, 255])))
            .to_rgb8()
            .write_to(&mut out, ImageFormat::Jpeg)
            .unwrap();
        let bytes = out.into_inner();
        // TIFF little-endian IFD with orientation=6 (90 degrees). Preview intentionally retains
        // the same encoded pixel orientation as compression and clipboard, not a new policy.
        let exif = [
            b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1,
            0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut tagged = bytes[..2].to_vec();
        tagged.extend_from_slice(&[0xff, 0xe1]);
        tagged.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        tagged.extend_from_slice(&exif);
        tagged.extend_from_slice(&bytes[2..]);
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&tagged)).unwrap();
        assert_eq!(
            decoder.orientation().unwrap(),
            image::metadata::Orientation::Rotate90
        );
        assert_eq!(decode(&tagged).unwrap().size(), (15, 9));
        assert_eq!(decode(&tagged).unwrap().rgba, decode(&bytes).unwrap().rgba);
    }

    #[test]
    fn current_worker_disconnect_is_a_visible_error_not_forever_loading() {
        let mut controller = Controller::default();
        controller.select(1, source());
        drop(controller.hold_decode());
        controller.poll();
        assert!(
            matches!(&controller.current().unwrap().state, LoadState::Failed(error) if error.contains("线程"))
        );
        assert!(controller.task.is_none());
    }
}
