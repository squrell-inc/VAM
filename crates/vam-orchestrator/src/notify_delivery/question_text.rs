//! The agent's words for a question with background, points or options: one plain-text block
//! under the agent's label. Text that does not fit is cut in a fixed order: background, points,
//! good and bad points, details, the recommendation's reason, then the end of the question.
//! Option names and "Recommended" always stay.

use serde_json::Value;
use vam_spec::v1::AgentText;

use super::{agent_text_capped, clean_agent_text, QUESTION_TEXT_MAX_BYTES};

/// Characters Slack takes in one section (the broker's `SECTION_MAX`).
const SECTION_MAX_CHARS: usize = 3000;
/// The broker draws `*label*`, a newline and the text in a fence: these characters are its own.
const SECTION_FRAME_CHARS: usize = 9;
const REST_IN_APP: &str = "(The rest is in the app.)";

pub(super) fn has_new_fields(data: &Value) -> bool {
    [
        "context",
        "points",
        "options",
        "recommended",
        "recommendedReason",
    ]
    .iter()
    .any(|name| data.get(name).is_some())
}

/// The parts of the block. An empty string is a part that is not there.
struct Card {
    question: String,
    context: String,
    points: Vec<String>,
    options: Vec<Choice>,
    reason: String,
}

struct Choice {
    name: String,
    detail: String,
    good: String,
    bad: String,
    recommended: bool,
}

#[derive(Clone, Copy)]
enum Part {
    Context,
    Point(usize),
    Bad(usize),
    Good(usize),
    Detail(usize),
    Reason,
    Question,
}

impl Card {
    fn read(data: &Value) -> Self {
        let text = |v: &Value, name: &str| {
            clean_agent_text(v.get(name).and_then(Value::as_str).unwrap_or(""))
        };
        let recommended = data.get("recommended").and_then(Value::as_str);
        Self {
            question: text(data, "question"),
            context: text(data, "context"),
            points: data
                .get("points")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(clean_agent_text)
                .collect(),
            options: data
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|o| Choice {
                    name: text(o, "label"),
                    detail: text(o, "detail"),
                    good: text(o, "good"),
                    bad: text(o, "bad"),
                    recommended: recommended.is_some()
                        && o.get("label").and_then(Value::as_str) == recommended,
                })
                .collect(),
            reason: text(data, "recommendedReason"),
        }
    }

    /// The parts that can be cut, the first to go first. Within a kind the last goes first.
    fn cut_order(&self) -> Vec<Part> {
        let options = (0..self.options.len()).rev();
        let mut order = vec![Part::Context];
        order.extend((0..self.points.len()).rev().map(Part::Point));
        order.extend(options.clone().flat_map(|i| [Part::Bad(i), Part::Good(i)]));
        order.extend(options.map(Part::Detail));
        order.extend([Part::Reason, Part::Question]);
        order
    }

    fn part(&mut self, part: Part) -> &mut String {
        match part {
            Part::Context => &mut self.context,
            Part::Point(i) => &mut self.points[i],
            Part::Bad(i) => &mut self.options[i].bad,
            Part::Good(i) => &mut self.options[i].good,
            Part::Detail(i) => &mut self.options[i].detail,
            Part::Reason => &mut self.reason,
            Part::Question => &mut self.question,
        }
    }

    fn render(&self, cut: bool) -> String {
        let mut blocks = vec![self.question.clone(), self.context.clone()];
        blocks.push(
            self.points
                .iter()
                .filter(|p| !p.is_empty())
                .map(|p| format!("- {p}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let options: Vec<String> = self
            .options
            .iter()
            .zip('A'..)
            .map(|(o, letter)| {
                let mut out = format!("{letter}. {}", o.name);
                if o.recommended {
                    out.push_str("\n   Recommended");
                    if !self.reason.is_empty() {
                        out.push_str(": ");
                        out.push_str(&self.reason);
                    }
                }
                for (mark, line) in [("", &o.detail), ("+ ", &o.good), ("- ", &o.bad)] {
                    if !line.is_empty() {
                        out.push_str(&format!("\n   {mark}{line}"));
                    }
                }
                out
            })
            .collect();
        blocks.push(options.join("\n"));
        if cut {
            blocks.push(REST_IN_APP.to_string());
        }
        blocks.retain(|b| !b.is_empty());
        blocks.join("\n\n")
    }
}

/// Characters `text` takes once the broker has escaped Slack's three control characters.
fn escaped_chars(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '&' => 5,
            '<' | '>' => 4,
            _ => 1,
        })
        .sum()
}

pub(super) fn agent_question(label: &str, data: &Value) -> Option<AgentText> {
    let max_chars = SECTION_MAX_CHARS.saturating_sub(SECTION_FRAME_CHARS + escaped_chars(label));
    let fits =
        |text: &str| text.len() <= QUESTION_TEXT_MAX_BYTES && escaped_chars(text) <= max_chars;
    let mut card = Card::read(data);
    let mut text = card.render(false);
    if !fits(&text) {
        for part in card.cut_order() {
            let whole = std::mem::take(card.part(part));
            text = card.render(true);
            if !fits(&text) {
                continue;
            }
            // Without this part it fits: keep as much of its start as still does.
            let ends: Vec<usize> = whole.char_indices().map(|(i, _)| i).collect();
            let (mut low, mut high) = (0, ends.len().saturating_sub(1));
            while low < high {
                let mid = (low + high).div_ceil(2);
                *card.part(part) = format!("{}\u{2026}", &whole[..ends[mid]]);
                if fits(&card.render(true)) {
                    low = mid;
                } else {
                    high = mid - 1;
                }
            }
            *card.part(part) = if low == 0 {
                String::new()
            } else {
                format!("{}\u{2026}", &whole[..ends[low]])
            };
            text = card.render(true);
            break;
        }
    }
    agent_text_capped(label, &text, QUESTION_TEXT_MAX_BYTES)
}
