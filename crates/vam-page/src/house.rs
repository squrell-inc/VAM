//! The house names of an app's design (full-apps FA-R337, FA-R338). What each is worth stands in
//! `spec/page/blocks/house.css`.

/// The colours, each the custom property `--h-<name>`.
pub const HOUSE_COLOURS: [&str; 12] = [
    "main", "on-main", "deep", "soft", "ground", "paper", "ink", "quiet", "line", "good", "warn",
    "bad",
];
/// Letter sizes, corners and the pace of motion.
pub const HOUSE_SIZES: [&str; 12] = [
    "t1", "t2", "t3", "t4", "t5", "t6", "r1", "r2", "r3", "fast", "slow", "ease",
];
/// The letters that can be read on each ground, in every look: (letters, ground). A rule that
/// sets another pair is warned about.
pub const READABLE_PAIRS: [(&str, &str); 10] = [
    ("ink", "ground"),
    ("ink", "paper"),
    ("ink", "soft"),
    ("quiet", "ground"),
    ("quiet", "paper"),
    ("quiet", "soft"),
    ("deep", "ground"),
    ("deep", "paper"),
    ("deep", "soft"),
    ("on-main", "main"),
];
