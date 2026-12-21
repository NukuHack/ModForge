//! Tests for `jobs` (split out of `jobs.rs` for readability).

use super::*;
use std::sync::mpsc::channel;

#[test]
fn panic_payload_shapes() {
    assert_eq!(panic_message(&"boom"), "boom");
    assert_eq!(panic_message(&"boom".to_owned()), "boom");
    assert_eq!(panic_message(&42_i32), "unknown panic payload");
}

#[test]
fn busy_job_reports_done_after_result() {
    let (tx, rx) = channel();
    run_job_catching(&tx, "load".to_owned(), true, JobRecovery::None, |tx| {
        let _ = tx.send(JobMsg::MergeSourcesFound(Vec::new()));
    });
    assert!(matches!(rx.try_recv(), Ok(JobMsg::MergeSourcesFound(_))));
    assert!(matches!(rx.try_recv(), Ok(JobMsg::JobDone)));
}

#[test]
fn non_busy_job_reports_no_done() {
    let (tx, rx) = channel();
    run_job_catching(&tx, "boot".to_owned(), false, JobRecovery::None, |_tx| {});
    assert!(rx.try_recv().is_err());
}

#[test]
fn panic_without_recovery_does_not_restore_forge() {
    let (tx, rx) = channel();
    run_job_catching(&tx, "export".to_owned(), true, JobRecovery::None, |_tx| {
        panic!("disk on fire")
    });
    match rx.try_recv() {
        Ok(JobMsg::Failed(failure)) => {
            assert_eq!(failure.message, "disk on fire");
            assert!(failure.clears_busy);
            assert!(!failure.restore_forge);
        }
        _ => panic!("expected JobMsg::Failed"),
    }
}

#[test]
fn panic_with_non_string_payload_still_reports() {
    let (tx, rx) = channel();
    run_job_catching(
        &tx,
        "boot".to_owned(),
        false,
        JobRecovery::RestoreForge,
        |_tx| std::panic::panic_any(7_i32),
    );
    match rx.try_recv() {
        Ok(JobMsg::Failed(failure)) => {
            assert_eq!(failure.message, "unknown panic payload");
            assert!(!failure.clears_busy);
            assert!(failure.restore_forge);
        }
        _ => panic!("expected JobMsg::Failed"),
    }
}
