//! The host's check of the image parts a guest sends (read-anything RA-R24). The guest is
//! untrusted: every part is checked before the provider is called or the budget charged.

use sha2::{Digest, Sha256};
use thiserror::Error;
use vam_spec::image_part::{
    image_dimensions, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_IMAGE_EDGE, MEDIA_JPEG, MEDIA_PNG,
};
use vam_spec::v1::ChatMessage;

/// Bytes the decoder may allocate for one part: a 1568 x 1568 RGBA image is under 10 MiB.
const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// The check an image part failed. The text after `image_invalid:` names it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImageCheckError {
    #[error("the request has {0} image parts; at most 5 are allowed")]
    TooMany(usize),
    #[error("message {0} has an image part but is not a tool result")]
    NotOnTool(usize),
    #[error("message {0}: media type '{1}' is not image/png or image/jpeg")]
    MediaType(usize, String),
    #[error("message {0}: the part is {1} bytes, over the 2 MiB limit")]
    TooLarge(usize, usize),
    #[error("message {0}: sha256 does not match the bytes")]
    Sha256(usize),
    #[error("message {0}: the image does not decode as {1}")]
    Decode(usize, String),
    #[error("message {0}: the image is {1}x{2} px; the long edge may be at most 1568 px")]
    TooBig(usize, u32, u32),
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Checks every image part of `messages`: at most 5, each on a tool message, PNG or JPEG, at
/// most 2 MiB, sha256 of its bytes, decodes, long edge at most 1568 px. Cheap checks come first;
/// the size is read from the header before any decode.
pub fn check_parts(messages: &[ChatMessage]) -> Result<(), ImageCheckError> {
    let total = vam_spec::image_part::count_parts(messages);
    if total > MAX_IMAGES {
        return Err(ImageCheckError::TooMany(total));
    }
    for (index, message) in messages.iter().enumerate() {
        if message.images.is_empty() {
            continue;
        }
        if message.role != "tool" {
            return Err(ImageCheckError::NotOnTool(index));
        }
        for part in &message.images {
            let format = match part.media_type.as_str() {
                MEDIA_PNG => image::ImageFormat::Png,
                MEDIA_JPEG => image::ImageFormat::Jpeg,
                other => return Err(ImageCheckError::MediaType(index, other.to_string())),
            };
            if part.data.len() > MAX_IMAGE_BYTES {
                return Err(ImageCheckError::TooLarge(index, part.data.len()));
            }
            if sha256_hex(&part.data) != part.sha256 {
                return Err(ImageCheckError::Sha256(index));
            }
            let decode_err = || ImageCheckError::Decode(index, part.media_type.clone());
            let (w, h) = image_dimensions(&part.data).ok_or_else(decode_err)?;
            if w.max(h) > MAX_IMAGE_EDGE {
                return Err(ImageCheckError::TooBig(index, w, h));
            }
            let mut reader =
                image::ImageReader::with_format(std::io::Cursor::new(&part.data[..]), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_IMAGE_EDGE);
            limits.max_image_height = Some(MAX_IMAGE_EDGE);
            limits.max_alloc = Some(MAX_DECODE_ALLOC);
            reader.limits(limits);
            let decoded = reader.decode().map_err(|_| decode_err())?;
            if decoded.width().max(decoded.height()) > MAX_IMAGE_EDGE {
                return Err(ImageCheckError::TooBig(
                    index,
                    decoded.width(),
                    decoded.height(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::ImagePart;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn part(data: Vec<u8>, media: &str) -> ImagePart {
        ImagePart {
            media_type: media.into(),
            sha256: sha256_hex(&data),
            data,
        }
    }

    fn tool(parts: Vec<ImagePart>) -> ChatMessage {
        ChatMessage {
            role: "tool".into(),
            content: "Image a.png, 8x8 px.".into(),
            tool_call_id: "c1".into(),
            images: parts,
            ..Default::default()
        }
    }

    #[test]
    fn a_good_part_passes() {
        assert_eq!(
            check_parts(&[tool(vec![part(png(8, 8), MEDIA_PNG)])]),
            Ok(())
        );
        assert_eq!(check_parts(&[tool(vec![])]), Ok(()));
    }

    #[test]
    fn each_failed_check_refuses() {
        let good = || part(png(8, 8), MEDIA_PNG);
        let six: Vec<ChatMessage> = (0..6).map(|_| tool(vec![good()])).collect();
        assert_eq!(check_parts(&six), Err(ImageCheckError::TooMany(6)));

        let mut user = tool(vec![good()]);
        user.role = "user".into();
        assert_eq!(check_parts(&[user]), Err(ImageCheckError::NotOnTool(0)));

        let gif = part(png(8, 8), "image/gif");
        assert!(matches!(
            check_parts(&[tool(vec![gif])]),
            Err(ImageCheckError::MediaType(0, _))
        ));

        let big = part(vec![0u8; MAX_IMAGE_BYTES + 1], MEDIA_PNG);
        assert!(matches!(
            check_parts(&[tool(vec![big])]),
            Err(ImageCheckError::TooLarge(0, _))
        ));

        let mut bad_sha = good();
        bad_sha.sha256 = "00".repeat(32);
        assert_eq!(
            check_parts(&[tool(vec![bad_sha])]),
            Err(ImageCheckError::Sha256(0))
        );

        let mut torn = png(8, 8);
        torn.truncate(40);
        assert!(matches!(
            check_parts(&[tool(vec![part(torn, MEDIA_PNG)])]),
            Err(ImageCheckError::Decode(0, _))
        ));

        // A PNG labelled JPEG does not decode as JPEG.
        assert!(matches!(
            check_parts(&[tool(vec![part(png(8, 8), MEDIA_JPEG)])]),
            Err(ImageCheckError::Decode(0, _))
        ));

        assert!(matches!(
            check_parts(&[tool(vec![part(png(1600, 10), MEDIA_PNG)])]),
            Err(ImageCheckError::TooBig(0, 1600, 10))
        ));
    }
}
