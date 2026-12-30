//! A bounded image preview. Pass only known first-frame raster formats to
//! ImageMagick, and import tightly packed pixels rather than decoding on GTK.
use super::convert;
mod actions;
mod region;
pub(super) use actions::{Actions, Original, connect};
pub(super) use region::Frame;
use std::{io::Write, process::Stdio, sync::Arc};

const EDGE: usize = 2560;
const LIMIT: usize = 4 * EDGE * EDGE + 96;
pub(super) struct Raster {
    pub original: (u32, u32),
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

pub(crate) fn image_format(data: &[u8]) -> Option<&'static str> {
    // Whitelist raster decoders. SVG and arbitrary document loaders are excluded.
    let format = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if data.starts_with(&[255, 216, 255]) {
        "jpeg"
    } else if data.starts_with(b"GIF89a") || data.starts_with(b"GIF87a") {
        "gif"
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        "webp"
    } else {
        return None;
    };
    Some(format)
}

pub(super) fn embedded(bytes: Arc<[u8]>) -> Result<Raster, String> {
    if bytes.len() > 20 * super::MB {
        return Err("Image exceeds the embedded preview limit.".into());
    }
    let format = image_format(&bytes).ok_or("Unsupported image format.")?;
    let _slot = slot()?;
    // The converter reads stdin while we drain stdout. No paths or temporary
    // files are required for an attachment.
    let (reader, mut writer) = std::io::pipe().map_err(|e| e.to_string())?;
    let feed = std::thread::Builder::new()
        .spawn(move || {
            let _ = writer.write_all(&bytes);
        })
        .map_err(|e| e.to_string())?;
    let result = render(reader.into(), format);
    let _ = feed.join();
    result
}

pub(super) fn decode(input: Stdio, format: &str) -> Result<Raster, String> {
    let _slot = slot()?;
    render(input, format)
}

fn slot() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SLOT.lock().map_err(|_| "Preview worker stopped.".into())
}

fn render(input: Stdio, format: &str) -> Result<Raster, String> {
    let bytes = convert(
        input,
        "/usr/bin/magick",
        &[
            "-limit",
            "memory",
            "384MiB",
            "-limit",
            "map",
            "0",
            "-limit",
            "disk",
            "0",
            "-limit",
            "thread",
            "1",
            &format!("{format}:-[0]"),
            "-auto-orient",
            "-print",
            "%w %h\n",
            // Area averaging avoids the extra full-size cache needed by
            // -thumbnail on high-depth builds of ImageMagick.
            "-scale",
            &format!("{EDGE}x{EDGE}>"),
            "-print",
            "%w %h\n",
            "-colorspace",
            "sRGB",
            "-depth",
            "8",
            "rgba:-",
        ],
        LIMIT,
    )?;
    parse(bytes).ok_or_else(|| "Could not display this image.".into())
}

fn dimensions(line: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = std::str::from_utf8(line).ok()?.split_once(' ')?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn parse(mut bytes: Vec<u8>) -> Option<Raster> {
    let mut fields = bytes.splitn(3, |b| *b == b'\n');
    let original = dimensions(fields.next()?)?;
    let (w, h) = dimensions(fields.next()?)?;
    if w as usize > EDGE || h as usize > EDGE || fields.next()?.len() != (4 * w * h) as usize {
        return None;
    }
    bytes.drain(..bytes.len() - (4 * w * h) as usize);
    // Cairo uses premultiplied ARGB32 in native byte order.
    for p in bytes.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        #[cfg(target_endian = "little")]
        p.swap(0, 2);
        #[cfg(target_endian = "big")]
        p.rotate_right(1);
    }
    Some(Raster {
        original,
        width: w as i32,
        height: h as i32,
        pixels: bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_pixels_preserve_size_and_alpha() {
        let data = parse(b"4096 2048\n2 1\n\xff\x80\x00\x80\x00\n\xff\xff".to_vec()).unwrap();
        assert_eq!(data.original, (4096, 2048));
        assert_eq!((data.width, data.height), (2, 1));
        assert_eq!(data.pixels[..4], 0x80804000u32.to_ne_bytes());
        assert_eq!(data.pixels[4..], 0xff000affu32.to_ne_bytes());
    }
    #[test]
    fn rejects_bad_geometry_and_truncated_frames() {
        for input in [
            "0 1\n1 1\nrgba",
            "1 1\n1 1\nrgb",
            "1 1\n1 1\nrgba!",
            "1 1\n4294967295 2\nrgba",
        ] {
            assert!(parse(input.as_bytes().to_vec()).is_none());
        }
    }
}
