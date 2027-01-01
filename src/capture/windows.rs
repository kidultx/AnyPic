//! Primary-display GDI capture. All handles stay on the capture worker thread.

use std::ptr::null_mut;
use std::time::Instant;

use cpui::Bitmap;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC,
    HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY,
    SelectObject,
};

use super::{Capture, NATIVE_CAPTURE_BUDGET, native_rgba_len, rgba_from_bgrx};

fn operation_error(operation: &str) -> String {
    format!(
        "Windows 截图 {operation} 失败：{}",
        std::io::Error::last_os_error()
    )
}

fn valid_object(object: HGDIOBJ) -> bool {
    !object.is_null() && object as isize != -1
}

struct Resources {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Resources {
    fn new() -> Self {
        Self {
            screen: null_mut(),
            memory: null_mut(),
            bitmap: null_mut(),
            previous: null_mut(),
        }
    }

    /// Restore the old selection before deleting the DIB. If restoration fails, destroy its
    /// memory DC first, so we never delete a bitmap still selected in a live DC.
    fn release(&mut self) -> Result<(), String> {
        let mut error = None;
        // SAFETY: these are this thread's successfully acquired, still-owned GDI resources.
        // A field is cleared only after release succeeds; Drop can retry failed releases.
        unsafe {
            if !self.memory.is_null() && !self.previous.is_null() {
                if valid_object(SelectObject(self.memory, self.previous)) {
                    self.previous = null_mut();
                } else {
                    error = Some(operation_error("SelectObject（恢复）"));
                    if DeleteDC(self.memory) != 0 {
                        self.memory = null_mut();
                        self.previous = null_mut();
                    }
                }
            }
            if !self.bitmap.is_null() && (self.previous.is_null() || self.memory.is_null()) {
                if DeleteObject(self.bitmap) != 0 {
                    self.bitmap = null_mut();
                } else if error.is_none() {
                    error = Some(operation_error("DeleteObject"));
                }
            }
            if !self.memory.is_null() {
                if DeleteDC(self.memory) != 0 {
                    self.memory = null_mut();
                    self.previous = null_mut();
                } else if error.is_none() {
                    error = Some(operation_error("DeleteDC"));
                }
            }
            if !self.screen.is_null() {
                if ReleaseDC(null_mut(), self.screen) != 0 {
                    self.screen = null_mut();
                } else if error.is_none() {
                    error = Some(operation_error("ReleaseDC"));
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

pub(super) fn capture() -> Result<Capture, String> {
    let started = Instant::now();
    // The Windows primary monitor contains (0, 0). The flag also selects the primary monitor
    // when that point does not lie on a monitor. Coordinates remain signed physical pixels.
    // SAFETY: a value POINT and documented monitor selection flag, no borrowed pointers.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if monitor.is_null() {
        return Err(operation_error("MonitorFromPoint"));
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: the monitor is a system handle; info is correctly sized and writable.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(operation_error("GetMonitorInfoW"));
    }
    let bounds = info.rcMonitor;
    let width = bounds
        .right
        .checked_sub(bounds.left)
        .ok_or_else(|| "Windows 主显示器宽度溢出".to_owned())?;
    let height = bounds
        .bottom
        .checked_sub(bounds.top)
        .ok_or_else(|| "Windows 主显示器高度溢出".to_owned())?;
    let len = native_rgba_len(width, height, NATIVE_CAPTURE_BUDGET)?;

    let mut resources = Resources::new();
    // SAFETY: NULL requests a screen DC; this worker releases it with the same NULL HWND.
    resources.screen = unsafe { GetDC(null_mut()) };
    if resources.screen.is_null() {
        return Err(operation_error("GetDC"));
    }
    // SAFETY: the screen DC is valid and owned through the following operations.
    resources.memory = unsafe { CreateCompatibleDC(resources.screen) };
    if resources.memory.is_null() {
        return Err(operation_error("CreateCompatibleDC"));
    }
    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down: the first row is the top of the display
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    let mut bits = null_mut();
    // SAFETY: valid DC, checked positive dimensions, sized BITMAPINFO. A NULL section lets
    // GDI own the pixel allocation until DeleteObject. bits is an out-pointer.
    resources.bitmap = unsafe {
        CreateDIBSection(
            resources.screen,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut bits,
            null_mut(),
            0,
        )
    };
    if resources.bitmap.is_null() || bits.is_null() {
        return Err(operation_error("CreateDIBSection"));
    }
    // SAFETY: bitmap and memory DC are this thread's valid GDI handles.
    let previous = unsafe { SelectObject(resources.memory, resources.bitmap) };
    if !valid_object(previous) {
        return Err(operation_error("SelectObject"));
    }
    resources.previous = previous;
    // SAFETY: both DCs and the selected DIB are live; width/height match the allocated DIB.
    if unsafe {
        BitBlt(
            resources.memory,
            0,
            0,
            width,
            height,
            resources.screen,
            bounds.left,
            bounds.top,
            SRCCOPY | CAPTUREBLT,
        )
    } == 0
    {
        return Err(operation_error("BitBlt"));
    }
    // SAFETY: finish this thread's GDI writes before reading the DIB pointer.
    if unsafe { GdiFlush() } == 0 {
        return Err(operation_error("GdiFlush"));
    }
    // SAFETY: a 32-bit BI_RGB row has width*4 bytes, with no additional padding. Dimensions
    // and len <= isize::MAX were checked before allocation. The DIB is live and GDI is flushed.
    let bgrx = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), len) };
    let rgba = rgba_from_bgrx(width, height, bgrx)?;
    resources.release()?;
    let bitmap = Bitmap::from_rgba(width as u32, height as u32, rgba)
        .ok_or_else(|| "创建 Windows 截图位图失败：像素尺寸不符".to_owned())?;
    Ok(Capture {
        bitmap,
        capture_ms: started.elapsed().as_millis(),
        png_bytes: None,
    })
}
