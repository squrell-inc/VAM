//! Image parts on tool messages (read-anything RA2): the limits both sides apply, image sizes
//! read from headers, the token estimate of a part and the notes that stand in for a part.
//!
//! Only `view_page` results carry parts (`ChatMessage.images`). The guest builds them; the host
//! checks each one before a provider sees it, because the guest is untrusted.

use crate::v1::{ChatMessage, ImagePart};

/// Longest edge of an image part, in pixels (RA-R19, R20, R24).
pub const MAX_IMAGE_EDGE: u32 = 1568;
/// Largest encoded image part (RA-R21, R24).
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// A part up to this size is sent as PNG; a bigger one is re-encoded as JPEG (RA-R21).
pub const PNG_MAX_BYTES: usize = 1024 * 1024;
/// JPEG quality of a re-encoded part (RA-R21).
pub const JPEG_QUALITY: u8 = 85;
/// Most image parts in one request (host, RA-R24) and live in one context (guest, RA-R29).
pub const MAX_IMAGES: usize = 5;
pub const MEDIA_PNG: &str = "image/png";
pub const MEDIA_JPEG: &str = "image/jpeg";

/// Prefix of the error the guest sees when the provider refused an image (RA-R33). The guest
/// replaces the parts with a note and retries once.
pub const IMAGE_REJECTED: &str = "image_rejected";
/// Prefix of the host's refusal of a request whose image parts fail a check (RA-R24).
pub const IMAGE_INVALID: &str = "image_invalid";

fn be16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}

fn le16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}

fn le24(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        0,
    ]))
}

/// Width and height of a PNG, JPEG, GIF or WebP, from its header.
pub fn image_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) && b.get(12..16) == Some(b"IHDR") {
        let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
        return Some((w, h));
    }
    if b.starts_with(b"GIF8") {
        return Some((le16(b, 6)?, le16(b, 8)?));
    }
    if b.len() >= 16 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return match &b[12..16] {
            b"VP8 " => Some((le16(b, 26)? & 0x3FFF, le16(b, 28)? & 0x3FFF)),
            b"VP8L" => {
                let (b1, b2, b3, b4) = (
                    *b.get(21)? as u32,
                    *b.get(22)? as u32,
                    *b.get(23)? as u32,
                    *b.get(24)? as u32,
                );
                Some((
                    1 + (b1 | ((b2 & 0x3F) << 8)),
                    1 + ((b2 >> 6) | (b3 << 2) | ((b4 & 0x0F) << 10)),
                ))
            }
            b"VP8X" => Some((1 + le24(b, 24)?, 1 + le24(b, 27)?)),
            _ => None,
        };
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 3 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if m == 0xFF || m == 0x01 || (0xD0..=0xD8).contains(&m) {
                i += if m == 0xFF { 1 } else { 2 };
                continue;
            }
            if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
                return Some((be16(b, i + 7)?, be16(b, i + 5)?));
            }
            i += 2 + be16(b, i + 2)? as usize;
        }
    }
    None
}

/// Tokens a model is charged for a `w` x `h` image: `ceil(w*h/750)` (RA-R30).
pub fn image_tokens(w: u32, h: u32) -> u64 {
    (u64::from(w) * u64::from(h)).div_ceil(750)
}

/// Tokens of one part, from its header; a part whose size cannot be read counts as the
/// largest allowed square.
pub fn part_tokens(part: &ImagePart) -> u64 {
    let (w, h) = image_dimensions(&part.data).unwrap_or((MAX_IMAGE_EDGE, MAX_IMAGE_EDGE));
    image_tokens(w, h)
}

/// The first line of a tool message, without a trailing full stop.
pub fn first_line(content: &str) -> &str {
    let line = content.lines().next().unwrap_or("").trim();
    line.strip_suffix('.').unwrap_or(line)
}

/// What a part shows, from the `view_page` line: `page 2 of chart.pdf` for
/// `Page 2 of chart.pdf, 800x600 px.` and `photo.png` for `Image photo.png, 800x600 px.`.
pub fn image_subject(content: &str) -> String {
    let line = first_line(content);
    let line = match line.rfind(", ") {
        Some(i) if line[i + 2..].ends_with(" px") => &line[..i],
        _ => line,
    };
    if let Some(rest) = line.strip_prefix("Page ") {
        format!("page {rest}")
    } else if let Some(rest) = line.strip_prefix("Image ") {
        rest.to_string()
    } else {
        line.to_string()
    }
}

/// The text a part becomes for a model that reads text only (RA-R27).
pub fn text_only_note(content: &str) -> String {
    format!(
        "[image of {} not shown: this model reads text only]",
        first_line(content)
    )
}

/// The text a part becomes after the provider refused it (RA-R33).
pub fn rejected_note(content: &str) -> String {
    format!(
        "[image of {} not accepted by the model]",
        first_line(content)
    )
}

/// The pointer a cleared part leaves (RA-R29), also used in checkpoints and summaries (RA-R32).
pub fn cleared_pointer(content: &str) -> String {
    format!(
        "[image of {} cleared; call view_page again to see it]",
        image_subject(content)
    )
}

/// `message` with each image part replaced by `note(content)` on a line of its own after the
/// text. A message with no parts is returned unchanged.
pub fn replace_parts(message: &mut ChatMessage, note: fn(&str) -> String) {
    if message.images.is_empty() {
        return;
    }
    let text = note(&message.content);
    for _ in 0..message.images.len() {
        if !message.content.is_empty() {
            message.content.push('\n');
        }
        message.content.push_str(&text);
    }
    message.images.clear();
}

/// Image parts across `messages`.
pub fn count_parts(messages: &[ChatMessage]) -> usize {
    messages.iter().map(|m| m.images.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b
    }

    #[test]
    fn tokens_follow_the_formula() {
        assert_eq!(image_tokens(1568, 1045), (1568u64 * 1045).div_ceil(750));
        assert_eq!(image_tokens(750, 1), 1);
        assert_eq!(image_tokens(751, 1), 2);
        let part = ImagePart {
            media_type: MEDIA_PNG.into(),
            data: png_header(100, 75),
            sha256: String::new(),
        };
        assert_eq!(part_tokens(&part), 10);
    }

    #[test]
    fn notes_and_pointers_name_what_was_shown() {
        let pdf = "Page 2 of chart.pdf, 1109x1568 px.";
        let img = "Image photo.png, 1568x1045 px.";
        assert_eq!(
            cleared_pointer(pdf),
            "[image of page 2 of chart.pdf cleared; call view_page again to see it]"
        );
        assert_eq!(
            cleared_pointer(img),
            "[image of photo.png cleared; call view_page again to see it]"
        );
        assert_eq!(
            text_only_note(img),
            "[image of Image photo.png, 1568x1045 px not shown: this model reads text only]"
        );
        assert!(rejected_note(pdf).ends_with("not accepted by the model]"));
    }

    #[test]
    fn replace_parts_keeps_text_and_drops_bytes() {
        let mut m = ChatMessage {
            role: "tool".into(),
            content: "Image a.png, 10x10 px.".into(),
            images: vec![ImagePart {
                media_type: MEDIA_PNG.into(),
                data: vec![1, 2, 3],
                sha256: "x".into(),
            }],
            ..Default::default()
        };
        replace_parts(&mut m, cleared_pointer);
        assert!(m.images.is_empty());
        assert_eq!(
            m.content,
            "Image a.png, 10x10 px.\n[image of a.png cleared; call view_page again to see it]"
        );
    }
}
