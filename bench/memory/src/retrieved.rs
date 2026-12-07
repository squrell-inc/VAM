//! `retrieved.jsonl` (MBM-R11, MBM-R12): what a system retrieved per question, the same shape for
//! `vam-keyword` and the mem0 runner.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// One retrieved memory item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub date: String,
    pub text: String,
}

/// One line of `retrieved.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retrieved {
    pub question_id: String,
    pub system: String,
    pub items: Vec<Item>,
    pub context_bytes: u64,
    pub latency_ms: u64,
}

/// Bytes of item text, the `context_bytes` of a line.
pub fn context_bytes(items: &[Item]) -> u64 {
    items.iter().map(|i| i.text.len() as u64).sum()
}

/// Parses a `retrieved.jsonl` text. A bad line is named by number, never quoted.
pub fn parse(text: &str) -> Result<Vec<Retrieved>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let r: Retrieved = serde_json::from_str(line)
            .map_err(|e| format!("retrieved line {}: {}", i + 1, e.classify_str()))?;
        out.push(r);
    }
    Ok(out)
}

trait Classify {
    fn classify_str(&self) -> &'static str;
}

impl Classify for serde_json::Error {
    fn classify_str(&self) -> &'static str {
        match self.classify() {
            serde_json::error::Category::Io => "io error",
            serde_json::error::Category::Syntax => "not JSON",
            serde_json::error::Category::Data => "wrong shape",
            serde_json::error::Category::Eof => "cut short",
        }
    }
}

pub fn read(path: &Path) -> Result<Vec<Retrieved>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mem0_fixture_file_parses() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/retrieved-mem0.jsonl");
        let rows = read(&path).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].system, "mem0-oss@0.0.0");
        assert_eq!(rows[0].items[0].date, "2023-05-08");
        assert_eq!(rows[0].context_bytes, context_bytes(&rows[0].items));
        assert!(rows[1].items.is_empty());
        assert!(parse("{\"nope\":1}\n").unwrap_err().contains("line 1"));
    }

    #[test]
    fn the_mem0_runner_is_valid_python_and_pins_one_version() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("mem0");
        let reqs = std::fs::read_to_string(dir.join("requirements.txt")).unwrap();
        let pins: Vec<&str> = reqs.lines().filter(|l| l.starts_with("mem0ai==")).collect();
        assert_eq!(pins.len(), 1);
        // Syntax only (no import, no file written, no network). Skipped where python3 is absent.
        let src = dir.join("run.py");
        let ok = std::process::Command::new("python3")
            .args([
                "-I",
                "-c",
                "import ast,sys; ast.parse(open(sys.argv[1]).read())",
            ])
            .arg(&src)
            .output();
        if let Ok(o) = ok {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    }
}
