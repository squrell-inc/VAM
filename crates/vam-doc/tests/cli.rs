//! RA-R16 and RA-R11 against the committed fixtures.
#![cfg(feature = "parse")]

use std::path::{Path, PathBuf};
use std::process::Command;

use vam_doc::cache::{write_entry, CacheSource};
use vam_doc::render::{self, Selector};
use vam_doc::{parse, Kind};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../e2e/world/fixtures/read-anything")
        .join(name)
}

fn cli(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_vam-doc"))
        .args(args)
        .output()
        .expect("run vam-doc");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// What `read_file` returns: parse once, write the cache entry, render from the cache.
fn read_file_text(path: &str, sel: &Selector) -> String {
    let bytes = std::fs::read(path).unwrap();
    let kind = Kind::sniff(&bytes, path).unwrap();
    let doc = parse::parse(&bytes, kind).unwrap();
    let dir = tempfile_dir();
    write_entry(&dir, &doc).unwrap();
    let src = CacheSource::open(&dir).unwrap();
    let text = match sel {
        Selector::Card => render::card_from_body(path, &src.card_body().unwrap()),
        other => render::render(path, &src, other).unwrap(),
    };
    std::fs::remove_dir_all(&dir).unwrap();
    text
}

fn tempfile_dir() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "vam-doc-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// RA-R16: CLI output equals read_file output for one fixture of each kind.
#[test]
fn cli_output_equals_read_file_output() {
    let cases: Vec<(&str, Vec<&str>, Selector)> = vec![
        ("report.pdf", vec!["card"], Selector::Card),
        (
            "report.pdf",
            vec!["pages", "2"],
            Selector::Pages("2".into()),
        ),
        ("memo.docx", vec!["card"], Selector::Card),
        ("memo.docx", vec!["pages", "1"], Selector::Pages("1".into())),
        ("deck.pptx", vec!["pages", "2"], Selector::Pages("2".into())),
        ("sales.xlsx", vec!["card"], Selector::Card),
        (
            "sales.xlsx",
            vec!["sheet", "Q3", "A1:C5"],
            Selector::Sheet {
                name: "Q3".into(),
                range: Some("A1:C5".into()),
            },
        ),
        (
            "sales.xlsx",
            vec!["sheet", "Q3"],
            Selector::Sheet {
                name: "Q3".into(),
                range: None,
            },
        ),
    ];
    for (name, args, sel) in cases {
        let path = fixture(name).display().to_string();
        let mut full = vec![args[0], path.as_str()];
        full.extend_from_slice(&args[1..]);
        let (ok, stdout, stderr) = cli(&full);
        assert!(ok, "{name} {args:?}: {stderr}");
        let expected = read_file_text(&path, &sel);
        assert_eq!(stdout.trim_end(), expected.trim_end(), "{name} {args:?}");
    }
}

/// RA-R11: two parses of one fixture write byte-equal files, with no time stamps.
#[test]
fn two_parses_are_byte_equal() {
    for name in [
        "report.pdf",
        "memo.docx",
        "deck.pptx",
        "sales.xlsx",
        "scan.pdf",
    ] {
        let path = fixture(name);
        let bytes = std::fs::read(&path).unwrap();
        let kind = Kind::sniff(&bytes, &path.display().to_string()).unwrap();
        let (a, b) = (tempfile_dir(), tempfile_dir());
        write_entry(&a, &parse::parse(&bytes, kind).unwrap()).unwrap();
        write_entry(&b, &parse::parse(&bytes, kind).unwrap()).unwrap();
        let mut files: Vec<_> = std::fs::read_dir(&a)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        files.sort();
        assert!(files.len() >= 3, "{name}: {files:?}");
        for f in files {
            assert_eq!(
                std::fs::read(a.join(&f)).unwrap(),
                std::fs::read(b.join(&f)).unwrap(),
                "{name} {f:?}"
            );
        }
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }
}

/// RA-R8 and RA-R9 at crate level.
#[test]
fn broken_locked_and_scanned_pdfs() {
    let read = |n: &str| std::fs::read(fixture(n)).unwrap();
    assert_eq!(
        parse::parse(&read("truncated.pdf"), Kind::Pdf)
            .unwrap_err()
            .code(),
        "parse_failed"
    );
    assert_eq!(
        parse::parse(&read("locked.pdf"), Kind::Pdf)
            .unwrap_err()
            .code(),
        "encrypted"
    );
    let scan = parse::parse(&read("scan.pdf"), Kind::Pdf).unwrap();
    assert_eq!(scan.meta.no_text, vec![2]);
    let (ok, _, stderr) = cli(&["card", &fixture("archive.zip").display().to_string()]);
    assert!(!ok);
    assert!(stderr.starts_with("unsupported_type"));
}
