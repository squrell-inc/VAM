//! The fixed word-to-concept table of the `mock` embedding provider (MEB-R18). Words in one group
//! share one concept, so a query and a text that use different words for the same idea still
//! meet ("automobile colour" finds "I drive a red car to work"). Words outside the table are
//! their own concept. Deterministic and offline: it is not a language model.

const GROUPS: &[&[&str]] = &[
    &[
        "car",
        "cars",
        "automobile",
        "automobiles",
        "vehicle",
        "vehicles",
        "drive",
        "driving",
        "drives",
        "drove",
    ],
    &[
        "colour", "colours", "color", "colors", "red", "blue", "green", "yellow", "black", "white",
    ],
    &["dog", "dogs", "puppy", "puppies", "canine", "pet", "pets"],
    &["cat", "cats", "kitten", "kittens", "feline"],
    &["tea", "coffee", "drink", "drinks", "beverage", "beverages"],
    &[
        "food",
        "meal",
        "meals",
        "dinner",
        "lunch",
        "breakfast",
        "eat",
        "eating",
    ],
    &["work", "job", "office", "career", "employer", "workplace"],
    &["home", "house", "apartment", "flat", "residence"],
    &["german", "deutsch", "germany"],
    &["bicycle", "bicycles", "bike", "bikes", "cycling"],
];

/// The concept a lowercase word stands for: the first word of its group, or the word itself.
pub fn concept(word: &str) -> &str {
    GROUPS
        .iter()
        .find(|g| g.contains(&word))
        .map_or(word, |g| g[0])
}
