//! Render tests (W3): host templates, formats, charts, actions, Html scoping and the cleaner.

use super::*;
use crate::blocks::{check, render, CheckOptions, Kind, Theme};
use std::collections::HashMap;
use vam_page::{CleanPage, FileSource, ReadError};

/// A read-only file source over a map.
#[derive(Default)]
pub(super) struct Files(pub HashMap<String, Vec<u8>>);

impl FileSource for Files {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match self.0.get(path) {
            Some(b) if b.len() > max_bytes => Err(ReadError::TooLarge {
                bytes: b.len() as u64,
            }),
            Some(b) => Ok(b.clone()),
            None => Err(ReadError::Missing),
        }
    }
}

pub(super) const NOW: i64 = 1_796_731_200; // 2026-12-08T12:00:00Z

pub(super) fn theme() -> Theme {
    Theme::new("en", "EUR", NOW)
}

/// Checks `src` against the shape of `data` and renders it.
pub(super) fn go(src: &str, data: &Value) -> Result<CleanPage, Vec<crate::blocks::Issue>> {
    go_with(src, data, &theme(), &Files::default(), Kind::Card, None)
}

pub(super) fn go_with(
    src: &str,
    data: &Value,
    th: &Theme,
    files: &Files,
    kind: Kind,
    manifest: Option<&Value>,
) -> Result<CleanPage, Vec<crate::blocks::Issue>> {
    let mut opts = CheckOptions::new(kind);
    opts.files = Some(files);
    let checked = match check(src, manifest, Some(data), &opts) {
        Ok(c) => c,
        Err(f) => panic!("check failed:\n{}", f.to_text()),
    };
    render(&checked, data, th, files)
}

#[track_caller]
pub(super) fn ok(src: &str, data: &Value) -> CleanPage {
    match go(src, data) {
        Ok(p) => p,
        Err(i) => panic!(
            "render failed: {}",
            i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
        ),
    }
}

fn data() -> Value {
    json!({
        "name": "Ada", "open": 12, "total": 1234.5, "paused": false, "due": "2026-12-08",
        "ratio": 0.256, "when": "2026-12-08T09:30:00Z", "nothing": null,
        "rows": [
            {"id": 1, "note": "Lunch <b>bold</b>", "amount": 12.5, "status": "paid", "done": true},
            {"id": 2, "note": "Taxi", "amount": 30, "status": "late", "done": false},
            {"id": 3, "note": "Train", "amount": 7.25, "status": "other", "done": false}
        ],
        "cats": [{"value": "a", "label": "Alpha"}, {"value": "b", "label": "Beta"}],
        "names": ["x", "y"]
    })
}

mod render_api {
    use super::*;

    /// BK-R32
    #[test]
    fn render_returns_a_clean_page_of_format_1_built_from_the_snapshot() {
        let p = ok(
            "root = Page(\"Hi {data.name}\", [Text(\"{data.open} open\")])\n",
            &data(),
        );
        assert_eq!(p.format, 1);
        assert_eq!(p.title, "Hi Ada");
        assert!(p.body.contains("12 open"), "{}", p.body);
        assert_eq!(p.lang.as_deref(), Some("en"));
        assert!(p.css.contains("vam-b-page"));
    }
}

/// Sample data from a JSON schema: lists of three rows, enums cycled, dates and links valid.
pub(super) fn sample(schema: &Value, key: &str, i: usize) -> Value {
    if let Some(e) = schema.get("enum").and_then(Value::as_array) {
        return e[i % e.len().max(1)].clone();
    }
    let ty = match schema.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or("string")
            .to_string(),
        _ => "object".to_string(),
    };
    match ty.as_str() {
        "object" => {
            let mut m = serde_json::Map::new();
            if let Some(p) = schema.get("properties").and_then(Value::as_object) {
                for (k, s) in p {
                    m.insert(k.clone(), sample(s, k, i));
                }
            }
            Value::Object(m)
        }
        "array" => {
            let items = schema.get("items").cloned().unwrap_or(json!({}));
            Value::Array((0..3).map(|n| sample(&items, key, n + i)).collect())
        }
        "integer" => json!((i as i64 + 1) * 7),
        "number" => json!((i as f64 + 1.0) * 12.5),
        "boolean" => json!(i.is_multiple_of(2)),
        _ => {
            let fmt = schema.get("format").and_then(Value::as_str).unwrap_or("");
            let k = key.to_lowercase();
            if fmt == "date" {
                json!(format!("2026-12-0{}", i % 9 + 1))
            } else if fmt == "date-time" || k.ends_with("_at") {
                json!(format!("2026-12-0{}T0{}:30:00Z", i % 9 + 1, i % 9))
            } else if k.contains("url") || k.contains("link") || k.contains("href") {
                json!("https://example.com/page")
            } else if k == "id" || k.ends_with("_id") {
                json!(format!("id_{}", i + 1))
            } else {
                json!(format!("{} {}", key, i + 1))
            }
        }
    }
}

/// Renders every program in `trial-out` over sample data and returns how many rendered cleanly.
mod corpus_render {
    use super::*;
    use std::fs;

    fn read_json(p: &std::path::Path) -> Option<Value> {
        serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
    }

    /// BK-R27: every one of the 40 accepted trial answers renders into a page the cleaner accepts.
    #[test]
    fn every_trial_answer_renders_and_passes_the_cleaner() {
        let mut n = 0;
        for model in ["sonnet", "haiku"] {
            for e in fs::read_dir(blocks_dir().join("trial")).unwrap() {
                let task = e.unwrap().file_name().to_string_lossy().to_string();
                let dir = blocks_dir().join("trial").join(&task);
                let kind = if task.starts_with('A') {
                    Kind::App
                } else {
                    Kind::Card
                };
                let src = fs::read_to_string(
                    blocks_dir()
                        .join("trial-out")
                        .join(model)
                        .join(format!("{task}.blocks")),
                )
                .unwrap();
                let schema = read_json(&dir.join("schema.json")).unwrap();
                let manifest = read_json(&dir.join("page.json"));
                let snap = sample(&schema, "data", 0);
                let checked = check_with_schema(
                    &src,
                    manifest.as_ref(),
                    Some(schema),
                    &CheckOptions::new(kind),
                )
                .unwrap_or_else(|f| panic!("{model}/{task}: {}", f.to_text()));
                let page =
                    render(&checked, &snap, &theme(), &Files::default()).unwrap_or_else(|i| {
                        panic!(
                            "{model}/{task}: {}",
                            i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
                        )
                    });
                assert_eq!(page.format, 1, "{model}/{task}");
                // `VAM_BLOCKS_DUMP=<dir>` also writes each page as a standalone HTML file, for
                // screenshots (grammar-trial.md); nothing is written otherwise.
                if let Ok(dir) = std::env::var("VAM_BLOCKS_DUMP") {
                    if model == "sonnet" {
                        let base = fs::read_to_string(blocks_dir().join("../base.css")).unwrap();
                        let html = format!(
                            "<!doctype html><html lang=\"en\"><head><title>{}</title><style>{base}</style><style>{}</style></head><body>{}</body></html>",
                            page.title, page.css, page.body
                        );
                        fs::write(
                            std::path::Path::new(&dir).join(format!("{task}.html")),
                            html,
                        )
                        .unwrap();
                    }
                }
                assert!(!page.body.is_empty());
                n += 1;
            }
        }
        assert_eq!(n, 40);
    }
}

fn body(src: &str) -> String {
    ok(src, &data()).body
}

mod formats {
    use super::*;
    use crate::blocks::format as f;

    fn show(call: &str, loc: &str, cur: &str) -> String {
        let src = format!("root = Page(\"T\", [Text({call})])\n");
        let th = Theme::new(loc, cur, NOW);
        let p = go_with(&src, &data(), &th, &Files::default(), Kind::Card, None).unwrap();
        let s = p
            .body
            .split("data-tone=\"neutral\">")
            .nth(1)
            .unwrap()
            .to_string();
        s.split("</p>").next().unwrap().replace("&nbsp;", "\u{a0}")
    }

    /// BK-R43: default locale en and currency EUR; a code overrides the currency.
    #[test]
    fn money_uses_the_theme_currency_and_a_code_overrides_it() {
        assert_eq!(show("money(data.total)", "en", "EUR"), "\u{20ac}1,234.50");
        assert_eq!(show("money(data.total, \"USD\")", "en", "EUR"), "$1,234.50");
        assert_eq!(
            show("money(data.total)", "de-DE", "EUR"),
            "1.234,50\u{a0}\u{20ac}"
        );
        assert_eq!(
            show("money(data.total)", "fr", "USD"),
            "1\u{202f}234,50\u{a0}$"
        );
        assert_eq!(
            show("money(data.total, \"JPY\")", "en", "EUR"),
            "\u{a5}1,235"
        );
    }

    #[test]
    fn number_and_percent_follow_the_locale_and_percent_reads_a_fraction() {
        assert_eq!(show("number(data.total)", "en", "EUR"), "1,234.5");
        assert_eq!(show("number(data.total, 2)", "de", "EUR"), "1.234,50");
        assert_eq!(show("number(data.open)", "en", "EUR"), "12");
        assert_eq!(show("percent(data.ratio)", "en", "EUR"), "25.6%");
        assert_eq!(show("percent(data.ratio, 0)", "de", "EUR"), "26\u{a0}%");
        assert_eq!(f::percent(f::locale("en"), 1.0, None), "100%");
        assert_eq!(f::percent(f::locale("en"), 0.25, None), "25%");
        assert_eq!(f::number(f::locale("es"), 1234.0, None), "1234");
        assert_eq!(f::number(f::locale("es"), 12345.0, None), "12.345");
    }

    /// Dates, datetimes and `ago` are in UTC and read `theme.now`.
    #[test]
    fn dates_and_ago_are_utc_from_theme_now() {
        assert_eq!(show("date(data.due)", "en", "EUR"), "Dec 8, 2026");
        assert_eq!(show("date(data.due)", "de", "EUR"), "8. Dez. 2026");
        assert_eq!(
            show("datetime(data.when)", "en", "EUR"),
            "Dec 8, 2026, 9:30\u{a0}AM UTC"
        );
        assert_eq!(
            show("datetime(data.when)", "fr", "EUR"),
            "8 d\u{e9}c. 2026, 09:30 UTC"
        );
        assert_eq!(show("ago(data.when)", "en", "EUR"), "2 h ago");
        assert_eq!(show("ago(data.when)", "de", "EUR"), "vor 2 Std.");
        // A zone offset is moved to UTC.
        let v = json!("2026-12-08T11:30:00+02:00");
        assert_eq!(
            f::datetime(f::locale("en"), &v),
            "Dec 8, 2026, 9:30\u{a0}AM UTC"
        );
        // The clock is the theme's.
        let src = "root = Page(\"T\", [Text(ago(data.when))])\n";
        let th = Theme::new("en", "EUR", NOW + 3 * 86_400);
        let p = go_with(src, &data(), &th, &Files::default(), Kind::Card, None).unwrap();
        assert!(p.body.contains("3 d ago"), "{}", p.body);
        let v = json!("2026-12-09T12:00:00Z");
        assert_eq!(f::ago(f::locale("en"), &v, NOW), "in 1 d");
        assert_eq!(
            f::ago(f::locale("en"), &json!("2026-01-02"), NOW),
            "Jan 2, 2026"
        );
        assert_eq!(f::ago(f::locale("en"), &json!(NOW - 20), NOW), "just now");
    }

    #[test]
    fn the_table_has_12_languages_and_falls_back_to_the_language_part_then_en() {
        let langs = f::languages();
        assert_eq!(
            langs,
            ["en", "de", "fr", "es", "it", "nl", "pt", "sv", "da", "nb", "fi", "pl"]
        );
        assert_eq!(f::locale("pt-BR").lang, "pt");
        assert_eq!(f::locale("de_AT").lang, "de");
        assert_eq!(f::locale("no").lang, "nb");
        assert_eq!(f::locale("ja-JP").lang, "en");
        assert_eq!(f::locale("").lang, "en");
        assert_eq!(f::locale("zz zz").lang, "en");
        let d = json!("2026-03-05");
        for l in langs {
            let s = f::date(f::locale(l), &d);
            assert!(s.contains("2026") && s.contains('5'), "{l}: {s}");
            assert!(!f::money(f::locale(l), 1.5, "EUR").is_empty());
        }
    }

    #[test]
    fn a_value_that_is_not_a_number_or_date_shows_a_dash_or_its_text() {
        assert_eq!(show("number(data.nothing)", "en", "EUR"), "\u{2014}");
        assert_eq!(f::money(f::locale("en"), f64::NAN, "EUR"), "\u{2014}");
        assert_eq!(show("date(data.name)", "en", "EUR"), "Ada");
        assert!(f::parse_time(&json!("2026-02-30")).is_none());
        assert_eq!(f::parse_time(&json!("1970-01-02")), Some(86_400));
    }
}

/// BK-R41
mod when {
    use super::*;

    #[test]
    fn a_false_condition_leaves_the_component_out() {
        let b = body("root = Page(\"T\", [Text(\"shown\", when: data.open > 3), Text(\"hidden\", when: data.open > 30), Text(\"also hidden\", when: data.paused), Text(\"not paused\", when: !data.paused && data.name == \"Ada\")])\n");
        assert!(b.contains("shown") && b.contains("not paused"));
        assert!(!b.contains("hidden"), "{b}");
    }

    #[test]
    fn when_reads_the_row_in_tables_and_lists() {
        let b = body("root = Page(\"T\", [List(data.rows, Text(\"{item.note}\", when: item.status == \"paid\")), Table(data.rows, [Col(\"S\", Badge(item.status, when: item.amount > 20))])])\n");
        assert!(b.contains("Lunch"), "{b}");
        assert!(!b.contains("Taxi</p>") && !b.contains("Train</p>"), "{b}");
        assert_eq!(b.matches("data-block=\"Badge\"").count(), 1);
        assert_eq!(b.matches("<li ").count(), 1);
    }

    #[test]
    fn a_hidden_child_leaves_no_trace_in_a_row() {
        let b = body(
            "root = Page(\"T\", [Row([Text(\"a\"), Text(\"b\", when: false), Text(\"c\")])])\n",
        );
        assert_eq!(b.matches("data-block=\"Text\"").count(), 2);
    }
}

mod tone_maps {
    use super::*;

    /// BK-R45
    #[test]
    fn a_tone_map_picks_by_the_rendered_value_with_a_default() {
        let src = "root = Page(\"T\", [Table(data.rows, [Col(\"S\", Badge(item.status, tone: {paid: \"success\", late: \"danger\", _: \"muted\"}))])])\n";
        let b = body(src);
        let tones: Vec<&str> = b
            .split("data-block=\"Badge\" data-tone=\"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap())
            .collect();
        assert_eq!(tones, ["success", "danger", "muted"], "{b}");
    }

    #[test]
    fn a_plain_tone_and_a_missing_one_are_written_as_tokens() {
        let b = body("root = Page(\"T\", [Badge(\"x\", tone: \"warning\"), Badge(\"y\"), Text(\"z\", tone: \"info\")])\n");
        assert!(b.contains("data-block=\"Badge\" data-tone=\"warning\""));
        assert!(b.contains("data-block=\"Badge\" data-tone=\"neutral\""));
        assert!(b.contains("data-block=\"Text\" data-tone=\"info\""));
    }
}

mod escaping {
    use super::*;

    /// BK-R16
    #[test]
    fn markup_in_a_string_literal_is_written_as_text() {
        let b = body("root = Page(\"<b>T</b>\", [Text(\"<script>alert(1)</script> & \\\"q\\\" 'x'\"), Heading(\"<img src=x onerror=y>\")])\n");
        assert!(!b.contains("<script") && !b.contains("<img"), "{b}");
        assert!(
            b.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; \"q\" 'x'"),
            "{b}"
        );
        let p = ok("root = Page(\"<b>T</b>\", [Text(\"x\")])\n", &data());
        assert_eq!(p.title, "<b>T</b>");
    }
}

mod interpolation {
    use super::*;

    /// BK-R77
    #[test]
    fn an_interpolated_value_is_written_as_escaped_text() {
        let b = body(
            "root = Page(\"T\", [List(data.rows, Text(\"{item.note} / {money(item.amount)}\"))])\n",
        );
        assert!(
            b.contains("Lunch &lt;b&gt;bold&lt;/b&gt; / \u{20ac}12.50"),
            "{b}"
        );
        assert!(!b.contains("<b>bold"), "{b}");
        let mut d = data();
        d["name"] = json!("</title><script>x</script>");
        let p = ok(
            "root = Page(\"Hi {data.name}\", [Text(\"{data.name}\")])\n",
            &d,
        );
        assert!(!p.body.contains("<script"), "{}", p.body);
        assert_eq!(p.title, "Hi </title><script>x</script>");
    }

    /// BK-R78
    #[test]
    fn double_braces_render_as_literal_braces() {
        let b = body("root = Page(\"T\", [Text(\"{{data.name}} is {data.name}, }} and {{\")])\n");
        assert!(b.contains("{data.name} is Ada, } and {"), "{b}");
    }
}

mod nulls {
    use super::*;

    /// BK-R67
    #[test]
    fn a_missing_or_null_path_shows_a_dash_and_a_missing_list_shows_the_empty_text() {
        let d = json!({"a": null, "rows": [], "nested": {"x": 1}});
        let s = "root = Page(\"T\", [Text(data.a), Stat(\"S\", data.nested.x), KeyValue(\"k\", data.a), Table(data.rows, [Col(\"c\", item.x)], empty: \"No rows\"), List(data.rows, Text(item.x), empty: \"No items\"), Text(\"{data.a}!\")])\n";
        let mut opts = CheckOptions::new(Kind::Card);
        opts.files = None;
        let schema = json!({"type": "object", "properties": {"a": {"type": ["string", "null"]}, "nested": {"type": "object", "properties": {"x": {"type": "integer"}}}, "rows": {"type": "array", "items": {"type": "object", "properties": {"x": {"type": "string"}}}}}});
        let checked = check_with_schema(s, None, Some(schema), &opts).unwrap();
        let p = render(&checked, &d, &theme(), &Files::default()).unwrap();
        assert!(p.body.contains(">\u{2014}</p>"), "{}", p.body);
        assert!(p.body.contains("\u{2014}!"));
        assert!(p.body.contains("No rows") && p.body.contains("No items"));
        // The whole list is missing.
        let p = render(&checked, &json!({}), &theme(), &Files::default()).unwrap();
        assert!(p.body.contains("No rows") && p.body.contains("No items"));
        assert!(p.body.contains("data-block=\"Stat\""));
        assert!(p.body.matches('\u{2014}').count() >= 4);
    }
}

mod row_limit {
    use super::*;

    fn many(n: usize) -> Value {
        json!({"rows": (0..n).map(|i| json!({"note": format!("row{i}")})).collect::<Vec<_>>()})
    }

    /// BK-R66
    #[test]
    fn a_table_or_list_paints_at_most_limit_rows_then_and_n_more() {
        let src = "root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.note)], limit: 5), List(data.rows, Text(item.note), limit: 3)])\n";
        let b = ok(src, &many(8)).body;
        assert_eq!(b.matches("<tr><td").count(), 5, "{b}");
        assert_eq!(b.matches("<li ").count(), 3);
        assert!(b.contains("and 3 more") && b.contains("and 5 more"), "{b}");
    }

    #[test]
    fn the_default_is_50_and_the_most_is_200() {
        let b = ok(
            "root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.note)])])\n",
            &many(60),
        )
        .body;
        assert_eq!(b.matches("<tr><td").count(), 50);
        assert!(b.contains("and 10 more"));
        let b = ok(
            "root = Page(\"T\", [List(data.rows, Text(item.note), limit: 200)])\n",
            &many(210),
        )
        .body;
        assert_eq!(b.matches("<li ").count(), 200);
        assert!(b.contains("and 10 more"));
        let d = Theme::new("de", "EUR", NOW);
        let src = "root = Page(\"T\", [List(data.rows, Text(item.note), limit: 1)])\n";
        let p = go_with(src, &many(3), &d, &Files::default(), Kind::Card, None).unwrap();
        assert!(p.body.contains("und 2 weitere"));
    }

    #[test]
    fn table_search_and_sort_map_to_the_runtime_attributes() {
        let b = ok(
            "root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.note)], search: true)])\n",
            &many(2),
        )
        .body;
        assert!(
            b.contains("data-vam-sort")
                && b.contains("data-vam-filter=\"vam-tbl1\"")
                && b.contains("id=\"vam-tbl1\""),
            "{b}"
        );
        let b = ok(
            "root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.note)], sort: false)])\n",
            &many(2),
        )
        .body;
        assert!(!b.contains("data-vam-sort") && !b.contains("data-vam-filter"));
    }
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

mod charts {
    use super::*;

    fn pts(n: usize) -> Value {
        json!({"rows": (0..n).map(|i| json!({"m": format!("m{i}"), "a": (i % 7) as f64 + 1.5, "b": i as i64 - 3, "s": if i % 2 == 0 { "x" } else { "y" }})).collect::<Vec<_>>()})
    }

    fn svg_of(src: &str, d: &Value) -> String {
        let b = ok(src, d).body;
        let i = b.find("<svg").expect("an svg");
        b[i..b.find("</svg>").unwrap() + 6].to_string()
    }

    /// BK-R20: hostile numbers (near f64::MAX, mixed signs) draw a chart instead of panicking.
    #[test]
    fn extreme_values_do_not_panic_any_chart() {
        let d = json!({"rows": [
            {"m": "a", "a": 1e308, "b": -1e308},
            {"m": "b", "a": -1.7e308, "b": 1.7e308},
            {"m": "c", "a": 0.0, "b": 5e-324}
        ]});
        for src in [
            "root = Page(\"T\", [LineChart(data.rows, \"m\", [\"a\", \"b\"], area: true)])\n",
            "root = Page(\"T\", [BarChart(data.rows, \"m\", [\"a\", \"b\"], stacked: true)])\n",
            "root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\", horizontal: true)])\n",
            "root = Page(\"T\", [PieChart(data.rows, \"m\", \"a\")])\n",
        ] {
            let p = ok(src, &d);
            assert!(p.body.contains("<svg"), "{src}");
            assert!(
                !p.body.contains("NaN") && !p.body.contains("inf"),
                "{src}: {}",
                p.body
            );
        }
    }

    /// BK-R20: server-drawn inline SVG, no script, no outside href.
    #[test]
    fn a_bar_chart_is_inline_svg_with_one_rect_per_point_and_no_script_or_href() {
        let s = svg_of(
            "root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\")])\n",
            &pts(4),
        );
        assert_eq!(count(&s, "class=\"vam-b-bar "), 4, "{s}");
        assert!(!s.contains("<script") && !s.contains("href") && !s.contains("onload"));
        // The value card says it, so no second box pops up.
        assert!(!s.contains("<title>"), "{s}");
        assert!(s.contains("<text x=\"9\" y=\"17\">m0</text>"), "{s}");
        assert!(s.contains("vam-b-bar vam-b-s0"));
    }

    #[test]
    fn series_stacked_horizontal_and_negative_values_draw_one_rect_per_value() {
        let d = pts(5);
        let two = "root = Page(\"T\", [BarChart(data.rows, \"m\", [\"a\", \"b\"], names: [\"A\", \"B\"]%S)])\n";
        for extra in [
            "",
            ", stacked: true",
            ", horizontal: true",
            ", stacked: true, horizontal: true",
        ] {
            let b = ok(&two.replace("%S", extra), &d).body;
            assert_eq!(count(&b, "class=\"vam-b-bar "), 10, "{extra}");
            assert!(
                b.contains("vam-b-legend") && b.contains("vam-b-s1"),
                "{extra}"
            );
        }
    }

    #[test]
    fn a_line_chart_draws_paths_dots_and_an_area_when_asked() {
        let d = pts(6);
        let b = svg_of(
            "root = Page(\"T\", [LineChart(data.rows, \"m\", [\"a\", \"b\"])])\n",
            &d,
        );
        assert_eq!(count(&b, "vam-b-line "), 2);
        assert_eq!(count(&b, "vam-b-dot "), 12);
        assert_eq!(count(&b, "class=\"vam-b-guide\""), 6);
        assert_eq!(count(&b, "vam-b-area"), 0);
        let b = svg_of("root = Page(\"T\", [LineChart(data.rows, \"m\", \"a\", area: true, height: \"large\")])\n", &d);
        assert_eq!(count(&b, "vam-b-area"), 1);
        assert!(b.contains("viewBox=\"0 0 720 480\""));
        // One point: a dot and no line.
        let b = svg_of(
            "root = Page(\"T\", [LineChart(data.rows, \"m\", \"a\")])\n",
            &pts(1),
        );
        assert_eq!(count(&b, "vam-b-dot "), 1);
        assert_eq!(count(&b, "vam-b-line "), 0);
    }

    #[test]
    fn a_pie_has_one_slice_per_positive_value_and_a_donut_is_thinner() {
        let d = json!({"rows": [{"l": "a", "v": 3}, {"l": "b", "v": 1}, {"l": "c", "v": 0}, {"l": "d", "v": null}]});
        let pie = ok(
            "root = Page(\"T\", [PieChart(data.rows, \"l\", \"v\")])\n",
            &d,
        )
        .body;
        assert_eq!(count(&pie, "class=\"vam-b-slice "), 2, "{pie}");
        assert_eq!(count(&pie, "class=\"vam-b-wedge "), 2, "{pie}");
        assert!(pie.contains(">3 (75%)</text>"), "{pie}");
        assert!(pie.contains("vam-b-legend"));
        let donut = ok(
            "root = Page(\"T\", [PieChart(data.rows, \"l\", \"v\", donut: true)])\n",
            &d,
        )
        .body;
        assert_ne!(pie, donut);
        // Nothing positive: a dash, no svg.
        let none = ok(
            "root = Page(\"T\", [PieChart(data.rows, \"l\", \"v\")])\n",
            &json!({"rows": [{"l": "a", "v": 0}]}),
        )
        .body;
        assert!(!none.contains("<svg") && none.contains('\u{2014}'));
    }

    /// BK-R93
    #[test]
    fn a_chart_over_200_points_draws_the_first_200_and_says_so() {
        let b = ok("root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\"), LineChart(data.rows, \"m\", \"a\")])\n", &pts(250)).body;
        assert_eq!(count(&b, "<rect"), 200);
        assert_eq!(count(&b, "<circle"), 0, "line dots stop above 40 points");
        assert_eq!(count(&b, "200 of 250 points"), 2, "{}", &b[b.len() - 300..]);
        assert!(!b.contains("m200") && b.contains("m199") || b.contains("m190"));
        let b = ok(
            "root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\")])\n",
            &pts(200),
        )
        .body;
        assert!(!b.contains("vam-b-note"));
    }

    #[test]
    fn axis_labels_are_thinned_and_nulls_and_empty_data_do_not_break_it() {
        let b = svg_of(
            "root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\")])\n",
            &pts(60),
        );
        let labels = count(&b, "text-anchor=\"middle\"");
        assert!(labels <= 12, "{labels}");
        let d = json!({"rows": [{"m": "a", "a": 1}, {"m": "b", "a": null}, {"m": "c"}]});
        let b = svg_of(
            "root = Page(\"T\", [BarChart(data.rows, \"m\", \"a\"), ])\n",
            &d,
        );
        assert_eq!(count(&b, "class=\"vam-b-bar "), 1);
        let b = body("root = Page(\"T\", [BarChart(data.rows, \"note\", \"amount\")])\n");
        assert!(b.contains("<svg"));
        let b = ok(
            "root = Page(\"T\", [LineChart(data.rows, \"m\", \"a\")])\n",
            &json!({"rows": []}),
        )
        .body;
        assert!(!b.contains("<svg") && b.contains('\u{2014}'));
    }
}

mod tabs {
    use super::*;

    /// BK-R71
    #[test]
    fn tabs_are_checked_radios_with_labels_and_panels_and_no_script() {
        let p = ok("root = Page(\"T\", [Tabs([Tab(\"First\", [Text(\"one\")]), Tab(\"Second\", [Text(\"two\")]), Tab(\"Third\", [Text(\"3\")])]), Tabs([Tab(\"X\", [Text(\"x\")])])])\n", &data());
        let b = &p.body;
        assert_eq!(count(b, "type=\"radio\""), 4);
        assert_eq!(
            count(b, "checked"),
            2,
            "the first tab of each Tabs is checked: {b}"
        );
        assert_eq!(count(b, "role=\"tab\""), 4);
        assert_eq!(count(b, "role=\"tabpanel\""), 4);
        assert!(b.contains("name=\"vam-t1\"") && b.contains("name=\"vam-t2\""));
        assert!(b.contains("for=\"vam-t1-2\"") && b.contains("id=\"vam-t1-2\""));
        assert!(!b.contains("<script") && !b.contains("onclick"));
        // The panel rules are `:checked` sibling selectors.
        assert!(p.css.contains(":checked"), "{}", p.css);
        assert!(p.css.contains("vam-b-tabpanel"));
        assert!(p.css.contains("display:block"));
    }
}

mod host_css {
    use super::*;

    /// BK-R70: container queries under 520 px stack Rows, make Grids one column (two for
    /// all-Stat grids) and scroll Tables sideways.
    #[test]
    fn the_narrow_rules_are_container_queries_under_520px() {
        let p = ok("root = Page(\"T\", [Row([Text(\"a\"), Text(\"b\")]), Grid([Stat(\"a\", 1), Stat(\"b\", 2)]), Table(data.rows, [Col(\"n\", item.note)])])\n", &data());
        let css = &p.css;
        assert!(css.contains("container-type"), "{css}");
        let q = css.find("@container").expect("a container query");
        let rest = &css[q..];
        assert!(
            rest.starts_with("@container (max-width:519.98px)") || rest.contains("519.98px"),
            "{rest}"
        );
        for want in [
            ".vam-b-row:not(.vam-b-beside)>:not(.vam-b-fix)",
            ".vam-b-grid",
            ".vam-b-allstat",
            ".vam-b-scroll",
            "repeat(2",
        ] {
            assert!(rest.contains(want), "narrow rules lack {want}: {rest}");
        }
        assert!(css.contains("overflow-x:auto"));
        // Two media queries and no more: the small look, which also reaches the page's own margin,
        // and the side column, which asks for the width of the whole app (AL-R245). The cleaner
        // writes `max-width` as a range.
        assert_eq!(count(css, "@media (width"), 2);
        assert!(
            css.contains("@media (width<=759.98px){.vam-b-grid.vam-b-wide{"),
            "{css}"
        );
        assert!(rest.contains("@media (width<=299.98px)"), "{css}");
        assert!(!css.contains("@media (max-width"), "{css}");
        // The page wrapper is the container, the rows sit inside it.
        assert!(p.body.starts_with("<main class=\"vam-b-page\""));
        // Rows of only Buttons, Badges or Links stay inline.
        let b = body("root = Page(\"T\", [Row([Badge(\"a\"), Link(\"l\", \"https://example.com\")]), Row([Badge(\"a\"), Text(\"b\")])])\n");
        assert_eq!(count(&b, "vam-b-inline"), 1);
        let b = body(
            "root = Page(\"T\", [Grid([Stat(\"a\", 1), Text(\"b\")]), Grid([Stat(\"a\", 1)])])\n",
        );
        assert_eq!(count(&b, "vam-b-allstat"), 1);
    }

    #[test]
    fn the_host_css_reads_theme_variables_and_never_sets_them() {
        let css = crate::blocks::HOST_CSS;
        assert!(!css.contains("--vam-brand:") && !css.contains("--vam-text:"));
        for line in css.lines() {
            // A custom property that is set has a name on the left of a colon.
            for part in line.split(';') {
                let p = part.trim();
                if let Some(rest) = p.strip_prefix("--vam-") {
                    panic!("sets a theme variable: --vam-{rest}");
                }
            }
        }
        assert!(css.contains("var(--vam-success"));
        assert!(
            !css.contains("#fff;") || css.contains("var(--vam-"),
            "colours come from the theme"
        );
    }
}

mod template_allowlist {
    use super::*;
    use crate::blocks::{svg, template};
    use std::collections::BTreeSet;

    fn tags(html: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let b = html.as_bytes();
        let mut i = 0;
        while i + 1 < b.len() {
            if b[i] == b'<' && (b[i + 1].is_ascii_alphabetic()) {
                let end = html[i + 1..]
                    .find(|c: char| !(c.is_ascii_alphanumeric()))
                    .map(|e| i + 1 + e)
                    .unwrap_or(b.len());
                out.insert(html[i + 1..end].to_string());
            }
            i += 1;
        }
        out
    }

    fn classes(html: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = html;
        while let Some(i) = rest.find(" class=\"") {
            rest = &rest[i + 8..];
            let end = rest.find('"').unwrap();
            out.extend(rest[..end].split_whitespace().map(str::to_string));
        }
        out
    }

    fn css_classes(css: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for part in css.split('.').skip(1) {
            let name: String = part
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !name.is_empty() && name.starts_with("vam") {
                out.insert(name);
            }
        }
        out
    }

    const EVERYTHING: &str = r#"root = Page("All", [a, b, c, d, e, f, g], subtitle: "s", updated: data.when)
a = Section("S", [Heading("h", level: 1), Text("t", tone: "info", size: "large"), Stat("St", money(data.total), delta: percent(data.ratio), hint: "h", tone: "success"), Badge("b", tone: {b: "danger", _: "muted"}), Progress(data.open, max: 20, label: "p"), KeyValue("k", "v"), Link("l", "https://example.com/a"), Link("m", "mailto:a@b.co")], subtitle: "sub")
b = Section("Folded", [Column([Text("x")], gap: "small")], collapsed: true)
c = Tabs([Tab("A", [Row([Text("1"), Text("2")], gap: "large", align: "between")]), Tab("B", [Grid([Text("g", span: 2), Text("h")], cols: 3)])])
d = Table(data.rows, [Col("N", item.note), Col("A", money(item.amount), align: "end"), Col("S", Badge(item.status)), Col("P", Progress(item.amount, max: 100)), Col("L", Link("go", "https://example.com"))], actions: [Button("Go", "act", values: {id: item.id}, confirm: "Sure?", tone: "danger"), Button("Plain", "act", values: {id: item.id}, tone: "neutral")], search: true)
e = List(data.rows, Row([Text("{item.note}"), Badge(item.status)]), limit: 2)
f = Form("act2", [Input("note", "Note", placeholder: "p", maxLength: 40), Input("long", "Long", multiline: true), Number("n", "N", min: 0, max: 9, step: 1), Select("cat", "Cat", data.cats, placeholder: "pick"), Date("day", "Day"), Toggle("flag", "Flag", value: true)], submit: "Go", values: {id: 1}, confirm: "Really?")
g = Row([BarChart(data.rows, "note", "amount"), LineChart(data.rows, "note", ["amount", "id"], area: true), PieChart(data.rows, "status", "amount", donut: true)])
"#;

    pub(super) fn everything() -> CleanPage {
        let manifest = json!({"format": "blocks/1", "actions": {
            "act": {"input": {"id": {"type": "integer", "required": true}}},
            "act2": {"input": {"id": {"type": "integer"}, "note": {"type": "string"}, "long": {"type": "string"}, "n": {"type": "number"}, "cat": {"type": "string"}, "day": {"type": "string"}, "flag": {"type": "boolean"}}}
        }});
        go_with(
            EVERYTHING,
            &data(),
            &theme(),
            &Files::default(),
            Kind::App,
            Some(&manifest),
        )
        .unwrap_or_else(|i| {
            panic!(
                "{}",
                i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
            )
        })
    }

    /// BK-R15: every tag in the output is in a host template or the chart SVG set; every class
    /// is in the host CSS or base.css.
    #[test]
    fn every_tag_and_class_in_the_output_comes_from_the_templates_and_host_css() {
        let mut ok_tags: BTreeSet<String> = ["body"].iter().map(|s| s.to_string()).collect();
        let mut ok_classes: BTreeSet<String> = css_classes(crate::blocks::HOST_CSS);
        for (_, tpl) in template::TEMPLATES {
            ok_tags.extend(tags(tpl));
            ok_classes.extend(classes(tpl));
        }
        ok_tags.extend(svg::SVG_TAGS.iter().map(|s| s.to_string()));
        let base = std::fs::read_to_string(blocks_dir().join("../base.css")).unwrap();
        ok_classes.extend(css_classes(&base));
        let page = everything();
        // The cleaner may write tags it normalises (tbody is explicit already); none are added.
        for t in tags(&page.body) {
            assert!(ok_tags.contains(&t), "tag <{t}> is in no template");
        }
        // Template classes that are built from tokens are listed in the CSS by token.
        for c in classes(&page.body) {
            assert!(
                ok_classes.contains(&c),
                "class {c} is in no template or CSS"
            );
        }
        // And every template is used by that one program or is a helper of one used.
        let used: BTreeSet<String> = tags(&page.body);
        for (name, tpl) in template::TEMPLATES {
            for t in tags(tpl) {
                if ["h1", "h3"].contains(&t.as_str()) {
                    continue;
                }
                assert!(
                    used.contains(&t) || ok_tags.contains(&t),
                    "{name} uses <{t}>"
                );
            }
        }
        assert!(template::TEMPLATES.len() >= 40);
    }

    #[test]
    fn the_everything_page_has_no_script_style_attribute_or_event_handler() {
        let page = everything();
        for bad in [
            "<script",
            " onclick",
            " onerror",
            "javascript:",
            "<iframe",
            "srcdoc",
        ] {
            assert!(!page.body.contains(bad), "{bad}");
        }
        assert!(page
            .warnings
            .iter()
            .all(|w| w.severity == vam_page::Severity::Warning));
    }
}

fn manifest() -> Value {
    json!({"format": "blocks/1", "actions": {
        "approve": {"input": {"id": {"type": "integer", "required": true}}},
        "add": {"input": {"id": {"type": "integer"}, "note": {"type": "string", "required": true},
            "amount": {"type": "number"}, "cat": {"type": "string"}, "flag": {"type": "boolean"}}}
    }})
}

fn app(src: &str) -> CleanPage {
    go_with(
        src,
        &data(),
        &theme(),
        &Files::default(),
        Kind::App,
        Some(&manifest()),
    )
    .unwrap_or_else(|i| {
        panic!(
            "{}",
            i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
        )
    })
}

mod action_markup {
    use super::*;

    /// BK-R22
    #[test]
    fn a_form_writes_data_vam_action_field_names_and_hidden_values() {
        let p = app("root = Page(\"T\", [Form(\"add\", [Input(\"note\", \"Note\", required: true), Number(\"amount\", \"Amount\", min: 0), Select(\"cat\", \"Cat\", data.cats), Toggle(\"flag\", \"Flag\")], values: {id: data.open}, submit: \"Add it\")])\n");
        let b = &p.body;
        assert!(
            b.contains("<form class=\"vam-b-form\" data-block=\"Form\" data-vam-action=\"add\">"),
            "{b}"
        );
        assert!(
            b.contains("<input type=\"hidden\" name=\"id\" value=\"12\">"),
            "{b}"
        );
        assert!(b.contains("name=\"note\"") && b.contains("required"));
        assert!(
            b.contains("type=\"number\"")
                && b.contains("name=\"amount\"")
                && b.contains("min=\"0\"")
                && b.contains("step=\"any\"")
        );
        assert!(b.contains("<option value=\"a\">Alpha</option>"), "{b}");
        // A Toggle sends false when off: a hidden false before the checkbox of the same name.
        assert!(
            b.contains("name=\"flag\" value=\"false\"")
                && b.contains("type=\"checkbox\" name=\"flag\" value=\"true\""),
            "{b}"
        );
        assert!(b.contains("data-vam-message"));
        assert!(b.contains(">Add it</button>") && b.contains("type=\"submit\""));
        assert_eq!(p.actions, ["add"]);
        assert!(!b.contains("action=\"") || b.contains("data-vam-action=\""));
    }

    #[test]
    fn a_button_is_a_one_button_form_and_table_actions_get_one_form_per_row() {
        let p = app("root = Page(\"T\", [Button(\"Go\", \"approve\", values: {id: data.open}), Table(data.rows, [Col(\"n\", item.note)], actions: [Button(\"Yes\", \"approve\", values: {id: item.id}, when: item.amount > 10)])])\n");
        let b = &p.body;
        assert_eq!(count(b, "data-vam-action=\"approve\""), 3, "{b}");
        assert!(
            b.contains("name=\"id\" value=\"1\"")
                && b.contains("name=\"id\" value=\"2\"")
                && !b.contains("name=\"id\" value=\"3\"")
        );
        assert_eq!(count(b, "<td class=\"vam-b-actions\">"), 3);
        assert!(b.contains("<th class=\"vam-b-actions\">"));
        assert_eq!(p.actions, ["approve"]);
    }

    #[test]
    fn field_values_and_text_are_escaped() {
        let mut d = data();
        d["name"] = json!("a\"><script>");
        let src = "root = Page(\"T\", [Form(\"add\", [Input(\"note\", \"N<\", value: data.name, placeholder: \"p\\\"q\"), Input(\"x\", \"X\", multiline: true, value: data.name)], values: {})])\n";
        let m = json!({"format": "blocks/1", "actions": {"add": {"input": {"note": {"type": "string"}, "x": {"type": "string"}}}}});
        let p = go_with(src, &d, &theme(), &Files::default(), Kind::App, Some(&m)).unwrap();
        assert!(!p.body.contains("<script"), "{}", p.body);
        assert!(p.body.contains("N&lt;"));
    }
}

mod confirm_popover {
    use super::*;

    /// BK-R59
    #[test]
    fn confirm_is_a_two_step_popover_holding_the_real_submit() {
        let p = app("root = Page(\"T\", [Button(\"Approve\", \"approve\", values: {id: data.open}, confirm: \"Approve order 12?\", tone: \"danger\")])\n");
        let b = &p.body;
        // The opener is a plain button; the submit sits in the popover, inside the same form.
        assert!(
            b.contains("type=\"button\"") && b.contains("popovertarget=\"vam-c1\""),
            "{b}"
        );
        assert!(b.contains("id=\"vam-c1\"") && b.contains("popover"), "{b}");
        let form_end = b.find("</form>").unwrap();
        let pop = b.find("popover").unwrap();
        let submit = b.find("type=\"submit\"").unwrap();
        assert!(
            pop < submit && submit < form_end,
            "the submit is inside the popover inside the form"
        );
        assert_eq!(count(b, "type=\"submit\""), 1);
        assert!(b.contains("Approve order 12?") && b.contains("Cancel"));
        assert!(b.contains("popovertargetaction=\"hide\""));
        // Only the form names the action, in the attribute of a form that asks (FA-R320).
        assert_eq!(count(b, "data-vam-asks=\"approve\""), 1);
        assert_eq!(count(b, "data-vam-action"), 0);
        assert!(!b.contains("data-vam-confirm") && !b.contains("data-vam-popover"));
        // A Form with confirm works the same way.
        let p = app("root = Page(\"T\", [Form(\"add\", [Input(\"note\", \"Note\")], confirm: \"Sure?\")])\n");
        assert!(p.body.contains("popovertarget") && count(&p.body, "type=\"submit\"") == 1);
    }

    #[test]
    fn each_confirm_gets_its_own_popover_id() {
        let p = app("root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.note)], actions: [Button(\"Go\", \"approve\", values: {id: item.id}, confirm: \"Sure?\")])])\n");
        for i in 2..=4 {
            assert!(p.body.contains(&format!("id=\"vam-c{i}\"")), "{}", p.body);
        }
    }
}

fn bypass(src: &str) -> Checked {
    Checked {
        classes: Default::default(),
        house_names: false,
        design: None,
        look: Vec::new(),
        origins: Default::default(),
        made_of_files: false,
        asked_first: vec![],
        parts: Default::default(),
        program: crate::blocks::parse(src).unwrap(),
        kind: Kind::Card,
        schema: None,
        actions: vec![],
        asking_actions: vec![],
        approver_actions: vec![],
        warnings: vec![],
        warnings_omitted: 0,
        catalog_digest: String::new(),
    }
}

mod html_blocks {
    use super::*;

    /// BK-R60
    #[test]
    fn html_is_inserted_with_no_interpolation() {
        let p = ok("root = Page(\"T\", [Html(\"\"\"<p class=\"x\">{data.name} {{ }} {money(data.total)}</p>\"\"\")])\n", &data());
        assert!(
            p.body.contains("{data.name} {{ }} {money(data.total)}"),
            "{}",
            p.body
        );
        assert!(!p.body.contains("Ada"));
    }

    /// BK-R60: a program that got past the check with a runtime hook in Html is still refused.
    #[test]
    fn a_data_vam_action_inside_html_is_refused_at_render() {
        let c = bypass("root = Page(\"T\", [Html(\"\"\"<form data-vam-action=\"approve\"><button>x</button></form>\"\"\")])\n");
        let e = render(&c, &data(), &theme(), &Files::default()).unwrap_err();
        assert_eq!(e[0].code.as_str(), "html_invalid", "{e:?}");
        assert!(e[0].message.contains("data-vam"));
        let c = bypass("root = Page(\"T\", [Html(\"\"\"<p DATA-VAM-GO=\"x\">y</p>\"\"\")])\n");
        assert!(render(&c, &data(), &theme(), &Files::default()).is_err());
    }

    /// BK-R61: a stray closing brace cannot close the wrapper and leak a page-wide rule.
    #[test]
    fn a_stray_closing_brace_cannot_escape_the_wrapper() {
        let c = bypass("root = Page(\"T\", [Html(\"\"\"<p>x</p><style>p{color:red}} body{background:red} .z{</style>\"\"\")])\n");
        if let Ok(p) = render(&c, &data(), &theme(), &Files::default()) {
            let top: String = {
                // Text outside every block: what is left after removing the wrapped rules.
                let i = p.css.find(".vam-b-html-1").expect("scoped");
                p.css[i..].to_string()
            };
            assert!(
                !top.contains("}body") && !top.contains("} body"),
                "{}",
                p.css
            );
            assert!(
                !p.css.lines().any(|l| l.trim_start().starts_with("body")),
                "{}",
                p.css
            );
        }
    }

    /// BK-R61
    #[test]
    fn html_css_is_scoped_to_its_block_with_one_wrapper_class() {
        let src = "root = Page(\"T\", [Html(\"\"\"<div class=\"x\">one</div><style>.x{color:red} p, .y > span{margin:0} @media (max-width: 300px){.x{color:blue}} @keyframes k{from{opacity:0}to{opacity:1}}</style>\"\"\"), Html(\"\"\"<div class=\"x\">two</div><style>.x{color:green}</style>\"\"\")])\n";
        let p = ok(src, &data());
        assert!(
            p.body.contains("class=\"vam-b-html vam-b-html-1\"") && p.body.contains("vam-b-html-2"),
            "{}",
            p.body
        );
        let css = &p.css;
        // Both rules sit inside their wrapper; no bare `.x{color:...}` at the top level.
        let i1 = css.find(".vam-b-html-1").expect("scoped one");
        let i2 = css.find(".vam-b-html-2").expect("scoped two");
        assert!(i1 < i2);
        assert!(css[i1..i2].contains("color:red") && css[i1..i2].contains("#00f"));
        assert!(css[i2..].contains("color:green"));
        assert!(!css[..i1].contains("color:red"));
        assert!(css.contains("@keyframes k"));
        // The host CSS comes first.
        assert!(css.find(".vam-b-page").unwrap() < i1);
    }

    #[test]
    fn a_style_in_html_that_the_cleaner_refuses_comes_back_as_an_error() {
        let c = bypass("root = Page(\"T\", [Html(\"\"\"<p>x</p><style>@import url(https://evil.example/a.css);</style>\"\"\")])\n");
        let e = render(&c, &data(), &theme(), &Files::default()).unwrap_err();
        assert!(e
            .iter()
            .all(|i| i.severity == crate::blocks::Severity::Error));
        let c = bypass("root = Page(\"T\", [Html(\"\"\"<script>alert(1)</script>\"\"\")])\n");
        assert!(render(&c, &data(), &theme(), &Files::default()).is_err());
    }
}

pub(super) const PNG: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

mod image_assets {
    use super::*;

    /// BK-R94
    #[test]
    fn an_image_lists_its_workspace_file_in_assets() {
        let mut files = Files::default();
        files.0.insert("img/logo.png".into(), PNG.to_vec());
        let src = "root = Page(\"T\", [Image(\"img/logo.png\", \"Our logo\", size: \"small\")])\n";
        let p = go_with(src, &data(), &theme(), &files, Kind::Card, None).unwrap();
        assert_eq!(p.assets.len(), 1, "{:?}", p.assets);
        assert_eq!(p.assets[0].path, "img/logo.png");
        assert_eq!(p.assets[0].mime, "image/png");
        assert!(p.body.contains("src=\"img/logo.png\"") && p.body.contains("alt=\"Our logo\""));
        assert!(p.body.contains("vam-b-size-small"));
    }

    #[test]
    fn a_file_that_went_missing_after_the_check_is_bad_asset() {
        let mut files = Files::default();
        files.0.insert("img/logo.png".into(), PNG.to_vec());
        let src = "root = Page(\"T\", [Image(\"img/logo.png\", \"Logo\")])\n";
        let mut opts = CheckOptions::new(Kind::Card);
        opts.files = Some(&files);
        let c = check(src, None, None, &opts).unwrap();
        let e = render(&c, &data(), &theme(), &Files::default()).unwrap_err();
        assert_eq!(e[0].code.as_str(), "bad_asset", "{e:?}");
        // A hand-built path that leaves the workspace never reaches the page.
        let c = bypass("root = Page(\"T\", [Image(\"../secret.png\", \"x\")])\n");
        assert_eq!(
            render(&c, &data(), &theme(), &files).unwrap_err()[0]
                .code
                .as_str(),
            "bad_asset"
        );
    }
}

mod link_markup {
    use super::*;

    /// BK-R95
    #[test]
    fn a_valid_link_is_an_anchor_the_cleaner_rewrites_to_data_vam_href() {
        let p = ok("root = Page(\"T\", [Link(\"Docs\", \"https://example.com/a?b=1&c=2\"), Link(\"Mail\", \"mailto:a@example.com\")])\n", &data());
        assert!(
            p.body
                .contains("data-vam-href=\"https://example.com/a?b=1&amp;c=2\""),
            "{}",
            p.body
        );
        assert!(p.body.contains("data-vam-href=\"mailto:a@example.com\""));
        assert!(!p.body.contains(" href="), "{}", p.body);
        assert!(p.body.contains(">Docs</a>"));
    }

    fn link_data(u: Value) -> Value {
        json!({"rows": [{"label": "x", "url": u}], "url": u})
    }

    const SRC: &str = "root = Page(\"T\", [Link(\"L\", data.url), Table(data.rows, [Col(\"c\", Link(item.label, item.url))])])\n";

    #[test]
    fn a_data_bound_https_or_mailto_value_is_a_link() {
        for u in [
            "https://example.com/x",
            "mailto:me@example.com",
            "HTTPS://EXAMPLE.COM",
        ] {
            let p = ok(SRC, &link_data(json!(u)));
            assert_eq!(count(&p.body, "data-vam-href"), 2, "{u}");
        }
    }

    /// BK-R72, render side: a data value that is not https or mailto never reaches the page; the
    /// render is refused with `bad_url`.
    #[test]
    fn a_data_bound_value_that_is_not_https_or_mailto_is_refused_with_bad_url() {
        for u in [
            json!("javascript:alert(1)"),
            json!("http://example.com"),
            json!("data:text/html;base64,AAAA"),
            json!("//evil.example"),
            json!("/relative"),
            json!(" https://example.com"),
            json!("https://exa mple.com"),
            json!("file:///etc/passwd"),
            json!(42),
            json!(true),
        ] {
            let e = go(SRC, &link_data(u.clone())).unwrap_err();
            assert_eq!(e[0].code.as_str(), "bad_url", "{u}");
            assert!(e[0].fix.contains("https://"), "{u}");
        }
    }

    #[test]
    fn a_missing_or_null_url_shows_the_label_as_text() {
        let p = ok(SRC, &link_data(Value::Null));
        assert!(
            !p.body.contains("data-vam-href") && !p.body.contains("<a "),
            "{}",
            p.body
        );
        assert!(p.body.contains("vam-b-link-off"));
    }
}

mod output_cleaned {
    use super::*;

    /// BK-R18: the output is the cleaner's own re-serialised page, its CleanPage returned.
    #[test]
    fn the_output_is_what_vam_page_clean_returns() {
        let page = super::template_allowlist::everything();
        assert_eq!(page.format, vam_page::FORMAT);
        // Only the cleaner rewrites an anchor, lists actions and writes lang.
        assert!(page.body.contains("data-vam-href"));
        assert_eq!(page.actions, ["act", "act2"]);
        assert_eq!(page.lang.as_deref(), Some("en"));
        assert_eq!(page.title, "All");
        assert!(page.css.contains(".vam-b-page"));
        // The CleanPage round-trips as JSON, camelCase, as lane 2 stores it.
        let j = serde_json::to_value(&page).unwrap();
        assert_eq!(j["format"], 1);
        assert!(j["assets"].is_array() && j["fonts"].is_array() && j["actions"].is_array());
        let back: CleanPage = serde_json::from_value(j).unwrap();
        assert_eq!(back, page);
    }

    #[test]
    fn a_page_the_cleaner_refuses_is_returned_as_issues_not_a_page() {
        // One text over the size cap: there are no rows to leave out (AL-R112).
        let d = json!({"note": "a".repeat(513 * 1024)});
        let e = go("root = Page(\"T\", [Text(data.note)])\n", &d).unwrap_err();
        assert_eq!(e[0].code.as_str(), "too_many", "{e:?}");
    }
}

mod pure_render {
    use super::*;

    /// BK-R26, render side: the same inputs give the same page, and the only clock is `now`.
    #[test]
    fn render_gives_the_same_page_for_the_same_inputs_and_reads_time_only_from_theme_now() {
        let src = "root = Page(\"T\", [Text(ago(data.when)), Tabs([Tab(\"a\", [Text(\"x\")])]), Button(\"Go\", \"approve\", values: {id: 1}, confirm: \"s\")], updated: data.when)\n";
        let go1 = |now: i64| {
            go_with(
                src,
                &data(),
                &Theme::new("en", "EUR", now),
                &Files::default(),
                Kind::App,
                Some(&manifest()),
            )
            .unwrap()
        };
        assert_eq!(go1(NOW), go1(NOW));
        assert_ne!(go1(NOW).body, go1(NOW + 7200).body);
        assert!(go1(NOW).body.contains("Updated 2 h ago"));
        assert!(go1(NOW + 7200).body.contains("Updated 4 h ago"));
        // Ids come from a per-render counter, not from a global.
        assert_eq!(
            go1(NOW).body.matches("vam-t1").count(),
            go1(NOW).body.matches("vam-t1").count()
        );
    }

    #[test]
    fn a_failed_render_leaves_no_trace_either() {
        let c = bypass("root = Page(\"T\", [Link(\"x\", data.url)])\n");
        let d = json!({"url": "http://x.example"});
        assert_eq!(
            render(&c, &d, &theme(), &Files::default()),
            render(&c, &d, &theme(), &Files::default())
        );
    }
}

/// A seeded generator of programs (no dependency): BK-R27 over generated programs.
mod generated {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
            v[self.next() as usize % v.len()]
        }
        fn chance(&mut self, pct: u64) -> bool {
            self.next() % 100 < pct
        }
    }

    fn when(r: &mut Rng) -> String {
        if r.chance(15) {
            format!(
                ", when: {}",
                r.pick(&[
                    "data.open > 3",
                    "data.open > 30",
                    "!data.paused",
                    "data.name == \"Ada\"",
                    "data.paused || data.open <= 12"
                ])
            )
        } else {
            String::new()
        }
    }

    fn leaf(r: &mut Rng) -> String {
        let w = when(r);
        match r.next() % 16 {
            0 => format!("Text(\"{} {{data.name}} & <b>{{{{x}}}}</b>\"{w}, tone: \"{}\")", r.pick(&["hello", "a < b", "\u{e9}\u{4e2d}"]), r.pick(&["info", "muted", "danger"])),
            1 => format!("Heading(\"H {{data.open}}\", level: {}{w})", 1 + r.next() % 3),
            2 => format!("Stat(\"L\", {}, delta: {}, good: \"{}\", hint: \"h\"{w})", r.pick(&["money(data.total)", "number(data.total, 1)", "data.open", "percent(data.ratio)", "date(data.due)"]), r.pick(&["percent(data.ratio)", "\"-3%\"", "data.open"]), r.pick(&["up", "down"])),
            3 => format!("Badge(data.name, tone: {{Ada: \"success\", _: \"muted\"}}{w})"),
            4 => format!("Progress(data.open, max: 20, label: \"x\"{w})"),
            5 => format!("KeyValue(\"k\", {}{})", r.pick(&["datetime(data.when)", "ago(data.when)", "data.nothing", "data.name"]), w),
            6 => format!("Link(\"l\", \"{}\"{w})", r.pick(&["https://example.com/a?b=1&c=2", "mailto:a@b.co"])),
            7 => format!("Table(data.rows, [Col(\"A\", item.note), Col(\"B\", money(item.amount), align: \"end\"), Col(\"C\", Badge(item.status, tone: {{paid: \"success\", _: \"warning\"}}))], limit: {}, search: {}{w})", 1 + r.next() % 5, r.chance(50)),
            8 => format!("List(data.rows, Row([Text(\"{{item.note}}\"), Badge(item.status)]), limit: {}{w})", 1 + r.next() % 4),
            9 => format!("BarChart(data.rows, \"note\", [\"amount\", \"id\"], stacked: {}, horizontal: {}{w})", r.chance(50), r.chance(50)),
            10 => format!("LineChart(data.rows, item.note, item.amount, area: {}, height: \"{}\"{w})", r.chance(50), r.pick(&["small", "medium", "large"])),
            11 => format!("PieChart(data.rows, \"status\", \"amount\", donut: {}{w})", r.chance(50)),
            12 => format!("Html(\"\"\"<div class=\"g{0}\">hi {0}</div><style>.g{0}{{color:red}}</style>\"\"\"{w})", r.next() % 100),
            13 => format!("Button(\"Go\", \"approve\", values: {{id: data.open}}, confirm: {}, tone: \"{}\"{w})", r.pick(&["\"Sure?\"", "\"<i>Sure</i>?\""]), r.pick(&["accent", "neutral", "danger"])),
            14 => format!("Form(\"add\", [Input(\"note\", \"Note\", required: true), Number(\"amount\", \"A\", min: 0), Select(\"cat\", \"C\", [\"a\", \"b\"]), Toggle(\"flag\", \"F\")], values: {{id: 1}}, submit: \"Add\"{w})"),
            _ => format!("KeyValue(\"{}\", data.name{w})", r.pick(&["a", "b & c"])),
        }
    }

    fn node(r: &mut Rng, depth: u32) -> String {
        if depth == 0 || r.chance(55) {
            return leaf(r);
        }
        let n = 1 + r.next() % 3;
        let kids: Vec<String> = (0..n).map(|_| node(r, depth - 1)).collect();
        let list = kids.join(", ");
        let w = when(r);
        match r.next() % 6 {
            0 => format!("Section(\"S\", [{list}], collapsed: {}{w})", r.chance(30)),
            1 => format!(
                "Row([{list}], gap: \"{}\", align: \"{}\"{w})",
                r.pick(&["small", "large"]),
                r.pick(&["start", "between", "end"])
            ),
            2 => format!("Column([{list}]{w})"),
            3 => format!("Grid([{list}], cols: {}{w})", 1 + r.next() % 4),
            4 => format!("Tabs([Tab(\"One\", [{list}]), Tab(\"Two\", [Text(\"2\")])]{w})"),
            _ => format!("Column([{list}], gap: \"large\")"),
        }
    }

    fn program(seed: u64) -> String {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let n = 1 + r.next() % 4;
        let kids: Vec<String> = (0..n).map(|_| node(&mut r, 3)).collect();
        format!("root = Page(\"Gen {seed}\", [{}], subtitle: \"s {{data.name}}\", updated: data.when)\n", kids.join(", "))
    }

    /// BK-R27: 500 generated programs; every one the check accepts renders, and no render gets a
    /// cleaner error. At least 400 pass the check, or the generator is broken.
    #[test]
    fn five_hundred_generated_programs_render_with_no_cleaner_error() {
        let d = data();
        let m = manifest();
        let mut accepted = 0;
        let mut kinds = std::collections::BTreeSet::new();
        for seed in 0..500u64 {
            let src = program(seed);
            let mut opts = CheckOptions::new(Kind::App);
            opts.files = None;
            let Ok(checked) = check(&src, Some(&m), Some(&d), &opts) else {
                continue;
            };
            accepted += 1;
            match render(&checked, &d, &theme(), &Files::default()) {
                Ok(p) => {
                    assert_eq!(p.format, 1);
                    for k in [
                        "Table", "BarChart", "Tabs", "Form", "Button", "Html", "PieChart",
                    ] {
                        if p.body.contains(&format!("data-block=\"{k}\"")) {
                            kinds.insert(k);
                        }
                    }
                }
                Err(i) => panic!(
                    "seed {seed} was accepted by check but render failed:\n{src}\n{}",
                    i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
                ),
            }
        }
        assert!(
            accepted >= 400,
            "only {accepted} of 500 generated programs pass the check"
        );
        assert!(kinds.len() >= 6, "the generator covers {kinds:?}");
    }
}

/// The golden CleanPage fixtures for the app scenarios (Squrell-App `e2e/fixtures/blocks/`
/// in W4): `UPDATE_GOLDEN=1 cargo test -p vam-spec golden` rewrites them, otherwise they are
/// compared.
mod golden {
    use super::*;
    use std::fs;

    fn render_golden(name: &str) -> CleanPage {
        let dir = blocks_dir().join("golden");
        let src = fs::read_to_string(dir.join(format!("{name}.blocks"))).unwrap();
        let snap: Value = serde_json::from_str(
            &fs::read_to_string(dir.join(format!("{name}.snapshot.json"))).unwrap(),
        )
        .unwrap();
        let manifest: Option<Value> = fs::read_to_string(dir.join(format!("{name}.manifest.json")))
            .ok()
            .map(|t| serde_json::from_str(&t).unwrap());
        let kind = if manifest.is_some() {
            Kind::App
        } else {
            Kind::Card
        };
        go_with(
            &src,
            &snap,
            &theme(),
            &Files::default(),
            kind,
            manifest.as_ref(),
        )
        .unwrap_or_else(|i| {
            panic!(
                "{name}: {}",
                i.iter().map(|i| i.to_text()).collect::<Vec<_>>().join("\n")
            )
        })
    }

    fn check_golden(name: &str) -> CleanPage {
        compare(name, render_golden(name))
    }

    /// A recipe of the agents' guide, drawn from the text of `recipes.md` itself, so the guide and
    /// this page can't drift apart (AL-R263).
    fn check_recipe(name: &str) -> CleanPage {
        let guide =
            blocks_dir().join("../../../crates/vam-orchestrator/skills/vam-pages/recipes.md");
        let guide = fs::read_to_string(guide).unwrap();
        let heading = format!("\n## {name}\n");
        let recipe = guide.split_once(&heading).unwrap().1;
        let recipe = recipe.split("\n## ").next().unwrap();
        // Its first fence is `app.blocks`; the actions and the data that the golden page is drawn
        // with stand beside that page. `vam-app` runs the recipe's own SQL.
        let program = recipe
            .split("```")
            .nth(1)
            .unwrap()
            .split_once('\n')
            .unwrap()
            .1;
        let slug = name.replace(' ', "-");
        let fixture = blocks_dir()
            .join("golden")
            .join(format!("recipe-{slug}.in.json"));
        let fixture: Value = serde_json::from_str(&fs::read_to_string(fixture).unwrap()).unwrap();
        let manifest = json!({ "format": "blocks/1", "actions": fixture["actions"] });
        let page = go_with(
            program,
            &fixture["data"],
            &theme(),
            &Files::default(),
            Kind::App,
            Some(&manifest),
        );
        let file = match name {
            // Its page has the name that AL3's spec gives it.
            "work list" => "app-work-list".to_string(),
            _ => format!("recipe-{name}"),
        };
        compare(&file, page.unwrap())
    }

    fn compare(name: &str, page: CleanPage) -> CleanPage {
        let path = blocks_dir()
            .join("golden")
            .join(format!("{name}.page.json"));
        let text = serde_json::to_string_pretty(&page).unwrap() + "\n";
        if std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
            fs::write(&path, &text).unwrap();
        } else {
            let want = fs::read_to_string(&path).unwrap_or_else(|_| {
                panic!("{} is missing: run with UPDATE_GOLDEN=1", path.display())
            });
            assert_eq!(
                want, text,
                "{name}.page.json differs: run with UPDATE_GOLDEN=1 to rewrite it"
            );
        }
        page
    }

    #[test]
    fn card_chart_has_a_badge_two_stats_one_dash_and_four_bars() {
        let p = check_golden("card-chart");
        assert_eq!(p.title, "Weekly sales");
        assert_eq!(count(&p.body, "class=\"vam-b-bar "), 4);
        assert_eq!(count(&p.body, "data-tone=\"success\""), 1);
        assert!(
            p.body.find("data-block=\"Badge\"").unwrap()
                < p.body.find("data-tone=\"success\"").unwrap() + 40
        );
        assert_eq!(count(&p.body, "\u{2014}"), 1);
        assert_eq!(count(&p.body, "data-block=\"Stat\""), 2);
        assert!(!p.body.contains("<script"));
    }

    #[test]
    fn card_small_starts_with_its_numbers_under_a_subtitle_and_an_age() {
        let p = check_golden("card-small");
        assert!(p.body.contains("vam-b-sub") && p.body.contains("vam-b-updated"));
        assert!(p.body.contains("</header><div class=\"vam-b-grid"));
        assert_eq!(count(&p.body, "data-block=\"Stat\""), 2);
    }

    #[test]
    fn app_narrow_has_a_row_of_three_a_grid_of_four_stats_and_a_six_column_table() {
        let p = check_golden("app-narrow");
        assert_eq!(count(&p.body, "<th "), 6);
        assert!(p.body.contains("vam-b-allstat") && p.body.contains("vam-b-cols-4"));
        let row = &p.body[p.body.find("data-block=\"Row\"").unwrap()..];
        let row = &row[..row.find("</div><div class=\"vam-b-grid").unwrap()];
        assert_eq!(count(row, "data-block=\"Text\""), 3);
        assert!(p.css.contains("@container"));
    }

    /// The menu of AL2 (AL-R210 to R223): what the scenarios in Squrell-App ask of this page.
    #[test]
    fn app_menu_has_seven_screens_with_a_long_table_and_tabs() {
        let p = check_golden("app-menu");
        let screens: Vec<&str> = p.body.split("<section class=\"vam-b-screen\"").collect();
        assert_eq!(screens.len(), 1 + 7);
        let first = screens[1];
        assert!(count(first, "data-block=\"Stat\"") >= 3);
        assert_eq!(count(first, "data-block=\"Card\""), 4);
        assert_eq!(count(&p.body, "vam-b-letter"), 2, "in the bar and in More");
        assert!(count(&p.body, "vam-b-count\">") >= 4);
        let table = screens.iter().find(|s| s.contains("<tbody>")).unwrap();
        assert!(count(table, "<tr>") > 40 && table.contains("role=\"alertdialog\""));
        assert_eq!(count(&p.body, "vam-b-quiet"), 2);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    /// The layout of AL2 (AL-R244 to R246).
    #[test]
    fn app_layout_has_actions_a_side_column_and_a_grid_of_numbers() {
        let p = check_golden("app-layout");
        let top = &p.body[p.body.find("vam-b-top").unwrap()..];
        assert!(
            top.find("data-vam-action=\"take_next\"").unwrap() < top.find("</header>").unwrap()
        );
        assert_eq!(count(&p.body, "vam-b-wide"), 1);
        assert_eq!(count(&p.body, "vam-b-allstat"), 1);
        assert!(count(&p.body, "vam-b-fix") > 4);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    /// AL-R263: numbers in a row, a wide part, and the rest beside it.
    #[test]
    fn the_recipes_have_a_wide_part_with_a_side_column() {
        for (name, block, numbers) in [
            ("numbers", "LineChart", 4),
            ("records", "Table", 4),
            ("form", "Form", 1),
        ] {
            let p = check_recipe(name);
            assert_eq!(count(&p.body, "vam-b-span-2"), 1, "{name}");
            assert_eq!(count(&p.body, "vam-b-wide"), 1, "{name}");
            let wide = &p.body[p.body.find("vam-b-span-2").unwrap()..];
            assert!(wide.contains(&format!("data-block=\"{block}\"")), "{name}");
            assert_eq!(count(&p.body, "data-block=\"Stat\""), numbers, "{name}");
            assert!(p.warnings.is_empty(), "{name}: {:?}", p.warnings);
        }
    }

    /// AL-R361: a Filter around a table whose rows open, and the form behind a button.
    #[test]
    fn the_work_list_has_a_filter_and_rows_that_open() {
        let p = check_recipe("work list");
        assert_eq!(count(&p.body, "class=\"vam-b-dialog\""), 1);
        assert_eq!(count(&p.body, "class=\"vam-b-detail\""), 3);
        assert_eq!(count(&p.body, "data-vam-pick="), 1 + 3);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    /// An agent's own HTML between VAM's pieces: a dark page puts it on a light panel (AL-R621).
    #[test]
    fn app_html_works_out_the_colours_again_in_the_agents_part() {
        let p = check_golden("app-html");
        assert!(p.body.contains("class=\"vam-b-html vam-b-html-1\""));
        assert!(
            p.css.contains(":root[data-vam-mode=dark] .vam-b-html{")
                || p.css
                    .contains(":root,:root[data-vam-mode=dark] .vam-b-html")
        );
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    /// The pop-ups and filters of AL3 (AL-R300 to R342): what the scenarios in Squrell-App ask of
    /// this page.
    #[test]
    fn app_pop_ups_has_a_dialog_a_menu_a_filter_and_rows_that_open() {
        let p = check_golden("app-pop-ups");
        assert_eq!(count(&p.body, "class=\"vam-b-dialog\""), 1);
        assert_eq!(count(&p.body, "class=\"vam-b-detail\""), 30 + 3 + 3 + 2);
        assert_eq!(count(&p.body, "class=\"vam-b-menu\""), 1);
        assert_eq!(count(&p.body, "data-vam-pick="), 1 + 3);
        assert_eq!(count(&p.body, "data-vam-is="), 30 + 3);
        assert_eq!(count(&p.body, "data-vam-none"), 2);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    #[test]
    fn app_actions_has_two_tabs_and_a_confirmed_button_that_sends_its_id() {
        let p = check_golden("app-actions");
        assert_eq!(count(&p.body, "role=\"tab\""), 2);
        assert_eq!(count(&p.body, "role=\"tabpanel\""), 2);
        assert!(
            p.body.contains("data-vam-asks=\"approve\"")
                && p.body.contains("name=\"id\" value=\"ord_1\"")
        );
        assert!(p.body.contains("popovertarget") && count(&p.body, "type=\"submit\"") == 1);
        assert_eq!(p.actions, ["approve"]);
    }
}

/// FA-R48: the last line of a list whose question has more rows than the data holds.
mod more_rows {
    use super::*;

    const BOTH: &str = "root = Page(\"T\", [Table(data.items, [Col(\"n\", item.note)]), List(data.items, Text(item.note), limit: 3)])\n";

    fn manifest(command: &str) -> Value {
        json!({"format": "blocks/1", "handler": {"command": [command]}})
    }

    fn data(n: usize, more: &Value) -> Value {
        let items: Vec<Value> = (0..n).map(|i| json!({"note": format!("row{i}")})).collect();
        json!({"items": items, "_more": more})
    }

    fn draw(src: &str, data: &Value, command: &str, language: &str) -> String {
        let theme = Theme::new(language, "EUR", NOW);
        let manifest = manifest(command);
        let drawn = go_with(
            src,
            data,
            &theme,
            &Files::default(),
            Kind::App,
            Some(&manifest),
        );
        drawn.map(|p| p.body).unwrap_or_default()
    }

    fn small(src: &str, data: &Value) -> String {
        draw(src, data, "vam:app", "en")
    }

    #[test]
    fn a_table_and_a_list_of_a_cut_question_say_that_there_are_more_rows() {
        // All 8 rows fit the table, and the list leaves 5 out: both say the same, and no number.
        let b = small(BOTH, &data(8, &json!(["items"])));
        assert_eq!(count(&b, "There are more rows"), 2, "{b}");
        assert!(!b.contains("and 5 more"), "{b}");
    }

    #[test]
    fn it_says_so_in_a_filter_too() {
        let src = "root = Page(\"T\", [Filter(\"note\", [Table(data.items, [Col(\"n\", item.note)]), List(data.items, Text(item.note), limit: 3)])])\n";
        let b = small(src, &data(8, &json!(["items"])));
        assert_eq!(count(&b, "There are more rows"), 2, "{b}");
        assert!(!b.contains("not in this filter"), "{b}");
        let b = small(src, &data(8, &json!([])));
        assert!(b.contains("and 5 more, not in this filter"), "{b}");
    }

    #[test]
    fn it_says_so_for_200_rows_with_a_limit_of_200_and_through_a_name_of_the_rows() {
        let src =
            "root = Page(\"T\", [List(rows, Text(item.note), limit: 200)])\nrows = data.items\n";
        let b = small(src, &data(200, &json!(["items"])));
        assert_eq!(count(&b, "<li "), 200);
        assert_eq!(count(&b, "There are more rows"), 1, "{b}");
    }

    #[test]
    fn a_chart_says_nothing_and_another_question_is_not_touched() {
        let src = "root = Page(\"T\", [BarChart(data.items, x: item.note, y: item.amount)])\n";
        let chart = json!({"items": [{"note": "a", "amount": 1}], "_more": ["items"]});
        let b = small(src, &chart);
        assert!(
            b.contains("<svg") && !b.contains("There are more rows"),
            "{b}"
        );
        // A name that the data doesn't hold, and a value that is no list of names, do no harm.
        for more in [
            json!(["gone"]),
            json!("items"),
            json!([1, null]),
            json!(null),
        ] {
            let b = small(BOTH, &data(8, &more));
            assert!(b.contains("and 5 more"), "{more}: {b}");
            assert!(!b.contains("There are more rows"), "{more}: {b}");
        }
    }

    #[test]
    fn the_more_of_an_old_apps_own_data_changes_nothing() {
        let with = draw(BOTH, &data(8, &json!(["items"])), "bin/run", "en");
        let without = draw(BOTH, &data(8, &json!(null)), "bin/run", "en");
        assert!(with.contains("and 5 more"), "{with}");
        assert_eq!(with, without);
    }

    #[test]
    fn each_language_says_it() {
        let said = [
            ("en", "There are more rows"),
            ("de", "Es gibt weitere Zeilen"),
            ("fr", "Il y a d\u{2019}autres lignes"),
            ("es", "Hay m\u{e1}s filas"),
            ("it", "Ci sono altre righe"),
            ("nl", "Er zijn meer rijen"),
            ("pt", "H\u{e1} mais linhas"),
            ("sv", "Det finns fler rader"),
            ("da", "Der er flere r\u{e6}kker"),
            ("nb", "Det finnes flere rader"),
            ("fi", "Rivej\u{e4} on lis\u{e4}\u{e4}"),
            ("pl", "Jest wi\u{119}cej wierszy"),
        ];
        assert_eq!(said.len(), crate::blocks::format::languages().len());
        for (language, line) in said {
            let b = draw(BOTH, &data(1, &json!(["items"])), "vam:app", language);
            assert_eq!(count(&b, line), 2, "{language}: {b}");
        }
    }
}

/// TA-R175: the forms of an approvers-only button carry a mark, a row button and a menu button
/// included, and a source can't write it.
mod approvers {
    use super::*;

    const MARK: &str = " data-vam-approvers=\"true\"";

    fn page(src: &str, only: Value) -> Result<String, String> {
        let manifest = json!({"format": "blocks/1", "actions": {
            "approve": {"askFirst": true, "approversOnly": only,
                "input": {"id": {"type": "integer"}}},
            "add": {"askFirst": false, "input": {"n": {"type": "string"}}},
        }, "schema": {"type": "object", "properties": {"rows": {"type": "array",
            "items": {"type": "object", "properties": {"id": {"type": "integer"}}}}}}});
        let opts = CheckOptions::new(Kind::App);
        let checked = check(src, Some(&manifest), None, &opts).map_err(|f| f.to_text())?;
        let data = json!({"rows": [{"id": 1}]});
        render(&checked, &data, &theme(), &Files::default())
            .map(|page| page.body)
            .map_err(|issues| format!("{issues:?}"))
    }

    #[test]
    fn only_the_marked_actions_get_the_mark() {
        let src = "root = Page(\"T\", [Form(\"approve\", [Number(\"id\", \"Id\")]), \
                   Button(\"Ok\", \"approve\", values: {id: 1}), Form(\"add\", [Input(\"n\", \"N\")]), \
                   Button(\"Add\", \"add\"), Menu([Button(\"Ok\", \"approve\", values: {id: 2})], label: \"More\")])\n";
        let body = page(src, json!(true)).unwrap();
        assert_eq!(body.matches(MARK).count(), 3, "{body}");
        assert_eq!(
            body.matches(&format!("data-vam-action=\"approve\"{MARK}"))
                .count(),
            3,
            "{body}"
        );
        assert!(!page(src, json!(false))
            .unwrap()
            .contains("data-vam-approvers"));
    }

    #[test]
    fn a_row_button_is_marked_too() {
        let src = "root = Page(\"T\", [Table(data.rows, [Col(\"n\", item.id)], \
                   actions: [Button(\"Ok\", \"approve\", values: {id: item.id})])])\n";
        let body = page(src, json!(true)).unwrap();
        assert!(body.contains(MARK), "{body}");
    }

    #[test]
    fn an_html_block_cannot_write_the_mark() {
        let src = "root = Page(\"T\", [Html(\"\"\"<p data-vam-approvers=\"true\">x</p>\"\"\")])\n";
        let said = page(src, json!(true)).unwrap_err();
        assert!(said.contains("data-vam-"), "{said}");
    }
}
