//! Image parts for `view_page` (read-anything RA-R19 to R21): decode a picture, scale it so its
//! long edge is at most 1568 px, and encode it as PNG when that is at most 1 MiB, else as JPEG
//! quality 85; anything still over 2 MiB is refused with `render_failed`.
//!
//! Runs only in the guest's helper processes (`vam-doc image`, `vam-doc-render`), never in the
//! runtime and never on the host.

use base64::Engine as _;
use image::{DynamicImage, ImageFormat};

use crate::{DocError, EncodedImage};

/// Longest edge of a part, in pixels.
pub const MAX_EDGE: u32 = 1568;
/// A PNG up to this size is kept; a bigger image is re-encoded as JPEG.
pub const PNG_MAX_BYTES: usize = 1024 * 1024;
/// Largest part.
pub const MAX_PART_BYTES: usize = 2 * 1024 * 1024;
/// JPEG quality of a re-encoded part.
pub const JPEG_QUALITY: u8 = 85;
/// Most bytes the decoder may allocate for one picture.
const MAX_DECODE_ALLOC: u64 = 160 * 1024 * 1024;
/// Largest picture decoded, per edge.
const MAX_DECODE_EDGE: u32 = 16_384;

/// Decodes a PNG, JPEG, GIF (first frame) or WebP, within allocation limits.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, DocError> {
    let format = image::guess_format(bytes)
        .map_err(|_| DocError::UnsupportedType("the file is not a readable image".into()))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Err(DocError::UnsupportedType(
            "view_page shows PNG, JPEG, GIF and WebP images".into(),
        ));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| DocError::RenderFailed(format!("the image could not be decoded ({e})")))
}

/// The size `w` x `h` scaled so its long edge is at most `max` (never enlarged, at least 1 px).
pub fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= max || long == 0 {
        return (w.max(1), h.max(1));
    }
    let scale = |v: u32| (u64::from(v) * u64::from(max) + u64::from(long) / 2) / u64::from(long);
    (scale(w).max(1) as u32, scale(h).max(1) as u32)
}

/// `img` scaled so its long edge is at most 1568 px.
pub fn scale_to_fit(img: DynamicImage) -> DynamicImage {
    let (w, h) = fit(img.width(), img.height(), MAX_EDGE);
    if (w, h) == (img.width(), img.height()) {
        return img;
    }
    img.resize_exact(w, h, image::imageops::FilterType::Triangle)
}

fn encode_as(img: &DynamicImage, format: ImageFormat) -> Result<Vec<u8>, DocError> {
    let mut out = Vec::new();
    let result = match format {
        ImageFormat::Jpeg => {
            let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                std::io::Cursor::new(&mut out),
                JPEG_QUALITY,
            );
            rgb.write_with_encoder(encoder)
        }
        _ => img.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png),
    };
    result.map_err(|e| DocError::RenderFailed(format!("the image could not be encoded ({e})")))?;
    Ok(out)
}

/// The encoder choice of RA-R21 with its limits as arguments (for tests): PNG when at most
/// `png_max` bytes, else JPEG; over `max` is `render_failed`.
pub fn encode_with(
    img: &DynamicImage,
    png_max: usize,
    max: usize,
) -> Result<EncodedImage, DocError> {
    let png = encode_as(img, ImageFormat::Png)?;
    let (media_type, data) = if png.len() <= png_max {
        ("image/png", png)
    } else {
        ("image/jpeg", encode_as(img, ImageFormat::Jpeg)?)
    };
    if data.len() > max {
        return Err(DocError::RenderFailed(format!(
            "the image is {} bytes even as JPEG, over the 2 MiB limit",
            data.len()
        )));
    }
    Ok(EncodedImage {
        media_type: media_type.to_string(),
        width: img.width(),
        height: img.height(),
        data: base64::engine::general_purpose::STANDARD.encode(data),
    })
}

/// Scales and encodes `img` as one image part (RA-R20, R21).
pub fn to_part(img: DynamicImage) -> Result<EncodedImage, DocError> {
    let img = scale_to_fit(img);
    encode_with(&img, PNG_MAX_BYTES, MAX_PART_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32) -> DynamicImage {
        // Deterministic noise: PNG compresses it badly, JPEG well.
        let mut x: u32 = 0x1234_5678;
        let img = image::RgbImage::from_fn(w, h, |_, _| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            image::Rgb([x as u8, (x >> 8) as u8, (x >> 16) as u8])
        });
        DynamicImage::ImageRgb8(img)
    }

    fn flat(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([10, 160, 60])))
    }

    #[test]
    fn fit_keeps_the_ratio_under_the_long_edge() {
        assert_eq!(fit(3000, 2000, 1568), (1568, 1045));
        assert_eq!(fit(2000, 3000, 1568), (1045, 1568));
        assert_eq!(fit(800, 600, 1568), (800, 600));
        assert_eq!(fit(10_000, 1, 1568), (1568, 1));
    }

    #[test]
    fn a_large_picture_is_scaled_to_1568() {
        let part = to_part(flat(3000, 2000)).unwrap();
        assert_eq!((part.width, part.height), (1568, 1045));
        assert_eq!(part.media_type, "image/png");
    }

    #[test]
    fn encoder_picks_png_then_jpeg_then_refuses() {
        let small = encode_with(&flat(64, 64), 1024, 4096).unwrap();
        assert_eq!(small.media_type, "image/png");
        let img = noise(256, 256);
        let jpeg = encode_with(&img, 1024, 10 * 1024 * 1024).unwrap();
        assert_eq!(jpeg.media_type, "image/jpeg");
        let refused = encode_with(&img, 1024, 2048).unwrap_err();
        assert_eq!(refused.code(), "render_failed");
    }

    #[test]
    fn non_images_are_unsupported() {
        assert_eq!(decode(b"%PDF-1.4").unwrap_err().code(), "unsupported_type");
        assert_eq!(decode(b"hello").unwrap_err().code(), "unsupported_type");
    }
}
