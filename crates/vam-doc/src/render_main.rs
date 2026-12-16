//! `vam-doc-render <page>`: renders one page of the PDF on stdin with PDFium and prints one
//! `ImageExport` JSON value on stdout (read-anything RA-R19, R21, R22).
//!
//! PDFium is the pinned prebuilt glibc release (`scripts/base/pins/pdfium.env`), opened at run
//! time from beside this binary or from `/usr/local/lib/vam-doc/`, so `vam-doc` stays static
//! musl and nothing else on the image links it. The runtime starts this binary as a limited
//! child (256 MiB, 20 s, no environment, agent user), with the document bytes it hashed on a
//! pipe. Without PDFium it answers `render_failed`.

use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::raw::{c_float, c_int, c_ulong};
use std::path::PathBuf;
use std::process::ExitCode;

use vam_doc::{codec, DocError, ImageExport, MAX_DOC_BYTES, MAX_PAGES};

/// Where the rootfs installs PDFium (RA-R34).
const ROOTFS_PDFIUM: &str = "/usr/local/lib/vam-doc/libpdfium.so";
/// Pixels per point before the 1568 px cap (200 dpi).
const SCALE: f32 = 200.0 / 72.0;
const FPDF_ERR_PASSWORD: c_ulong = 4;
const FPDF_ANNOT: c_int = 0x01;

type Doc = *mut c_void;
type Page = *mut c_void;
type Bitmap = *mut c_void;

/// The PDFium functions this binary calls, resolved once.
struct Pdfium {
    _lib: libloading::Library,
    destroy_library: unsafe extern "C" fn(),
    load_mem_document64: unsafe extern "C" fn(*const c_void, usize, *const i8) -> Doc,
    get_last_error: unsafe extern "C" fn() -> c_ulong,
    get_page_count: unsafe extern "C" fn(Doc) -> c_int,
    load_page: unsafe extern "C" fn(Doc, c_int) -> Page,
    page_width: unsafe extern "C" fn(Page) -> c_float,
    page_height: unsafe extern "C" fn(Page) -> c_float,
    bitmap_create: unsafe extern "C" fn(c_int, c_int, c_int) -> Bitmap,
    bitmap_fill: unsafe extern "C" fn(Bitmap, c_int, c_int, c_int, c_int, u32) -> c_int,
    render: unsafe extern "C" fn(Bitmap, Page, c_int, c_int, c_int, c_int, c_int, c_int),
    bitmap_buffer: unsafe extern "C" fn(Bitmap) -> *mut c_void,
    bitmap_stride: unsafe extern "C" fn(Bitmap) -> c_int,
    bitmap_destroy: unsafe extern "C" fn(Bitmap),
    close_page: unsafe extern "C" fn(Page),
    close_document: unsafe extern "C" fn(Doc),
}

fn unavailable() -> DocError {
    DocError::RenderFailed(vam_doc::reason::RENDERER_MISSING.to_string())
}

fn library_path() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("libpdfium.so")));
    beside
        .into_iter()
        .chain([PathBuf::from(ROOTFS_PDFIUM)])
        .find(|p| p.is_file())
}

impl Pdfium {
    fn open() -> Result<Self, DocError> {
        let path = library_path().ok_or_else(unavailable)?;
        // SAFETY: loading the pinned PDFium runs its initialisers, which have no
        // preconditions; the path was found on disk just now.
        let lib = unsafe { libloading::Library::new(&path) }.map_err(|_| unavailable())?;
        macro_rules! sym {
            ($name:literal) => {
                // SAFETY: each symbol is declared with the signature of `fpdfview.h` of the
                // pinned release, and the pointer stays valid while `_lib` is held.
                *unsafe { lib.get($name) }.map_err(|_| unavailable())?
            };
        }
        let init: unsafe extern "C" fn() = sym!(b"FPDF_InitLibrary\0");
        let pdfium = Self {
            destroy_library: sym!(b"FPDF_DestroyLibrary\0"),
            load_mem_document64: sym!(b"FPDF_LoadMemDocument64\0"),
            get_last_error: sym!(b"FPDF_GetLastError\0"),
            get_page_count: sym!(b"FPDF_GetPageCount\0"),
            load_page: sym!(b"FPDF_LoadPage\0"),
            page_width: sym!(b"FPDF_GetPageWidthF\0"),
            page_height: sym!(b"FPDF_GetPageHeightF\0"),
            bitmap_create: sym!(b"FPDFBitmap_Create\0"),
            bitmap_fill: sym!(b"FPDFBitmap_FillRect\0"),
            render: sym!(b"FPDF_RenderPageBitmap\0"),
            bitmap_buffer: sym!(b"FPDFBitmap_GetBuffer\0"),
            bitmap_stride: sym!(b"FPDFBitmap_GetStride\0"),
            bitmap_destroy: sym!(b"FPDFBitmap_Destroy\0"),
            close_page: sym!(b"FPDF_ClosePage\0"),
            close_document: sym!(b"FPDF_CloseDocument\0"),
            _lib: lib,
        };
        // SAFETY: called once, before any other PDFium function.
        unsafe { init() };
        Ok(pdfium)
    }

    /// Page `page` (1-based) of `bytes` as RGB pixels, long edge at most 1568 px.
    fn render_page(&self, bytes: &[u8], page: u32) -> Result<image::RgbImage, DocError> {
        // SAFETY: `bytes` outlives the document, which is closed before returning.
        let doc = unsafe {
            (self.load_mem_document64)(bytes.as_ptr().cast(), bytes.len(), std::ptr::null())
        };
        if doc.is_null() {
            // SAFETY: no preconditions.
            let code = unsafe { (self.get_last_error)() };
            return Err(if code == FPDF_ERR_PASSWORD {
                DocError::Encrypted
            } else {
                DocError::RenderFailed(format!("PDFium could not open the document (error {code})"))
            });
        }
        let result = self.render_open(doc, page);
        // SAFETY: `doc` is a live document handle.
        unsafe { (self.close_document)(doc) };
        result
    }

    fn render_open(&self, doc: Doc, page: u32) -> Result<image::RgbImage, DocError> {
        // SAFETY: `doc` is a live document handle.
        let count = unsafe { (self.get_page_count)(doc) }.max(0) as u32;
        if count > MAX_PAGES {
            return Err(DocError::TooLarge(format!(
                "the document has {count} pages"
            )));
        }
        if page == 0 || page > count {
            return Err(DocError::BadSelector(format!(
                "page {page} is out of range; the document has pages 1-{count}"
            )));
        }
        // SAFETY: the index is in range.
        let handle = unsafe { (self.load_page)(doc, (page - 1) as c_int) };
        if handle.is_null() {
            return Err(DocError::RenderFailed(format!(
                "PDFium could not load page {page}"
            )));
        }
        let result = self.render_loaded(handle);
        // SAFETY: `handle` is a live page handle.
        unsafe { (self.close_page)(handle) };
        result
    }

    fn render_loaded(&self, page: Page) -> Result<image::RgbImage, DocError> {
        // SAFETY: `page` is a live page handle.
        let (w_pt, h_pt) = unsafe { ((self.page_width)(page), (self.page_height)(page)) };
        if !(w_pt.is_finite() && h_pt.is_finite()) || w_pt <= 0.0 || h_pt <= 0.0 {
            return Err(DocError::RenderFailed("the page has no size".to_string()));
        }
        let w0 = (w_pt * SCALE).round().clamp(1.0, 100_000.0) as u32;
        let h0 = (h_pt * SCALE).round().clamp(1.0, 100_000.0) as u32;
        let (w, h) = codec::fit(w0, h0, codec::MAX_EDGE);
        // SAFETY: the size is at most 1568 x 1568; 0 asks for BGRx (4 bytes a pixel).
        let bitmap = unsafe { (self.bitmap_create)(w as c_int, h as c_int, 0) };
        if bitmap.is_null() {
            return Err(DocError::RenderFailed("no memory for the page".to_string()));
        }
        // SAFETY: `bitmap` is live and `w` x `h` is its size; the buffer has `stride * h`
        // bytes and is read before the bitmap is destroyed.
        let pixels = unsafe {
            (self.bitmap_fill)(bitmap, 0, 0, w as c_int, h as c_int, 0xFFFF_FFFF);
            (self.render)(bitmap, page, 0, 0, w as c_int, h as c_int, 0, FPDF_ANNOT);
            let stride = (self.bitmap_stride)(bitmap).max(0) as usize;
            let buffer = (self.bitmap_buffer)(bitmap) as *const u8;
            let copied = if buffer.is_null() || stride < w as usize * 4 {
                None
            } else {
                Some(std::slice::from_raw_parts(buffer, stride * h as usize).to_vec())
            };
            (self.bitmap_destroy)(bitmap);
            copied.map(|b| (b, stride))
        };
        let (bgrx, stride) =
            pixels.ok_or_else(|| DocError::RenderFailed("the page did not render".to_string()))?;
        Ok(image::RgbImage::from_fn(w, h, |x, y| {
            let i = y as usize * stride + x as usize * 4;
            image::Rgb([bgrx[i + 2], bgrx[i + 1], bgrx[i]])
        }))
    }
}

impl Drop for Pdfium {
    fn drop(&mut self) {
        // SAFETY: every document and page was closed; the library is still loaded.
        unsafe { (self.destroy_library)() };
    }
}

fn run(page: &str) -> Result<vam_doc::EncodedImage, DocError> {
    let page: u32 = page
        .trim()
        .parse()
        .map_err(|_| DocError::BadSelector(format!("page '{page}' is not a page number")))?;
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_DOC_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| DocError::RenderFailed(format!("stdin could not be read ({e})")))?;
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(DocError::TooLarge("the file is over 100 MiB".to_string()));
    }
    let pdfium = Pdfium::open()?;
    let pixels = pdfium.render_page(&bytes, page)?;
    codec::encode_with(
        &image::DynamicImage::ImageRgb8(pixels),
        codec::PNG_MAX_BYTES,
        codec::MAX_PART_BYTES,
    )
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [page] = args.as_slice() else {
        eprintln!("usage: vam-doc-render <page>   (the PDF on stdin)");
        return ExitCode::from(2);
    };
    let export = match run(page) {
        Ok(part) => ImageExport::Ok(part),
        Err(e) => ImageExport::Error(e),
    };
    let mut out = std::io::stdout().lock();
    match serde_json::to_writer(&mut out, &export) {
        Ok(()) => {
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(3),
    }
}

#[cfg(test)]
mod tests {
    /// HH-R61: the renderer's own "missing" answer is the text the guest uses.
    #[test]
    fn unavailable_uses_the_shared_reason() {
        let e = super::unavailable();
        assert_eq!(e.code(), "render_failed");
        assert_eq!(
            e.for_path("a.pdf"),
            format!(
                "render_failed (a.pdf): {}",
                vam_doc::reason::RENDERER_MISSING
            )
        );
    }
}
