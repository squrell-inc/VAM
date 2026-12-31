//! Typed issues the cleaner returns (design 4.2).

use serde::{Deserialize, Serialize};
use std::fmt;

/// What went wrong. Error kinds refuse the page; warning kinds only go into `warnings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IssueKind {
    NotUtf8,
    TooLarge,
    TooManyElements,
    TooDeep,
    ElementNotAllowed,
    AttributeNotAllowed,
    ScriptNotAllowed,
    EventAttribute,
    Redirect,
    OutsideAddress,
    BadScheme,
    AssetMissing,
    AssetType,
    AssetTooLarge,
    TooManyAssets,
    CssImport,
    CssParse,
    ReservedVariable,
    ReservedLayer,
    ReservedAttribute,
    BadActionName,
    // Warnings.
    MissingAlt,
    UnlabeledInput,
    UnknownFont,
    ChromiumOnly,
    HeadingOrder,
    /// Two colours of an app's design that may be hard to read together.
    HardToRead,
}

impl IssueKind {
    /// The kind's name as it appears in JSON and in messages.
    pub fn as_str(self) -> &'static str {
        match self {
            IssueKind::NotUtf8 => "NotUtf8",
            IssueKind::TooLarge => "TooLarge",
            IssueKind::TooManyElements => "TooManyElements",
            IssueKind::TooDeep => "TooDeep",
            IssueKind::ElementNotAllowed => "ElementNotAllowed",
            IssueKind::AttributeNotAllowed => "AttributeNotAllowed",
            IssueKind::ScriptNotAllowed => "ScriptNotAllowed",
            IssueKind::EventAttribute => "EventAttribute",
            IssueKind::Redirect => "Redirect",
            IssueKind::OutsideAddress => "OutsideAddress",
            IssueKind::BadScheme => "BadScheme",
            IssueKind::AssetMissing => "AssetMissing",
            IssueKind::AssetType => "AssetType",
            IssueKind::AssetTooLarge => "AssetTooLarge",
            IssueKind::TooManyAssets => "TooManyAssets",
            IssueKind::CssImport => "CssImport",
            IssueKind::CssParse => "CssParse",
            IssueKind::ReservedVariable => "ReservedVariable",
            IssueKind::ReservedLayer => "ReservedLayer",
            IssueKind::ReservedAttribute => "ReservedAttribute",
            IssueKind::BadActionName => "BadActionName",
            IssueKind::MissingAlt => "MissingAlt",
            IssueKind::UnlabeledInput => "UnlabeledInput",
            IssueKind::UnknownFont => "UnknownFont",
            IssueKind::ChromiumOnly => "ChromiumOnly",
            IssueKind::HeadingOrder => "HeadingOrder",
            IssueKind::HardToRead => "HardToRead",
        }
    }

    /// Whether this kind is a warning (lint, never blocking).
    pub fn is_warning(self) -> bool {
        matches!(
            self,
            IssueKind::MissingAlt
                | IssueKind::UnlabeledInput
                | IssueKind::UnknownFont
                | IssueKind::ChromiumOnly
                | IssueKind::HeadingOrder
                | IssueKind::HardToRead
        )
    }
}

impl fmt::Display for IssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One issue: `{"kind", "severity", "file", "line", "col"?, "message", "fix"}`. HTML gives the
/// line only; CSS gives line and column (design 4.2). `line` is 1-based, `col` 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{file}:{line}{} {kind}: {message} Fix: {fix}", col.map(|c| format!(":{c}")).unwrap_or_default())]
pub struct PageIssue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub file: String,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    pub message: String,
    pub fix: String,
}

impl PageIssue {
    pub(crate) fn new(
        kind: IssueKind,
        file: &str,
        line: u32,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        PageIssue {
            kind,
            severity: if kind.is_warning() {
                Severity::Warning
            } else {
                Severity::Error
            },
            file: file.to_string(),
            line: line.max(1),
            col: None,
            message: message.into(),
            fix: fix.into(),
        }
    }

    pub(crate) fn at_col(mut self, col: u32) -> Self {
        self.col = Some(col.max(1));
        self
    }
}
