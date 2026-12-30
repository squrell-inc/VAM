//! Server-drawn charts as inline SVG (BK-R20, BK-R93): no script, no `href`, fills from `--vam-*`
//! variables through the host CSS classes (`vam-b-s0`..`vam-b-s5`). Axis labels are thinned.

use super::format::{chart_dates, compact, ChartDates, Locale};
use super::template::esc;

/// The SVG elements the charts use (the template allowlist test reads this).
#[cfg(test)]
pub(crate) const SVG_TAGS: &[&str] = &[
    "svg", "g", "line", "rect", "path", "circle", "text", "title",
];

/// Most points one chart draws; the rest are dropped and noted (BK-R93).
pub(crate) const MAX_POINTS: usize = 200;

/// Letter size as a part of the chart's box: in a box under 390 px, and in one from 620 px, where
/// every label shows. `blocks.css` has the same numbers, and two steps more (FA-R304).
pub(super) const NARROW: f64 = 0.041;
pub(super) const WIDE: f64 = 0.0162;

/// How wide the drawing of a chart is, for the share of the page's columns that its box has.
pub(super) fn units(share: f64) -> f64 {
    if share > 0.75 {
        720.0
    } else if share > 0.45 {
        480.0
    } else {
        320.0
    }
}

/// How much larger than 11 units the letters of a drawing `w` wide are, at `k`.
fn scale(w: f64, k: f64) -> f64 {
    w * k / 11.0
}

pub(super) fn n(x: f64) -> String {
    let s = format!("{x:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn chart_height(size: &str) -> f64 {
    match size {
        "small" => 160.0,
        "large" => 320.0,
        _ => 240.0,
    }
}

fn nice_step(range: f64, ticks: f64) -> f64 {
    let raw = range / ticks;
    let mag = 10f64.powf(raw.log10().floor());
    let f = raw / mag;
    let nf = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nf * mag
}

/// `(min, max, ticks)` of a nice axis covering `lo..=hi` and zero.
fn axis(lo: f64, hi: f64) -> (f64, f64, Vec<f64>) {
    let lo = lo.min(0.0);
    let mut hi = hi.max(0.0);
    if hi - lo < 1e-9 {
        hi = lo + 1.0;
    }
    let step = nice_step(hi - lo, 4.0);
    let tmin = (lo / step).floor() * step;
    let tmax = (hi / step).ceil() * step;
    let mut ticks = Vec::new();
    let mut v = tmin;
    while v <= tmax + step * 1e-6 && ticks.len() < 12 {
        ticks.push(if v.abs() < step * 1e-9 { 0.0 } else { v });
        v += step;
    }
    (tmin, tmax, ticks)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut o: String = s.chars().take(max.saturating_sub(1)).collect();
        o.push('\u{2026}');
        o
    }
}

fn open(w: f64, h: f64, label: &str) -> String {
    let class = match w as u32 {
        480 => String::new(),
        w => format!(" class=\"vam-b-w{w}\""),
    };
    format!(
        "<svg{class} viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{}\" preserveAspectRatio=\"xMidYMid meet\">",
        n(w),
        n(h),
        esc(label)
    )
}

/// A label of an axis: `x` along the bottom, hanging from `y`; `y` beside it, centred on `y`.
fn text_at(x: f64, y: f64, anchor: &str, class: &str, odd: bool, s: &str) -> String {
    let odd = if odd { " vam-b-odd" } else { "" };
    format!(
        "<text class=\"vam-b-axis vam-b-{class}{odd}\" x=\"{}\" y=\"{}\" text-anchor=\"{anchor}\">{}</text>",
        n(x),
        n(y),
        esc(s)
    )
}

/// A label that shows: where it stands, what it says, and whether a small box leaves it out.
struct Mark {
    at: f64,
    text: String,
    odd: bool,
}

/// The labels of one axis, so few that none is over another. `text(thin)` has every `thin`th,
/// empty elsewhere, at `at(i)`. `size` is the room a label takes at 11 units. In a box from 620 px
/// all of them show; in a smaller one every second may hide, unless `needed` says it says more.
fn spread(
    w: f64,
    base: usize,
    text: impl Fn(usize) -> Vec<String>,
    at: impl Fn(usize, &str) -> f64,
    size: impl Fn(&str) -> f64,
    needed: impl Fn(usize, &str) -> bool,
) -> Vec<Mark> {
    let (wide, narrow) = (scale(w, WIDE), scale(w, NARROW));
    let mut thin = base.max(1);
    loop {
        let all = text(thin);
        let marks: Vec<(usize, Mark)> = all
            .into_iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, text)| {
                let at = at(i, &text);
                (
                    i,
                    Mark {
                        at,
                        text,
                        odd: false,
                    },
                )
            })
            .collect();
        let fits = |step: usize, by: f64| {
            let shown: Vec<&Mark> = marks.iter().step_by(step).map(|m| &m.1).collect();
            shown.windows(2).all(|p| {
                (p[1].at - p[0].at).abs() >= (size(&p[0].text) + size(&p[1].text)) / 2.0 * by
            })
        };
        let last = marks.len() <= 1;
        if last || fits(1, wide) {
            let every = last || fits(1, narrow);
            let odd = !every
                && fits(2, narrow)
                && !marks
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .any(|(i, m)| needed(*i, &m.text));
            if every || odd {
                return marks
                    .into_iter()
                    .enumerate()
                    .map(|(j, (_, m))| Mark {
                        odd: odd && j % 2 == 1,
                        ..m
                    })
                    .collect();
            }
        }
        thin += 1;
    }
}

fn tip(cat: &str, name: &str, v: &str) -> String {
    let who = if name.is_empty() {
        String::new()
    } else {
        format!(" ({name})")
    };
    format!("<title>{}{}: {}</title>", esc(cat), esc(&who), esc(v))
}

/// Most categories that answer the mouse, and most bytes of value cards for one chart (FA-R302,
/// R305). A chart over either has no cards and keeps the `<title>` of each mark.
const MAX_TIPS: usize = 40;
const MAX_TIP_BYTES: usize = 24 * 1024;

/// A row of a value card: the series it shows the colour of, and its text.
type Line = (Option<usize>, String);

/// The width of a letter at the card's 11 units, a little on the wide side: there is no font to ask.
fn glyph(c: char) -> f64 {
    match c {
        'W' | 'M' | '@' => 10.5,
        'm' | 'w' | '%' => 9.5,
        'i' | 'l' | 'j' | '.' | ',' | ':' | '\'' | ' ' => 3.4,
        c if c >= '\u{2e80}' => 11.0,
        c if c.is_uppercase() => 8.0,
        _ => 6.3,
    }
}

fn width(s: &str) -> f64 {
    s.chars().map(glyph).sum()
}

/// `s`, cut with an ellipsis where it is wider than `max`.
fn fit(s: &str, max: f64) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut used = glyph('\u{2026}');
    let mut o: String = s
        .chars()
        .take_while(|c| {
            used += glyph(*c);
            used <= max
        })
        .collect();
    o.push('\u{2026}');
    o
}

/// `s` over up to three rows of at most `max`, broken at a space where there is one.
fn wrap(s: &str, max: f64) -> Vec<String> {
    let mut rows = Vec::new();
    let mut rest = s;
    while rows.len() < 2 && width(rest) > max {
        let mut used = 0.0;
        let end = rest
            .char_indices()
            .find(|(_, c)| {
                used += glyph(*c);
                used > max
            })
            .map_or(rest.len(), |(i, _)| i);
        let cut = rest[..end].rfind(' ').filter(|i| *i > 0).unwrap_or(end);
        if cut == 0 {
            break;
        }
        rows.push(rest[..cut].to_string());
        rest = rest[cut..].trim_start();
    }
    rows.push(fit(rest, max));
    rows
}

/// Where the text of a row starts, past its colour dot.
const fn left(line: &Line) -> f64 {
    match line.0 {
        Some(_) => 21.0,
        None => 9.0,
    }
}

/// What shows while the mouse is over `hit` (or a finger tapped it): CSS alone, no script. The card
/// stands beside `at` and stays inside the `room` of the drawing (FA-R300, R301), also at `g` times
/// its size, which the style makes it in a small box. It grows from the corner it stands by.
fn hover(
    hit: &str,
    at: (f64, f64),
    room: (f64, f64),
    (g, written): (f64, bool),
    lines: &[Line],
) -> String {
    let w = lines
        .iter()
        .map(|l| left(l) + width(&l.1) + 9.0)
        .fold(0.0, f64::max)
        .min(room.0 / g);
    let h = lines.len() as f64 * 16.0 + 10.0;
    // `from` is where the card starts, seen from the point it grows from.
    let (x, from) = if at.0 + 10.0 + w * g <= room.0 {
        (at.0 + 10.0, 0.0)
    } else {
        ((at.0 - 10.0).max(w * g), -w)
    };
    let y = at.1.min(room.1 - h * g).max(0.0);
    // A pie's card has one size in every box, so it is written here and not left to the style.
    let size = if written {
        format!(" scale({g:.3})")
    } else {
        String::new()
    };
    let mut o = format!(
        "<g class=\"vam-b-at\">{hit}<g class=\"vam-b-tip\" transform=\"translate({} {}){size}\"><rect x=\"{}\" width=\"{}\" height=\"{}\" rx=\"6\"/>",
        n(x),
        n(y),
        n(from),
        n(w),
        n(h)
    );
    for (i, line) in lines.iter().enumerate() {
        let base = 17.0 + i as f64 * 16.0;
        if let Some(si) = line.0 {
            o.push_str(&format!(
                "<circle class=\"vam-b-s{}\" cx=\"{}\" cy=\"{}\" r=\"4\"/>",
                si % 6,
                n(from + 12.0),
                n(base - 4.0)
            ));
        }
        o.push_str(&format!(
            "<text x=\"{}\" y=\"{}\">{}</text>",
            n(from + left(line)),
            n(base),
            esc(&line.1)
        ));
    }
    o.push_str("</g></g>");
    o
}

/// One series: a value per category (`None` draws nothing).
pub(crate) struct Chart<'a> {
    pub loc: &'a Locale,
    pub cats: &'a [String],
    pub series: &'a [Vec<Option<f64>>],
    pub names: &'a [String],
    pub height: &'a str,
    pub label: &'a str,
    /// The share of the page's columns that the chart's box has.
    pub share: f64,
}

impl Chart<'_> {
    fn name(&self, i: usize) -> &str {
        self.names.get(i).map(String::as_str).unwrap_or("")
    }
    fn fmt(&self, v: f64) -> String {
        super::format::number(self.loc, v, None)
    }
    /// The category in full, as its card and its `<title>` say it.
    fn full(&self, dates: Option<&ChartDates>, i: usize) -> String {
        dates.map_or_else(|| self.cats[i].clone(), |d| d.full(self.loc, i))
    }
    /// The height of the drawing: the chosen one, or what the tallest value card needs where
    /// its letters are largest. A drawing over 480 units wide keeps the shape of one that is 480,
    /// so that it is no flatter on a phone.
    fn tall(&self, w: f64) -> f64 {
        let chosen = chart_height(self.height) * (w / 480.0).max(1.0);
        if self.cats.len() > MAX_TIPS {
            return chosen;
        }
        let rows = (0..self.cats.len())
            .map(|i| {
                self.series
                    .iter()
                    .filter(|s| s.get(i).copied().flatten().is_some())
                    .count()
            })
            .max()
            .unwrap_or(0);
        let card = (rows + 1) as f64 * 16.0 + 10.0;
        chosen.max((card * scale(w, NARROW)).ceil())
    }
    /// The value cards of every category, to stand on top of the drawing, or `None` for too many.
    /// `strip` gives the x, y, width and height that answer for a category.
    fn tips(
        &self,
        dates: Option<&ChartDates>,
        room: (f64, f64),
        guide: bool,
        strip: impl Fn(usize) -> (f64, f64, f64, f64),
    ) -> Option<String> {
        if self.cats.len() > MAX_TIPS {
            return None;
        }
        let g = scale(room.0, NARROW);
        let mut o = String::new();
        for ci in 0..self.cats.len() {
            let name = match dates {
                Some(d) => d.full(self.loc, ci),
                None => clip(&self.cats[ci], 28),
            };
            let mut lines = vec![(None, fit(&name, room.0 / g - 18.0))];
            for (si, s) in self.series.iter().enumerate() {
                if let Some(v) = s.get(ci).copied().flatten() {
                    // The name is cut to what the value leaves, so that the value stays whole.
                    let max = room.0 / g - 30.0;
                    let v = self.fmt(v);
                    let left = max - width(&v) - glyph(' ') - 0.01;
                    let row = format!("{} {v}", fit(&clip(self.name(si), 20), left));
                    lines.push((Some(si), fit(row.trim(), max)));
                }
            }
            if lines.len() == 1 {
                continue;
            }
            let (x, y, w, h) = strip(ci);
            let mut hit = format!(
                "<rect class=\"vam-b-hit\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/>",
                n(x),
                n(y),
                n(w),
                n(h)
            );
            if guide {
                hit.push_str(&format!(
                    "<line class=\"vam-b-guide\" x1=\"{0}\" y1=\"{1}\" x2=\"{0}\" y2=\"{2}\"/>",
                    n(x + w / 2.0),
                    n(y),
                    n(y + h)
                ));
            }
            o.push_str(&hover(
                &hit,
                (x + w / 2.0, y + 6.0),
                room,
                (g, false),
                &lines,
            ));
            if o.len() > MAX_TIP_BYTES {
                return None;
            }
        }
        Some(o)
    }
}

/// The label of each category that has one, by its index: every `thin`th. A date says its year
/// at the first label and where it changes.
fn labels(c: &Chart<'_>, dates: Option<&ChartDates>, thin: usize, cut: usize) -> Vec<String> {
    let mut year = None;
    (0..c.cats.len())
        .map(|i| match dates {
            _ if i % thin != 0 => String::new(),
            None => clip(&c.cats[i], cut),
            Some(d) => {
                let new = year != Some(d.year(i));
                year = Some(d.year(i));
                d.short(c.loc, i, new && d.has_years())
            }
        })
        .collect()
}

/// The labels of the categories along the bottom of a plot from `x0` to `x1`.
fn along(c: &Chart<'_>, dates: Option<&ChartDates>, w: f64, x0: f64, x1: f64) -> Vec<Mark> {
    let count = c.cats.len().max(1);
    let cw = (x1 - x0) / count as f64;
    spread(
        w,
        count.div_ceil(8),
        |thin| labels(c, dates, thin, 10),
        |i, s| inside(w, x0 + (i as f64 + 0.5) * cw, s),
        |s| width(s) + 4.0,
        |i, s| says_year(c, dates, i, s),
    )
}

/// Where a label centred at `x` stands, so that the edge of the drawing does not cut it.
fn inside(w: f64, x: f64, s: &str) -> f64 {
    let half = (width(s) / 2.0 * scale(w, NARROW)).min(w / 2.0);
    x.clamp(half, w - half)
}

/// Whether the label of a date says the year, which a small box must not leave out.
fn says_year(c: &Chart<'_>, dates: Option<&ChartDates>, i: usize, s: &str) -> bool {
    dates.is_some_and(|d| d.has_years() && s != d.short(c.loc, i, false))
}

/// The numbers of the value axis beside the plot, at the height `sy` gives each.
fn up(w: f64, ticks: &[String], sy: impl Fn(usize) -> f64) -> Vec<Mark> {
    spread(
        w,
        1,
        |thin| {
            let kept = |(i, s): (usize, &String)| {
                if i % thin == 0 {
                    s.clone()
                } else {
                    String::new()
                }
            };
            ticks.iter().enumerate().map(kept).collect()
        },
        |i, _| sy(i),
        |_| 13.0,
        |_, _| false,
    )
}

/// The room around a plot with the categories along the bottom: left, top and bottom.
fn margins(w: f64, ticks: &[String]) -> (f64, f64, f64) {
    let g = scale(w, NARROW);
    let widest = ticks.iter().map(|s| width(s)).fold(0.0, f64::max);
    let below = under(w);
    (widest * g + 10.0, (7.0 * g).max(8.0), below + 13.0 * g)
}

/// How far under the plot the labels of the bottom axis start.
fn under(w: f64) -> f64 {
    (6.0 * scale(w, NARROW)).max(6.0)
}

pub(crate) fn bar(c: &Chart<'_>, stacked: bool, horizontal: bool) -> String {
    let w = units(c.share);
    let h = c.tall(w);
    let g = scale(w, NARROW);
    let count = c.cats.len().max(1);
    let k = c.series.len().max(1);
    // Value range: stacked sums or single values.
    let (mut lo, mut hi) = (0.0f64, 0.0f64);
    for i in 0..c.cats.len() {
        let (mut pos, mut neg) = (0.0, 0.0);
        for s in c.series {
            if let Some(v) = s.get(i).copied().flatten() {
                if stacked {
                    if v >= 0.0 {
                        pos += v
                    } else {
                        neg += v
                    }
                } else {
                    hi = hi.max(v);
                    lo = lo.min(v);
                }
            }
        }
        hi = hi.max(pos);
        lo = lo.min(neg);
    }
    let (tmin, tmax, ticks) = axis(lo, hi);
    let tick_labels: Vec<String> = ticks.iter().map(|t| compact(c.loc, *t)).collect();
    let dates = chart_dates(c.cats);
    let mut o = open(w, h, c.label);
    let (l, r, t, b) = if horizontal {
        let widest = labels(c, dates.as_ref(), 1, 18)
            .iter()
            .map(|s| width(s))
            .fold(0.0, f64::max);
        let last = tick_labels.last().map_or(0.0, |s| width(s));
        (
            (widest * g + 10.0).min(w * 0.4),
            (last / 2.0 * g).max(12.0),
            (7.0 * g).max(8.0),
            under(w) + 13.0 * g,
        )
    } else {
        let (l, t, b) = margins(w, &tick_labels);
        (l, 8.0, t, b)
    };
    let (x0, x1, y0, y1) = (l, w - r, t, h - b);
    if horizontal {
        let sx = |v: f64| x0 + (v - tmin) / (tmax - tmin) * (x1 - x0);
        for tk in &ticks {
            o.push_str(&format!(
                "<line class=\"vam-b-grid-line\" x1=\"{0}\" y1=\"{1}\" x2=\"{0}\" y2=\"{2}\"/>",
                n(sx(*tk)),
                n(y0),
                n(y1)
            ));
        }
        let below = spread(
            w,
            1,
            |thin| {
                let kept = |(i, s): (usize, &String)| {
                    if i % thin == 0 {
                        s.clone()
                    } else {
                        String::new()
                    }
                };
                tick_labels.iter().enumerate().map(kept).collect()
            },
            |i, s| inside(w, sx(ticks[i]), s),
            |s| width(s) + 4.0,
            |_, _| false,
        );
        for m in below {
            o.push_str(&text_at(m.at, y1 + under(w), "middle", "x", m.odd, &m.text));
        }
        let ch = (y1 - y0) / count as f64;
        let gh = ch * 0.7;
        let bh = if stacked { gh } else { gh / k as f64 };
        let tips = c.tips(dates.as_ref(), (w, h), false, |i| {
            (x0, y0 + i as f64 * ch, x1 - x0, ch)
        });
        let names = spread(
            w,
            count.div_ceil(8),
            |thin| labels(c, dates.as_ref(), thin, 18),
            |i, _| y0 + (i as f64 + 0.5) * ch,
            |_| 12.0,
            |i, s| says_year(c, dates.as_ref(), i, s),
        );
        for m in names {
            o.push_str(&text_at(
                x0 - 6.0,
                m.at,
                "end",
                "y",
                m.odd,
                &fit(&m.text, (x0 - 8.0) / g),
            ));
        }
        for ci in 0..c.cats.len() {
            let top = y0 + ci as f64 * ch + (ch - gh) / 2.0;
            let (mut pos, mut neg) = (0.0, 0.0);
            for (si, s) in c.series.iter().enumerate() {
                let Some(v) = s.get(ci).copied().flatten() else {
                    continue;
                };
                let (a, bb, yy) = if stacked {
                    let (from, to) = if v >= 0.0 {
                        pos += v;
                        (pos - v, pos)
                    } else {
                        neg += v;
                        (neg - v, neg)
                    };
                    (from, to, top)
                } else {
                    (0.0, v, top + si as f64 * bh)
                };
                let (xa, xb) = (sx(a), sx(bb));
                o.push_str(&format!(
                    "<rect class=\"vam-b-bar vam-b-s{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">{}</rect>",
                    si % 6,
                    n(xa.min(xb)),
                    n(yy),
                    n((xb - xa).abs()),
                    n(bh),
                    if tips.is_some() {
                        String::new()
                    } else {
                        tip(&c.full(dates.as_ref(), ci), c.name(si), &c.fmt(v))
                    }
                ));
            }
        }
        o.push_str(&format!(
            "<line class=\"vam-b-axisline\" x1=\"{0}\" y1=\"{1}\" x2=\"{0}\" y2=\"{2}\"/>",
            n(sx(0.0)),
            n(y0),
            n(y1)
        ));
        o.push_str(tips.as_deref().unwrap_or(""));
    } else {
        let sy = |v: f64| y1 - (v - tmin) / (tmax - tmin) * (y1 - y0);
        for tk in &ticks {
            o.push_str(&format!(
                "<line class=\"vam-b-grid-line\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
                n(x0),
                n(x1),
                n(sy(*tk))
            ));
        }
        for m in up(w, &tick_labels, |i| sy(ticks[i])) {
            o.push_str(&text_at(x0 - 6.0, m.at, "end", "y", m.odd, &m.text));
        }
        let cw = (x1 - x0) / count as f64;
        let gw = cw * 0.7;
        let bw = if stacked { gw } else { gw / k as f64 };
        let tips = c.tips(dates.as_ref(), (w, h), false, |i| {
            (x0 + i as f64 * cw, y0, cw, y1 - y0)
        });
        for m in along(c, dates.as_ref(), w, x0, x1) {
            o.push_str(&text_at(m.at, y1 + under(w), "middle", "x", m.odd, &m.text));
        }
        for ci in 0..c.cats.len() {
            let left = x0 + ci as f64 * cw + (cw - gw) / 2.0;
            let (mut pos, mut neg) = (0.0, 0.0);
            for (si, s) in c.series.iter().enumerate() {
                let Some(v) = s.get(ci).copied().flatten() else {
                    continue;
                };
                let (a, bb, xx) = if stacked {
                    let (from, to) = if v >= 0.0 {
                        pos += v;
                        (pos - v, pos)
                    } else {
                        neg += v;
                        (neg - v, neg)
                    };
                    (from, to, left)
                } else {
                    (0.0, v, left + si as f64 * bw)
                };
                let (ya, yb) = (sy(a), sy(bb));
                o.push_str(&format!(
                    "<rect class=\"vam-b-bar vam-b-s{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">{}</rect>",
                    si % 6,
                    n(xx),
                    n(ya.min(yb)),
                    n(bw),
                    n((yb - ya).abs()),
                    if tips.is_some() {
                        String::new()
                    } else {
                        tip(&c.full(dates.as_ref(), ci), c.name(si), &c.fmt(v))
                    }
                ));
            }
        }
        o.push_str(&format!(
            "<line class=\"vam-b-axisline\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
            n(x0),
            n(x1),
            n(sy(0.0))
        ));
        o.push_str(tips.as_deref().unwrap_or(""));
    }
    o.push_str("</svg>");
    o
}

pub(crate) fn line(c: &Chart<'_>, area: bool) -> String {
    let w = units(c.share);
    let h = c.tall(w);
    let count = c.cats.len().max(1);
    let (mut lo, mut hi) = (0.0f64, 0.0f64);
    for s in c.series {
        for v in s.iter().flatten() {
            hi = hi.max(*v);
            lo = lo.min(*v);
        }
    }
    let (tmin, tmax, ticks) = axis(lo, hi);
    let tick_labels: Vec<String> = ticks.iter().map(|t| compact(c.loc, *t)).collect();
    let (x0, y0, below) = margins(w, &tick_labels);
    let (x1, y1) = (w - 8.0, h - below);
    let sy = |v: f64| y1 - (v - tmin) / (tmax - tmin) * (y1 - y0);
    let cw = (x1 - x0) / count as f64;
    let px = |i: usize| x0 + (i as f64 + 0.5) * cw;
    let mut o = open(w, h, c.label);
    for tk in &ticks {
        o.push_str(&format!(
            "<line class=\"vam-b-grid-line\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
            n(x0),
            n(x1),
            n(sy(*tk))
        ));
    }
    for m in up(w, &tick_labels, |i| sy(ticks[i])) {
        o.push_str(&text_at(x0 - 6.0, m.at, "end", "y", m.odd, &m.text));
    }
    let dates = chart_dates(c.cats);
    for m in along(c, dates.as_ref(), w, x0, x1) {
        o.push_str(&text_at(m.at, y1 + under(w), "middle", "x", m.odd, &m.text));
    }
    let tips = c.tips(dates.as_ref(), (w, h), true, |i| {
        (x0 + i as f64 * cw, y0, cw, y1 - y0)
    });
    let title = |i: usize, si: usize, v: f64| match tips {
        Some(_) => String::new(),
        None => tip(&c.full(dates.as_ref(), i), c.name(si), &c.fmt(v)),
    };
    let base = sy(0.0f64.max(tmin).min(tmax)); // never panics, even on a NaN axis
    for (si, s) in c.series.iter().enumerate() {
        // Contiguous runs of present values.
        let mut runs: Vec<Vec<(usize, f64)>> = Vec::new();
        let mut cur: Vec<(usize, f64)> = Vec::new();
        for (i, v) in s.iter().enumerate().take(count) {
            match v {
                Some(v) => cur.push((i, *v)),
                None => {
                    if !cur.is_empty() {
                        runs.push(std::mem::take(&mut cur));
                    }
                }
            }
        }
        if !cur.is_empty() {
            runs.push(cur);
        }
        for run in &runs {
            let pts: Vec<String> = run
                .iter()
                .enumerate()
                .map(|(j, (i, v))| {
                    format!(
                        "{}{} {}",
                        if j == 0 { "M" } else { "L" },
                        n(px(*i)),
                        n(sy(*v))
                    )
                })
                .collect();
            if area && run.len() > 1 {
                o.push_str(&format!(
                    "<path class=\"vam-b-area vam-b-s{}\" d=\"{} L{} {} L{} {} Z\"/>",
                    si % 6,
                    pts.join(" "),
                    n(px(run[run.len() - 1].0)),
                    n(base),
                    n(px(run[0].0)),
                    n(base)
                ));
            }
            if run.len() > 1 {
                o.push_str(&format!(
                    "<path class=\"vam-b-line vam-b-s{}\" d=\"{}\"/>",
                    si % 6,
                    pts.join(" ")
                ));
            }
        }
        if count <= 40 {
            for (i, v) in s.iter().enumerate().take(count) {
                if let Some(v) = v {
                    o.push_str(&format!(
                        "<circle class=\"vam-b-dot vam-b-s{}\" cx=\"{}\" cy=\"{}\" r=\"3\">{}</circle>",
                        si % 6,
                        n(px(i)),
                        n(sy(*v)),
                        title(i, si, *v)
                    ));
                }
            }
        } else {
            // A single present point still shows.
            for run in runs.iter().filter(|r| r.len() == 1) {
                let (i, v) = run[0];
                o.push_str(&format!(
                    "<circle class=\"vam-b-dot vam-b-s{}\" cx=\"{}\" cy=\"{}\" r=\"3\">{}</circle>",
                    si % 6,
                    n(px(i)),
                    n(sy(v)),
                    title(i, si, v)
                ));
            }
        }
    }
    o.push_str(&format!(
        "<line class=\"vam-b-axisline\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
        n(x0),
        n(x1),
        n(base)
    ));
    o.push_str(tips.as_deref().unwrap_or(""));
    o.push_str("</svg>");
    o
}

/// A pie or donut: one circle per slice, drawn with a dash of the circumference. Slices that are
/// not positive are skipped. Returns `None` when nothing is positive.
pub(crate) fn pie(
    loc: &Locale,
    labels: &[String],
    values: &[f64],
    donut: bool,
    height: &str,
    label: &str,
) -> Option<String> {
    let total: f64 = values.iter().filter(|v| **v > 0.0).sum();
    if total <= 0.0 {
        return None;
    }
    let size = chart_height(height);
    let c = size / 2.0;
    let outer = c * 0.92;
    let (rr, sw) = if donut {
        (outer * 0.775, outer * 0.45)
    } else {
        (outer / 2.0, outer)
    };
    let circ = 2.0 * std::f64::consts::PI * rr;
    let mut o = format!(
        "<svg class=\"vam-b-pie\" viewBox=\"0 0 {0} {0}\" role=\"img\" aria-label=\"{1}\">",
        n(size),
        esc(label)
    );
    // The cards of the slices. A wedge on top takes the mouse, because a dashed line is not hit the
    // same way in every browser; it also lights the slice up. The n-th of them is the n-th legend
    // entry, which the style uses.
    let tips = pie_tips(loc, labels, values, total, donut, size);
    let mut start = 0.0;
    for (i, v) in values.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        let len = v / total * circ;
        let extra = if i >= 6 {
            " stroke-opacity=\"0.6\""
        } else {
            ""
        };
        o.push_str(&format!(
            "<circle class=\"vam-b-slice vam-b-s{}\" cx=\"{}\" cy=\"{}\" r=\"{}\" stroke-width=\"{}\" stroke-dasharray=\"{} {}\" stroke-dashoffset=\"{}\" transform=\"rotate(-90 {} {})\"{extra}>{}</circle>",
            i % 6,
            n(c),
            n(c),
            n(rr),
            n(sw),
            n(len),
            n(circ - len),
            n(-start),
            n(c),
            n(c),
            if tips.is_some() {
                String::new()
            } else {
                tip(labels.get(i).map(String::as_str).unwrap_or(""), "", &share(loc, *v, total))
            }
        ));
        start += len;
    }
    o.push_str(tips.as_deref().unwrap_or(""));
    o.push_str("</svg>");
    Some(o)
}

/// `3 (75%)`
fn share(loc: &Locale, v: f64, total: f64) -> String {
    format!(
        "{} ({})",
        super::format::number(loc, v, None),
        super::format::percent(loc, v / total, None)
    )
}

/// The part of a pie from `from` to `to` (turns, clockwise from the top), between two radii.
fn wedge(c: f64, outer: f64, inner: f64, from: f64, to: f64) -> String {
    // A whole circle is two halves: an arc can't end where it starts.
    if to - from > 0.999 {
        let half = from + (to - from) / 2.0;
        return wedge(c, outer, inner, from, half) + &wedge(c, outer, inner, half, to);
    }
    let point = |r: f64, part: f64| {
        let a = (part - 0.25) * std::f64::consts::TAU;
        format!("{} {}", n(c + r * a.cos()), n(c + r * a.sin()))
    };
    let large = u8::from(to - from > 0.5);
    let start = point(outer, from);
    let arc = format!("A{0} {0} 0 {large} 1 {1}", n(outer), point(outer, to));
    if inner > 0.0 {
        format!(
            "M{start}{arc}L{}A{2} {2} 0 {large} 0 {}Z",
            point(inner, to),
            point(inner, from),
            n(inner)
        )
    } else {
        format!("M{0} {0}L{start}{arc}Z", n(c))
    }
}

fn pie_tips(
    loc: &Locale,
    labels: &[String],
    values: &[f64],
    total: f64,
    donut: bool,
    size: f64,
) -> Option<String> {
    if values.iter().filter(|v| **v > 0.0).count() > MAX_TIPS {
        return None;
    }
    let c = size / 2.0;
    let outer = c * 0.92;
    // The pie is at most 260 px wide, so this makes its letters 12 px there.
    let g = scale(size, 0.046);
    let inner = if donut { outer * 0.55 } else { 0.0 };
    let mut o = String::new();
    let mut from = 0.0;
    for (i, v) in values.iter().enumerate().filter(|(_, v)| **v > 0.0) {
        let to = from + v / total;
        let faint = if i >= 6 { " fill-opacity=\"0.6\"" } else { "" };
        let hit = format!(
            "<path class=\"vam-b-wedge vam-b-s{}\" d=\"{}\"{faint}/>",
            i % 6,
            wedge(c, outer, inner, from, to)
        );
        let name = clip(labels.get(i).map(String::as_str).unwrap_or(""), 28);
        let mut lines: Vec<Line> = wrap(&name, size / g - 18.0)
            .into_iter()
            .map(|row| (None, row))
            .collect();
        lines.push((Some(i), fit(&share(loc, *v, total), size / g - 30.0)));
        // In the middle of the drawing, and on the side that the slice is not on.
        let lower = (((from + to) / 2.0 - 0.25) * std::f64::consts::TAU).sin() > 0.0;
        let wide = lines
            .iter()
            .map(|l| left(l) + width(&l.1) + 9.0)
            .fold(0.0, f64::max);
        let y = if lower { 2.0 } else { size };
        let at = ((size - wide * g) / 2.0 - 10.0, y);
        o.push_str(&hover(&hit, at, (size, size - 2.0), (g, true), &lines));
        if o.len() > MAX_TIP_BYTES {
            return None;
        }
        from = to;
    }
    Some(o)
}
