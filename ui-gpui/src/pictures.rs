//! The pictures on the soundboard's pads. Each is kept as a small copy in the
//! soundboard's folder, so it stays when the file it came from goes.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageFormat, ImageReader, Limits, imageops::FilterType};

use crate::store::new_id;

pub const PICTURE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// The longer side of what is kept. The largest pad is far smaller.
const SIDE: u32 = 720;
const LARGEST_FILE: u64 = 64 << 20;

pub fn is_picture(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    PICTURE_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// Keeps a small copy of a picture in `folder` and gives its file name. Slow:
/// run it off the UI thread.
pub fn keep_picture(folder: &Path, source: &Path) -> Result<String, String> {
    let shown = source.file_name().unwrap_or_default().to_string_lossy();
    let unreadable = || format!("yap can't read the picture {shown}.");
    let size = fs::metadata(source).map_err(|_| unreadable())?.len();
    if size > LARGEST_FILE {
        return Err(format!("{shown} is too large."));
    }
    let bytes = fs::read(source).map_err(|_| unreadable())?;
    let (small, format) = shrink(&bytes).ok_or_else(unreadable)?;
    let extension = if format == ImageFormat::Png {
        "png"
    } else {
        "jpg"
    };
    // A name of its own: what was drawn from the last one is remembered by it.
    let file = format!("{}.{extension}", new_id());
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(folder.join(&file), small))
        .map_err(|error| format!("Couldn't save the picture: {error}"))?;
    Ok(file)
}

/// The picture no larger than needed: as PNG where some of it is see-through.
fn shrink(bytes: &[u8]) -> Option<(Vec<u8>, ImageFormat)> {
    // By what is in the file, whatever its name says.
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    if picture.width().max(picture.height()) > SIDE {
        picture = picture.resize(SIDE, SIDE, FilterType::Triangle);
    }
    let clear =
        picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel.0[3] < 255);
    let (picture, format) = if clear {
        (DynamicImage::from(picture.to_rgba8()), ImageFormat::Png)
    } else {
        (DynamicImage::from(picture.to_rgb8()), ImageFormat::Jpeg)
    };
    let mut small = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut small), format)
        .ok()?;
    Some((small, format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::from(RgbaImage::from_pixel(width, height, Rgba(color)))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn large_pictures_are_kept_small() {
        let (small, format) = shrink(&png(1600, 800, [200, 40, 40, 255])).unwrap();
        assert_eq!(format, ImageFormat::Jpeg);
        let small = image::load_from_memory(&small).unwrap();
        assert_eq!((small.width(), small.height()), (720, 360));
        // One that is see-through stays so, and a small one its size.
        let (clear, format) = shrink(&png(64, 32, [0, 0, 0, 90])).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(image::load_from_memory(&clear).unwrap().width(), 64);
        assert!(shrink(b"not a picture").is_none());
    }

    #[test]
    fn pictures_are_known_by_their_name() {
        assert!(is_picture(Path::new("a/Cover.JPG")) && is_picture(Path::new("b.webp")));
        assert!(!is_picture(Path::new("song.mp3")) && !is_picture(Path::new("png")));
    }
}
