//! Queue thumbnails: the small rounded picture at the left of each row, so a screenshot can be
//! recognised in the list.
//!
//! Nothing here touches the UI: [`load`] and [`render`] are plain functions run on the worker
//! threads of a [`Pool`]; the finished bitmap (128 × 96 RGBA, 48 KiB) is kept in the item and
//! drawn at 64 × 48 pt — one bitmap pixel per device pixel on a 2× display, and on a 1× display
//! CPUI averages it down once and keeps that copy.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use cpui::{Bitmap, Waker};
use image::imageops::FilterType;
use image::{DynamicImage, ImageBuffer, ImageFormat, Pixel};

use crate::compress::{self, InputKind};

/// Size of the thumbnail on screen, in logical pixels (points on macOS).
pub const WIDTH: f32 = 64.0;
pub const HEIGHT: f32 = 48.0;
/// Corner radius on screen, in logical pixels.
pub const RADIUS: f32 = 6.0;
/// Pixel size of the bitmap handed to CPUI: [`WIDTH`] × [`HEIGHT`] at 2× (128 × 96 RGBA, 48 KiB).
pub const BITMAP_W: u32 = 128;
pub const BITMAP_H: u32 = 96;
/// Corner radius in bitmap pixels: [`RADIUS`] at 2×.
const BITMAP_RADIUS: f32 = RADIUS * 2.0;
/// A picture more than this many times the bitmap's size is box-averaged down to this multiple
/// first, then Lanczos'd the rest of the way (see [`render_pixels`]).
const BOX_FIRST: u32 = 4;
/// Pictures decoded at the same time: two keeps a batch moving without holding more than two
/// full-size decodes in memory.
const WORKERS: usize = 2;

/// The largest centred rectangle of a `src_w` × `src_h` picture with the aspect ratio of a
/// `dst_w` × `dst_h` tile, as `(x, y, width, height)`. `None` if either one is empty.
pub fn center_crop(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Option<(u32, u32, u32, u32)> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    // Compare src_w / src_h with dst_w / dst_h by cross-multiplying: exact, no floats.
    let (w, h) = (u64::from(src_w), u64::from(src_h));
    let (dw, dh) = (u64::from(dst_w), u64::from(dst_h));
    if w * dh > h * dw {
        // Wider than the tile: keep the full height, trim the sides evenly.
        let crop_w = ((h * dw + dh / 2) / dh).clamp(1, w) as u32;
        Some(((src_w - crop_w) / 2, 0, crop_w, src_h))
    } else if w * dh < h * dw {
        // Taller than the tile: keep the full width, trim top and bottom evenly.
        let crop_h = ((w * dh + dw / 2) / dw).clamp(1, h) as u32;
        Some((0, (src_h - crop_h) / 2, src_w, crop_h))
    } else {
        Some((0, 0, src_w, src_h))
    }
}

/// Renders the thumbnail bitmap of a decoded picture: centre-cropped to the 4:3 tile, reduced to
/// 128 × 96, corners rounded in the alpha channel. `None` for an empty picture.
pub fn render(image: &DynamicImage) -> Option<Bitmap> {
    match image {
        // JPEG decodes and most PNGs are RGB8: resizing them as RGB keeps the RGBA copy for the
        // tiny result instead of the whole picture.
        DynamicImage::ImageRgb8(img) => render_pixels(img),
        DynamicImage::ImageRgba8(img) => render_pixels(img),
        other => render_pixels(&other.to_rgba8()),
    }
}

fn render_pixels<P>(image: &ImageBuffer<P, Vec<u8>>) -> Option<Bitmap>
where
    P: Pixel<Subpixel = u8> + 'static,
{
    let (w, h) = image.dimensions();
    let (x, y, crop_w, crop_h) = center_crop(w, h, BITMAP_W, BITMAP_H)?;
    let crop = image::imageops::crop_imm(image, x, y, crop_w, crop_h);
    // `crop` derefs to the `GenericImageView` the resamplers take (no copy of the crop).
    let crop = &*crop;
    // A 6-lobe Lanczos over every pixel of a 12 MP photo takes hundreds of milliseconds; a box
    // average to 4× the tile is one integer pass over the pixels, and the Lanczos pass over that
    // is tiny — the same thumbnail to the eye.
    let small = if crop_w >= BITMAP_W * BOX_FIRST || crop_h >= BITMAP_H * BOX_FIRST {
        let boxed = image::imageops::thumbnail(crop, BITMAP_W * BOX_FIRST, BITMAP_H * BOX_FIRST);
        image::imageops::resize(&boxed, BITMAP_W, BITMAP_H, FilterType::Lanczos3)
    } else {
        image::imageops::resize(crop, BITMAP_W, BITMAP_H, FilterType::Lanczos3)
    };
    let mut rgba = Vec::with_capacity((BITMAP_W * BITMAP_H * 4) as usize);
    for pixel in small.pixels() {
        rgba.extend_from_slice(&pixel.to_rgba().0);
    }
    round_corners(&mut rgba, BITMAP_W, BITMAP_H, BITMAP_RADIUS);
    Bitmap::from_rgba(BITMAP_W, BITMAP_H, rgba)
}

/// Multiplies the alpha channel of `rgba` (a `w × h` grid of RGBA rows) by a rounded-rectangle
/// mask with corner radius `radius`, anti-aliased over one pixel; RGB is left untouched. Only
/// the corners change: the straight edges and the middle stay as they are.
pub fn round_corners(rgba: &mut [u8], w: u32, h: u32, radius: f32) {
    if w == 0 || h == 0 || rgba.len() != (w as usize * h as usize * 4) {
        return;
    }
    let r = radius.clamp(0.0, w.min(h) as f32 / 2.0);
    if r <= 0.0 {
        return;
    }
    let (wf, hf) = (w as f32, h as f32);
    for y in 0..h {
        let py = y as f32 + 0.5;
        // The corner circle's centre for this row: clamped to the inner rectangle.
        let cy = py.clamp(r, hf - r);
        for x in 0..w {
            let px = x as f32 + 0.5;
            let cx = px.clamp(r, wf - r);
            let (dx, dy) = (px - cx, py - cy);
            if dx == 0.0 && dy == 0.0 {
                continue; // in the middle: fully inside
            }
            let dist = (dx * dx + dy * dy).sqrt();
            let coverage = (r - dist + 0.5).clamp(0.0, 1.0);
            if coverage < 1.0 {
                let alpha = &mut rgba[((y * w + x) * 4 + 3) as usize];
                *alpha = (f32::from(*alpha) * coverage).round() as u8;
            }
        }
    }
}

/// Decodes the file at `path` and renders its thumbnail. JPEG and PNG, identified by content
/// like the compressor; anything that cannot be read or decoded gives `None` and never panics,
/// so a bad file only loses its picture. An APNG shows its first frame.
pub fn load(path: &Path) -> Option<Bitmap> {
    let bytes = std::fs::read(path).ok()?;
    from_bytes(&bytes)
}

/// [`load`] for encoded bytes in memory.
pub fn from_bytes(bytes: &[u8]) -> Option<Bitmap> {
    let format = match compress::sniff(bytes)? {
        InputKind::Jpeg => ImageFormat::Jpeg,
        InputKind::Png => ImageFormat::Png,
    };
    let decoded = image::load_from_memory_with_format(bytes, format).ok()?;
    render(&decoded)
}

/// One file to turn into a thumbnail.
pub struct Job {
    pub id: u64,
    pub path: PathBuf,
    /// The queue's epoch when the job was submitted; a job from an older one is not decoded.
    pub epoch: u64,
}

/// A finished decode: `bitmap` is `None` when the file is not a picture the thumbnailer can read.
pub struct Done {
    pub id: u64,
    pub bitmap: Option<Bitmap>,
}

/// Background workers that turn queued files into thumbnails: the same channel + waker pattern
/// as the compression worker, so the UI thread only ever hands over a path and later receives a
/// ready [`Bitmap`].
///
/// The epoch is shared with the app: `clear_queue` bumps it, and jobs stamped with an earlier
/// value are dropped without being decoded.
pub struct Pool {
    jobs: Sender<Job>,
    results: Receiver<Done>,
    epoch: Arc<AtomicU64>,
}

impl Pool {
    /// Starts the worker threads. Each result wakes `waker` so that the app drains it in
    /// `update`.
    pub fn start(waker: Waker, epoch: Arc<AtomicU64>) -> Pool {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (done_tx, done_rx) = mpsc::channel::<Done>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..WORKERS {
            let job_rx = Arc::clone(&job_rx);
            let done_tx = done_tx.clone();
            let waker = waker.clone();
            let epoch = Arc::clone(&epoch);
            std::thread::spawn(move || {
                loop {
                    // One worker waits on the channel at a time; the lock is released before
                    // the picture is decoded.
                    let job = match job_rx.lock() {
                        Ok(receiver) => receiver.recv(),
                        Err(poisoned) => poisoned.into_inner().recv(),
                    };
                    let Ok(job) = job else { return };
                    let current = || epoch.load(Ordering::Relaxed) == job.epoch;
                    if !current() {
                        continue;
                    }
                    let bitmap = load(&job.path);
                    // The queue was cleared while this one decoded: its row is gone.
                    if !current() {
                        continue;
                    }
                    if done_tx.send(Done { id: job.id, bitmap }).is_err() {
                        return;
                    }
                    waker.wake();
                }
            });
        }
        Pool {
            jobs: job_tx,
            results: done_rx,
            epoch,
        }
    }

    /// Queues `path` as item `id`. False when no worker is left to take it.
    pub fn submit(&self, id: u64, path: PathBuf) -> bool {
        self.submit_with_epoch(id, path, self.epoch.load(Ordering::Relaxed))
    }

    fn submit_with_epoch(&self, id: u64, path: PathBuf, epoch: u64) -> bool {
        self.jobs.send(Job { id, path, epoch }).is_ok()
    }

    /// A finished thumbnail, or `Empty` while the workers are busy.
    pub fn try_recv(&self) -> Result<Done, TryRecvError> {
        self.results.try_recv()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, Instant};

    use image::{Rgba, RgbaImage};

    fn rgba_image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba(f(x, y)))
    }

    fn pixel(bitmap: &Bitmap, x: u32, y: u32) -> [u8; 4] {
        let (w, _) = bitmap.size();
        let i = ((y * w + x) * 4) as usize;
        bitmap.rgba()[i..i + 4].try_into().unwrap()
    }

    fn assert_close(got: [u8; 4], want: [u8; 3]) {
        assert!(
            got[0].abs_diff(want[0]) <= 8
                && got[1].abs_diff(want[1]) <= 8
                && got[2].abs_diff(want[2]) <= 8,
            "{got:?} is not close to {want:?}"
        );
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-thumb-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png_bytes(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn center_crop_matches_the_tile_aspect_and_is_centred() {
        // A 4:3 picture fits the 4:3 tile whole.
        assert_eq!(center_crop(1600, 1200, 128, 96), Some((0, 0, 1600, 1200)));
        assert_eq!(center_crop(64, 48, 128, 96), Some((0, 0, 64, 48)));

        // 16:10 screenshot (2560 × 1600): full height, sides trimmed evenly.
        let (x, y, w, h) = center_crop(2560, 1600, 128, 96).unwrap();
        assert_eq!((y, h), (0, 1600));
        assert_eq!(x, (2560 - w) / 2);
        let aspect = w as f64 / h as f64;
        assert!((aspect - 128.0 / 96.0).abs() < 0.001, "{w}×{h}");

        // Portrait 3:4 photo (3000 × 4000): full width, top and bottom trimmed evenly.
        let (x, y, w, h) = center_crop(3000, 4000, 128, 96).unwrap();
        assert_eq!((x, w), (0, 3000));
        assert_eq!(y, (4000 - h) / 2);
        let aspect = w as f64 / h as f64;
        assert!((aspect - 128.0 / 96.0).abs() < 0.001, "{w}×{h}");

        // Square 100 × 100: 100 × 75 kept, 12 px off the top and 13 px off the bottom.
        assert_eq!(center_crop(100, 100, 128, 96), Some((0, 12, 100, 75)));
    }

    #[test]
    fn center_crop_refuses_empty_pictures() {
        assert_eq!(center_crop(0, 100, 128, 96), None);
        assert_eq!(center_crop(100, 0, 128, 96), None);
        assert_eq!(center_crop(100, 100, 0, 96), None);
        assert_eq!(center_crop(100, 100, 128, 0), None);
        // A single pixel still has a crop: itself.
        assert_eq!(center_crop(1, 1, 128, 96), Some((0, 0, 1, 1)));
    }

    #[test]
    fn render_makes_a_128x96_bitmap_with_rounded_corners() {
        // 400 × 300 (4:3): four solid quadrants, red / green / blue / white.
        let img = rgba_image(400, 300, |x, y| match (x < 200, y < 150) {
            (true, true) => [255, 0, 0, 255],
            (false, true) => [0, 255, 0, 255],
            (true, false) => [0, 0, 255, 255],
            (false, false) => [255, 255, 255, 255],
        });
        let bitmap = render(&DynamicImage::ImageRgba8(img)).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        assert_eq!(bitmap.rgba().len(), 128 * 96 * 4);

        // Each quadrant keeps its colour at the middle of its quarter.
        assert_close(pixel(&bitmap, 30, 22), [255, 0, 0]);
        assert_close(pixel(&bitmap, 98, 22), [0, 255, 0]);
        assert_close(pixel(&bitmap, 30, 74), [0, 0, 255]);
        assert_close(pixel(&bitmap, 98, 74), [255, 255, 255]);

        // Corners are cut away to transparent; straight edges and the middle stay opaque.
        for (x, y) in [(0, 0), (127, 0), (0, 95), (127, 95)] {
            assert_eq!(pixel(&bitmap, x, y)[3], 0, "corner ({x},{y})");
        }
        for (x, y) in [(64, 0), (64, 95), (0, 48), (127, 48), (64, 48)] {
            assert!(pixel(&bitmap, x, y)[3] >= 253, "({x},{y})");
        }
        // Just inside the arc the corner is still partly transparent (anti-aliased).
        let edge = pixel(&bitmap, 3, 3)[3];
        assert!(edge > 0 && edge < 255, "alpha {edge} at (3, 3)");
    }

    #[test]
    fn render_center_crops_a_wide_picture_instead_of_squashing_it() {
        // 1000 × 400 in three solid thirds (blue, green, red). The tile keeps the middle 533
        // columns (x 233..766), so the blue and red bands appear only as narrow side strips.
        let img = rgba_image(1000, 400, |x, _| match x {
            0..333 => [0, 0, 255, 255],
            333..666 => [0, 255, 0, 255],
            _ => [255, 0, 0, 255],
        });
        let bitmap = render(&DynamicImage::ImageRgba8(img)).unwrap();
        assert_close(pixel(&bitmap, 8, 48), [0, 0, 255]);
        assert_close(pixel(&bitmap, 64, 48), [0, 255, 0]);
        assert_close(pixel(&bitmap, 120, 48), [255, 0, 0]);
    }

    #[test]
    fn render_keeps_transparency_and_scales_small_pictures_up() {
        // 32 × 24 RGBA, already 4:3: transparent left half, opaque red right half.
        let img = rgba_image(32, 24, |x, _| {
            if x < 16 {
                [0, 0, 0, 0]
            } else {
                [220, 40, 40, 255]
            }
        });
        let bitmap = render(&DynamicImage::ImageRgba8(img)).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        assert_eq!(pixel(&bitmap, 24, 48)[3], 0);
        let right = pixel(&bitmap, 104, 48);
        assert_eq!(right[3], 255);
        assert_close(right, [220, 40, 40]);
    }

    #[test]
    fn render_accepts_rgb_pictures_too() {
        // JPEGs decode to RGB8 without an alpha channel: opaque, corners still rounded.
        let img = image::RgbImage::from_pixel(300, 200, image::Rgb([10, 120, 250]));
        let bitmap = render(&DynamicImage::ImageRgb8(img)).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        assert_eq!(pixel(&bitmap, 64, 48), [10, 120, 250, 255]);
        assert_eq!(pixel(&bitmap, 0, 0)[3], 0);
    }

    #[test]
    fn render_box_averages_large_pictures_before_lanczos() {
        // 1024 × 768 is over 4× the bitmap: the box-first path. Left half red, right half blue.
        let img = rgba_image(1024, 768, |x, _| {
            if x < 512 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        });
        let bitmap = render(&DynamicImage::ImageRgba8(img)).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        assert_close(pixel(&bitmap, 32, 48), [255, 0, 0]);
        assert_close(pixel(&bitmap, 96, 48), [0, 0, 255]);
    }

    #[test]
    fn round_corners_touches_only_the_corners() {
        let mut rgba = vec![255u8; 128 * 96 * 4];
        round_corners(&mut rgba, 128, 96, 12.0);
        let alpha = |x: u32, y: u32| rgba[((y * 128 + x) * 4 + 3) as usize];
        // The four corner pixels are fully cut away; RGB stays white.
        for (x, y) in [(0, 0), (127, 0), (0, 95), (127, 95)] {
            assert_eq!(alpha(x, y), 0, "({x},{y})");
        }
        assert_eq!(&rgba[0..3], &[255, 255, 255]);
        // Straight edges and the middle are untouched.
        for (x, y) in [(64, 0), (64, 1), (0, 48), (127, 48), (64, 48), (12, 12)] {
            assert_eq!(alpha(x, y), 255, "({x},{y})");
        }
        // On the arc: partial coverage, the same in all four corners.
        let arc = alpha(3, 3);
        assert!(arc > 0 && arc < 255, "{arc}");
        assert_eq!(arc, alpha(124, 3));
        assert_eq!(arc, alpha(3, 92));
        assert_eq!(arc, alpha(124, 92));
    }

    #[test]
    fn round_corners_keeps_partial_alpha_and_clamps_the_radius() {
        let mut rgba = vec![255u8; 10 * 10 * 4];
        rgba[(4 * 10 + 4) * 4 + 3] = 128;
        // Radius larger than half the square: a circle, without panicking.
        round_corners(&mut rgba, 10, 10, 100.0);
        let alpha = |x: u32, y: u32| rgba[((y * 10 + x) * 4 + 3) as usize];
        assert_eq!(alpha(4, 4), 128, "interior alpha is multiplied by 1");
        for (x, y) in [(0, 0), (9, 0), (0, 9), (9, 9)] {
            assert_eq!(alpha(x, y), 0, "({x},{y})");
        }
        assert!(alpha(4, 0) > 230, "edge midpoint: {}", alpha(4, 0));

        // Zero radius, or a buffer that does not match the size: nothing changes.
        let mut same = vec![7u8; 4 * 4 * 4];
        round_corners(&mut same, 4, 4, 0.0);
        round_corners(&mut same, 5, 4, 3.0);
        assert!(same.iter().all(|&b| b == 7));
    }

    #[test]
    fn bad_files_give_none_instead_of_panicking() {
        assert!(from_bytes(b"").is_none());
        assert!(from_bytes(b"not an image at all").is_none());
        // JPEG magic, then nothing usable.
        assert!(from_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0]).is_none());
        // PNG signature with garbage after it.
        assert!(
            from_bytes(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 1, 2, 3]).is_none()
        );
        // WebP / GIF are not JPEG or PNG.
        assert!(from_bytes(b"GIF89a\x01\x00\x01\x00").is_none());
        // Zero pixels is not a picture.
        assert!(render(&DynamicImage::ImageRgba8(RgbaImage::new(0, 0))).is_none());

        let dir = temp_dir("bad");
        let text = dir.join("notes.jpg");
        fs::write(&text, b"this is not a photo").unwrap();
        assert!(load(&text).is_none());
        assert!(load(&dir.join("missing.png")).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_reads_png_and_jpeg_files() {
        let dir = temp_dir("load");
        let png = dir.join("sample.png");
        let img = rgba_image(200, 150, |x, _| {
            if x < 100 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        });
        fs::write(&png, png_bytes(&img)).unwrap();
        let bitmap = load(&png).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        assert_close(pixel(&bitmap, 32, 48), [255, 0, 0]);
        assert_close(pixel(&bitmap, 96, 48), [0, 0, 255]);

        // JPEG: a solid green 320 × 240 picture.
        let jpg = dir.join("sample.jpg");
        let mut bytes = Vec::new();
        let green = image::RgbImage::from_pixel(320, 240, image::Rgb([20, 200, 40]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .encode_image(&DynamicImage::ImageRgb8(green))
            .unwrap();
        fs::write(&jpg, &bytes).unwrap();
        let bitmap = load(&jpg).unwrap();
        assert_eq!(bitmap.size(), (128, 96));
        let center = pixel(&bitmap, 64, 48);
        assert_close(center, [20, 200, 40]);
        assert_eq!(center[3], 255);

        // A PNG named .jpg is read as the PNG it is: content, not extension.
        let misnamed = dir.join("actually-png.jpg");
        fs::write(&misnamed, fs::read(&png).unwrap()).unwrap();
        assert!(load(&misnamed).is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pool_returns_results_by_id_and_skips_stale_jobs() {
        let dir = temp_dir("pool");
        let good = dir.join("good.png");
        fs::write(
            &good,
            png_bytes(&rgba_image(64, 48, |_, _| [10, 200, 30, 255])),
        )
        .unwrap();

        let epoch = Arc::new(AtomicU64::new(0));
        let pool = Pool::start(Waker::new(|| {}), Arc::clone(&epoch));
        // Job 1 was stamped before the queue was cleared: the worker skips it without a result.
        epoch.fetch_add(1, Ordering::Relaxed);
        assert!(pool.submit_with_epoch(1, good.clone(), 0));
        assert!(pool.submit(2, good.clone()));
        assert!(pool.submit(3, dir.join("missing.png")));

        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < 2 && Instant::now() < deadline {
            match pool.try_recv() {
                Ok(done) => got.push((done.id, done.bitmap.map(|b| b.size()))),
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                Err(TryRecvError::Disconnected) => panic!("pool disconnected"),
            }
        }
        got.sort();
        assert_eq!(got, vec![(2, Some((128, 96))), (3, None)]);

        // The stale job never produced a result (the pool is FIFO: it was taken first).
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(pool.try_recv(), Err(TryRecvError::Empty)));
        let _ = fs::remove_dir_all(&dir);
    }
}
