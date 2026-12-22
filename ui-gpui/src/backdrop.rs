//! A blurred picture of the window, to lay behind the search box. GPUI has no
//! blur of its own, and asking Windows for one would blur only what is behind
//! the window. The picture is small, so it costs little to make and to draw.

use std::sync::Arc;

use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, ReleaseDC, SRCCOPY, SelectObject,
    SetStretchBltMode, StretchBlt,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, WindowFromPoint,
};

use crate::theme::window_hwnd;

/// How much smaller the picture is than the window.
const SHRINK: i32 = 6;
const RADIUS: usize = 3;

/// The window as it is on screen, small, as BGRA.
fn capture(window: &Window) -> Option<(usize, usize, Vec<u8>)> {
    let hwnd = HWND(window_hwnd(window)? as *mut _);
    // SAFETY: plain GDI on our own window's part of the screen; everything
    // made here is freed here, after its pixels are copied out.
    unsafe {
        let (mut area, mut origin) = (RECT::default(), POINT::default());
        GetClientRect(hwnd, &mut area).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        // Another window over ours would be in the picture.
        let covered = [(1, 1), (1, 9), (5, 5), (9, 1), (9, 9)]
            .iter()
            .any(|(x, y)| {
                let at = POINT {
                    x: origin.x + area.right * x / 10,
                    y: origin.y + area.bottom * y / 10,
                };
                GetAncestor(WindowFromPoint(at), GA_ROOT) != hwnd
            });
        if covered {
            return None;
        }
        let (width, height) = (area.right / SHRINK, area.bottom / SHRINK);
        if width < 8 || height < 8 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = std::ptr::null_mut();
        let mut pixels = None;
        if let Ok(bitmap) =
            CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            let before = SelectObject(memory, bitmap.into());
            SetStretchBltMode(memory, HALFTONE);
            let copied = StretchBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                origin.x,
                origin.y,
                area.right,
                area.bottom,
                SRCCOPY,
            );
            if copied.as_bool() && !bits.is_null() {
                let size = (width * height * 4) as usize;
                pixels = Some(std::slice::from_raw_parts(bits.cast::<u8>(), size).to_vec());
            }
            SelectObject(memory, before);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        Some((width as usize, height as usize, pixels?))
    }
}

/// Averages each pixel with its neighbours along rows and then columns; three
/// times over is close to a Gaussian blur.
fn blur(pixels: &mut [u8], width: usize, height: usize, radius: usize) {
    let mut line = Vec::new();
    let mut run = |start: usize, step: usize, count: usize| {
        for channel in 0..3 {
            line.clear();
            line.extend((0..count).map(|i| u32::from(pixels[(start + i * step) * 4 + channel])));
            let at = |i: isize| line[i.clamp(0, count as isize - 1) as usize];
            let reach = radius as isize;
            let mut sum: u32 = (-reach..=reach).map(at).sum();
            for i in 0..count {
                pixels[(start + i * step) * 4 + channel] = (sum / (2 * radius as u32 + 1)) as u8;
                sum = sum + at(i as isize + reach + 1) - at(i as isize - reach);
            }
        }
    };
    for _ in 0..3 {
        (0..height).for_each(|y| run(y * width, 1, width));
        (0..width).for_each(|x| run(x, width, height));
    }
}

pub fn blurred(window: &Window) -> Option<Arc<RenderImage>> {
    let (width, height, mut pixels) = capture(window)?;
    blur(&mut pixels, width, height, RADIUS);
    pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|pixel| pixel[3] = 255);
    let image = RgbaImage::from_raw(width as u32, height as u32, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(image)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blur_spreads_light_evenly() {
        let (width, height) = (21, 15);
        let mut pixels = vec![0u8; width * height * 4];
        let middle = (7 * width + 10) * 4;
        for y in 5..10 {
            for x in 8..13 {
                pixels[(y * width + x) * 4] = 250;
            }
        }
        blur(&mut pixels, width, height, 2);
        let at = |x: usize, y: usize| pixels[(y * width + x) * 4];
        assert!(pixels[middle] < 200 && at(10, 7) > at(6, 7) && at(6, 7) > at(3, 7));
        assert!(at(6, 7).abs_diff(at(14, 7)) <= 1);
        // A flat picture stays as it is, up to its edges.
        let mut flat = vec![90u8; width * height * 4];
        blur(&mut flat, width, height, 3);
        assert!(flat.iter().all(|v| *v == 90));
    }
}
