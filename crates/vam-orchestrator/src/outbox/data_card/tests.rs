use super::*;

fn ids(n: usize) -> String {
    let rows: Vec<Value> = (0..n)
        .map(|i| json!({ "id": i, "title": format!("Issue {i}"), "state": "open" }))
        .collect();
    json!({ "issues": rows, "workspace": "acme", "open": 3, "closed": false }).to_string()
}

#[test]
fn the_template_passes_blocks_check() {
    check().unwrap_or_else(|e| panic!("data-card.blocks does not pass: {e}"));
}

#[test]
fn a_result_with_fields_and_a_list_is_shaped_and_drawn() {
    let s = shape("list_issues", &ids(3));
    assert!(s.trimmed.is_none());
    let d = &s.data;
    assert_eq!(d["title"], "list_issues");
    assert_eq!(d["total"], 3);
    assert_eq!(d["shown"], 3);
    assert_eq!(d["ncols"], 3);
    // Scalar top-level fields become label and text value.
    let fields = d["fields"].as_array().unwrap();
    assert!(fields
        .iter()
        .any(|f| f["label"] == "workspace" && f["value"] == "acme"));
    assert!(fields
        .iter()
        .any(|f| f["label"] == "open" && f["value"] == "3"));
    assert!(fields
        .iter()
        .any(|f| f["label"] == "closed" && f["value"] == "false"));
    // Positional cells, in the order of the columns.
    let cols: Vec<&str> = d["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(cols.len(), 3);
    assert_eq!(
        d["rows"][1][format!("c{}", cols.iter().position(|c| *c == "title").unwrap())],
        "Issue 1"
    );
    let page = render_page(d, &Theme::default()).expect("drawn");
    let body = page["body"].as_str().unwrap();
    assert!(body.contains("Issue 2") && body.contains("acme"));
}

#[test]
fn a_top_level_list_is_the_rows_and_values_are_text_of_at_most_200_chars() {
    let long = "x".repeat(500);
    let src = json!([{ "a": long, "b": { "n": 1 }, "c": null, "d": 1.5 }]).to_string();
    let s = shape("t", &src);
    assert_eq!(s.data["total"], 1);
    assert_eq!(s.data["nfields"], 0);
    let cells = &s.data["rows"][0];
    assert_eq!(
        cells["c0"].as_str().unwrap().chars().count(),
        MAX_CELL_CHARS
    );
    assert_eq!(cells["c1"], r#"{"n":1}"#);
    assert_eq!(cells["c2"], "null");
    assert_eq!(cells["c3"], "1.5");
}

#[test]
fn fields_stop_at_20_columns_at_6_and_rows_at_50_with_the_total_before_the_cut() {
    let mut obj = Map::new();
    for i in 0..30 {
        obj.insert(format!("k{i:02}"), json!(i));
    }
    let wide: Vec<Value> = (0..80)
        .map(|r| {
            let row: Map<String, Value> = (0..9)
                .map(|c| (format!("col{c}"), json!(r * 10 + c)))
                .collect();
            Value::Object(row)
        })
        .collect();
    obj.insert("rows".into(), Value::Array(wide));
    let s = shape("t", &Value::Object(obj).to_string());
    assert_eq!(s.data["fields"].as_array().unwrap().len(), MAX_FIELDS);
    assert_eq!(s.data["columns"].as_array().unwrap().len(), MAX_COLUMNS);
    assert_eq!(s.data["rows"].as_array().unwrap().len(), MAX_ROWS);
    assert_eq!(s.data["total"], 80);
    assert_eq!(s.data["shown"], 50);
    assert_eq!(s.data["is_cut"], true);
    assert!(render_page(&s.data, &Theme::default()).is_some());
}

#[test]
fn data_over_16_kib_drops_rows_and_says_so() {
    let rows: Vec<Value> = (0..50)
        .map(
            |i| json!({ "a": "a".repeat(200), "b": "b".repeat(200), "c": "c".repeat(200), "i": i }),
        )
        .collect();
    let s = shape("t", &json!(rows).to_string());
    let size = serde_json::to_vec(&s.data).unwrap().len();
    assert!(size <= MAX_CARD_DATA_BYTES, "{size}");
    let t = s.trimmed.expect("trimmed");
    assert_eq!(t["path"], "/rows");
    assert_eq!(t["total"], 50);
    let kept = t["kept"].as_u64().unwrap() as usize;
    assert!(kept > 0 && kept < 50);
    assert_eq!(s.data["rows"].as_array().unwrap().len(), kept);
    assert_eq!(s.data["total"], 50);
}

#[test]
fn text_that_is_not_json_or_has_nothing_to_show_falls_back_to_the_first_2000_chars() {
    for src in [
        "plain words ".repeat(400),
        "[1,2,3]".into(),
        "42".into(),
        r#"{"a":{"b":1}}"#.into(),
        "{}".into(),
    ] {
        let s = shape("t", &src);
        assert_eq!(s.data["has_text"], true, "{src}");
        assert_eq!(
            s.data["text"].as_str().unwrap().chars().count(),
            src.chars().count().min(MAX_TEXT_CHARS)
        );
        assert_eq!(s.data["rows"], json!([]));
        assert!(s.trimmed.is_none());
        let page = render_page(&s.data, &Theme::default()).expect("drawn");
        assert!(
            page["body"].as_str().unwrap().contains(
                &src.chars()
                    .take(5)
                    .collect::<String>()
                    .replace('"', "&quot;")
            ) || !src.starts_with(char::is_alphabetic)
        );
    }
}

#[test]
fn columns_and_fields_keep_the_vendors_key_order() {
    // Not alphabetical: the order the vendor wrote.
    let text = r#"{"zeta":"z","alpha":1,"items":[{"title":"T","id":"I-1","meta":{"y":1,"b":2}}]}"#;
    let d = shape("list_issues", text).data;
    assert_eq!(d["columns"], json!(["title", "id", "meta"]));
    assert_eq!(d["rows"][0]["c0"], "T");
    assert_eq!(d["rows"][0]["c2"], r#"{"y":1,"b":2}"#);
    let labels: Vec<&str> = d["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["zeta", "alpha"]);
}
