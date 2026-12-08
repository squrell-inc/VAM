//! Runs the Page cleaner (`vam-page`) over a workspace's committed head (design
//! `page-protocol.md` 4.2, PP-R10).
//!
//! The cleaner is pure; this module gives it the workspace files and runs it in
//! `spawn_blocking` with a 2 s budget and `catch_unwind`. A panic or a timeout is logged and
//! answers `page check failed, try again`; issues answer `invalid page: ` and the list. Nothing is
//! stored here: lane 2's `page_publish` calls it and stores the clean page.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use vam_page::{CleanOptions, CleanPage, FileSource, PageIssue, INVALID_PAGE_PREFIX};
use vam_storage::{read_workspace_file_from_head, Drive9Error, Drive9Layout};

/// How long one page check may run.
pub const CHECK_BUDGET: Duration = Duration::from_secs(2);

/// The answer when the check panics or runs out of time.
pub const CHECK_FAILED: &str = "page check failed, try again";

/// Why a page was not cleaned.
#[derive(Debug, thiserror::Error)]
pub enum PageCheckError {
    /// The page broke the format rules; the agent can fix it.
    #[error("{INVALID_PAGE_PREFIX}{}", join_issues(.0))]
    Invalid(Vec<PageIssue>),
    /// The cleaner panicked or ran past its budget (already logged).
    #[error("page check failed, try again")]
    Failed,
}

fn join_issues(issues: &[PageIssue]) -> String {
    issues
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Workspace files at the committed head, each read with a size cap.
struct HeadFiles {
    layout: Drive9Layout,
    workspace_id: String,
    max_bytes: u64,
}

impl FileSource for HeadFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        match read_workspace_file_from_head(&self.layout, &self.workspace_id, path, self.max_bytes)
        {
            Ok(bytes) => Some(bytes),
            Err(Drive9Error::NotFound(_)) => None,
            Err(e) => {
                tracing::debug!(path, error = %e, "page check: file not read");
                None
            }
        }
    }
}

/// Cleans the page whose entry HTML file is `entry` (a workspace path) at the workspace head.
pub async fn clean_from_head(
    layout: Drive9Layout,
    workspace_id: &str,
    entry: &str,
    opts: CleanOptions,
) -> Result<CleanPage, PageCheckError> {
    let files = HeadFiles {
        layout,
        workspace_id: workspace_id.to_string(),
        max_bytes: opts.limits.largest_file() as u64,
    };
    let entry = entry.to_string();
    run_guarded(CHECK_BUDGET, move || vam_page::clean(&entry, &files, &opts)).await
}

/// Runs `check` on the blocking pool with `budget`, turning a panic or a timeout into `Failed`.
async fn run_guarded<F>(budget: Duration, check: F) -> Result<CleanPage, PageCheckError>
where
    F: FnOnce() -> Result<CleanPage, Vec<PageIssue>> + Send + 'static,
{
    let task = tokio::task::spawn_blocking(move || catch_unwind(AssertUnwindSafe(check)));
    match tokio::time::timeout(budget, task).await {
        Ok(Ok(Ok(Ok(page)))) => Ok(page),
        Ok(Ok(Ok(Err(issues)))) => Err(PageCheckError::Invalid(issues)),
        Ok(Ok(Err(panic))) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            tracing::error!(panic = %message, "page check panicked");
            Err(PageCheckError::Failed)
        }
        Ok(Err(join)) => {
            tracing::error!(error = %join, "page check task failed");
            Err(PageCheckError::Failed)
        }
        Err(_) => {
            tracing::error!(
                budget_ms = budget.as_millis() as u64,
                "page check timed out"
            );
            Err(PageCheckError::Failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_page::IssueKind;
    use vam_storage::{put_workspace_file_to_head, Drive9Config};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn workspace(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Drive9Layout) {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        for (path, bytes) in files {
            put_workspace_file_to_head(&layout, "ws-page", path, bytes).unwrap();
        }
        (dir, layout)
    }

    #[tokio::test]
    async fn clean_page_from_head() {
        let (_dir, layout) = workspace(&[
            (
                "workspace/report/index.html",
                b"<title>Report</title><style>h1{color:red}</style><h1>Q4</h1><img alt=\"chart\" src=\"img/c.png\">",
            ),
            ("workspace/report/img/c.png", PNG),
        ]);
        let page = clean_from_head(
            layout,
            "ws-page",
            "workspace/report/index.html",
            CleanOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(page.title, "Report");
        assert_eq!(
            page.body,
            "<h1>Q4</h1><img alt=\"chart\" src=\"img/c.png\">"
        );
        assert_eq!(page.assets.len(), 1);
        assert_eq!(page.assets[0].path, "img/c.png");
        assert_eq!(page.assets[0].bytes, PNG.len() as u64);
        assert!(page.css.contains("color: red"));
    }

    #[tokio::test]
    async fn issues_start_with_prefix() {
        let (_dir, layout) = workspace(&[(
            "workspace/p/index.html",
            b"<p>x</p>\n<script>alert(1)</script>\n<img alt=a src=missing.png>",
        )]);
        let err = clean_from_head(
            layout,
            "ws-page",
            "workspace/p/index.html",
            CleanOptions::default(),
        )
        .await
        .unwrap_err();
        let PageCheckError::Invalid(issues) = &err else {
            panic!("expected issues, got {err:?}");
        };
        assert_eq!(issues[0].kind, IssueKind::ScriptNotAllowed);
        assert_eq!(issues[1].kind, IssueKind::AssetMissing);
        let text = err.to_string();
        assert!(text.starts_with("invalid page: "), "{text}");
        assert!(
            text.contains("workspace/p/index.html:2 ScriptNotAllowed: "),
            "{text}"
        );
        assert!(
            text.contains("\nworkspace/p/index.html:3 AssetMissing: "),
            "{text}"
        );
    }

    #[tokio::test]
    async fn missing_entry_is_an_issue() {
        let (_dir, layout) = workspace(&[("workspace/a.txt", b"x")]);
        let err = clean_from_head(
            layout,
            "ws-page",
            "workspace/none.html",
            CleanOptions::default(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().starts_with(INVALID_PAGE_PREFIX));
    }

    #[tokio::test]
    async fn panic_gives_try_again() {
        let err = run_guarded(CHECK_BUDGET, || panic!("cleaner bug"))
            .await
            .unwrap_err();
        assert!(matches!(err, PageCheckError::Failed));
        assert_eq!(err.to_string(), CHECK_FAILED);
    }

    #[tokio::test]
    async fn timeout_gives_try_again() {
        let err = run_guarded(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_millis(500));
            Err(Vec::new())
        })
        .await
        .unwrap_err();
        assert!(matches!(err, PageCheckError::Failed));
        assert_eq!(err.to_string(), "page check failed, try again");
    }

    #[test]
    fn budget_is_two_seconds() {
        assert_eq!(CHECK_BUDGET, Duration::from_secs(2));
    }
}
