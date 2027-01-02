//! People's pictures. What others send is not trusted: it has to be a small JPEG of one exact size,
//! and the window only ever gets a new copy of it that we drew ourselves.

use std::io::Cursor;

use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, Rgb, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder},
    imageops::{self, FilterType},
    metadata::Orientation,
};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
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
/// How wide or high it can be.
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
    let (mut picture, turned, colours) = match image::guess_format(file).map_err(bad)? {
        ImageFormat::Jpeg => {
            let Photo {
                dots,
                turned,
                colours,
            } = read_jpeg(file, false)?;
            (DynamicImage::ImageRgb8(dots), turned, colours)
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
    let mut picture = on_white(picture);
    if let Some(colours) = colours {
        use_usual_colours(&mut picture, &colours);
    }
    write_jpeg(&picture, 95)
}

/// Many phones say what they mean by each colour. Our copy does not, so without this it would look
/// dull. If that part of the file is damaged, the colours stay as they are.
fn use_usual_colours(picture: &mut RgbImage, colours: &[u8]) {
    let Ok(theirs) = ColorProfile::new_from_slice(colours) else {
        return;
    };
    if theirs.color_space != DataColorSpace::Rgb {
        return;
    }
    let usual = ColorProfile::new_srgb();
    let options = TransformOptions::default();
    let Ok(change) = theirs.create_transform_8bit(Layout::Rgb, &usual, Layout::Rgb, options) else {
        return;
    };
    let mut changed = vec![0; picture.len()];
    if change.transform(picture, &mut changed).is_ok() {
        picture.copy_from_slice(&changed);
    }
}

/// Makes someone's picture from a part of what `open` returned.
pub fn make(preview: &[u8], part: Part) -> Result<Vec<u8>, Error> {
    let picture = read_jpeg(preview, false)?.dots;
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
    if !is_plain(sent) {
        return Err(Error::BadPicture);
    }
    let picture = read_jpeg(sent, true)?.dots;
    (picture.dimensions() == (SIDE, SIDE))
        .then_some(picture)
        .ok_or(Error::BadPicture)
}

/// Whether it has only the parts that our own app writes, and ends where the picture does. So nothing
/// else can be hidden in it, and the less common parts of the library are never used on it.
fn is_plain(sent: &[u8]) -> bool {
    let Some(mut rest) = sent.strip_prefix(b"\xff\xd8") else {
        return false;
    };
    loop {
        let [0xff, kind, high, low, ..] = *rest else {
            return false;
        };
        let size = usize::from(u16::from_be_bytes([high, low]));
        let Some(after) = rest.get(2 + size..) else {
            return false;
        };
        rest = after;
        match kind {
            0xda => break,
            0xe0 if size == 16 => {}
            0xc0 | 0xc4 | 0xdb => {}
            _ => return false,
        }
    }
    // Among the dots, this byte is always followed by a zero.
    let end = rest.windows(2).position(|w| w[0] == 0xff && w[1] != 0);
    end.is_some_and(|at| rest[at..] == *b"\xff\xd9")
}

struct Photo {
    dots: RgbImage,
    /// How it has to be turned.
    turned: Orientation,
    /// What the file says about its colours.
    colours: Option<Vec<u8>>,
}

/// Uses none of the unsafe code in the library. `sent` is whether someone else sent it: then it has to be small and whole. People's own files often have
/// small faults that every other program ignores.
fn read_jpeg(bytes: &[u8], sent: bool) -> Result<Photo, Error> {
    // The library would not say that this is what was wrong with someone's own file.
    let edge = if sent { SIDE as usize } else { 65_535 };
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
    if (width as u64).saturating_mul(height as u64) > MAX_DOTS
        || width.max(height) > MAX_EDGE as usize
    {
        return Err(Error::LargePicture);
    }
    let turned = decoder
        .exif()
        .and_then(|exif| Orientation::from_exif_chunk(exif))
        .unwrap_or(Orientation::NoTransforms);
    let colours = decoder.icc_profile();
    let dots = decoder.decode().map_err(bad)?;
    let dots = RgbImage::from_raw(width as u32, height as u32, dots).ok_or(Error::BadPicture)?;
    Ok(Photo {
        dots,
        turned,
        colours,
    })
}

type Decoded = (DynamicImage, Orientation, Option<Vec<u8>>);

fn decode(mut decoder: impl ImageDecoder) -> Result<Decoded, Error> {
    let bad = |_| Error::BadPicture;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_DOTS || width.max(height) > MAX_EDGE {
        return Err(Error::LargePicture);
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_MEMORY);
    decoder.set_limits(limits).map_err(bad)?;
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let colours = decoder.icc_profile().unwrap_or(None);
    let picture = DynamicImage::from_decoder(decoder).map_err(bad)?;
    Ok((picture, turned, colours))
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
    use image::{ImageEncoder, codecs::png::PngEncoder};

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
        let picture = read_jpeg(made, false).unwrap().dots;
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
                let shown = read_jpeg(&preview, false).unwrap().dots;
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
        let shown = read_jpeg(&preview, false).unwrap().dots;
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
        // Nothing else can be in it, or behind it.
        for odd in [
            [&good[..2], b"\xff\xfe\0\x08SECRET", &good[2..]].concat(),
            [&good[..], b"SECRET"].concat(),
            [&good[..], b"SECRET\xff\xd9"].concat(),
            [&good[..], &good[..]].concat(),
        ] {
            assert!(read_jpeg(&odd, true).is_ok(), "only `is_plain` stops it");
            assert!(!is_sound(&odd) && redraw(&odd).is_err());
        }
    }

    /// From other programs: in several passes, for printing, grey, and in pieces.
    #[test]
    fn other_kinds_of_jpeg_can_be_chosen_but_not_sent() {
        for (what, other) in [
            (
                "passes",
                &include_bytes!("../tests/pictures/passes.jpg")[..],
            ),
            ("print", include_bytes!("../tests/pictures/print.jpg")),
            ("pieces", include_bytes!("../tests/pictures/pieces.jpg")),
        ] {
            let made = make(&open(other).expect(what), WHOLE).unwrap();
            assert!(is_sound(&made), "{what}");
            assert!(!is_sound(other), "{what}");
        }
    }

    #[test]
    fn a_long_picture_says_that_it_is_too_large() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let long = open(&file(halves(MAX_EDGE + 1, 2), format));
            assert!(matches!(long, Err(Error::LargePicture)), "{format:?}");
            assert!(open(&file(halves(MAX_EDGE, 2), format)).is_ok());
        }
    }

    /// The same red, as a newer phone writes it.
    #[test]
    fn colours_look_as_they_did() {
        let red = RgbImage::from_pixel(40, 40, Rgb([234, 51, 35]));
        let colours = ColorProfile::new_display_p3().encode().unwrap();
        let mut photo = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut photo, 100);
        encoder.set_icc_profile(colours.clone()).unwrap();
        encoder.encode_image(&red).unwrap();
        let mut png = Vec::new();
        let mut encoder = PngEncoder::new(&mut png);
        encoder.set_icc_profile(colours).unwrap();
        red.write_with_encoder(encoder).unwrap();
        for file in [photo, png] {
            let made = make(&open(&file).unwrap(), WHOLE).unwrap();
            let dot = read_jpeg(&made, true).unwrap().dots.get_pixel(99, 99).0;
            assert!(matches!(dot, [250..=255, ..8, ..8]), "{dot:?}");
        }
    }
}
