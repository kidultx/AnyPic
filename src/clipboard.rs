//! Clipboard support: compressed results out as PNG, pasted images in as files.
//!
//! CPUI's clipboard speaks PNG in both directions (`ClipboardImage`). A compressed result that
//! is already PNG is handed over byte for byte; a JPEG result is decoded and re-encoded as PNG
//! with the `image` crate, so the clipboard receives the same pixels the decoded JPEG shows.
//! Pasted images are written to `~/Pictures/AnyPic/paste-<stamp>.png` and then join the queue
//! like any other file.

use std::path::{Path, PathBuf};

use cpui::ClipboardImage;
use image::DynamicImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};

use crate::compress::{Codec, Output};
use crate::paths;

/// The 8 bytes every PNG file starts with.
pub const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// PNG bytes for a compressed result, ready for `ClipboardImage::from_png`.
///
/// - PNG results are returned as they are — no re-encode, the bytes are already a lossless PNG.
/// - JPEG results are decoded and encoded as PNG. Compression is kept light (`Fast` + adaptive
///   row filters): the clipboard is transient, so speed matters more than the last few bytes.
pub fn copy_png(output: &Output) -> Result<Vec<u8>, String> {
    if output.codec == Codec::Png && output.bytes.starts_with(PNG_SIGNATURE) {
        return Ok(output.bytes.clone());
    }
    let decoded =
        image::load_from_memory(&output.bytes).map_err(|e| format!("解码压缩结果失败：{e}"))?;
    encode_png(&decoded)
}

fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive);
    img.write_with_encoder(encoder)
        .map_err(|e| format!("编码 PNG 失败：{e}"))?;
    Ok(png)
}

/// The clipboard image for a finished result.
pub fn clipboard_image(output: &Output) -> Result<ClipboardImage, String> {
    let png = copy_png(output)?;
    ClipboardImage::from_png(png).ok_or_else(|| "PNG 编码结果无效".to_owned())
}

/// Writes an image pasted from the clipboard to `dir / paste-<stamp>.png`; a second paste in the
/// same second becomes `paste-<stamp>-2.png`, and so on.
pub fn save_pasted(png: &[u8], dir: &Path, stamp: &str) -> Result<PathBuf, String> {
    if !png.starts_with(PNG_SIGNATURE) {
        return Err("剪贴板数据不是 PNG".to_owned());
    }
    paths::write_unique_png(dir, paths::PASTE_PREFIX, stamp, png)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;
    use crate::compress::{OutputFormat, Settings, compress_bytes};

    fn auto() -> Settings {
        Settings {
            format: OutputFormat::Auto,
            resize_long_edge: None,
            target_bytes: None,
            frame: None,
        }
    }

    fn photo(w: u32, h: u32) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([
                ((x * 255) / w.max(1)) as u8,
                ((y * 255) / h.max(1)) as u8,
                (((x * 5 + y * 11) % 200) + 30) as u8,
            ]);
        }
        img
    }

    fn jpeg_input() -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(photo(96, 64))
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
            .unwrap();
        out
    }

    fn transparent_png_input() -> Vec<u8> {
        let mut img = RgbaImage::new(40, 30);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([
                (x * 6) as u8,
                (y * 8) as u8,
                128,
                if x < 20 { 255 } else { 0 },
            ]);
        }
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anypic-clipboard-test-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn jpeg_result_is_reencoded_as_png_with_the_same_pixels() {
        let output = compress_bytes(&jpeg_input(), &auto()).unwrap();
        assert_eq!(output.codec, Codec::Jpeg);
        assert!(
            output.bytes.starts_with(&[0xff, 0xd8]),
            "expected a JPEG result"
        );

        let png = copy_png(&output).unwrap();
        assert!(png.starts_with(PNG_SIGNATURE));

        let from_png = image::load_from_memory(&png).unwrap().to_rgb8();
        let from_jpeg = image::load_from_memory(&output.bytes).unwrap().to_rgb8();
        assert_eq!(from_png.dimensions(), (output.width, output.height));
        assert_eq!(from_png.dimensions(), from_jpeg.dimensions());
        // PNG is lossless, so it carries exactly what the JPEG decodes to — no second generation
        // of loss.
        assert_eq!(from_png.as_raw(), from_jpeg.as_raw());
    }

    #[test]
    fn png_result_bytes_are_put_on_the_clipboard_unchanged() {
        let output = compress_bytes(&transparent_png_input(), &auto()).unwrap();
        assert_eq!(output.codec, Codec::Png);
        let png = copy_png(&output).unwrap();
        assert_eq!(png, output.bytes, "a PNG result must not be re-encoded");
    }

    #[test]
    fn clipboard_image_has_the_result_size_and_png_contents() {
        let jpeg = compress_bytes(&jpeg_input(), &auto()).unwrap();
        let copied = clipboard_image(&jpeg).unwrap();
        assert_eq!(copied.size(), (jpeg.width, jpeg.height));
        assert!(copied.png().starts_with(PNG_SIGNATURE));
        assert_eq!(copied.png(), copy_png(&jpeg).unwrap().as_slice());
        assert_eq!(
            image::load_from_memory(copied.png()).unwrap().width(),
            jpeg.width
        );

        let png = compress_bytes(&transparent_png_input(), &auto()).unwrap();
        let copied = clipboard_image(&png).unwrap();
        assert_eq!(copied.size(), (png.width, png.height));
        assert_eq!(copied.png(), png.bytes.as_slice());
    }

    #[test]
    fn save_pasted_writes_png_bytes_to_pictures_with_sequence_numbers() {
        let png = transparent_png_input();
        let dir = temp_dir("paste").join("Pictures").join("AnyPic");
        let a = save_pasted(&png, &dir, "20261227-101500").unwrap();
        let b = save_pasted(&png, &dir, "20261227-101500").unwrap();
        let c = save_pasted(&png, &dir, "20261227-101500").unwrap();
        assert_eq!(a, dir.join("paste-20261227-101500.png"));
        assert_eq!(b, dir.join("paste-20261227-101500-2.png"));
        assert_eq!(c, dir.join("paste-20261227-101500-3.png"));
        assert_eq!(fs::read(&a).unwrap(), png);
        assert_eq!(fs::read(&b).unwrap(), png);

        // The saved file is a normal PNG the local pipeline accepts.
        let output = compress_bytes(&fs::read(&a).unwrap(), &auto()).unwrap();
        assert_eq!((output.width, output.height), (40, 30));
        let _ = fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn save_pasted_rejects_data_that_is_not_png() {
        let dir = temp_dir("paste-bad");
        assert!(save_pasted(b"plain text, not an image", &dir, "20261227-101500").is_err());
        assert!(save_pasted(&jpeg_input(), &dir, "20261227-101500").is_err());
        assert!(!dir.exists() || fs::read_dir(&dir).unwrap().next().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
