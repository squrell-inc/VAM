//! PPTX: slides in presentation order with title, body text, tables and speaker notes (RA-R3).

use super::xml::El;
use super::{core_title, md_table, tidy, Zip};
use crate::error::DocError;
use crate::model::{unit_chunk, Doc, Heading, Kind, Meta};
use crate::MAX_PAGES;

const SLIDE_REL: &str = "/slide";
const NOTES_REL: &str = "/notesSlide";

pub(super) fn parse(bytes: &[u8]) -> Result<Doc, DocError> {
    let mut z = Zip::open(bytes)?;
    let pres = z.xml("ppt/presentation.xml")?.ok_or_else(|| {
        DocError::UnsupportedType(
            "the file is a zip without a PowerPoint presentation part".to_string(),
        )
    })?;
    let rels = z.rels("ppt/presentation.xml")?;
    let mut ids = Vec::new();
    pres.find_all("sldId", &mut ids);
    let slides: Vec<String> = ids
        .iter()
        .filter_map(|s| s.prefixed_attr("id"))
        .filter_map(|rid| {
            rels.iter()
                .find(|(id, ty, _)| id == rid && ty.ends_with(SLIDE_REL))
                .map(|(_, _, t)| t.clone())
        })
        .collect();
    if slides.len() as u64 > MAX_PAGES as u64 {
        return Err(DocError::TooLarge(format!(
            "the deck has {} slides",
            slides.len()
        )));
    }
    let mut units = Vec::new();
    let mut headings = Vec::new();
    for (i, part) in slides.iter().enumerate() {
        let n = i as u32 + 1;
        let Some(slide) = z.xml(part)? else {
            units.push(unit_chunk(Kind::Pptx, n, ""));
            continue;
        };
        let (title, body) = shapes(&slide);
        let mut md = Vec::new();
        if let Some(t) = &title {
            headings.push(Heading {
                title: t.clone(),
                unit: n,
            });
            md.push(format!("### {t}"));
        }
        md.extend(body);
        let notes_part = z
            .rels(part)?
            .into_iter()
            .find(|(_, ty, _)| ty.ends_with(NOTES_REL))
            .map(|(_, _, t)| t);
        if let Some(np) = notes_part {
            if let Some(notes) = z.xml(&np)? {
                let text = notes_text(&notes);
                if !text.is_empty() {
                    md.push(format!("Notes: {text}"));
                }
            }
        }
        units.push(unit_chunk(Kind::Pptx, n, &md.join("\n\n")));
    }
    Ok(Doc {
        meta: Meta {
            kind: Kind::Pptx,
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

fn placeholder(sp: &El) -> Option<&str> {
    sp.child("nvSpPr")
        .and_then(|n| n.child("nvPr"))
        .and_then(|n| n.child("ph"))
        .map(|ph| ph.attr("type").unwrap_or("body"))
}

fn text_lines(tx: &El) -> Vec<String> {
    tx.children()
        .filter(|p| p.name == "p")
        .map(|p| {
            let mut s = String::new();
            for r in p.children() {
                match r.name.as_str() {
                    "r" | "fld" => {
                        if let Some(t) = r.child("t") {
                            s.push_str(&t.text());
                        }
                    }
                    "br" => s.push(' '),
                    _ => {}
                }
            }
            tidy(&s)
        })
        .filter(|l| !l.is_empty())
        .collect()
}

fn table(tbl: &El) -> Vec<Vec<String>> {
    tbl.children()
        .filter(|r| r.name == "tr")
        .map(|tr| {
            tr.children()
                .filter(|c| c.name == "tc")
                .map(|tc| {
                    tc.child("txBody")
                        .map(|t| text_lines(t).join(" "))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect()
}

fn walk(tree: &El, title: &mut Option<String>, body: &mut Vec<String>, depth: usize) {
    if depth > 16 {
        return;
    }
    for c in tree.children() {
        match c.name.as_str() {
            "sp" => {
                let ph = placeholder(c);
                if matches!(ph, Some("sldNum" | "dt" | "ftr" | "hdr")) {
                    continue;
                }
                let lines = c.child("txBody").map(text_lines).unwrap_or_default();
                if lines.is_empty() {
                    continue;
                }
                if matches!(ph, Some("title" | "ctrTitle")) && title.is_none() {
                    *title = Some(lines.join(" "));
                } else {
                    body.push(lines.join("\n"));
                }
            }
            "graphicFrame" => {
                if let Some(t) = c.find("tbl") {
                    let rows = table(t);
                    if !rows.is_empty() {
                        body.push(md_table(&rows));
                    }
                }
            }
            "grpSp" => walk(c, title, body, depth + 1),
            _ => {}
        }
    }
}

fn shapes(slide: &El) -> (Option<String>, Vec<String>) {
    let mut title = None;
    let mut body = Vec::new();
    if let Some(tree) = slide.find("spTree") {
        walk(tree, &mut title, &mut body, 0);
    }
    (title, body)
}

fn notes_text(notes: &El) -> String {
    let mut out = Vec::new();
    if let Some(tree) = notes.find("spTree") {
        for sp in tree.children().filter(|c| c.name == "sp") {
            if placeholder(sp) == Some("body") {
                if let Some(tx) = sp.child("txBody") {
                    out.extend(text_lines(tx));
                }
            }
        }
    }
    out.join(" ")
}
