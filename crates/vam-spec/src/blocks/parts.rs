//! The HTML parts of an app as its pages hold them (full-apps FA-R316, FA-R320): each read once,
//! with what its forms and buttons send.

use vam_page::Press;

use super::fill::{Filler, Mode};
use super::issue::Issue;
use crate::app_files::{Body, OwnBlock};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HtmlPart {
    pub name: String,
    pub params: Vec<String>,
    pub file: String,
    pub filler: Filler,
    pub presses: Vec<Press>,
}

/// The HTML parts of one app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parts {
    /// What a part that can't be filled does: a fault of the drawing, or an empty place.
    pub mode: Mode,
    list: Vec<HtmlPart>,
    /// Parts that could not be read. Their uses have no fault of their own.
    broken: Vec<String>,
}

impl Parts {
    /// Reads the HTML parts among `blocks`, with what is wrong in them.
    pub(crate) fn read(blocks: &[&OwnBlock]) -> (Parts, Vec<Issue>) {
        let mut parts = Parts::default();
        let mut issues = Vec::new();
        for block in blocks {
            let Body::Html(text) = &block.body else {
                continue;
            };
            match Filler::new(&block.file, &block.params, text) {
                Ok(filler) => {
                    issues.extend(filler.warnings.iter().cloned());
                    // The same text has just passed the page check.
                    let presses = vam_page::part_presses(&filler.html).unwrap_or_default();
                    parts.list.push(HtmlPart {
                        name: block.name.clone(),
                        params: block.params.clone(),
                        file: block.file.clone(),
                        filler,
                        presses,
                    });
                }
                Err(wrong) => {
                    parts.broken.push(block.name.clone());
                    issues.extend(wrong);
                }
            }
        }
        (parts, issues)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&HtmlPart> {
        self.list.iter().find(|p| p.name == name)
    }

    pub(crate) fn is_broken(&self, name: &str) -> bool {
        self.broken.iter().any(|b| b == name)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}
