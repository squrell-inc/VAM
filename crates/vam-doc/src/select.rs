//! Selector parsing: `pages` ("7", "3-9") and A1 `range` ("A1:H40") (RA-R2, RA-R4, RA-R6).

use crate::error::DocError;
use crate::model::{CellRange, Kind};

/// Most pages, slides or parts one call returns (RA-R2).
pub const MAX_PAGES_PER_CALL: u32 = 20;

/// `1-N`, or `1` when there is one unit.
pub fn span(first: u32, last: u32) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    }
}

/// Parse a `pages` selector against `total` units; errors name the valid range.
pub fn parse_pages(sel: &str, total: u32, kind: Kind) -> Result<(u32, u32), DocError> {
    let unit = kind.unit();
    let valid = if total == 0 {
        format!("the document has no {unit}s")
    } else {
        format!("valid {unit}s are {}", span(1, total))
    };
    let bad = |why: &str| {
        DocError::BadSelector(format!(
            "pages=\"{sel}\" {why}; {valid}, at most {MAX_PAGES_PER_CALL} a call, written \"7\" or \"3-9\""
        ))
    };
    let s = sel.trim();
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (a.trim(), b.trim()),
        None => (s, s),
    };
    let a: u32 = a
        .parse()
        .map_err(|_| bad("is not a page number or range"))?;
    let b: u32 = b
        .parse()
        .map_err(|_| bad("is not a page number or range"))?;
    if a == 0 || b < a {
        return Err(bad("is not a valid range"));
    }
    if b > total {
        return Err(bad("is out of range"));
    }
    if b - a + 1 > MAX_PAGES_PER_CALL {
        return Err(bad("asks for more than 20"));
    }
    Ok((a, b))
}

fn parse_cell(cell: &str) -> Option<(u32, u32)> {
    let cell = cell.trim();
    let split = cell.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = cell.split_at(split);
    if letters.is_empty() || letters.len() > 3 || !letters.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let mut col: u32 = 0;
    for c in letters.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 || col > 16_384 || row > 1_048_576 {
        return None;
    }
    Some((row, col))
}

/// Parse an A1 range (`A1:H40`, or one cell `B3`). `None` when malformed.
pub fn parse_range(sel: &str) -> Option<CellRange> {
    let (a, b) = match sel.split_once(':') {
        Some((a, b)) => (a, b),
        None => (sel, sel),
    };
    let (r1, c1) = parse_cell(a)?;
    let (r2, c2) = parse_cell(b)?;
    if r2 < r1 || c2 < c1 {
        return None;
    }
    Some(CellRange {
        first_row: r1,
        first_col: c1,
        last_row: r2,
        last_col: c2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_parse_and_refuse() {
        assert_eq!(parse_pages("7", 9, Kind::Pdf), Ok((7, 7)));
        assert_eq!(parse_pages(" 3-9 ", 9, Kind::Pdf), Ok((3, 9)));
        for bad in ["9", "0", "a", "3-2", "1-30", ""] {
            let e = parse_pages(bad, 3, Kind::Pdf).unwrap_err();
            assert!(e.to_string().starts_with("bad_selector"), "{bad}");
            assert!(e.to_string().contains("1-3"), "{bad}: {e}");
        }
        assert!(parse_pages("1-21", 40, Kind::Pdf).is_err());
    }

    #[test]
    fn ranges_parse() {
        let r = parse_range("A1:C5").unwrap();
        assert_eq!(r.to_string(), "A1:C5");
        assert_eq!(parse_range("b3").unwrap().to_string(), "B3:B3");
        assert_eq!(parse_range("AA10:AB12").unwrap().first_col, 27);
        assert!(parse_range("C5:A1").is_none());
        assert!(parse_range("A0").is_none());
        assert!(parse_range("1A").is_none());
    }
}
