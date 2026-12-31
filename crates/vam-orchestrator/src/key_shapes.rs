//! Where in a text something has the form of a known key: what a chore refuses (CH-R106), and
//! what is hidden in the kept values of a press (team-apps TA-R183).

/// Whether `text` has a form that a chore refuses (CH-R106).
pub(crate) fn looks_like_a_key(text: &str) -> bool {
    !found(text, Shapes::Chores).is_empty()
}

/// Every place in `text` that is hidden in kept values, as byte ranges on character boundaries:
/// what a chore refuses, GitHub's other keys, Slack's and private key blocks. A key also counts
/// right after a letter that is not ASCII. The ranges may overlap.
pub(crate) fn places(text: &str) -> Vec<(usize, usize)> {
    let mut places = found(text, Shapes::Hidden);
    places.extend(private_key_blocks(text));
    places
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shapes {
    Chores,
    Hidden,
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

/// How many bytes at the start of `text` are ones that `ok` takes.
fn run(text: &str, ok: impl Fn(u8) -> bool) -> &str {
    let end = text.bytes().position(|b| !ok(b)).unwrap_or(text.len());
    text.get(..end).unwrap_or("")
}

/// A prefix and what must follow it.
struct Shape {
    prefix: &'static str,
    takes: fn(u8) -> bool,
    least: usize,
    /// `sk-` alone starts many words.
    digit: bool,
}

const fn shape(prefix: &'static str, takes: fn(u8) -> bool, least: usize) -> Shape {
    Shape {
        prefix,
        takes,
        least,
        digit: false,
    }
}

fn capital(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

const CHORES: [Shape; 6] = [
    Shape {
        prefix: "sk-",
        takes: word,
        least: 20,
        digit: true,
    },
    shape("ghp_", alnum, 36),
    shape("AKIA", capital, 16),
    shape("ASIA", capital, 16),
    shape("vam_sk_", word, 0),
    shape("vam_rg_", word, 0),
];

/// A newer GitHub server token has dots in it.
fn github_server(b: u8) -> bool {
    word(b) || b == b'.'
}

/// Slack's browser token is written as in an address.
fn slack(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'%')
}

const MORE: [Shape; 16] = [
    shape("gho_", alnum, 36),
    shape("ghu_", alnum, 36),
    shape("ghr_", alnum, 36),
    shape("ghs_", github_server, 36),
    shape("github_pat_", word, 22),
    shape("xoxa-", slack, 10),
    shape("xoxb-", slack, 10),
    shape("xoxc-", slack, 10),
    shape("xoxd-", slack, 10),
    shape("xoxe-", slack, 10),
    shape("xoxe.", slack, 10),
    shape("xoxo-", slack, 10),
    shape("xoxp-", slack, 10),
    shape("xoxr-", slack, 10),
    shape("xoxs-", slack, 10),
    shape("xapp-", slack, 10),
];

fn found(text: &str, shapes: Shapes) -> Vec<(usize, usize)> {
    let starts = std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| match shapes {
                Shapes::Chores => !c.is_alphanumeric(),
                Shapes::Hidden => !c.is_ascii_alphanumeric(),
            })
            .map(|(at, c)| at + c.len_utf8()),
    );
    let more: &[Shape] = match shapes {
        Shapes::Chores => &[],
        Shapes::Hidden => &MORE,
    };
    let all: Vec<&Shape> = CHORES.iter().chain(more).collect();
    // Up to where each shape has been looked at: a later start inside the same run can't do
    // better, so a long text is read once per shape.
    let mut looked = vec![0; all.len()];
    let mut places = Vec::new();
    for at in starts {
        let Some(rest) = text.get(at..) else { continue };
        if let Some(end) = bearer(rest) {
            places.push((at, at + end));
        }
        for (shape, looked) in all.iter().zip(looked.iter_mut()) {
            if at < *looked {
                continue;
            }
            let Some(after) = rest.strip_prefix(shape.prefix) else {
                continue;
            };
            let key = run(after, shape.takes);
            let end = at + shape.prefix.len() + key.len();
            *looked = end;
            if key.len() >= shape.least && (!shape.digit || key.bytes().any(|b| b.is_ascii_digit()))
            {
                places.push((at, end));
            }
        }
    }
    places
}

/// The length of `Bearer <token>` at the start of `rest`.
fn bearer(rest: &str) -> Option<usize> {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b);
    rest.get(..7)
        .filter(|w| w.eq_ignore_ascii_case("bearer "))?;
    let after = rest.get(7..)?.trim_start();
    let key = run(after, token);
    (key.len() >= 16 && !key.starts_with("vamsec_")).then(|| rest.len() - after.len() + key.len())
}

/// `-----BEGIN … PRIVATE KEY…-----` to its end line, or to the end of the text without one.
fn private_key_blocks(text: &str) -> Vec<(usize, usize)> {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    const DASHES: &str = "-----";
    let find = |from: usize, what: &str| Some(from + text.get(from..)?.find(what)?);
    let mut places = Vec::new();
    let mut from = 0;
    while let Some(start) = find(from, BEGIN) {
        let label = start + BEGIN.len();
        let Some(label_end) = find(label, DASHES) else {
            break;
        };
        from = label;
        if !text[label..label_end].contains("PRIVATE KEY") {
            continue;
        }
        let body = label_end + DASHES.len();
        let end = find(body, END)
            .and_then(|at| find(at + END.len(), DASHES))
            .map_or(text.len(), |at| at + DASHES.len());
        places.push((start, end));
        from = end;
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden(text: &str) -> Vec<&str> {
        places(text).into_iter().map(|(a, b)| &text[a..b]).collect()
    }

    #[test]
    fn each_shape_is_found_whole_and_only_the_key() {
        let a = |n: usize| "a1".repeat(n);
        let keys = [
            format!("Bearer {}", a(8)),
            format!("bearer   {}", a(8)),
            format!("sk-ant-{}", a(12)),
            format!("ghp_{}", a(18)),
            format!("gho_{}", a(18)),
            format!("ghu_{}", a(18)),
            format!("ghr_{}", a(18)),
            format!("ghs_{}.{}", a(12), a(12)),
            format!("github_pat_{}_{}", a(11), a(20)),
            format!("xoxb-12-{}", a(6)),
            format!("xoxp-{}", a(6)),
            format!("xapp-1-{}", a(6)),
            format!("xoxe.xoxp-{}", a(6)),
            format!("AKIA{}", "A1".repeat(8)),
            format!("vam_sk_{}", a(4)),
        ];
        for key in &keys {
            for around in ["{}", "the key is {}, ok", "キー{}です"] {
                let text = around.replace("{}", key);
                assert!(hidden(&text).contains(&key.as_str()), "{text}");
            }
        }
        let block = "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----";
        assert_eq!(hidden(&format!("x {block} y")), [block]);
        // Cut off, the rest of the text goes with it.
        let open = "-----BEGIN PRIVATE KEY----- MIIabc and more";
        assert_eq!(hidden(open), [open]);
        let public = "-----BEGIN PUBLIC KEY-----\nMII\n-----END PUBLIC KEY-----";
        assert!(hidden(public).is_empty());
        let after = format!("{public}\n{block}");
        assert_eq!(hidden(&after), [block]);
        for close in [
            "task-board-of-the-second-quarter-2026",
            "vamsec_bank_api_production_key_2026",
            "ghp_short",
            "xoxb-short",
            "a bearer token",
        ] {
            assert!(hidden(close).is_empty(), "{close}");
        }
    }

    #[test]
    fn chores_answer_as_before() {
        let key = format!("ghs_{}", "a1".repeat(18));
        assert!(!looks_like_a_key(&key));
        assert!(!looks_like_a_key("-----BEGIN PRIVATE KEY-----"));
        assert!(!looks_like_a_key(&format!("キーsk-{}", "a1".repeat(12))));
        assert!(looks_like_a_key(&format!("é sk-{}", "a1".repeat(12))));
    }

    #[test]
    fn a_long_text_of_prefixes_is_read_quickly() {
        let text = "sk-".repeat(40_000);
        let started = std::time::Instant::now();
        assert!(places(&text).is_empty());
        assert!(started.elapsed().as_secs() < 10);
    }
}
