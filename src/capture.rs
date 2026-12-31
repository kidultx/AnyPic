//! Screen capture for the screenshot overlay: grab the primary display with `screencapture`,
//! decode the PNG, crop the dragged selection and write it under `~/Pictures/AnyPic`.
//!
//! `/usr/sbin/screencapture -x -D 1 -t png` is used instead of `CGDisplayCreateImage`, which is
//! deprecated on macOS 15. `-D 1` is the main display (the one with the menu bar), the same
//! display the overlay is placed on; on a Retina screen the PNG is in physical pixels.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::Bitmap;

use crate::paths;
use crate::selection::PixelRect;

/// The frozen screenshot shown in the overlay, decoded to straight RGBA.
pub struct Capture {
    pub bitmap: Bitmap,
    /// Time spent in `screencapture` plus PNG decoding (not the settle delay before it).
    pub capture_ms: u128,
    pub png_bytes: usize,
}

/// A cropped screenshot PNG written to disk.
pub struct SavedShot {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// The PNG bytes that were written. With 「截图后复制到剪贴板」 on, the same bytes go on the
    /// clipboard.
    pub png: Vec<u8>,
}

/// Waits `settle` so the hidden main window leaves the screen, then captures the main display.
pub fn capture_primary_display(settle: Duration) -> Result<Capture, String> {
    std::thread::sleep(settle);
    let temp = std::env::temp_dir().join(format!(
        "anypic-capture-{}-{}.png",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let started = Instant::now();
    let output = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-D", "1", "-t", "png"])
        .arg(&temp)
        .output()
        .map_err(|e| format!("无法启动 /usr/sbin/screencapture：{e}"))?;
    let png = fs::read(&temp);
    let _ = fs::remove_file(&temp);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("screencapture 失败（退出码 {}）", output.status)
        } else {
            format!("screencapture 失败（{}）：{detail}", output.status)
        });
    }
    let png = png.map_err(|e| format!("读取临时截图失败：{e}"))?;
    let png_bytes = png.len();
    let bitmap = Bitmap::from_png(&png).map_err(|e| format!("解码截图 PNG 失败：{e}"))?;
    Ok(Capture {
        bitmap,
        capture_ms: started.elapsed().as_millis(),
        png_bytes,
    })
}

/// Copies the `rect` pixels out of a screenshot as tightly packed straight RGBA.
pub fn crop_rgba(bitmap: &Bitmap, rect: PixelRect) -> Result<Vec<u8>, String> {
    let (width, height) = bitmap.size();
    let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
    if w == 0
        || h == 0
        || x.checked_add(w).is_none_or(|r| r > width)
        || y.checked_add(h).is_none_or(|b| b > height)
    {
        return Err(format!(
            "选区 {w}×{h}+{x}+{y} 超出截图范围 {width}×{height}"
        ));
    }
    let source = bitmap.rgba();
    let stride = width as usize * 4;
    let row_bytes = w as usize * 4;
    let mut out = Vec::with_capacity(row_bytes * h as usize);
    for row in y..y + h {
        let start = row as usize * stride + x as usize * 4;
        out.extend_from_slice(&source[start..start + row_bytes]);
    }
    Ok(out)
}

/// Crops the frozen screenshot, encodes a PNG and writes `shot-<stamp>.png` under `dir`
/// (created on first save). An existing file is never overwritten: a second shot within the same
/// second becomes `shot-<stamp>-2.png`, then `-3`, and so on.
pub fn save_crop(
    bitmap: &Bitmap,
    rect: PixelRect,
    dir: &Path,
    stamp: &str,
) -> Result<SavedShot, String> {
    let rgba = crop_rgba(bitmap, rect)?;
    let png = cpui_render::png::encode(rect.w, rect.h, &rgba);
    let path = paths::write_unique_png(dir, paths::SHOT_PREFIX, stamp, &png)?;
    Ok(SavedShot {
        path,
        width: rect.w,
        height: rect.h,
        png,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_bitmap() -> Bitmap {
        // 4x3, each pixel encodes (x, y): R = x*40, G = y*50, B = 7, A = 255.
        let mut rgba = Vec::new();
        for y in 0..3u8 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x * 40, y * 50, 7, 255]);
            }
        }
        Bitmap::from_rgba(4, 3, rgba).unwrap()
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-capture-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn crops_the_exact_rows_and_columns() {
        let bitmap = test_bitmap();
        let rgba = crop_rgba(
            &bitmap,
            PixelRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            },
        )
        .unwrap();
        assert_eq!(
            rgba,
            vec![
                40, 50, 7, 255, 80, 50, 7, 255, // (1,1), (2,1)
                40, 100, 7, 255, 80, 100, 7, 255, // (1,2), (2,2)
            ]
        );
    }

    #[test]
    fn crop_outside_the_image_is_an_error() {
        let bitmap = test_bitmap();
        assert!(
            crop_rgba(
                &bitmap,
                PixelRect {
                    x: 3,
                    y: 0,
                    w: 2,
                    h: 1
                }
            )
            .is_err()
        );
        assert!(
            crop_rgba(
                &bitmap,
                PixelRect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 1
                }
            )
            .is_err()
        );
        assert!(
            crop_rgba(
                &bitmap,
                PixelRect {
                    x: 0,
                    y: 2,
                    w: 1,
                    h: 2
                }
            )
            .is_err()
        );
    }

    #[test]
    fn saves_a_png_that_decodes_to_the_cropped_pixels() {
        let bitmap = test_bitmap();
        let dir = test_dir("save");
        let rect = PixelRect {
            x: 1,
            y: 0,
            w: 3,
            h: 3,
        };
        let saved = save_crop(&bitmap, rect, &dir, "20261227-105500").unwrap();
        assert_eq!(saved.path, dir.join("shot-20261227-105500.png"));
        assert_eq!((saved.width, saved.height), (3, 3));
        let bytes = fs::read(&saved.path).unwrap();
        assert_eq!(
            bytes, saved.png,
            "the saved file is exactly the PNG handed back"
        );
        let decoded = Bitmap::from_png(&bytes).unwrap();
        assert_eq!(decoded.size(), (3, 3));
        assert_eq!(decoded.rgba(), crop_rgba(&bitmap, rect).unwrap().as_slice());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_second_shots_get_distinct_names() {
        let bitmap = test_bitmap();
        let dir = test_dir("unique");
        let rect = PixelRect {
            x: 0,
            y: 0,
            w: 2,
            h: 2,
        };
        let a = save_crop(&bitmap, rect, &dir, "20261227-105500").unwrap();
        let b = save_crop(&bitmap, rect, &dir, "20261227-105500").unwrap();
        let c = save_crop(&bitmap, rect, &dir, "20261227-105500").unwrap();
        assert_eq!(a.path.file_name().unwrap(), "shot-20261227-105500.png");
        assert_eq!(b.path.file_name().unwrap(), "shot-20261227-105500-2.png");
        assert_eq!(c.path.file_name().unwrap(), "shot-20261227-105500-3.png");
        let _ = fs::remove_dir_all(&dir);
    }
}
