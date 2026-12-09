//! URL and workspace path classification shared by HTML attributes and CSS.

/// What a URL written in the page points at.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UrlKind {
    /// `#id`: a place in the same document.
    Fragment,
    /// `http:` or `https:`.
    Http,
    /// `mailto:`.
    Mailto,
    /// `data:`.
    Data,
    /// Any other scheme (`javascript:`, `file:`, `blob:`, ...), lowercased.
    OtherScheme(String),
    /// `//host/...` or a leading `/` or `\`: outside the page folder.
    Absolute,
    /// Empty: the document itself.
    Empty,
    /// A relative path (not yet checked).
    Relative,
}

/// The URL as a browser reads it: leading and trailing C0 controls and spaces removed, and tab,
/// line feed and carriage return removed anywhere (WHATWG URL parsing).
pub(crate) fn browser_view(raw: &str) -> String {
    raw.trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

/// Classifies a URL already passed through [`browser_view`].
pub(crate) fn classify(url: &str) -> UrlKind {
    if url.is_empty() {
        return UrlKind::Empty;
    }
    if url.starts_with('#') {
        return UrlKind::Fragment;
    }
    if url.starts_with('/') || url.starts_with('\\') {
        return UrlKind::Absolute;
    }
    if let Some(scheme) = scheme(url) {
        return match scheme.as_str() {
            "http" | "https" => UrlKind::Http,
            "mailto" => UrlKind::Mailto,
            "data" => UrlKind::Data,
            _ => UrlKind::OtherScheme(scheme),
        };
    }
    UrlKind::Relative
}

fn scheme(url: &str) -> Option<String> {
    let colon = url.find(':')?;
    let candidate = &url[..colon];
    let mut chars = candidate.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        Some(candidate.to_ascii_lowercase())
    } else {
        None
    }
}

/// Why a relative path cannot name a workspace file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PathError {
    /// `..`, a backslash or a leading slash: it would leave the page folder.
    Outside,
    /// A query, fragment, percent-escape, empty segment or control character.
    Unsupported(&'static str),
}

/// Resolves `rel` against `dir` (a page-relative folder, empty or ending in `/`) and returns the
/// page-relative path. No `..`, no leading `/`, no backslash (design 4.1 "Files").
pub(crate) fn resolve(dir: &str, rel: &str) -> Result<String, PathError> {
    if rel.starts_with('/') || rel.contains('\\') {
        return Err(PathError::Outside);
    }
    if rel.contains('?') || rel.contains('#') {
        return Err(PathError::Unsupported(
            "a file path may not have a query or a fragment",
        ));
    }
    if rel.contains('%') {
        return Err(PathError::Unsupported(
            "a file path may not use percent-escapes",
        ));
    }
    if rel.chars().any(|c| c.is_control()) {
        return Err(PathError::Unsupported(
            "a file path may not hold control characters",
        ));
    }
    let mut out: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    let segments: Vec<&str> = rel.split('/').collect();
    for (i, segment) in segments.iter().enumerate() {
        match *segment {
            "." => {}
            ".." => return Err(PathError::Outside),
            "" if i + 1 == segments.len() && i > 0 => {
                return Err(PathError::Unsupported("a file path may not end with `/`"))
            }
            "" => {
                return Err(PathError::Unsupported(
                    "a file path may not have empty parts",
                ))
            }
            s => out.push(s),
        }
    }
    if out.is_empty() {
        return Err(PathError::Unsupported("the path names no file"));
    }
    Ok(out.join("/"))
}

/// The folder part of a page-relative path, empty or ending in `/`.
pub(crate) fn dir_of(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[..=i].to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_view_strips_like_a_browser() {
        assert_eq!(browser_view("  java\tscr\nipt:x \u{1}"), "javascript:x");
    }

    #[test]
    fn classify_schemes() {
        assert_eq!(classify("#a"), UrlKind::Fragment);
        assert_eq!(classify("HTTPS://x"), UrlKind::Http);
        assert_eq!(classify("MailTo:a@b"), UrlKind::Mailto);
        assert_eq!(classify("data:image/png,"), UrlKind::Data);
        assert_eq!(
            classify("JavaScript:alert(1)"),
            UrlKind::OtherScheme("javascript".into())
        );
        assert_eq!(classify("//evil.example/x"), UrlKind::Absolute);
        assert_eq!(classify("\\\\evil"), UrlKind::Absolute);
        assert_eq!(classify("img/a.png"), UrlKind::Relative);
        assert_eq!(classify("a:b"), UrlKind::OtherScheme("a".into()));
        assert_eq!(classify("./a:b"), UrlKind::Relative);
    }

    #[test]
    fn resolve_paths() {
        assert_eq!(resolve("", "./img/a.png").as_deref(), Ok("img/a.png"));
        assert_eq!(resolve("css/", "b.png").as_deref(), Ok("css/b.png"));
        assert_eq!(resolve("css/", "../b.png"), Err(PathError::Outside));
        assert_eq!(resolve("", "a/../../b"), Err(PathError::Outside));
        assert_eq!(resolve("", "a\\b"), Err(PathError::Outside));
        assert!(matches!(
            resolve("", "a.png?x"),
            Err(PathError::Unsupported(_))
        ));
        assert!(matches!(
            resolve("", "a%2e%2e/b"),
            Err(PathError::Unsupported(_))
        ));
        assert!(matches!(
            resolve("", "a//b"),
            Err(PathError::Unsupported(_))
        ));
    }
}
