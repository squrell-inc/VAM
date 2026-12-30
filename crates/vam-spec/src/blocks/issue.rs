//! Issues: one record per problem, as JSON and as the one-line text form (grammar.md section 15).

use serde::{Deserialize, Serialize};

/// The most issues one round returns.
pub const MAX_ISSUES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// Every error and warning code of grammar.md section 15 (and no other).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Syntax,
    BadString,
    UnterminatedString,
    BadName,
    DuplicateName,
    NoRoot,
    RootNotPage,
    UnknownRef,
    Cycle,
    TooDeep,
    UnknownComponent,
    UnknownProp,
    MissingProp,
    DuplicateProp,
    TooManyArgs,
    PositionalAfterNamed,
    WrongType,
    BadToken,
    OutOfRange,
    UnknownFunction,
    OperatorNotAllowed,
    BadPath,
    ItemOutsideRows,
    NestedRows,
    NotAllowedHere,
    UnknownAction,
    FieldNotInAction,
    MissingField,
    FieldType,
    DuplicateField,
    BadUrl,
    BadAsset,
    HtmlInvalid,
    TooMany,
    UnsupportedFormat,
    // warnings
    Unused,
    UnusedAction,
    NotRequired,
    Unchecked,
    HtmlStatic,
    Deprecated,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Syntax => "syntax",
            Code::BadString => "bad_string",
            Code::UnterminatedString => "unterminated_string",
            Code::BadName => "bad_name",
            Code::DuplicateName => "duplicate_name",
            Code::NoRoot => "no_root",
            Code::RootNotPage => "root_not_page",
            Code::UnknownRef => "unknown_ref",
            Code::Cycle => "cycle",
            Code::TooDeep => "too_deep",
            Code::UnknownComponent => "unknown_component",
            Code::UnknownProp => "unknown_prop",
            Code::MissingProp => "missing_prop",
            Code::DuplicateProp => "duplicate_prop",
            Code::TooManyArgs => "too_many_args",
            Code::PositionalAfterNamed => "positional_after_named",
            Code::WrongType => "wrong_type",
            Code::BadToken => "bad_token",
            Code::OutOfRange => "out_of_range",
            Code::UnknownFunction => "unknown_function",
            Code::OperatorNotAllowed => "operator_not_allowed",
            Code::BadPath => "bad_path",
            Code::ItemOutsideRows => "item_outside_rows",
            Code::NestedRows => "nested_rows",
            Code::NotAllowedHere => "not_allowed_here",
            Code::UnknownAction => "unknown_action",
            Code::FieldNotInAction => "field_not_in_action",
            Code::MissingField => "missing_field",
            Code::FieldType => "field_type",
            Code::DuplicateField => "duplicate_field",
            Code::BadUrl => "bad_url",
            Code::BadAsset => "bad_asset",
            Code::HtmlInvalid => "html_invalid",
            Code::TooMany => "too_many",
            Code::UnsupportedFormat => "unsupported_format",
            Code::Unused => "unused",
            Code::UnusedAction => "unused_action",
            Code::NotRequired => "not_required",
            Code::Unchecked => "unchecked",
            Code::HtmlStatic => "html_static",
            Code::Deprecated => "deprecated",
        }
    }
}

/// One problem. `path` is `/statement/prop/index/...` (positional arguments are named by their prop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: Code,
    pub path: String,
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub fix: String,
    /// The file of an app made of files that `line` is in, when it is not `app.blocks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

impl Issue {
    pub fn new(
        severity: Severity,
        code: Code,
        path: &str,
        line: u32,
        col: u32,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Issue {
            severity,
            code,
            path: if path.is_empty() {
                "/".into()
            } else {
                path.into()
            },
            line,
            col,
            message: message.into(),
            fix: fix.into(),
            file: None,
        }
    }

    /// The one-line form, as `page_publish` returns it after `invalid page: `:
    /// `error page.blocks:14:22 /table/columns/2/value bad_path: message. Fix: fix`.
    pub fn to_text(&self) -> String {
        let loc = if self.line > 0 {
            format!("page.blocks:{}:{}", self.line, self.col)
        } else {
            "page.blocks".to_string()
        };
        let mut s = format!(
            "{} {} {} {}: {}",
            self.severity.as_str(),
            loc,
            self.path,
            self.code.as_str(),
            self.message
        );
        if !self.fix.is_empty() {
            s.push_str(". Fix: ");
            s.push_str(&self.fix);
        }
        s
    }

    #[cfg(feature = "blocks")]
    fn sort_key(&self) -> (u8, u32, u32) {
        (
            match self.severity {
                Severity::Error => 0,
                Severity::Warning => 1,
            },
            self.line,
            self.col,
        )
    }
}

/// What a failed `check` returns: at most [`MAX_ISSUES`] issues (errors before warnings, by line)
/// and the count of the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    pub issues: Vec<Issue>,
    pub omitted: usize,
}

impl Failed {
    /// One line per issue, then a count line when some were left out.
    pub fn to_text(&self) -> String {
        let mut lines: Vec<String> = self.issues.iter().map(Issue::to_text).collect();
        if self.omitted > 0 {
            lines.push(format!("{} more not shown; fix these first", self.omitted));
        }
        lines.join("\n")
    }
}

#[cfg(feature = "blocks")]
/// Sorts errors before warnings, by line then column, and keeps the first [`MAX_ISSUES`].
/// Returns the kept issues and the count of those left out.
pub fn cap_issues(mut issues: Vec<Issue>) -> (Vec<Issue>, usize) {
    issues.sort_by_key(Issue::sort_key);
    let omitted = issues.len().saturating_sub(MAX_ISSUES);
    issues.truncate(MAX_ISSUES);
    (issues, omitted)
}
