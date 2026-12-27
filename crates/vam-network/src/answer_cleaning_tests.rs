use std::io::Write;

use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use flate2::Compression;
use vam_security::secret_forms::SecretRedactor;

use super::*;

const KEY: &str = "sk-live-9f8e7d6c5b4a39281706";

fn headers(lines: &[(&str, &str)]) -> HashMap<String, String> {
    let owned = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
    lines.iter().map(owned).collect()
}

fn asked(lines: &[(&str, &str)]) -> (AskedAnswer, HashMap<String, String>) {
    let mut headers = headers(lines);
    let asked = AskedAnswer::prepare("GET", &mut headers, &[]);
    (asked, headers)
}

fn scrub(answer: &mut EgressResponse) {
    let redactor = SecretRedactor::with_replacement(&[KEY], "vamsec_shop");
    crate::secrets::redact_answer(answer, &redactor);
}

fn answer(status_code: u32, lines: &[(&str, &str)], body: impl Into<Vec<u8>>) -> EgressResponse {
    EgressResponse {
        status_code,
        headers: headers(lines),
        body: body.into(),
        error: None,
    }
}

fn gzip(plain: &[u8]) -> Vec<u8> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::best());
    packed.write_all(plain).unwrap();
    packed.finish().unwrap()
}

/// Long enough to be compressed, so that no secret is readable in the packed bytes.
fn text_with(secret: &str) -> String {
    format!("your key is {secret}, keep it. ").repeat(20)
}

/// What a service with `file` answers to the headers that leave VAM.
fn serve(file: &[u8], sent: &HashMap<String, String>) -> EgressResponse {
    let range = sent
        .get("Range")
        .or_else(|| sent.get("x-ms-range"))
        .expect("a part is asked for");
    let end = file.len() - 1;
    let (first, last) = match range
        .strip_prefix("bytes=")
        .unwrap()
        .split_once('-')
        .unwrap()
    {
        ("", count) => (file.len().saturating_sub(count.parse().unwrap()), end),
        (first, "") => (first.parse().unwrap(), end),
        (first, last) => (
            first.parse().unwrap(),
            last.parse::<usize>().unwrap().min(end),
        ),
    };
    let came = format!("bytes {first}-{last}/{}", file.len());
    answer(206, &[("content-range", &came)], &file[first..=last])
}

/// KT-R340.
#[test]
fn only_encodings_that_can_be_read_are_asked_for() {
    for (sent, leaves) in [
        (None, None),
        (Some("gzip"), Some("gzip")),
        (Some("gzip, deflate, br, zstd"), Some("gzip, deflate")),
        (Some("br;q=1.0, GZIP;q=0.5"), Some("gzip;q=0.500")),
        (Some("gzip; br"), Some("gzip")),
        (
            Some("deflate;x=br;Q=1, gzip;q=9;br"),
            Some("deflate;q=1.000, gzip"),
        ),
        (Some("x-gzip"), Some("x-gzip")),
        (Some("br"), Some("identity")),
        (Some("*"), Some("identity")),
        (Some(""), Some("identity")),
        (Some("gzipped"), Some("identity")),
    ] {
        let lines = sent.map(|value| ("accept-encoding", value));
        let (_, headers) = asked(lines.as_slice());
        let left = headers.get("Accept-Encoding").map(String::as_str);
        assert_eq!(left, leaves, "{sent:?}");
        assert_eq!(headers.len(), usize::from(leaves.is_some()), "{sent:?}");
    }
    let (_, headers) = asked(&[("Accept-Encoding", "gzip"), ("Range", "bytes=0-7")]);
    assert_eq!(headers["Accept-Encoding"], "identity");

    // A further line of the header counts too, and leaves in the one line.
    let mut lines = headers_of_two();
    let more = [("Accept-Encoding".to_string(), "deflate, br".to_string())];
    let prepared = AskedAnswer::prepare("GET", &mut lines, &more);
    assert_eq!(lines["Accept-Encoding"], "gzip, deflate");
    assert!(prepared
        .header_names()
        .any(|name| name == "Accept-Encoding"));
    assert_eq!(AskedAnswer::default().header_names().count(), 0);
}

fn headers_of_two() -> HashMap<String, String> {
    headers(&[("accept-encoding", "gzip")])
}

/// KT-R341.
#[test]
fn every_packing_is_looked_into() {
    let plain = text_with(KEY);
    let plain = plain.as_bytes();
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::best());
    zlib.write_all(plain).unwrap();
    let mut raw = DeflateEncoder::new(Vec::new(), Compression::best());
    raw.write_all(plain).unwrap();
    let mut two_in_a_row = gzip(b"nothing here. ");
    two_in_a_row.extend(gzip(plain));
    let (asked, _) = asked(&[("Accept-Encoding", "gzip, deflate")]);
    for (name, lines, body) in [
        ("gzip", vec![("Content-Encoding", "gzip")], gzip(plain)),
        ("x-gzip", vec![("content-encoding", "X-GZIP")], gzip(plain)),
        (
            "zlib",
            vec![("content-encoding", "deflate")],
            zlib.finish().unwrap(),
        ),
        (
            "raw deflate",
            vec![("content-encoding", "deflate")],
            raw.finish().unwrap(),
        ),
        (
            "twice",
            vec![("content-encoding", "gzip, gzip")],
            gzip(&gzip(plain)),
        ),
        (
            "twice, one said",
            vec![("content-encoding", "gzip")],
            gzip(&gzip(plain)),
        ),
        (
            "twice, in two lines",
            vec![("content-encoding", "gzip"), ("content-encoding 2", "gzip")],
            gzip(&gzip(plain)),
        ),
        (
            "two in a row",
            vec![("content-encoding", "gzip")],
            two_in_a_row,
        ),
    ] {
        for status in [200, 206, 403] {
            let mut lines = lines.clone();
            lines.push(("content-md5", "of the packed one"));
            lines.push(("x-keep", "1"));
            let cleaned = asked.clean(answer(status, &lines, body.clone()), scrub);
            let text = String::from_utf8(cleaned.body).expect(name);
            // Of rows, which come with 206, no length changes.
            let covered = "*".repeat(KEY.len());
            let instead = if status == 206 {
                &covered
            } else {
                "vamsec_shop"
            };
            assert!(text.ends_with(&text_with(instead)), "{name}: {text}");
            assert_eq!(cleaned.headers, headers(&[("x-keep", "1")]), "{name}");
            assert_eq!(cleaned.status_code, status, "{name}");
        }
    }
}

/// KT-R341. The start of this text is, by chance, also a tiny packed one.
#[test]
fn plain_text_that_looks_packed_is_still_looked_into() {
    let (asked, _) = asked(&[("Accept-Encoding", "deflate")]);
    for start in ["{\n  ", "[\n  ", "\n\n\n\n", "{\"a\"", "x\u{1}"] {
        let text = |key: &str| format!("{start}\"key\": \"{key}\"\n}}");
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::best());
        packed.write_all(text(KEY).as_bytes()).unwrap();
        let body = packed.finish().unwrap();
        let came = answer(200, &[("content-encoding", "deflate")], body);
        let cleaned = String::from_utf8(asked.clean(came, scrub).body).unwrap();
        assert_eq!(cleaned, text("vamsec_shop"));
    }
}

/// KT-R341.
#[test]
fn a_compressed_answer_without_a_key_is_untouched() {
    let (asked, _) = asked(&[("Accept-Encoding", "gzip")]);
    let clean = text_with("somewhere else");
    let lines = [("content-encoding", "gzip"), ("content-md5", "x")];
    for body in [gzip(clean.as_bytes()), b"not packed".to_vec(), Vec::new()] {
        let came = answer(200, &lines, body);
        assert_eq!(asked.clean(came.clone(), scrub), came);
    }
    // Nobody asked for it, and it can't be read: as before.
    let came = answer(200, &[("content-encoding", "br")], gzip(clean.as_bytes()));
    assert_eq!(asked.clean(came.clone(), scrub), came);
    // Not a website of a secret: not looked into.
    let packed = gzip(text_with(KEY).as_bytes());
    let came = answer(200, &lines, packed);
    let other = AskedAnswer::default();
    assert_eq!(other.clean(came.clone(), scrub), came);
}

/// KT-R341.
#[test]
fn a_damaged_answer_is_read_as_far_as_it_goes() {
    let (asked, _) = asked(&[("Accept-Encoding", "gzip")]);
    let whole = gzip(text_with(KEY).as_bytes());
    let mut wrong_sum = whole.clone();
    *wrong_sum.last_mut().unwrap() ^= 1;
    for body in [whole[..whole.len() - 8].to_vec(), wrong_sum] {
        let came = answer(200, &[("content-encoding", "gzip")], body);
        let cleaned = String::from_utf8(asked.clean(came, scrub).body).unwrap();
        assert!(cleaned.starts_with("your key is vamsec_shop"), "{cleaned}");
        assert!(!cleaned.contains(KEY));
    }
}

/// KT-R342.
#[test]
fn an_answer_that_unpacks_without_end_is_refused() {
    let (asked, _) = asked(&[("Accept-Encoding", "gzip")]);
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..65 {
        packed.write_all(&zeros).unwrap();
    }
    let came = answer(
        200,
        &[("content-encoding", "gzip")],
        packed.finish().unwrap(),
    );
    let refused = asked.clean(came, scrub);
    assert_eq!(refused.status_code, 502);
    let text = String::from_utf8(refused.body).unwrap();
    assert!(text.contains("64 MiB"), "{text}");
}

/// KT-R343.
#[test]
fn a_part_without_a_key_is_the_part_that_was_asked_for() {
    let file: Vec<u8> = (0..40_000u32).map(|n| (n * 7 % 251) as u8).collect();
    for (range, first, last) in [
        ("bytes=0-7", 0, 7),
        ("bytes=0-0", 0, 0),
        ("bytes=5-", 5, 39_999),
        ("bytes=20000-20099", 20_000, 20_099),
        ("bytes=39990-50000", 39_990, 39_999),
        ("bytes=39999-", 39_999, 39_999),
        ("bytes=-1", 39_999, 39_999),
        ("bytes=-30000", 10_000, 39_999),
        ("bytes=-50000", 0, 39_999),
        ("Bytes= 100-199 ", 100, 199),
    ] {
        for name in ["range", "X-Ms-Range"] {
            let (asked, sent) = asked(&[(name, range)]);
            let mut came = serve(&file, &sent);
            came.headers.insert("content-md5".into(), "x".into());
            let part = asked.clean(came, scrub);
            assert_eq!(part.status_code, 206, "{range}");
            assert_eq!(part.body, &file[first..=last], "{range}");
            let came = format!("bytes {first}-{last}/40000");
            assert_eq!(part.headers, headers(&[("content-range", &came)]));
        }
    }
    let (_, sent) = asked(&[("Range", "bytes=20000-20099")]);
    assert_eq!(sent["Range"], "bytes=11808-28291");
}

/// KT-R343.
#[test]
fn a_key_is_covered_wherever_a_part_is_cut() {
    let text = format!("{}{KEY}{}", "a".repeat(9_000), "b".repeat(9_000));
    let covered = text.replace(KEY, &"*".repeat(KEY.len()));
    for size in [1, 3, 8, 11, 40] {
        let mut read = Vec::new();
        for first in (8_980..9_060).step_by(size) {
            let range = format!("bytes={first}-{}", first + size - 1);
            let (asked, sent) = asked(&[("Range", &range)]);
            read.extend(asked.clean(serve(text.as_bytes(), &sent), scrub).body);
        }
        let read = String::from_utf8(read).unwrap();
        assert_eq!(read, covered[8_980..8_980 + read.len()], "{size}");
    }
}

/// KT-R344.
#[test]
fn odd_answers_to_a_part_are_handled() {
    let (asked, _) = asked(&[("Range", "bytes=10000-10007")]);
    // Everything instead of the part.
    let all = asked.clean(answer(200, &[], text_with(KEY)), scrub);
    assert_eq!(all.body, text_with("vamsec_shop").into_bytes());
    // The file ends before the part, but not before the margin.
    let short = answer(206, &[("content-range", "bytes 1808-1999/2000")], [0; 192]);
    let nothing = asked.clean(short, scrub);
    assert_eq!(nothing.status_code, 416);
    assert_eq!(nothing.headers["content-range"], "bytes */2000");
    // The service's own 416 passes.
    let own = answer(416, &[("content-range", "bytes */9")], "no");
    assert_eq!(asked.clean(own.clone(), scrub), own);

    // It stops early: the end of what came isn't known to be free of a key.
    let early = |last: usize| {
        let range = format!("bytes 1808-{last}/90000");
        let body = vec![b'a'; last - 1807];
        asked.clean(answer(206, &[("content-range", &range)], body), scrub)
    };
    assert_eq!(early(18_199).body, b"aaaaaaaa");
    assert_eq!(early(18_195).body, b"aaaa");
    assert_eq!(
        early(18_195).headers["content-range"],
        "bytes 10000-10003/90000"
    );
    assert_eq!(early(18_191).status_code, 502);

    for (range, length) in [
        (None, 192),
        (Some("rows 1-2/3"), 192),
        (Some("bytes 1809-18199/90000"), 16_391),
        (Some("bytes 1808-18199/90000"), 7),
        (Some("bytes 5-2/9"), 4),
        (Some("bytes 18446744073709551615-18446744073709551615/*"), 1),
        (Some("bytes 0-18446744073709551615/*"), 1),
    ] {
        let lines = range.map(|range| ("content-range", range));
        let refused = asked.clean(answer(206, lines.as_slice(), vec![b'k'; length]), scrub);
        assert_eq!(refused.status_code, 502, "{range:?}");
        assert!(!refused.body.contains(&b'k') || refused.body.starts_with(b"VAM refused"));
    }
}

/// KT-R343. A file can be stored packed, and a part can be all of it.
#[test]
fn a_part_of_a_packed_text_with_a_key_is_refused() {
    for (range, key, status) in [
        ("bytes=0-", KEY, 502),
        ("bytes=0-7", KEY, 502),
        ("bytes=0-", "no key", 206),
    ] {
        let (asked, _) = asked(&[("Range", range)]);
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::best());
        packed.write_all(text_with(key).as_bytes()).unwrap();
        let body = packed.finish().unwrap();
        let came = format!("bytes 0-{}/{}", body.len() - 1, body.len());
        let lines = [
            ("content-range", came.as_str()),
            ("content-encoding", "deflate"),
        ];
        let given = asked.clean(answer(206, &lines, body.clone()), scrub);
        assert_eq!(given.status_code, status, "{range} {key}");
        if status == 206 {
            assert_eq!(given.body, body);
        }
    }
}

/// KT-R345.
#[test]
fn several_parts_become_the_whole() {
    for range in [
        "bytes=0-7,20-27",
        "bytes=",
        "bytes=7-3",
        "bytes=+1-2",
        "bytes",
    ] {
        let (asked, headers) = asked(&[("Range", range)]);
        assert!(!headers.contains_key("Range"), "{range}");
        assert_eq!(asked.part, None, "{range}");
    }
    // Some servers find `bytes=` in it.
    let (asked_oddly, sent) = asked(&[("Range", "abytes=0-7")]);
    assert_eq!(
        (asked_oddly.part, sent.contains_key("Range")),
        (None, false)
    );
    let (old_name, sent) = asked(&[("Request-Range", "bytes=0-7")]);
    assert_eq!(old_name.part, Some(Part::From(0, Some(7))));
    assert_eq!(sent["Request-Range"], "bytes=0-8199");
    // In two lines as well.
    let mut lines = headers(&[("range", "bytes=0-7")]);
    let more = [("Range".to_string(), "bytes=8-15".to_string())];
    let several = AskedAnswer::prepare("GET", &mut lines, &more);
    assert_eq!((several.part, lines.len()), (None, 1));
    // Azure goes by its own header.
    let (both, sent) = asked(&[("Range", "bytes=0-1"), ("x-ms-range", "bytes=2-3")]);
    assert_eq!(both.part, Some(Part::From(2, Some(3))));
    assert!(!sent.contains_key("Range"));
    // Rows are no bytes.
    let (rows, sent) = asked(&[("Range", "0-24"), ("Range-Unit", "items")]);
    assert_eq!((rows.part, sent["Range"].as_str()), (None, "0-24"));
}

/// KT-R343. With these methods a range says what is written or erased.
#[test]
fn what_a_request_writes_is_never_widened() {
    for method in ["PUT", "PATCH", "DELETE", "HEAD"] {
        let lines = [
            ("x-ms-range", "bytes=1048576-1049087"),
            ("Range", "bytes=0-7"),
        ];
        let mut sent = headers(&lines);
        let asked = AskedAnswer::prepare(method, &mut sent, &[]);
        assert_eq!(sent, headers(&lines), "{method}");
        assert_eq!(asked.header_names().count(), 0, "{method}");
        let done = answer(201, &[("etag", "1")], "");
        assert_eq!(asked.clean(done.clone(), scrub), done);
        // The answer to HEAD has the headers of a part, and no body.
        let done = answer(206, &[("content-range", "bytes 0-7/90")], "");
        assert_eq!(asked.clean(done.clone(), scrub), done);
    }
    // Some services read with POST.
    let mut sent = headers(&[
        ("Range", "bytes=0-7"),
        ("x-ms-range-get-content-md5", "true"),
    ]);
    AskedAnswer::prepare("post", &mut sent, &[]);
    assert_eq!(sent["Range"], "bytes=0-8199");
    assert!(!sent.contains_key("x-ms-range-get-content-md5"));
}

/// KT-R344. A part that VAM didn't see asked for can be one of many.
#[test]
fn a_part_that_was_not_asked_for_is_refused() {
    let (asked, _) = asked(&[("Accept", "text/plain")]);
    for line in [
        ("content-range", "bytes 0-7/90"),
        ("content-range", "Bytes 0-7/90"),
        ("content-type", "multipart/byteranges; boundary=x"),
    ] {
        let part = answer(206, &[line], "sk-live-");
        assert_eq!(
            asked.clean(part.clone(), scrub).status_code,
            502,
            "{line:?}"
        );
        assert_eq!(AskedAnswer::default().clean(part.clone(), scrub), part);
    }
    // Rows pass, cleaned.
    let rows = answer(206, &[("content-range", "0-24/90")], format!("[{KEY}]"));
    let covered = format!("[{}]", "*".repeat(KEY.len()));
    assert_eq!(asked.clean(rows, scrub).body, covered.into_bytes());
}
