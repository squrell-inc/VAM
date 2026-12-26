//! The size of a widget on a person's dashboard: columns by rows, up to 4 by 3 (spec
//! `app-home/3-widget-sizes.md` in Squrell-App, AH-R300 to AH-R306).
//!
//! `s`, `m` and `l` are the old names. They are still taken and still sent, because an older app
//! and an older VAM know nothing else.

use std::fmt;

pub const MAX_COLS: u8 = 4;
pub const MAX_ROWS: u8 = 3;

/// A size within the limits: 1 to 4 columns, 1 to 3 rows. The default is 2 by 1, the size of a
/// widget nobody chose one for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WidgetSize {
    cols: u8,
    rows: u8,
}

impl Default for WidgetSize {
    fn default() -> Self {
        Self::MEDIUM
    }
}

impl fmt::Display for WidgetSize {
    /// The form agents write: `4x2`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.cols, self.rows)
    }
}

impl WidgetSize {
    pub const SMALL: Self = Self { cols: 1, rows: 1 };
    pub const MEDIUM: Self = Self { cols: 2, rows: 1 };
    pub const LARGE: Self = Self { cols: 2, rows: 2 };

    /// The sizes an agent picks from, smallest first. Each one holds what the one before it holds.
    pub const FOR_AGENTS: [Self; 5] = [
        Self::SMALL,
        Self::MEDIUM,
        Self::LARGE,
        Self { cols: 4, rows: 2 },
        Self { cols: 4, rows: 3 },
    ];

    /// `None` outside 1 to 4 columns and 1 to 3 rows.
    pub fn new(cols: i64, rows: i64) -> Option<Self> {
        let within = |n: i64, max: u8| u8::try_from(n).ok().filter(|n| (1..=max).contains(n));
        Some(Self {
            cols: within(cols, MAX_COLS)?,
            rows: within(rows, MAX_ROWS)?,
        })
    }

    pub fn from_old_name(name: &str) -> Option<Self> {
        match name {
            "s" => Some(Self::SMALL),
            "m" => Some(Self::MEDIUM),
            "l" => Some(Self::LARGE),
            _ => None,
        }
    }

    /// What an agent may write: one of [`Self::FOR_AGENTS`] or an old name.
    pub fn from_agent(text: &str) -> Option<Self> {
        Self::FOR_AGENTS
            .into_iter()
            .find(|size| size.to_string() == text)
            .or_else(|| Self::from_old_name(text))
    }

    /// The size a row holds. An older VAM writes only the name, so when the name is not the old
    /// name of `cols` and `rows` it was written last, and it counts (AH-R300).
    pub fn stored(name: &str, cols: Option<i64>, rows: Option<i64>) -> Option<Self> {
        cols.zip(rows)
            .and_then(|(cols, rows)| Self::new(cols, rows))
            .filter(|size| size.old_name() == name)
            .or_else(|| Self::from_old_name(name))
    }

    pub fn cols(self) -> u8 {
        self.cols
    }

    pub fn rows(self) -> u8 {
        self.rows
    }

    /// The nearest old name (AH-R301).
    pub fn old_name(self) -> &'static str {
        match (self.cols, self.rows) {
            (1, 1) => "s",
            (_, 1) => "m",
            _ => "l",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_has_one_old_name() {
        let mut names = Vec::new();
        for rows in 1..=3 {
            for cols in 1..=4 {
                names.push(WidgetSize::new(cols, rows).unwrap().old_name());
            }
        }
        assert_eq!(names.concat(), "smmmllllllll");
        for old in ["s", "m", "l"] {
            assert_eq!(WidgetSize::from_old_name(old).unwrap().old_name(), old);
        }
    }

    #[test]
    fn a_size_outside_the_limits_is_none() {
        for (cols, rows) in [(0, 1), (1, 0), (5, 1), (1, 4), (-1, 1), (257, 1)] {
            assert_eq!(WidgetSize::new(cols, rows), None, "{cols} by {rows}");
        }
    }

    #[test]
    fn an_agent_writes_one_of_five_sizes_or_an_old_name() {
        let read = |text| WidgetSize::from_agent(text).map(|size| size.to_string());
        for text in ["1x1", "2x1", "2x2", "4x2", "4x3"] {
            assert_eq!(read(text).as_deref(), Some(text));
        }
        assert_eq!(read("s").as_deref(), Some("1x1"));
        assert_eq!(read("m").as_deref(), Some("2x1"));
        assert_eq!(read("l").as_deref(), Some("2x2"));
        for text in ["3x1", "4x1", "1x2", "4X2", "xl", "", " 1x1"] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn a_size_written_by_an_older_vam_counts() {
        let stored = |name, cols, rows| WidgetSize::stored(name, cols, rows).unwrap().to_string();
        assert_eq!(stored("l", Some(4), Some(2)), "4x2");
        assert_eq!(stored("s", Some(4), Some(2)), "1x1");
        assert_eq!(stored("m", None, None), "2x1");
        assert_eq!(stored("m", Some(4), None), "2x1");
        // Not to be noticed: both sizes have the same old name.
        assert_eq!(stored("m", Some(4), Some(1)), "4x1");
    }
}
