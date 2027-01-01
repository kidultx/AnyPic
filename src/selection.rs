//! Pure geometry for drag selection: logical window coordinates -> screenshot pixels.

/// A rectangle in the overlay window's logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A rectangle in the screenshot's physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A drag shorter than this in either direction is treated as a click, not a selection.
pub const MIN_DRAG_LOGICAL: f32 = 2.0;

impl LogicalRect {
    /// Normalizes a drag from `a` to `b` and clamps it to `bounds` (width, height).
    pub fn from_drag(a: (f32, f32), b: (f32, f32), bounds: (f32, f32)) -> Self {
        let (bw, bh) = (bounds.0.max(0.0), bounds.1.max(0.0));
        let clamp = |p: (f32, f32)| (p.0.clamp(0.0, bw), p.1.clamp(0.0, bh));
        let (ax, ay) = clamp(a);
        let (bx, by) = clamp(b);
        let x = ax.min(bx);
        let y = ay.min(by);
        Self {
            x,
            y,
            w: ax.max(bx) - x,
            h: ay.max(by) - y,
        }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    /// Whether the drag is large enough to count as a selection.
    pub fn is_drag(self) -> bool {
        self.w >= MIN_DRAG_LOGICAL && self.h >= MIN_DRAG_LOGICAL
    }
}

/// Maps a logical selection to the screenshot's pixel grid.
///
/// The overlay window is in logical pixels while the screenshot is in physical pixels (2x on a
/// Retina display), so the two axes are scaled independently. `floor` on the top-left and `ceil`
/// on the bottom-right make the crop cover the selected region; the displayed size label is
/// derived from this exact rectangle, so it always equals the saved PNG's size.
pub fn to_pixel_rect(
    selection: LogicalRect,
    window: (f32, f32),
    image: (u32, u32),
) -> Option<PixelRect> {
    if window.0 <= 0.0 || window.1 <= 0.0 || image.0 == 0 || image.1 == 0 {
        return None;
    }
    if selection.w <= 0.0 || selection.h <= 0.0 {
        return None;
    }
    let sx = image.0 as f32 / window.0;
    let sy = image.1 as f32 / window.1;
    let left = (selection.x * sx).floor().clamp(0.0, image.0 as f32) as u32;
    let top = (selection.y * sy).floor().clamp(0.0, image.1 as f32) as u32;
    let right = (selection.right() * sx).ceil().clamp(0.0, image.0 as f32) as u32;
    let bottom = (selection.bottom() * sy).ceil().clamp(0.0, image.1 as f32) as u32;
    if right <= left || bottom <= top {
        return None;
    }
    Some(PixelRect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lr(x: f32, y: f32, w: f32, h: f32) -> LogicalRect {
        LogicalRect { x, y, w, h }
    }

    #[test]
    fn drag_is_normalized_in_all_directions() {
        let expected = lr(100.0, 80.0, 320.0, 220.0);
        assert_eq!(
            LogicalRect::from_drag((100.0, 80.0), (420.0, 300.0), (1920.0, 1080.0)),
            expected
        );
        assert_eq!(
            LogicalRect::from_drag((420.0, 300.0), (100.0, 80.0), (1920.0, 1080.0)),
            expected
        );
        assert_eq!(
            LogicalRect::from_drag((100.0, 300.0), (420.0, 80.0), (1920.0, 1080.0)),
            expected
        );
    }

    #[test]
    fn drag_is_clamped_to_the_window() {
        let r = LogicalRect::from_drag((-50.0, -20.0), (5000.0, 5000.0), (1920.0, 1080.0));
        assert_eq!(r, lr(0.0, 0.0, 1920.0, 1080.0));
    }

    #[test]
    fn click_is_not_a_drag() {
        assert!(!LogicalRect::from_drag((10.0, 10.0), (10.0, 10.0), (1920.0, 1080.0)).is_drag());
        assert!(!LogicalRect::from_drag((10.0, 10.0), (11.5, 100.0), (1920.0, 1080.0)).is_drag());
        assert!(LogicalRect::from_drag((10.0, 10.0), (12.0, 12.0), (1920.0, 1080.0)).is_drag());
    }

    #[test]
    fn maps_one_to_one_on_a_non_retina_display() {
        let r = to_pixel_rect(
            lr(300.0, 200.0, 420.0, 300.0),
            (1920.0, 1080.0),
            (1920, 1080),
        );
        assert_eq!(
            r,
            Some(PixelRect {
                x: 300,
                y: 200,
                w: 420,
                h: 300
            })
        );
    }

    #[test]
    fn maps_to_physical_pixels_on_a_retina_display() {
        // 1512x982 points at 2x gives a 3024x1964 screenshot.
        let r = to_pixel_rect(
            lr(210.0, 150.0, 420.0, 300.0),
            (1512.0, 982.0),
            (3024, 1964),
        );
        assert_eq!(
            r,
            Some(PixelRect {
                x: 420,
                y: 300,
                w: 840,
                h: 600
            })
        );
    }

    #[test]
    fn fractional_drag_covers_the_selected_pixels() {
        let r = to_pixel_rect(lr(10.4, 20.6, 99.2, 49.1), (1000.0, 800.0), (2000, 1600));
        // x: [20.8, 219.2] -> [20, 220), y: [41.2, 139.4] -> [41, 140)
        assert_eq!(
            r,
            Some(PixelRect {
                x: 20,
                y: 41,
                w: 200,
                h: 99
            })
        );
    }

    #[test]
    fn pixel_rect_stays_inside_the_image() {
        let r = to_pixel_rect(
            lr(1900.0, 1070.0, 100.0, 100.0),
            (1920.0, 1080.0),
            (3840, 2160),
        );
        let r = r.unwrap();
        assert!(r.x + r.w <= 3840 && r.y + r.h <= 2160);
        assert_eq!((r.x, r.y, r.w, r.h), (3800, 2140, 40, 20));
    }

    #[test]
    fn windows_fractional_scaling_uses_actual_dimensions_and_covers_edges() {
        for (window, image) in [
            ((1920.0, 1080.0), (1920, 1080)),      // 100%
            ((1536.0, 864.0), (1920, 1080)),       // 125%
            ((1280.0, 720.0), (1920, 1080)),       // 150%
            ((1280.6666, 720.6666), (1921, 1081)), // odd physical dimensions
        ] {
            let full = to_pixel_rect(lr(0.0, 0.0, window.0, window.1), window, image).unwrap();
            assert_eq!(
                full,
                PixelRect {
                    x: 0,
                    y: 0,
                    w: image.0,
                    h: image.1
                }
            );
            let edge =
                to_pixel_rect(lr(window.0 - 2.0, window.1 - 2.0, 5.0, 5.0), window, image).unwrap();
            assert_eq!(edge.x + edge.w, image.0);
            assert_eq!(edge.y + edge.h, image.1);
            assert!(edge.w > 0 && edge.h > 0);
        }
    }

    #[test]
    fn fractional_dpi_does_not_scale_the_selection_twice() {
        assert_eq!(
            to_pixel_rect(lr(10.4, 20.6, 99.2, 49.1), (1536.0, 864.0), (1920, 1080)),
            Some(PixelRect {
                x: 13,
                y: 25,
                w: 124,
                h: 63
            })
        );
    }

    #[test]
    fn zero_area_or_zero_window_has_no_pixel_rect() {
        assert_eq!(
            to_pixel_rect(lr(10.0, 10.0, 0.0, 20.0), (100.0, 100.0), (100, 100)),
            None
        );
        assert_eq!(
            to_pixel_rect(lr(10.0, 10.0, 20.0, 20.0), (0.0, 100.0), (100, 100)),
            None
        );
        assert_eq!(
            to_pixel_rect(lr(10.0, 10.0, 20.0, 20.0), (100.0, 100.0), (0, 100)),
            None
        );
    }
}
