//! Apps' own icons, read from their executables once, away from the UI thread.

use std::sync::Arc;

use gpui::{Context, RenderImage};
use image::{Frame, RgbaImage};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, HBITMAP,
    ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
};

use crate::app::YapApp;

/// Large enough to stay sharp on a high-DPI screen.
const SIZE: i32 = 48;

/// A bitmap's pixels as top-down BGRA.
fn pixels(bitmap: HBITMAP) -> Option<Vec<u8>> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bytes = vec![0u8; (SIZE * SIZE * 4) as usize];
    // SAFETY: `bytes` holds SIZE rows of SIZE 32-bit pixels, as `info` asks for.
    let rows = unsafe {
        let screen = GetDC(None);
        let to = Some(bytes.as_mut_ptr().cast());
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            SIZE as u32,
            to,
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        rows
    };
    (rows == SIZE).then_some(bytes)
}

/// The first icon in the file at `path`, or `None` when it has none.
fn read(path: &str) -> Option<Vec<u8>> {
    let mut file = [0u16; 260];
    let wide: Vec<u16> = path.encode_utf16().collect();
    // The last place stays 0, the end of the name.
    file[..259].get_mut(..wide.len())?.copy_from_slice(&wide);
    let mut icons = [HICON::default()];
    // SAFETY: the name ends in 0; the icon and its bitmaps are freed below.
    unsafe {
        let found = PrivateExtractIconsW(&file, 0, SIZE, SIZE, Some(&mut icons), None, 0);
        if found == 0 || found == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let read = GetIconInfo(icons[0], &mut info);
        let (colour, mask) = (pixels(info.hbmColor), pixels(info.hbmMask));
        for bitmap in [info.hbmColor, info.hbmMask] {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
            }
        }
        let _ = DestroyIcon(icons[0]);
        read.ok()?;
        let mut colour = colour?;
        // An old icon without alpha takes its shape from the mask: black is opaque.
        if colour.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
            let mask = mask?;
            for (pixel, mask) in colour
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask.as_chunks::<4>().0)
            {
                pixel[3] = if mask[0] == 0 { 255 } else { 0 };
            }
        }
        Some(colour)
    }
}

impl YapApp {
    /// Reads the icons of apps not seen before.
    pub fn load_app_icons(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .apps
            .iter()
            .filter_map(|app| app.path.as_ref())
            .filter(|path| !self.app_icons.contains_key(*path))
            .cloned()
            .collect();
        for path in paths {
            self.app_icons.insert(path.clone(), None);
            let file = path.clone();
            let reading = cx.background_executor().spawn(async move { read(&file) });
            cx.spawn(async move |this, cx| {
                let Some(pixels) = reading.await else { return };
                // GPUI draws BGRA, whatever the buffer's type is called.
                let Some(image) = RgbaImage::from_raw(SIZE as u32, SIZE as u32, pixels) else {
                    return;
                };
                let image = Arc::new(RenderImage::new(vec![Frame::new(image)]));
                let _ = this.update(cx, |this, cx| {
                    this.app_icons.insert(path, Some(image));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn app_icon(&self, path: Option<&str>) -> Option<Arc<RenderImage>> {
        self.app_icons.get(path?)?.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_icon_and_survives_files_without_one() {
        let folder = std::env::var("WINDIR").unwrap();
        let pixels = read(&format!("{folder}\\explorer.exe")).unwrap();
        assert_eq!(pixels.len(), (SIZE * SIZE * 4) as usize);
        assert!(
            pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 255)
                && pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 0)
        );
        assert!(read(&format!("{folder}\\win.ini")).is_none());
        assert!(read(&"x".repeat(400)).is_none());
    }
}
