//! `view_page` (read-anything RA2): one PDF page or one picture as an image part on the tool
//! message, for a model that reads images.
//!
//! The page or picture is turned into a part by a limited child process (RA-R10's limits):
//! `vam-doc-render` (PDFium) for a PDF page, `vam-doc image` for a PNG, JPEG, GIF or WebP. The
//! runtime never decodes an image itself. The host checks every part again (RA-R24).

use std::path::Path;

use base64::Engine as _;
use prost_types::Struct;
use vam_doc::{DocError, EncodedImage, ImageExport};
use vam_spec::image_part::{MAX_IMAGES, MAX_IMAGE_BYTES, MEDIA_JPEG, MEDIA_PNG};
use vam_spec::v1::ImagePart;

pub const TOOL_NAME: &str = "view_page";

/// The refusal when 5 parts are live in the context (RA-R29).
pub const IMAGE_LIMIT: &str = "image_limit: 5 images are open; older ones clear at the next clearing, or ask about what you have";

/// What the tool returns: the one-line text and the part.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewResult {
    pub text: String,
    pub part: ImagePart,
}

fn arg_string(args: &Struct, key: &str) -> Option<String> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        Some(prost_types::value::Kind::StringValue(s)) => Some(s.clone()),
        _ => None,
    }
}

/// `page`, default 1: a number, or a string holding one.
fn arg_page(args: &Struct, path: &str) -> Result<u32, String> {
    let bad = |what: &str| {
        DocError::BadSelector(format!("page must be a page number from 1, not {what}"))
            .for_path(path)
    };
    match args.fields.get("page").and_then(|v| v.kind.as_ref()) {
        None | Some(prost_types::value::Kind::NullValue(_)) => Ok(1),
        Some(prost_types::value::Kind::NumberValue(n)) => {
            if n.fract() != 0.0 || *n < 1.0 || *n > f64::from(u32::MAX) {
                Err(bad(&n.to_string()))
            } else {
                Ok(*n as u32)
            }
        }
        Some(prost_types::value::Kind::StringValue(s)) => match s.trim().parse::<u32>() {
            Ok(n) if n >= 1 => Ok(n),
            _ => Err(bad(&format!("'{s}'"))),
        },
        Some(_) => Err(bad("that value")),
    }
}

/// A child's failure as `view_page` reports it: a timeout or a crash is `render_failed`.
fn as_render_error(e: DocError) -> DocError {
    match e {
        DocError::ParseTimeout => {
            DocError::RenderFailed("rendering took longer than 20 s".to_string())
        }
        DocError::ParseFailed(why) => DocError::RenderFailed(why),
        other => other,
    }
}

fn run_helper(bin: &Path, args: &[&str], bytes: &[u8]) -> Result<EncodedImage, DocError> {
    let (out, _) = crate::docs::run_child(bin, args, bytes, crate::docs::CHILD_WALL);
    let out = out.map_err(as_render_error)?;
    match serde_json::from_slice::<ImageExport>(&out) {
        Ok(ImageExport::Ok(part)) => Ok(part),
        Ok(ImageExport::Error(e)) => Err(e),
        Err(_) => Err(DocError::RenderFailed(
            "the renderer returned no readable result".to_string(),
        )),
    }
}

/// The part from a helper's answer, checked as the host will check it (RA-R21).
fn to_part(encoded: &EncodedImage) -> Result<(ImagePart, u32, u32), DocError> {
    if encoded.media_type != MEDIA_PNG && encoded.media_type != MEDIA_JPEG {
        return Err(DocError::RenderFailed(format!(
            "the renderer returned {}",
            encoded.media_type
        )));
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded.data.as_bytes())
        .map_err(|_| DocError::RenderFailed("the renderer returned bad bytes".to_string()))?;
    part_from_bytes(&encoded.media_type, data)
}

fn part_from_bytes(media_type: &str, data: Vec<u8>) -> Result<(ImagePart, u32, u32), DocError> {
    if data.len() > MAX_IMAGE_BYTES {
        return Err(DocError::RenderFailed(format!(
            "the image is {} bytes, over the 2 MiB limit",
            data.len()
        )));
    }
    let (w, h) = vam_spec::image_part::image_dimensions(&data)
        .ok_or_else(|| DocError::RenderFailed("the image has no readable size".to_string()))?;
    let part = ImagePart {
        media_type: media_type.to_string(),
        sha256: crate::docs::sha256_hex(&data),
        data,
    };
    Ok((part, w, h))
}

/// Runs `view_page` with `live` image parts already in the context.
pub fn run(args: &Struct, live: usize) -> Result<ViewResult, String> {
    let path = arg_string(args, "path")
        .or_else(|| arg_string(args, "filepath"))
        .ok_or_else(|| "view_page requires 'path'".to_string())?;
    let page = arg_page(args, &path)?;
    if live >= MAX_IMAGES {
        return Err(IMAGE_LIMIT.to_string());
    }
    let resolved = crate::primitives::resolve_read_path(&path)?;
    let bytes =
        std::fs::read(&resolved).map_err(|e| format!("failed to read '{}': {}", path, e))?;
    let mime = crate::primitives::binary_mime(&bytes, &path);
    let unsupported = || {
        DocError::UnsupportedType(format!(
            "view_page shows PDF pages and PNG, JPEG, GIF or WebP images; this file is {}",
            if std::str::from_utf8(&bytes).is_ok() {
                "text"
            } else {
                mime
            }
        ))
        .for_path(&path)
    };
    if std::str::from_utf8(&bytes).is_ok() && !bytes.starts_with(b"%PDF-") {
        return Err(unsupported());
    }
    match mime {
        "application/pdf" => view_pdf_page(&path, &bytes, page),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => view_image(&path, &bytes),
        _ => Err(unsupported()),
    }
}

fn view_pdf_page(path: &str, bytes: &[u8], page: u32) -> Result<ViewResult, String> {
    if bytes.len() as u64 > vam_doc::MAX_DOC_BYTES {
        return Err(
            DocError::TooLarge(format!("the file is {} bytes", bytes.len())).for_path(path),
        );
    }
    let ws = crate::primitives::workspace_root();
    let sha = crate::docs::sha256_hex(bytes);
    let (part, w, h) = match crate::docs::cached_page(&ws, &sha, page)
        .and_then(|(media, data)| part_from_bytes(&media, data).ok())
    {
        Some(found) => found,
        None => {
            let bin = crate::docs::find_vam_doc_render().ok_or_else(|| {
                DocError::RenderFailed("page rendering is not available on this image".into())
                    .for_path(path)
            })?;
            let page_arg = page.to_string();
            let encoded =
                run_helper(&bin, &[page_arg.as_str()], bytes).map_err(|e| e.for_path(path))?;
            let found = to_part(&encoded).map_err(|e| e.for_path(path))?;
            crate::docs::cache_page(&ws, &sha, page, &found.0.media_type, &found.0.data);
            found
        }
    };
    Ok(ViewResult {
        text: format!("Page {page} of {path}, {w}x{h} px."),
        part,
    })
}

fn view_image(path: &str, bytes: &[u8]) -> Result<ViewResult, String> {
    if bytes.len() as u64 > vam_doc::MAX_IMAGE_FILE_BYTES {
        return Err(DocError::RenderFailed(format!(
            "the image is {} bytes; view_page reads images up to 20 MiB",
            bytes.len()
        ))
        .for_path(path));
    }
    let bin = crate::docs::find_vam_doc().ok_or_else(|| {
        DocError::RenderFailed("image decoding is not available on this image".into())
            .for_path(path)
    })?;
    let encoded = run_helper(&bin, &["image"], bytes).map_err(|e| e.for_path(path))?;
    let (part, w, h) = to_part(&encoded).map_err(|e| e.for_path(path))?;
    Ok(ViewResult {
        text: format!("Image {path}, {w}x{h} px."),
        part,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost_types::{value::Kind as V, Value};

    fn args(fields: &[(&str, V)]) -> Struct {
        let mut s = Struct::default();
        for (k, v) in fields {
            s.fields.insert(
                (*k).into(),
                Value {
                    kind: Some(v.clone()),
                },
            );
        }
        s
    }

    #[test]
    fn the_sixth_image_is_refused_before_any_file_is_read() {
        let a = args(&[("path", V::StringValue("missing.png".into()))]);
        assert_eq!(run(&a, 5).unwrap_err(), IMAGE_LIMIT);
    }

    #[test]
    fn page_must_be_a_positive_whole_number() {
        for bad in [
            V::NumberValue(0.0),
            V::NumberValue(1.5),
            V::StringValue("x".into()),
        ] {
            let a = args(&[("path", V::StringValue("a.pdf".into())), ("page", bad)]);
            assert!(run(&a, 0).unwrap_err().starts_with("bad_selector (a.pdf)"));
        }
    }

    #[test]
    fn a_part_over_2_mib_is_refused() {
        let err = part_from_bytes(MEDIA_PNG, vec![0; MAX_IMAGE_BYTES + 1]).unwrap_err();
        assert_eq!(err.code(), "render_failed");
    }
}
