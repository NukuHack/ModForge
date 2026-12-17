//! Background job runner: worker threads report back over a
//! channel; a panic becomes `JobMsg::Failed` instead of silence.

use crate::app::App;
use modforge_core::conflicts::ScanResult;
use modforge_core::error::Error;
use modforge_core::pak::{MergePlan, MergeReport};
use modforge_core::services::Forge;
use modforge_core::update::Release;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

/// Successful export job result.
pub struct ExportDone {
    pub bumped_version: Option<String>,
    pub backup_warning: Option<String>,
}

pub enum JobMsg {
    ForgeReady(Box<Forge>),
    /// System CJK font files discovered+read off the UI thread at
    /// startup (tens of MB); installed into egui when they land.
    /// The embedded subsets cover the first frames.
    SystemFonts(Vec<Vec<u8>>),
    UpdateAvailable(Release),
    Installed(Vec<String>, Vec<String>), // placed, errors
    /// Mod id + outcome: Ok carries the bumped version if the
    /// build changed (bumping only happens on success, so the
    /// old (name, Option<version>, Option<error>) triple had an
    /// unrepresentable both-set state) plus a rollback-backup
    /// warning when the backup failed but the export succeeded.
    Exported(String, Result<ExportDone, Error>),
    ConflictScan(Box<ScanResult>),
    /// Modal body text, Ok = done title, Err = error title.
    ArchiveDone(Result<String, Error>),
    /// Converter log either way; Err marks failure for the toast.
    KcdDone(Result<Vec<String>, Vec<String>>),
    Reloaded(Box<Forge>),
    /// Merge page: pak analysis (reads every source pak) done.
    MergePlanDone(Result<Box<MergePlan>, Error>),
    /// Merge page: merged pak written; dest for the success toast.
    MergeDone(PathBuf, Result<MergeReport, Error>),
    /// Merge page: .pak files found under a picked folder.
    MergeSourcesFound(Vec<PathBuf>),
    /// Audio page: collect .ogg/.wav from a folder/pak/game Data.
    AudioLoaded(String, Vec<modforge_core::audio::CollectedAudio>, usize),
    /// Audio page: waveform peaks for one file (location,
    /// normalized bars, decoded duration; empty = decode
    /// failed). Sent by a
    /// plain worker thread, not a busy job: it must not block
    /// loads or show the busy spinner.
    AudioWaveform(String, Vec<f32>, Option<std::time::Duration>),
    /// Materials page: collect .mtl from a folder/pak/game Data.
    MaterialsLoaded(String, Vec<crate::pages::MaterialEntryState>, usize),
    /// Files page: index of a source (names+sizes only).
    FilesLoaded(String, Vec<modforge_core::files::IndexedFile>, usize),
    /// ADB page: collect .adb from a folder/pak/game Data.
    AdbLoaded(String, Vec<crate::pages::AdbEntryState>, usize),
    /// Skin page: batch patch done (Ok = summary, Err = failures).
    SkinPatchDone(Result<String, Error>),
    /// Items page: icon image read + BC7 conversion done;
    /// Ok = DDS bytes to store on the mod.
    IconReplaced {
        mod_index: usize,
        icon_id: String,
        result: Result<Vec<u8>, Error>,
    },
    /// Mods page: trash move done (rename, or a whole-mod copy
    /// when Trash is on another device). Ok = trash target, or
    /// None when the mod folder was already gone.
    ModTrashed {
        id: String,
        result: Result<Option<PathBuf>, Error>,
    },
    /// Mods page: trash restore done. Ok = restored folder.
    ModRestored(Result<PathBuf, Error>),
    /// Settings: Trash/Backups recursive delete done.
    ClearConfigSubdirDone {
        name: &'static str,
        done_key: &'static str,
        failed: usize,
    },
    /// A worker thread panicked. Without this the channel just
    /// went silent: `busy` stayed set forever and the UI waited
    /// on a job that would never report back.
    Failed(JobFailure),
}

/// What the poll handler must do about a panicked worker.
pub struct JobFailure {
    /// Human-readable job name for the error toast.
    pub job: String,
    /// Panic payload text.
    pub message: String,
    /// This job owned the `busy` label, so clear it. Boot and
    /// update-check run beside busy jobs and must not clear theirs.
    pub clears_busy: bool,
    /// Boot/reload took the `Forge` with them; if it never came
    /// back, install a minimal one so the UI is not stuck on the
    /// splash screen forever.
    pub restore_forge: bool,
}

/// Whether a panicked job must restore a minimal `Forge`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobRecovery {
    None,
    RestoreForge,
}

/// Panic payload as text (same shapes the panic hook handles).
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

/// Run `job`, converting a panic into a `JobMsg::Failed` on the
/// same channel its result would have used. The panic hook still
/// logs the crash (with recovery dump); this is what un-sticks
/// the UI. Channel-disconnect monitoring cannot do this job:
/// `App` holds its own `tx` clone, so `rx` never disconnects.
pub fn run_job_catching(
    tx: &Sender<JobMsg>,
    job_name: String,
    clears_busy: bool,
    recovery: JobRecovery,
    job: impl FnOnce(Sender<JobMsg>),
) {
    let tx_job = tx.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || job(tx_job)));
    if let Err(payload) = result {
        let _ = tx.send(JobMsg::Failed(JobFailure {
            job: job_name,
            message: panic_message(&*payload),
            clears_busy,
            restore_forge: recovery == JobRecovery::RestoreForge,
        }));
    }
}

impl App {
    /// Set the busy label and run `job` on a thread with a sender
    /// for its result message. Single-flight: while a job is
    /// busy, further jobs are refused (`false`) instead of
    /// overwriting the label and having the first finisher clear
    /// it under the second. Callers with side effects before the
    /// spawn (taking the forge, clearing a log) must check
    /// `busy` themselves first. A panic in `job` comes back as
    /// `JobMsg::Failed`, which clears `busy` and toasts.
    pub fn spawn_job(
        &mut self,
        busy_key: &str,
        job: impl FnOnce(Sender<JobMsg>) + Send + 'static,
    ) -> bool {
        self.spawn_job_with_recovery(busy_key, JobRecovery::None, job)
    }

    pub fn spawn_job_with_recovery(
        &mut self,
        busy_key: &str,
        recovery: JobRecovery,
        job: impl FnOnce(Sender<JobMsg>) + Send + 'static,
    ) -> bool {
        if self.busy.is_some() {
            return false;
        }
        let label = self.t(busy_key);
        self.busy = Some(label.clone());
        let tx = self.tx.clone();
        let ctx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            run_job_catching(&tx, label, true, recovery, job);
            // Wake idle egui so the result toast/busy-clear shows
            // immediately instead of at the next input event. (The
            // busy repaint_after poll already bounds this to
            // ~120ms; this makes it exact and covers any future
            // job that does not set busy.)
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn panic_payload_shapes() {
        assert_eq!(panic_message(&"boom"), "boom");
        assert_eq!(panic_message(&"boom".to_owned()), "boom");
        assert_eq!(panic_message(&42_i32), "unknown panic payload");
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
}
