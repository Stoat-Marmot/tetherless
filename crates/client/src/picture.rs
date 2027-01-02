//! People's pictures. What others send is not trusted: it has to be a small JPEG of one exact size,
//! and the window only ever gets a new copy of it that we drew ourselves.

use std::io::Cursor;

use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, Rgb, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder},
    imageops::{self, FilterType},
    metadata::Orientation,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

use crate::Error;

/// How wide and high every picture is.
pub const SIDE: u32 = 256;
/// The largest one that is sent or taken.
pub const MAX_BYTES: usize = 64 * 1024;
/// The largest file that someone can choose theirs from.
pub const MAX_FILE: usize = 25 * 1024 * 1024;
/// How many dots that file can have. A small file can claim to have far too many to fit in memory.
const MAX_DOTS: u64 = 110_000_000;
const MAX_EDGE: u32 = 30_000;
const MAX_MEMORY: u64 = 1024 * 1024 * 1024;
/// The shorter side of what they choose the part from. It can be made four times as large.
const PREVIEW: u32 = 4 * SIDE;

/// Which part of a preview to use, in its dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub x: u32,
    pub y: u32,
    pub side: u32,
}

/// Reads a file that someone chose, and returns it smaller and the right way up, as a JPEG. Nothing
/// else that was in the file is in that, such as where a photo was taken.
pub fn open(file: &[u8]) -> Result<Vec<u8>, Error> {
    if file.len() > MAX_FILE {
        return Err(Error::LargePicture);
    }
    let bad = |_| Error::BadPicture;
    let (mut picture, turned) = match image::guess_format(file).map_err(bad)? {
        ImageFormat::Jpeg => {
            let (picture, turned) = read_jpeg(file, false)?;
            (DynamicImage::ImageRgb8(picture), turned)
        }
        ImageFormat::Png => decode(PngDecoder::new(Cursor::new(file)).map_err(bad)?)?,
        ImageFormat::WebP => decode(WebPDecoder::new(Cursor::new(file)).map_err(bad)?)?,
        _ => return Err(Error::BadPicture),
    };
    let (width, height) = (picture.width(), picture.height());
    let shorter = width.min(height);
    if shorter == 0 {
        return Err(Error::BadPicture);
    }
    if shorter > PREVIEW {
        let smaller =
            |edge: u32| (u64::from(edge) * u64::from(PREVIEW) / u64::from(shorter)) as u32;
        picture = picture.thumbnail_exact(smaller(width), smaller(height));
    }
    picture.apply_orientation(turned);
    write_jpeg(&on_white(picture), 95)
}

/// Makes someone's picture from a part of what `open` returned.
pub fn make(preview: &[u8], part: Part) -> Result<Vec<u8>, Error> {
    let (picture, _) = read_jpeg(preview, false)?;
    let side = part.side.clamp(1, picture.width().min(picture.height()));
    let x = part.x.min(picture.width() - side);
    let y = part.y.min(picture.height() - side);
    let part = imageops::crop_imm(&picture, x, y, side, side);
    let small = imageops::resize(&*part, SIDE, SIDE, FilterType::Lanczos3);
    for quality in (10..=90).rev().step_by(10) {
        let made = write_jpeg(&small, quality)?;
        if made.len() <= MAX_BYTES {
            return Ok(made);
        }
    }
    Err(Error::LargePicture)
}

/// Checks a picture that someone sent, and draws it again for the window.
pub fn redraw(sent: &[u8]) -> Result<Vec<u8>, Error> {
    write_jpeg(&read(sent)?, 95)
}

/// Whether this is a picture that an app may send.
pub fn is_sound(sent: &[u8]) -> bool {
    read(sent).is_ok()
}

fn read(sent: &[u8]) -> Result<RgbImage, Error> {
    if sent.len() > MAX_BYTES {
        return Err(Error::LargePicture);
    }
    let (picture, _) = read_jpeg(sent, true)?;
    (picture.dimensions() == (SIDE, SIDE))
        .then_some(picture)
        .ok_or(Error::BadPicture)
}

/// Uses none of the unsafe code in the library. Also returns how a photo has to be turned. `sent` is
/// whether someone else sent it: then it has to be small and whole. People's own files often have
/// small faults that every other program ignores.
fn read_jpeg(bytes: &[u8], sent: bool) -> Result<(RgbImage, Orientation), Error> {
    let edge = if sent { SIDE } else { MAX_EDGE } as usize;
    let options = DecoderOptions::new_safe()
        .set_strict_mode(sent)
        .set_use_unsafe(false)
        .set_max_width(edge)
        .set_max_height(edge)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let bad = |_| Error::BadPicture;
    decoder.decode_headers().map_err(bad)?;
    let (width, height) = decoder.dimensions().ok_or(Error::BadPicture)?;
    if (width as u64).saturating_mul(height as u64) > MAX_DOTS {
        return Err(Error::LargePicture);
    }
    let turned = decoder
        .exif()
        .and_then(|exif| Orientation::from_exif_chunk(exif))
        .unwrap_or(Orientation::NoTransforms);
    let dots = decoder.decode().map_err(bad)?;
    let picture = RgbImage::from_raw(width as u32, height as u32, dots);
    Ok((picture.ok_or(Error::BadPicture)?, turned))
}

fn decode(mut decoder: impl ImageDecoder) -> Result<(DynamicImage, Orientation), Error> {
    let bad = |_| Error::BadPicture;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_DOTS || width.max(height) > MAX_EDGE {
        return Err(Error::LargePicture);
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_MEMORY);
    decoder.set_limits(limits).map_err(bad)?;
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok((DynamicImage::from_decoder(decoder).map_err(bad)?, turned))
}

/// A JPEG has no see-through parts.
fn on_white(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let picture = picture.into_rgba8();
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0;
        let over = |dot: u8| {
            let (dot, a) = (u32::from(dot), u32::from(a));
            ((dot * a + 255 * (255 - a)) / 255) as u8
        };
        Rgb([r, g, b].map(over))
    })
}

fn write_jpeg(picture: &RgbImage, quality: u8) -> Result<Vec<u8>, Error> {
    let mut made = Vec::new();
    JpegEncoder::new_with_quality(&mut made, quality)
        .encode_image(picture)
        .map_err(|_| Error::BadPicture)?;
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Part = Part {
        x: 0,
        y: 0,
        side: u32::MAX,
    };

    fn file(picture: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut made = Cursor::new(Vec::new());
        picture.into().write_to(&mut made, format).unwrap();
        made.into_inner()
    }

    /// Red on the left and blue on the right.
    fn halves(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, _| match x < width / 2 {
            true => Rgb([250, 0, 0]),
            false => Rgb([0, 0, 250]),
        })
    }

    fn colour(made: &[u8], x: u32, y: u32) -> &'static str {
        let (picture, _) = read_jpeg(made, false).unwrap();
        match picture.get_pixel(x, y).0 {
            [200..=255, ..60, ..60] => "red",
            [..60, ..60, 200..=255] => "blue",
            [240..=255, 240..=255, 240..=255] => "white",
            _ => "other",
        }
    }

    #[test]
    fn only_the_first_image_of_a_moving_file_is_used() {
        // Eight by eight dots, first red and then blue.
        let webp = include_bytes!("../tests/pictures/moving.webp");
        let png = include_bytes!("../tests/pictures/moving.png");
        for moving in [&webp[..], &png[..]] {
            let made = make(&open(moving).unwrap(), WHOLE).unwrap();
            assert_eq!(colour(&made, 128, 128), "red");
        }
    }

    #[test]
    fn every_kind_of_file_becomes_a_small_square() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            for (width, height) in [(3000, 2000), (40, 90), (1, 1)] {
                let preview = open(&file(halves(width, height), format)).unwrap();
                let (shown, _) = read_jpeg(&preview, false).unwrap();
                assert!(shown.width().min(shown.height()) <= PREVIEW);
                let made = make(&preview, WHOLE).unwrap();
                assert!(made.len() <= MAX_BYTES && is_sound(&made), "{format:?}");
                assert!(redraw(&made).is_ok());
            }
        }
        let grey = image::GrayImage::from_pixel(300, 300, image::Luma([255]));
        let made = make(&open(&file(grey, ImageFormat::Jpeg)).unwrap(), WHOLE).unwrap();
        assert_eq!(colour(&made, 100, 100), "white");
    }

    #[test]
    fn they_get_the_part_they_chose() {
        let preview = open(&file(halves(800, 400), ImageFormat::Png)).unwrap();
        for (x, at_left, at_right) in [
            (0, "red", "red"),
            (200, "red", "blue"),
            (400, "blue", "blue"),
        ] {
            let made = make(&preview, Part { x, y: 0, side: 400 }).unwrap();
            assert_eq!(
                (colour(&made, 20, 128), colour(&made, 235, 128)),
                (at_left, at_right)
            );
        }
        // Further than it goes.
        let part = Part {
            x: u32::MAX,
            y: u32::MAX,
            side: 0,
        };
        assert_eq!(colour(&make(&preview, part).unwrap(), 9, 9), "blue");
    }

    #[test]
    fn what_was_see_through_is_white() {
        let clear = image::RgbaImage::from_pixel(300, 300, image::Rgba([0, 0, 0, 0]));
        let preview = open(&file(clear, ImageFormat::Png)).unwrap();
        assert_eq!(colour(&preview, 150, 150), "white");
    }

    /// The hardest thing there is to make small.
    #[test]
    fn random_dots_still_fit() {
        let mut state = 1u32;
        let noise = RgbImage::from_fn(SIDE, SIDE, |_, _| {
            Rgb([0; 3].map(|_: u8| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            }))
        });
        let made = make(&open(&file(noise, ImageFormat::Png)).unwrap(), WHOLE).unwrap();
        assert!(made.len() <= MAX_BYTES);
    }

    /// A photo taken with the phone on its side, with a note of where that was.
    #[test]
    fn a_photo_is_turned_and_loses_what_else_is_in_it() {
        let plain = file(halves(600, 400), ImageFormat::Jpeg);
        let mut note =
            b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        note.extend(b"51.5007 N SECRET PLACE");
        let length = (note.len() as u16 + 2).to_be_bytes();
        let photo = [&plain[..2], &[0xff, 0xe1], &length, &note, &plain[2..]].concat();
        let preview = open(&photo).unwrap();
        let (shown, _) = read_jpeg(&preview, false).unwrap();
        assert_eq!(shown.dimensions(), (400, 600));
        // The left side is at the top now.
        assert_eq!(
            (colour(&preview, 200, 50), colour(&preview, 200, 550)),
            ("red", "blue")
        );
        for bytes in [&preview, &make(&preview, WHOLE).unwrap()] {
            assert!(!bytes.windows(6).any(|w| w == b"SECRET" || w == b"Exif\0\0"));
        }
    }

    #[test]
    fn other_files_are_refused() {
        let gif = b"GIF89a\x01\0\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\0;";
        let png = file(halves(50, 50), ImageFormat::Png);
        for bad in [
            &b""[..],
            b"hello",
            gif,
            &png[..png.len() / 2],
            b"\xff\xd8\xff",
        ] {
            assert!(matches!(open(bad), Err(Error::BadPicture)), "{bad:?}");
        }
        assert!(matches!(
            open(&vec![0; MAX_FILE + 1]),
            Err(Error::LargePicture)
        ));
        // Only says that it is huge.
        let mut claims = png.clone();
        claims[16..24].copy_from_slice(&[0, 0, 0x70, 0, 0, 0, 0x70, 0]);
        let crc = crc(&claims[12..29]);
        claims[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(matches!(open(&claims), Err(Error::LargePicture)));
    }

    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
            })
        })
    }

    #[test]
    fn others_can_only_send_a_small_jpeg() {
        let good = write_jpeg(&halves(SIDE, SIDE), 90).unwrap();
        assert!(is_sound(&good));
        for bad in [
            write_jpeg(&halves(SIDE + 1, SIDE), 90).unwrap(),
            write_jpeg(&halves(SIDE, 8), 90).unwrap(),
            file(halves(SIDE, SIDE), ImageFormat::Png),
            [&good[..], &vec![0; MAX_BYTES]].concat(),
            good[..good.len() / 3].to_vec(),
            Vec::new(),
        ] {
            assert!(!is_sound(&bad) && redraw(&bad).is_err());
        }
        // Whatever else is in theirs does not reach the window.
        let odd = [&good[..2], b"\xff\xfe\0\x08SECRET", &good[2..]].concat();
        let shown = redraw(&odd).unwrap();
        assert!(!shown.windows(6).any(|w| w == b"SECRET"));
    }
}
