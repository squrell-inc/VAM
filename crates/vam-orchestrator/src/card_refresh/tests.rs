use super::*;

#[test]
fn the_page_prompt_names_title_path_note_and_the_instruction() {
    // DB-R25
    let p = page_prompt(
        "Q3 report",
        "report.html",
        Some("e2e-step:x Update the totals"),
    );
    assert!(p.contains("\"Q3 report\""), "{p}");
    assert!(p.contains("report.html"), "{p}");
    assert!(p.contains("e2e-step:x Update the totals"), "{p}");
    assert!(
        p.contains("update the data, then call page_publish with the same path"),
        "{p}"
    );
    let bare = page_prompt("T", "a/b.html", None);
    assert!(!bare.contains("note"), "{bare}");
    assert!(bare.contains("page_publish with the same path (a/b.html)"));
    // A blank note is no note.
    assert_eq!(bare, page_prompt("T", "a/b.html", Some("  ")));
}

#[test]
fn the_tool_card_prompt_names_the_tool_and_the_stored_arguments() {
    // DB-R26
    let p = tool_card_prompt("mail_list", Some(r#"{"folder":"inbox"}"#));
    assert!(p.contains("mail_list"), "{p}");
    assert!(p.contains(r#"{"folder":"inbox"}"#), "{p}");
    let none = tool_card_prompt("mail_list", None);
    assert!(
        none.contains("mail_list") && none.contains("no arguments"),
        "{none}"
    );
}

#[test]
fn the_cap_answers_with_the_seconds_until_a_slot_frees() {
    // DB-R23: below the cap nothing; at the cap, until the oldest leaves the hour.
    let now = 10_000;
    assert_eq!(retry_after(&[], 4, now), None);
    assert_eq!(retry_after(&[now - 100, now - 50, now - 10], 4, now), None);
    let four = [now - 600, now - 500, now - 100, now - 10];
    assert_eq!(retry_after(&four, 4, now), Some(3600 - 600));
    // Over the cap (the cap was lowered): the run whose leaving makes room.
    let five = [now - 900, now - 600, now - 500, now - 100, now - 10];
    assert_eq!(retry_after(&five, 4, now), Some(3600 - 600));
    // Never zero.
    assert_eq!(retry_after(&[now - 4000; 4], 4, now), Some(1));
}

#[test]
fn the_default_cap_is_four_and_a_refresh_run_stops_at_five_minutes() {
    assert_eq!(DEFAULT_PER_HOUR, 4);
    assert_eq!(MAX_RUN_SECS, 300);
    assert_eq!(SOURCE_PREFIX, "card_refresh:");
}
