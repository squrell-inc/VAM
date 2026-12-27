//! Server-drawn charts as inline SVG (BK-R20, BK-R93): no script, no `href`, fills from `--vam-*`
//! variables through the host CSS classes (`vam-b-s0`..`vam-b-s5`). Axis labels are thinned.

use super::format::{compact, Locale};
use super::template::esc;

/// The SVG elements the charts use (the template allowlist test reads this).
#[cfg(test)]
pub(crate) const SVG_TAGS: &[&str] = &[
    "svg", "g", "line", "rect", "path", "circle", "text", "title",
];

/// Most points one chart draws; the rest are dropped and noted (BK-R93).
pub(crate) const MAX_POINTS: usize = 200;

const W: f64 = 480.0;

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

fn open(h: f64, label: &str) -> String {
    format!(
        "<svg viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{}\" preserveAspectRatio=\"xMidYMid meet\">",
        n(W),
        n(h),
        esc(label)
    )
}

fn text_at(x: f64, y: f64, anchor: &str, s: &str) -> String {
    format!(
        "<text class=\"vam-b-axis\" x=\"{}\" y=\"{}\" text-anchor=\"{anchor}\">{}</text>",
        n(x),
        n(y),
        esc(s)
    )
}

fn tip(cat: &str, name: &str, v: &str) -> String {
    let who = if name.is_empty() {
        String::new()
    } else {
        format!(" ({name})")
    };
    format!("<title>{}{}: {}</title>", esc(cat), esc(&who), esc(v))
}

/// One series: a value per category (`None` draws nothing).
pub(crate) struct Chart<'a> {
    pub loc: &'a Locale,
    pub cats: &'a [String],
    pub series: &'a [Vec<Option<f64>>],
    pub names: &'a [String],
    pub height: &'a str,
    pub label: &'a str,
}

impl Chart<'_> {
    fn name(&self, i: usize) -> &str {
        self.names.get(i).map(String::as_str).unwrap_or("")
    }
    fn fmt(&self, v: f64) -> String {
        super::format::number(self.loc, v, None)
    }
}

pub(crate) fn bar(c: &Chart<'_>, stacked: bool, horizontal: bool) -> String {
    let h = chart_height(c.height);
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
    let max_tick = tick_labels
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(1) as f64;
    let max_cat = c
        .cats
        .iter()
        .map(|s| s.chars().count().min(18))
        .max()
        .unwrap_or(1) as f64;
    let mut o = open(h, c.label);
    let (l, r, t, b) = if horizontal {
        ((8.0 + max_cat * 6.2).min(130.0), 12.0, 8.0, 22.0)
    } else {
        (10.0 + max_tick * 6.2, 8.0, 8.0, 24.0)
    };
    let (x0, x1, y0, y1) = (l, W - r, t, h - b);
    let max_labels = 8usize;
    let thin = count.div_ceil(max_labels).max(1);
    if horizontal {
        let sx = |v: f64| x0 + (v - tmin) / (tmax - tmin) * (x1 - x0);
        for (i, tk) in ticks.iter().enumerate() {
            o.push_str(&format!(
                "<line class=\"vam-b-grid-line\" x1=\"{0}\" y1=\"{1}\" x2=\"{0}\" y2=\"{2}\"/>",
                n(sx(*tk)),
                n(y0),
                n(y1)
            ));
            o.push_str(&text_at(sx(*tk), y1 + 14.0, "middle", &tick_labels[i]));
        }
        let ch = (y1 - y0) / count as f64;
        let gh = ch * 0.7;
        let bh = if stacked { gh } else { gh / k as f64 };
        for (ci, cat) in c.cats.iter().enumerate() {
            let top = y0 + ci as f64 * ch + (ch - gh) / 2.0;
            if ci % thin == 0 {
                o.push_str(&text_at(
                    x0 - 6.0,
                    y0 + ci as f64 * ch + ch / 2.0 + 4.0,
                    "end",
                    &clip(cat, 18),
                ));
            }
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
                    tip(cat, c.name(si), &c.fmt(v))
                ));
            }
        }
        o.push_str(&format!(
            "<line class=\"vam-b-axisline\" x1=\"{0}\" y1=\"{1}\" x2=\"{0}\" y2=\"{2}\"/>",
            n(sx(0.0)),
            n(y0),
            n(y1)
        ));
    } else {
        let sy = |v: f64| y1 - (v - tmin) / (tmax - tmin) * (y1 - y0);
        for (i, tk) in ticks.iter().enumerate() {
            o.push_str(&format!(
                "<line class=\"vam-b-grid-line\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
                n(x0),
                n(x1),
                n(sy(*tk))
            ));
            o.push_str(&text_at(x0 - 6.0, sy(*tk) + 4.0, "end", &tick_labels[i]));
        }
        let cw = (x1 - x0) / count as f64;
        let gw = cw * 0.7;
        let bw = if stacked { gw } else { gw / k as f64 };
        for (ci, cat) in c.cats.iter().enumerate() {
            let left = x0 + ci as f64 * cw + (cw - gw) / 2.0;
            if ci % thin == 0 {
                o.push_str(&text_at(
                    x0 + ci as f64 * cw + cw / 2.0,
                    y1 + 16.0,
                    "middle",
                    &clip(cat, 10),
                ));
            }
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
                    tip(cat, c.name(si), &c.fmt(v))
                ));
            }
        }
        o.push_str(&format!(
            "<line class=\"vam-b-axisline\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
            n(x0),
            n(x1),
            n(sy(0.0))
        ));
    }
    o.push_str("</svg>");
    o
}

pub(crate) fn line(c: &Chart<'_>, area: bool) -> String {
    let h = chart_height(c.height);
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
    let max_tick = tick_labels
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(1) as f64;
    let (x0, x1, y0, y1) = (10.0 + max_tick * 6.2, W - 8.0, 8.0, h - 24.0);
    let sy = |v: f64| y1 - (v - tmin) / (tmax - tmin) * (y1 - y0);
    let cw = (x1 - x0) / count as f64;
    let px = |i: usize| x0 + (i as f64 + 0.5) * cw;
    let mut o = open(h, c.label);
    for (i, tk) in ticks.iter().enumerate() {
        o.push_str(&format!(
            "<line class=\"vam-b-grid-line\" x1=\"{}\" y1=\"{2}\" x2=\"{}\" y2=\"{2}\"/>",
            n(x0),
            n(x1),
            n(sy(*tk))
        ));
        o.push_str(&text_at(x0 - 6.0, sy(*tk) + 4.0, "end", &tick_labels[i]));
    }
    let thin = count.div_ceil(8).max(1);
    for (ci, cat) in c.cats.iter().enumerate() {
        if ci % thin == 0 {
            o.push_str(&text_at(px(ci), y1 + 16.0, "middle", &clip(cat, 10)));
        }
    }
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
                        tip(&c.cats[i], c.name(si), &c.fmt(*v))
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
                    tip(&c.cats[i], c.name(si), &c.fmt(v))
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
            tip(labels.get(i).map(String::as_str).unwrap_or(""), "", &format!("{} ({})", super::format::number(loc, *v, None), super::format::percent(loc, v / total, None)))
        ));
        start += len;
    }
    o.push_str("</svg>");
    Some(o)
}
