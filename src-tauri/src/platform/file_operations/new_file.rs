//! Creates one empty file. The create itself refuses an existing name, so a file
//! that appears after the check is never opened, truncated or replaced.
use super::NativeProgress;
use crate::domain::{Fault, FaultCode, operations::*};
use std::{
    fs::OpenOptions,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// The caller has already run `check_plan` on this plan.
pub(super) fn execute(
    parent: &OperationSource,
    name: &str,
    cancel: &AtomicBool,
    progress: &NativeProgress,
) -> Result<OperationReport, Fault> {
    let target = Path::new(&parent.path).join(name);
    let destination = target
        .to_str()
        .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?
        .to_owned();
    let mut counts = OutcomeCounts::default();
    let cancelled = cancel.load(Ordering::Acquire);
    let (status, hresult) = if cancelled {
        counts.skipped = 1;
        (ItemStatus::Skipped, -1)
    } else {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => {
                counts.changed = 1;
                (ItemStatus::Changed, 0)
            }
            Err(error) => {
                counts.failed = 1;
                (ItemStatus::Failed, hresult(&error))
            }
        }
    };
    progress.update(1, 1);
    Ok(OperationReport {
        failure: None,
        counts,
        items: vec![ItemOutcome {
            source: parent.path.clone(),
            destination: Some(destination),
            status,
            hresult,
        }],
        user_skipped: vec![],
        user_decisions_only: None,
        evidence: FinishEvidence {
            perform_succeeded: status == ItemStatus::Changed,
            aborted: Some(cancelled),
            outcomes_complete: true,
            cancellation_confirmed: cancelled,
        },
    })
}

/// The same value `HRESULT_FROM_WIN32` gives; negative for every Win32 error.
fn hresult(error: &std::io::Error) -> i32 {
    match error.raw_os_error() {
        Some(code) if code > 0 => (0x8007_0000_u32 | (code as u32 & 0xffff)) as i32,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use std::{fs, sync::Arc};

    fn plan(root: &Path, name: &str) -> OperationPlan {
        OperationPlan {
            project_id: None,
            action: PreparedAction::NewFile {
                parent: capture_source(root.to_str().unwrap()).unwrap(),
                name: name.into(),
            },
        }
    }

    #[tokio::test]
    async fn creates_an_empty_file_with_any_extension_and_keeps_an_existing_one() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let lane = NativeFileOperationLane::start().unwrap();
        for name in ["새 텍스트 문서.txt", "main.rs", "Makefile", ".gitignore"] {
            let report = lane
                .execute(plan(root, name), 0, Arc::default())
                .await
                .unwrap();
            assert_eq!(report.status(), OperationStatus::Succeeded, "{report:?}");
            assert_eq!(fs::metadata(root.join(name)).unwrap().len(), 0);
        }
        fs::write(root.join("main.rs"), b"fn main() {}").unwrap();
        let taken = lane.execute(plan(root, "main.rs"), 0, Arc::default()).await;
        assert_eq!(taken.unwrap_err().code, FaultCode::DestinationExists);
        let cancelled = lane
            .execute(plan(root, "never.txt"), 0, Arc::new(AtomicBool::new(true)))
            .await
            .unwrap();
        assert_eq!(cancelled.status(), OperationStatus::Cancelled);
        assert!(!root.join("never.txt").exists());
        assert_eq!(fs::read(root.join("main.rs")).unwrap(), b"fn main() {}");
        lane.shutdown().await.unwrap();
    }

    #[test]
    fn a_file_that_appears_after_the_check_is_reported_and_kept() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = capture_source(fixture.path().to_str().unwrap()).unwrap();
        fs::write(fixture.path().join("late.txt"), b"theirs").unwrap();
        let report = execute(
            &parent,
            "late.txt",
            &AtomicBool::new(false),
            &Default::default(),
        );
        let report = report.unwrap();
        assert_eq!(report.status(), OperationStatus::Failed, "{report:?}");
        // ERROR_FILE_EXISTS
        assert_eq!(report.items[0].hresult as u32, 0x8007_0050);
        let kept = fs::read(fixture.path().join("late.txt")).unwrap();
        assert_eq!(kept, b"theirs");
    }
}
