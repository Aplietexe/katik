//! Images small enough for the clients to show.

use crate::decode::find;
use fast_image_resize::Resizer;
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    metadata::Orientation,
};
use std::io::Cursor;

pub(crate) const LONGEST_SIDE: u32 = 2048;
pub(crate) const MOST_BYTES: usize = 3 << 20;
const MOST_PIXELS: u64 = 50_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
    /// As the site sent it, turned the way it's meant to be seen.
    pub original: Size,
    pub shown: Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// Reduces a PNG, JPEG, GIF or WebP only if it's too large to show. The error is Katik's own words.
pub fn fit(file: &[u8]) -> Result<Image, String> {
    let damaged = |_| "Katik couldn't read this image. It may be damaged.".to_owned();
    let reader = ImageReader::new(Cursor::new(file)).with_guessed_format().map_err(|error| damaged(error.into()))?;
    let format = reader.format();
    let mut decoder = reader.into_decoder().map_err(damaged)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(format!("This image has {width} x {height} pixels, too many for Katik to show."));
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Even if the file goes out unchanged, because a client can fail on a damaged one.
    let image = DynamicImage::from_decoder(decoder).map_err(damaged)?;
    let original = match orientation {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => {
            Size { width: height, height: width }
        }
        _ => Size { width, height },
    };
    let mut side = width.max(height);
    if let Some(format) = format
        && side <= LONGEST_SIDE
        && file.len() <= MOST_BYTES
        && !(format == ImageFormat::Jpeg && is_cut(file))
    {
        return Ok(Image { bytes: file.to_vec(), media_type: format.to_mime_type(), original, shown: original });
    }
    side = side.min(LONGEST_SIDE);
    loop {
        let mut small = reduce(&image, side)?;
        small.apply_orientation(orientation);
        let shown = Size { width: small.width(), height: small.height() };
        if let Some((bytes, media_type)) = encode(small, format == Some(ImageFormat::Jpeg)).map_err(damaged)? {
            return Ok(Image { bytes, media_type, original, shown });
        }
        side = side * 3 / 4;
    }
}

/// Whether a JPEG stops before its end. The decoder leaves the rest gray, but a client can fail on the file.
fn is_cut(jpeg: &[u8]) -> bool {
    let pixels = jpeg.windows(2).rposition(|marker| marker == b"\xff\xda").unwrap_or_default();
    find(&jpeg[pixels..], b"\xff\xd9").is_none()
}

fn reduce(image: &DynamicImage, side: u32) -> Result<DynamicImage, String> {
    let longest = image.width().max(image.height());
    let scale = |length: u32| (length * side).div_ceil(longest);
    let mut small = DynamicImage::new(scale(image.width()), scale(image.height()), image.color());
    let resized = Resizer::new().resize(image, &mut small, None);
    resized.map_err(|_| "Katik couldn't reduce this image.".to_owned())?;
    Ok(small)
}

/// JPEG for a photo, and otherwise PNG unless only JPEG makes it small enough. JPEG can't keep transparency.
/// `None` if the file is still too large.
fn encode(image: DynamicImage, photo: bool) -> ImageResult<Option<(Vec<u8>, &'static str)>> {
    let transparent = image.color().has_alpha() && image.to_rgba8().pixels().any(|pixel| pixel.0[3] < u8::MAX);
    let image = match (transparent, image.color().has_color()) {
        (true, _) => DynamicImage::from(image.into_rgba8()),
        (false, true) => image.into_rgb8().into(),
        (false, false) => image.into_luma8().into(),
    };
    let mut file = Vec::new();
    if !photo {
        image.write_with_encoder(PngEncoder::new(&mut file))?;
        if file.len() <= MOST_BYTES {
            return Ok(Some((file, "image/png")));
        }
    }
    if !transparent {
        file.clear();
        image.write_with_encoder(JpegEncoder::new_with_quality(&mut file, 90))?;
        if file.len() <= MOST_BYTES {
            return Ok(Some((file, "image/jpeg")));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgba, RgbaImage};

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);

    /// The left half in one color and the right half in another.
    fn halves(width: u32, height: u32, left: Rgba<u8>, right: Rgba<u8>) -> DynamicImage {
        RgbaImage::from_fn(width, height, |x, _| if x < width / 2 { left } else { right }).into()
    }

    /// Exif data that says only how to turn the image.
    fn turned(orientation: u8) -> Vec<u8> {
        [&b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"[..], &[orientation, 0, 0, 0, 0, 0, 0]].concat()
    }

    fn jpeg(image: DynamicImage, exif: Vec<u8>) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 90);
        encoder.set_exif_metadata(exif).expect("JPEG has Exif data");
        image.to_rgb8().write_with_encoder(encoder).expect("an encoded image");
        file
    }

    fn png(image: DynamicImage) -> Vec<u8> {
        let mut file = Vec::new();
        image.write_with_encoder(PngEncoder::new(&mut file)).expect("an encoded image");
        file
    }

    fn shown(image: &Image) -> RgbaImage {
        image::load_from_memory(&image.bytes).expect("a readable image").into_rgba8()
    }

    #[test]
    fn a_small_file_is_passed_on_unchanged() {
        let file = png(halves(2048, 10, RED, BLUE));
        let size = Size { width: 2048, height: 10 };
        assert_eq!(fit(&file), Ok(Image { bytes: file, media_type: "image/png", original: size, shown: size }));
    }

    #[test]
    fn a_large_photo_shrinks_and_stands_upright() {
        // Turned a quarter to the right, the left half comes out on top.
        let image = fit(&jpeg(halves(3000, 1500, RED, BLUE), turned(6))).expect("an image");
        assert_eq!(image.media_type, "image/jpeg");
        assert_eq!(image.original, Size { width: 1500, height: 3000 });
        assert_eq!(image.shown, Size { width: 1024, height: 2048 });
        let pixels = shown(&image);
        assert_eq!(pixels.dimensions(), (1024, 2048));
        assert!(pixels[(500, 100)].0[0] > 240 && pixels[(500, 100)].0[2] < 15);
        assert!(pixels[(500, 1900)].0[2] > 240 && pixels[(500, 1900)].0[0] < 15);
    }

    #[test]
    fn a_reduced_image_keeps_its_transparency() {
        let image = fit(&png(halves(4096, 100, Rgba([255, 0, 0, 0]), BLUE))).expect("an image");
        assert_eq!((image.media_type, image.shown), ("image/png", Size { width: 2048, height: 50 }));
        let pixels = shown(&image);
        assert_eq!((pixels[(100, 25)].0[3], pixels[(2000, 25)]), (0, BLUE));
    }

    #[test]
    fn a_file_with_few_pixels_can_still_be_too_large() {
        let mut state = 1u32;
        let noise = RgbaImage::from_fn(1500, 1500, |_, _| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255])
        });
        let file = png(noise.into());
        assert!(file.len() > MOST_BYTES);
        let image = fit(&file).expect("an image");
        assert!(image.bytes.len() <= MOST_BYTES);
        assert_eq!((image.media_type, image.shown.width), ("image/jpeg", image.shown.height));
    }

    #[test]
    fn clients_never_get_a_broken_file() {
        let photo = jpeg(halves(1000, 1000, RED, BLUE), turned(1));
        let cut = fit(&photo[..photo.len() / 2]).expect("the part that arrived");
        assert!(cut.bytes.ends_with(b"\xff\xd9"));
        assert!(shown(&cut)[(100, 100)].0[0] > 240);
        assert!(fit(&png(halves(100, 100, RED, BLUE))[..60]).is_err());
    }

    #[test]
    fn a_huge_image_gives_its_size() {
        let header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x27\x10\0\0\x13\x89\x08\0\0\0\0\xf9\x60\xfb1";
        let error = fit(&[&header[..], b"\0\0\0\0IDAT5\xaf\x06\x1e"].concat()).expect_err("over 50 megapixels");
        assert!(error.contains("10000 x 5001"), "{error}");
    }
}
