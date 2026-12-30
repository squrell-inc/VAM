use super::*;

fn refused(text: &str) -> String {
    match check("parts/x.html", text) {
        Ok(part) => panic!("not refused: {text} -> {}", part.html),
        Err(issues) => issues
            .iter()
            .map(|i| format!("{}: {}", i.line, i.message))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

fn passed(text: &str) -> Part {
    check("parts/x.html", text).unwrap_or_else(|e| panic!("refused: {text} -> {e:?}"))
}

fn places(text: &str) -> Vec<Place> {
    passed(text).holes.iter().map(|h| h.place).collect()
}

/// Puts `value` in every hole, written as its place wants it, and runs the check on the result.
fn filled(text: &str, value: &str) -> String {
    let part = passed(text);
    let mut out = String::new();
    let mut from = 0;
    for hole in &part.holes {
        out.push_str(&text[from..hole.expr.start - 2]);
        out.push_str(&hole.place.write(value).unwrap_or_default());
        from = hole.expr.end + 2;
    }
    out.push_str(&text[from..]);
    vam_page::clean_part(&out)
        .unwrap_or_else(|e| panic!("{out} -> {e:?}"))
        .body
}

const GOOD: &str = "\n<section class=\"bar stage-{{ s }}\" title='{{ t|upper }}'>\n<h3>{{ t }}</h3>\n{# a note #}<!-- another -->\n<ul>{% for s in stages %}<li class=\"stage-{{ s.stage }}{% if s.late %} late{% endif %}\" style=\"width: {{ s.cost }}px; margin: 0 {{ s.gap|round(1) }}px\">{{ s.title }}: {{ s.cost|money(\"INR\") }}</li>{% else %}<li>Nothing yet</li>{% endfor %}</ul>\n{% set n = stages|length %}{% if n > (1 + 2) and not (n == 9) %}<p data-n=\"{{ n }}\">{{ [1, 2]|sum }}</p>{% elif n %}<br/>{% endif %}\n<svg viewBox=\"0 0 9 9\"><rect width=\"{{ n }}\" height=\"1\" fill=\"currentColor\"/></svg>\n<form data-vam-action=\"add\"><label>What <input type=\"text\" name=\"title\" value=\"{{ t }}\"></label><textarea name=\"note\" aria-label=\"Note\">{{ t }}</textarea><button>Add</button></form>\n</section>";

#[test]
fn a_full_part_passes_and_each_hole_has_its_place() {
    use Place::{Attr, Class, Style, Text};
    assert_eq!(
        places(GOOD),
        [Class, Attr, Text, Class, Style, Style, Text, Text, Attr, Text, Attr, Attr, Text]
    );
    let part = passed(GOOD);
    assert_eq!(part.html.matches('\n').count(), GOOD.matches('\n').count());
    assert!(!part.html.contains('{'), "{}", part.html);
    assert_eq!(&GOOD[part.holes[2].expr.clone()], " t ");
    assert_eq!(part.holes[2].line, 3);
}

#[test]
fn a_hole_stands_only_in_text_and_in_quoted_values() {
    for text in [
        // Tag and attribute names.
        "<{{ t }}>x</div>",
        "<di{{ t }}>x</div>",
        "</{{ t }}>",
        "<div></di{{ t }}>",
        "<{% if a %}script{% endif %}>",
        "<{# c #}script>",
        "< {%- if a %}script{% endif %}",
        "<div {{ a }}>x</div>",
        "<div a{{ b }}=\"1\">x</div>",
        "<div data-{{ b }}=\"1\">x</div>",
        "<div title=\"a\"{{ b }}>x</div>",
        "<div title=\"a\" {% if x %}hidden{% endif %}>x</div>",
        // Without quotes.
        "<div title={{ a }}>x</div>",
        "<div title=a{{ a }}>x</div>",
        "<div title={% if x %}a{% endif %}>x</div>",
        // Comments.
        "<!-- {{ a }} -->",
        "<!-- {% if a %} --><p></p><!-- {% endif %} -->",
        "<!--> {{ a }} -->",
        "<!-- a --!> <b title=\"{{ a }}\">",
        // Attributes that do things.
        "<div data-vam-action=\"{{ a }}\">x</div>",
        "<div DATA-VAM-Message=\"{{ a }}\">x</div>",
        "<form data-vam-action=\"{% if a %}add{% else %}remove{% endif %}\"></form>",
        "<input name=\"{{ a }}\" aria-label=\"x\">",
        "<input TYPE=\"{{ a }}\" aria-label=\"x\">",
        "<a href=\"{{ a }}\">x</a>",
        "<img src=\"{{ a }}\" alt=\"\">",
        "<div onclick=\"{{ a }}\">x</div>",
        "<div onx='{% if a %}y{% endif %}'>x</div>",
        // A browser reads these in another way.
        "<textarea></{% if a %}textarea{% endif %}></textarea>",
        "<textarea><p title=\"</textarea>\">",
        "<svg><div></div></svg>",
        "<svg><textarea></textarea></svg>",
        "<svg><title><b>x</b></title></svg>",
        "<svg><desc><title></title></desc></svg>",
        "<svg><var></var></svg>",
        "<svg><foreignObject></foreignObject></svg>",
        "<textarea>{% if a %}<p title=\"</textarea>\">{% endif %}",
        "<textarea>{% for x in l %}<!-- </textarea> -->{% endfor %}</textarea>",
        "<title>{{ a }}</title>",
        "<div/>",
        "<div title=\"x\"/>",
        "<![CDATA[{{ a }}]]>",
        "<?x {{ a }}>",
        "<body onload=\"x\">",
        "<div title=\"a\" title=\"{{ a }}\">x</div>",
        "<form><form></form></form>",
        "<plaintext>{{ a }}",
        "<script>{{ a }}</script>",
        "<style>p{ {{ a }} }</style>",
        "<div>\0{{ a }}</div>",
    ] {
        refused(text);
    }
    assert_eq!(places("a < b, {{ a }} <= {{ b }}").len(), 2);
    assert_eq!(places("<div title='\"{{ a }}\"'>x</div>"), [Place::Attr]);
}

#[test]
fn a_template_word_can_not_split_a_tag_or_a_quote() {
    for text in [
        "{% if a %}<div>{% endif %}x",
        "<div>{% if a %}</div>{% endif %}",
        "{% if a %}<div>{% else %}<div>{% endif %}x</div>",
        "<div>{% if a %}x{% else %}</div>{% endif %}",
        "{% for x in l %}</li><li>{% endfor %}",
        "<div title=\"{% if a %}x\">{% endif %}</div>",
        "{% if a %}<div title=\"{% endif %}\"></div>",
        "<div title=\"{% for x in l %}\"></div>{% endfor %}",
        "<div title=\"{% endif %}\"></div>",
        "{% if a %}<p></p>",
        "<p></p>{% endif %}",
        "<div>",
        "<div title=\"x",
        "<b><i></b></i>",
    ] {
        refused(text);
    }
    passed("<div title=\"{% if a %}x{% else %}y{% endif %}\">{% if a %}<b>x</b>{% endif %}</div>");
}

#[test]
fn a_hole_in_style_is_a_value_after_a_colon() {
    for text in [
        "<div style=\"{{ a }}\">x</div>",
        "<div style=\"{{ a }}: 1px\">x</div>",
        "<div style=\"wid{{ a }}th: 1px\">x</div>",
        "<div style=\"width: 1px; {{ a }}\">x</div>",
        "<div style=\"{% if a %}width:{% endif %}{{ n }}\">x</div>",
        "<div style=\"width: {% if a %}1px;{% endif %}{{ n }}\">x</div>",
        "<div style=\"width: {% for x in l %}{{ x }};{% endfor %}\">x</div>",
        "<div style=\"width&#58; {{ a }}\">x</div>",
        "<div style=\"grid-template-areas: ':' {{ a }}\">x</div>",
        "<div style=\"width: {{ a }}px /* x */\">x</div>",
        "<div style=\"color: {{ a }}\">x</div>",
        "<div style=\"{% if a %}color: red{% endif %}\">x</div>",
        "<div style=\"{% if a %}color{% else %}width{% endif %}: 1px\">x</div>",
        "<div style=\"wid{% if a %}th{% endif %}: 1px\">x</div>",
    ] {
        refused(text);
    }
    passed("<div style=\"{% for x in l %}margin: {{ x }}px;{% endfor %}\">x</div>");
    passed("<div style=\"width: {% if a %}{{ n }}{% else %}0{% endif %}%\">x</div>");
    for bad in [
        "1;color:red",
        "x onclick=",
        "\"",
        "inf",
        "NaN",
        "1e9",
        "1.",
        ".5",
        "-",
        " 1",
    ] {
        assert_eq!(Place::Style.write(bad), None, "{bad}");
    }
    for good in ["", "0", "-12", "3.50"] {
        assert_eq!(Place::Style.write(good).as_deref(), Some(good));
    }
}

#[test]
fn a_hole_in_class_stands_after_two_fixed_letters() {
    for text in [
        "<p class=\"{{ a }}\">x</p>",
        "<p class=\"a{{ a }}\">x</p>",
        "<p class=\"a-{{ a }}\">x</p>",
        "<p class=\"ok {{ a }}\">x</p>",
        "<p class=\"va{{ a }}\">x</p>",
        "<p class=\"vam-{{ a }}\">x</p>",
        "<p class=\"VAM-b-{{ a }}\">x</p>",
        "<p class=\"at{{ a }}\">x</p>",
        "<p class=\"fx-{{ a }}\">x</p>",
        "<p class=\"{% if a %}stage-{% endif %}{{ a }}\">x</p>",
        "<p class=\"st{% if a %} {% endif %}{{ a }}\">x</p>",
        "<p class=\"va{% if a %}{% endif %}m-{{ a }}\">x</p>",
        "<p class=\"xx{% for x in l %}{{ x }} {% endfor %}\">x</p>",
        "<p class=\"stage&#32;{{ a }}\">x</p>",
    ] {
        refused(text);
    }
    passed("<p class=\"{% if a %}stage-{{ a }}{% endif %} x\">x</p>");
    passed("<p class=\"{% for t in l %} tag-{{ t }}{% endfor %}\">x</p>");
    passed("<p class=\"stage-{{ a }}-{{ b }} fx-rise\">x</p>");
    for bad in ["x onclick=", "a b", "\"", "A", "a_b", "é"] {
        assert_eq!(Place::Class.write(bad), None, "{bad}");
    }
}

#[test]
fn a_value_from_the_data_stays_where_its_hole_is() {
    let text =
        "<p title=\"{{ a }}\" class=\"stage-{{ a }}\" style=\"width: {{ a }}px\">{{ a }}</p>";
    for value in [
        "x onclick=",
        "1;color:red",
        "\"",
        "'><script>1</script>",
        "</p><div class=\"vam-b-confirm\">",
        "vam-b-confirm",
        "<b>x</b>",
        "&lt;b>",
        "{{ 7 }}",
    ] {
        let body = filled(text, value);
        assert_eq!(body.matches('<').count(), 2, "one element only: {body}");
        assert!(body.starts_with("<p title=\""), "{body}");
        let class = body
            .split("class=\"")
            .nth(1)
            .and_then(|s| s.split('"').next());
        assert!(class.is_some_and(|c| c.starts_with("stage-")), "{body}");
        let style = body
            .split("style=\"")
            .nth(1)
            .and_then(|s| s.split('"').next());
        assert!(style.is_some_and(|s| !s.contains("color")), "{body}");
    }
    assert!(filled("<b>{{ a }}</b>", "<b>x</b>").contains("&lt;b&gt;x&lt;/b&gt;"));
}

#[test]
fn only_the_named_words_and_filters_are_taken() {
    for text in [
        "{% autoescape false %}x{% endautoescape %}",
        "{% raw %}x{% endraw %}",
        "{% filter upper %}x{% endfilter %}",
        "{% with a = 1 %}x{% endwith %}",
        "{% do a %}",
        "{% set a %}x{% endset %}",
        "{% set a, b = 1, 2 %}",
        "{% set a.b = 1 %}",
        "{% include \"x\" %}",
        "{% extends \"x\" %}",
        "{% import \"x\" as y %}",
        "{% macro m() %}{% endmacro %}",
        "{% call m() %}{% endcall %}",
        "{% block b %}{% endblock %}",
        "{% for x in l recursive %}{% endfor %}",
        "{% for x %}{% endfor %}",
        "{% else %}",
        "{{ a|safe }}",
        "{{ a|escape }}",
        "{{ a|map(\"upper\") }}",
        "{% if a|safe %}{% endif %}",
        "{{ range(9) }}",
        "{{ loop.cycle(1, 2) }}",
        "{{ a.upper() }}",
        "{{ a[0](1) }}",
        "{{ (a)(1) }}",
        "{{ \"x\"(1) }}",
        "{{ a.in(1) }}",
        "{{ a is divisibleby(3) }}",
        "{% set a = a ~ a %}",
        "{{ {\"a\": 1} }}",
        "{{ a }",
        "{{ }}",
        "{{- a }}",
        "{{ a -}}",
        "{%- if a %}{% endif %}",
        "{% if a +%}{% endif %}",
        "{#- x #}",
        "{# x -#}",
        "{{ \"x }}",
        "{# x",
    ] {
        refused(text);
    }
    assert!(refused("\n<p>{{ r.title|safe }}</p>").starts_with("2: `safe`"));
    for name in FILTERS {
        passed(&format!("<p>{{{{ a|{name} }}}}</p>"));
    }
    passed("<p>{{ \"}} <script>\" }}{{ 'a\\'b' }}</p>");
}

#[test]
fn what_the_agent_wrote_is_checked_on_every_way() {
    for text in [
        "{% if a %}<img alt=\"\" src=\"x.png\">{% endif %}",
        "{% if a %}<p>x</p>{% else %}<div id=\"a\">x</div>{% endif %}",
        "<p class=\"{% if a %}vam-b-confirm{% endif %}\">x</p>",
        "<p class=\"a {% if a %}x{% else %}at-x{% endif %}\">x</p>",
        "<p class=\"vam{# c #}-b-confirm\">x</p>",
        "<p role=\"{% if a %}dialog{% endif %}\">x</p>",
        "<svg><rect fill=\"{% if a %}red{% else %}none{% endif %}\"/></svg>",
        "<svg><rect fill=\"#{{ a }}\"/></svg>",
        "<a href=\"https://example.com\">{{ a }}</a>",
        "<p popover>{{ a }}</p>",
    ] {
        refused(text);
    }
    let deep = "<div>".repeat(40) + &"</div>".repeat(40);
    refused(&deep);
}
