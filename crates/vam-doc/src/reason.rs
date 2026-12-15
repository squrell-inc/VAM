//! The plain reasons a tool gives when a piece it needs is missing on this node (HH6). Each names
//! only the missing piece and the `vam node check` command: never a path, environment variable,
//! library or binary name, URL or version (HH-R64). `vam-runtime` and `vam-doc-render` share them,
//! so the guest shows one text whichever side finds the piece missing (HH-R61).

/// The line after `read_file`'s binary line when the document reader is missing (HH-R60).
pub const READER_MISSING: &str =
    "The document reader is not installed on this node. An admin can run vam node check.";

/// The `render_failed` text when the page renderer or its PDF library is missing (HH-R61).
pub const RENDERER_MISSING: &str =
    "the page renderer is not installed on this node. An admin can run vam node check.";

/// The `render_failed` text when `view_page` needs the document reader for an image (HH-R62).
pub const READER_MISSING_FOR_IMAGE: &str =
    "the document reader is not installed on this node. An admin can run vam node check.";

/// The line after an image's size when the run is not offered `view_page` (HH-R63).
pub const NO_VISION_MODEL: &str = "No vision model is enabled for this run, so only the image size is shown. An admin can run vam node check.";

/// Every reason above, for the HH-R64 check.
pub const ALL: [&str; 4] = [
    READER_MISSING,
    RENDERER_MISSING,
    READER_MISSING_FOR_IMAGE,
    NO_VISION_MODEL,
];

#[cfg(test)]
mod tests {
    /// HH-R64: no reason names a path, variable, URL, library, binary or version.
    #[test]
    fn reasons_name_only_the_missing_piece_and_the_check() {
        for r in super::ALL {
            assert!(r.contains("vam node check"), "{r}");
            for bad in ["/", "VAM_", "http", ".so", "vam-doc", "pdfium", "PDFium"] {
                assert!(!r.contains(bad), "{r} contains {bad}");
            }
            assert!(!r.chars().any(|c| c.is_ascii_digit()), "{r} has a digit");
        }
    }
}
