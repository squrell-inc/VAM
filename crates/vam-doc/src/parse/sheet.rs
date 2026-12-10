//! XLSX, XLS and ODS through calamine: each sheet's used range and cells (RA-R4).

use std::io::Cursor;

use calamine::{open_workbook_auto_from_rs, Data, Reader};

use super::{tidy, Zip};
use crate::error::DocError;
use crate::model::{CellRange, Doc, Kind, Meta, SheetMeta};

/// Most cells read from one workbook, so a huge sheet stops with `too_large`, not an OOM.
const MAX_CELLS: usize = 5_000_000;

pub(super) fn parse(bytes: &[u8], kind: Kind) -> Result<Doc, DocError> {
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("password")
            || msg.to_ascii_lowercase().contains("encrypt")
        {
            DocError::Encrypted
        } else {
            DocError::ParseFailed(format!("the workbook could not be opened ({msg})"))
        }
    })?;
    let mut sheets = Vec::new();
    let mut all_rows = Vec::new();
    let mut cells = 0usize;
    for name in wb.sheet_names() {
        let range = wb.worksheet_range(&name).map_err(|e| {
            DocError::ParseFailed(format!("sheet \"{name}\" could not be read ({e})"))
        })?;
        let (h, w) = range.get_size();
        cells = cells.saturating_add(h.saturating_mul(w));
        if cells > MAX_CELLS {
            return Err(DocError::TooLarge(format!(
                "the workbook has more than {MAX_CELLS} cells"
            )));
        }
        let rows: Vec<Vec<String>> = range
            .rows()
            .map(|r| r.iter().map(cell_text).collect())
            .collect();
        let used = match (range.start(), range.end()) {
            (Some((r0, c0)), Some((r1, c1))) if !rows.is_empty() => Some(CellRange {
                first_row: r0 + 1,
                first_col: c0 + 1,
                last_row: r1 + 1,
                last_col: c1 + 1,
            }),
            _ => None,
        };
        let header = if used.is_some() {
            rows.first().cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        sheets.push(SheetMeta {
            name,
            range: used,
            header,
        });
        all_rows.push(if used.is_some() { rows } else { Vec::new() });
    }
    let title = match kind {
        Kind::Xlsx => Zip::open(bytes)
            .ok()
            .and_then(|mut z| super::core_title(&mut z, "docProps/core.xml")),
        Kind::Ods => Zip::open(bytes)
            .ok()
            .and_then(|mut z| super::core_title(&mut z, "meta.xml")),
        _ => None,
    };
    Ok(Doc {
        meta: Meta {
            kind,
            bytes: bytes.len() as u64,
            title,
            units: sheets.len() as u32,
            headings: Vec::new(),
            no_text: Vec::new(),
            sheets,
        },
        units: Vec::new(),
        sheets: all_rows,
    })
}

fn cell_text(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => tidy(s),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::Error(e) => format!("#{e:?}"),
    }
}
