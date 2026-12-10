//! DOCX: paragraphs, headings, lists and tables as Markdown, in parts of about 1,500 words cut
//! at the nearest heading before that size (RA-R3).

use std::collections::HashMap;

use super::xml::El;
use super::{core_title, md_table, tidy, Zip};
use crate::error::DocError;
use crate::model::{unit_chunk, Doc, Heading, Kind, Meta};

/// Target part size in words.
pub(crate) const PART_WORDS: usize = 1_500;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Block {
    Heading(u32, String),
    Para(String),
    Item(String),
    Table(Vec<Vec<String>>),
}

impl Block {
    fn words(&self) -> usize {
        match self {
            Block::Heading(_, t) | Block::Para(t) | Block::Item(t) => t.split_whitespace().count(),
            Block::Table(rows) => rows
                .iter()
                .flatten()
                .map(|c| c.split_whitespace().count())
                .sum(),
        }
    }

    fn markdown(&self) -> String {
        match self {
            Block::Heading(level, t) => format!("{} {t}", "#".repeat((*level as usize + 2).min(6))),
            Block::Para(t) => t.clone(),
            Block::Item(t) => format!("- {t}"),
            Block::Table(rows) => md_table(rows),
        }
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Doc, DocError> {
    let mut z = Zip::open(bytes)?;
    let body_xml = z.xml("word/document.xml")?.ok_or_else(|| {
        DocError::UnsupportedType("the file is a zip without a Word document part".to_string())
    })?;
    let styles = match z.xml("word/styles.xml")? {
        Some(s) => heading_styles(&s),
        None => HashMap::new(),
    };
    let mut blocks = Vec::new();
    if let Some(body) = body_xml.find("body") {
        collect(body, &styles, &mut blocks);
    }
    let parts = split_parts(&blocks, PART_WORDS);
    let mut units = Vec::new();
    let mut headings = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let n = i as u32 + 1;
        let mut md = Vec::new();
        for b in part {
            if let Block::Heading(_, t) = b {
                headings.push(Heading {
                    title: t.clone(),
                    unit: n,
                });
            }
            md.push(b.markdown());
        }
        units.push(unit_chunk(Kind::Docx, n, &md.join("\n\n")));
    }
    Ok(Doc {
        meta: Meta {
            kind: Kind::Docx,
            bytes: bytes.len() as u64,
            title: core_title(&mut z, "docProps/core.xml"),
            units: units.len() as u32,
            headings,
            no_text: Vec::new(),
            sheets: Vec::new(),
        },
        units,
        sheets: Vec::new(),
    })
}

/// Style id to heading level, from the style names (`heading 1`, `Title`).
fn heading_styles(styles: &El) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    let mut all = Vec::new();
    styles.find_all("style", &mut all);
    for s in all {
        let (Some(id), Some(name)) = (
            s.attr("styleId"),
            s.child("name").and_then(|n| n.attr("val")),
        ) else {
            continue;
        };
        if let Some(level) = level_of(name).or_else(|| level_of(id)) {
            map.insert(id.to_string(), level);
        }
    }
    map
}

fn level_of(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase().replace(' ', "");
    if n == "title" {
        return Some(1);
    }
    n.strip_prefix("heading")
        .and_then(|d| d.parse::<u32>().ok())
        .filter(|l| (1..=9).contains(l))
}

fn para_text(p: &El) -> String {
    let mut s = String::new();
    walk_runs(p, &mut s);
    tidy(&s)
}

fn walk_runs(e: &El, s: &mut String) {
    for c in e.children() {
        match c.name.as_str() {
            "t" => s.push_str(&c.text()),
            "tab" => s.push(' '),
            "br" | "cr" => s.push(' '),
            "delText" | "instrText" | "pPr" | "rPr" => {}
            _ => walk_runs(c, s),
        }
    }
}

fn collect(e: &El, styles: &HashMap<String, u32>, out: &mut Vec<Block>) {
    for c in e.children() {
        match c.name.as_str() {
            "p" => {
                let text = para_text(c);
                if text.is_empty() {
                    continue;
                }
                let ppr = c.child("pPr");
                let style = ppr
                    .and_then(|p| p.child("pStyle"))
                    .and_then(|s| s.attr("val"))
                    .unwrap_or_default();
                let outline = ppr
                    .and_then(|p| p.child("outlineLvl"))
                    .and_then(|o| o.attr("val"))
                    .and_then(|v| v.parse::<u32>().ok())
                    .map(|v| v + 1);
                let level = styles
                    .get(style)
                    .copied()
                    .or_else(|| level_of(style))
                    .or(outline);
                if let Some(l) = level {
                    out.push(Block::Heading(l, text));
                } else if ppr.and_then(|p| p.child("numPr")).is_some() {
                    out.push(Block::Item(text));
                } else {
                    out.push(Block::Para(text));
                }
            }
            "tbl" => {
                let mut rows = Vec::new();
                for tr in c.children().filter(|r| r.name == "tr") {
                    let cells: Vec<String> = tr
                        .children()
                        .filter(|tc| tc.name == "tc")
                        .map(|tc| {
                            let mut ps = Vec::new();
                            tc.find_all("p", &mut ps);
                            ps.iter()
                                .map(|p| para_text(p))
                                .filter(|t| !t.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect();
                    rows.push(cells);
                }
                if !rows.is_empty() {
                    out.push(Block::Table(rows));
                }
            }
            "sdt" | "sdtContent" | "customXml" | "smartTag" | "ins" => collect(c, styles, out),
            _ => {}
        }
    }
}

/// Split blocks into parts of about `target` words. When a part would pass the target, it is
/// cut at its last heading (if that heading is not its first block), else before this block.
pub(crate) fn split_parts(blocks: &[Block], target: usize) -> Vec<Vec<Block>> {
    let mut parts: Vec<Vec<Block>> = Vec::new();
    let mut cur: Vec<Block> = Vec::new();
    let mut words = 0usize;
    for b in blocks {
        let w = b.words();
        if !cur.is_empty() && words + w > target {
            let cut = cur
                .iter()
                .rposition(|x| matches!(x, Block::Heading(..)))
                .filter(|&i| i > 0);
            match cut {
                Some(i) => {
                    let rest = cur.split_off(i);
                    parts.push(std::mem::take(&mut cur));
                    cur = rest;
                }
                None => parts.push(std::mem::take(&mut cur)),
            }
            words = cur.iter().map(Block::words).sum();
        }
        cur.push(b.clone());
        words += w;
    }
    if !cur.is_empty() || parts.is_empty() {
        parts.push(cur);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(n: usize) -> Block {
        Block::Para(vec!["w"; n].join(" "))
    }

    #[test]
    fn parts_cut_at_the_nearest_heading_before_the_size() {
        let blocks = vec![
            Block::Heading(1, "One".into()),
            para(900),
            Block::Heading(1, "Two".into()),
            para(400),
            para(400),
        ];
        let parts = split_parts(&blocks, 1_500);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].len(), 2);
        assert_eq!(parts[1][0], Block::Heading(1, "Two".into()));
        assert_eq!(parts[1].len(), 3);
    }

    #[test]
    fn parts_without_headings_cut_before_the_block() {
        let blocks = vec![para(1_000), para(1_000), para(10)];
        let parts = split_parts(&blocks, 1_500);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].len(), 2);
    }
}
