//! Background job runner: worker threads report back over a
//! channel; a panic becomes `JobMsg::Failed` instead of silence.

use crate::app::{App, FilesTarget};
use modforge_core::conflicts::ScanResult;
use modforge_core::error::Error;
use modforge_core::language::Language;
use modforge_core::model::ModData;
use modforge_core::pak::{MergePlan, MergeReport};
use modforge_core::services::{ExportOutcome, Forge, FullExportOutcome, GameData};
use modforge_core::update::Release;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

pub enum JobMsg {
    ForgeReady(Box<Forge>),
    /// System CJK font files discovered+read off the UI thread at
    /// startup (tens of MB); installed into egui when they land.
    /// The embedded subsets cover the first frames.
    SystemFonts(Vec<Vec<u8>>),
    UpdateAvailable(Release),
    /// Latest KCD2 version from Steam news (Mods-page
    /// version check prefill); None = offline/unparseable.
    LatestGameVersion(Option<String>),
    Installed(Vec<String>, Vec<String>), // placed, errors
    /// Mod id + outcome: Ok carries the bumped version if the
    /// build changed (bumping only happens on success, so the
    /// old (name, Option<version>, Option<error>) triple had an
    /// unrepresentable both-set state) plus a rollback-backup
    /// warning when the backup failed but the export succeeded.
    /// (mod id, unexported-generation snapshot at export
    /// start, outcome): completion clears the unexported
    /// flag only when no edit landed during the export.
    /// On failure the merge prefiles come back too, so a
    /// retry still has the merged loose files (taking them
    /// before the job used to lose them on any failure).
    Exported(
        String,
        Option<u64>,
        Result<FullExportOutcome, Error>,
        Option<crate::pages::PendingMergeCopies>,
    ),
    /// Export as: (mod id, destination, outcome). Does not
    /// clear the unexported flag — the installed mod was
    /// not exported.
    ExportedAs(String, PathBuf, Result<ExportOutcome, Error>),
    ConflictScan(Box<ScanResult>),
    /// Modal body text, Ok = done title, Err = error title.
    ArchiveDone(Result<String, Error>),
    /// Check mod folder done on a worker (title, report
    /// text): the checker reads pak central directories and
    /// decompresses table XML, which froze the frame when it
    /// ran on the click.
    ModCheckDone(String, String, Option<crate::app::ModCheckOffer>),
    /// Converter log either way; Err marks failure for the toast.
    KcdDone(Result<Vec<String>, Vec<String>>),
    /// Items page Load / game-data Load now: base-game data
    /// computed on a worker, swapped into the live forge (the
    /// forge is never taken, so no splash lock). Bool =
    /// announce with the refresh-success toast. The token
    /// (game dir + generation) drops stale landings: an unload
    /// or a newer load supersedes this one.
    GameDataLoaded(crate::pages::LoadToken<String>, Box<GameData>, bool),
    /// Relation index built on a worker (generation, source,
    /// pool, index); stale generations/sources are dropped.
    /// Background file write finished (Save as PNG):
    /// Ok = success toast, Err = error toast.
    FileWritten(Result<String, String>),
    RelationCacheLoaded(
        u64,
        Option<usize>,
        Vec<(Option<usize>, usize)>,
        modforge_core::relations::RelationIndex,
    ),
    /// Mods rescan done: token, mods, mod ids from before the
    /// scan (for index remapping), announce-count flag.
    ModsLoaded(
        crate::pages::LoadToken<String>,
        Vec<ModData>,
        Vec<String>,
        bool,
    ),
    /// Refresh all / settings reload: game data + mods in one
    /// job, swapped in together. Each half carries its own
    /// token, so unloading one half mid-load drops only it.
    ReloadedAll(
        crate::pages::LoadToken<String>,
        crate::pages::LoadToken<String>,
        Box<GameData>,
        Vec<ModData>,
        Vec<String>,
    ),
    /// Lang page: one game language read on a worker
    /// (None = no such localization pak / empty table). The
    /// token's source is the language; a stale landing still
    /// inserts its (correctly keyed) map but never warns.
    LanguageLoaded(
        crate::pages::LoadToken<Language>,
        Option<indexmap::IndexMap<String, String>>,
    ),
    /// Scripts page collect done (see ScriptsPayload).
    ScriptsLoaded(Box<ScriptsPayload>),
    /// Entities tab collect done: token + entities.
    EntitiesLoaded(
        crate::pages::LoadToken<crate::pages::PageSource>,
        Vec<modforge_core::entities::EntityDef>,
    ),
    /// One or more metadata-only mods full-loaded on a
    /// worker; swap into the forge by id, then run the
    /// pending continuation (export preview) if any.
    ModContentLoaded {
        loaded: Vec<ModData>,
        then: Option<crate::app::PendingModAction>,
    },
    /// Merge page: merged mod exported to a chosen output
    /// folder (`<root>/<modid>/`, not installed). The plan
    /// and picks stay put until this lands Ok, so a failure
    /// retries from the same state.
    MergeFolderExported {
        /// Pool the merge ran from; success clears only
        /// that pool's selection/form state.
        folder_mode: bool,
        id: String,
        dest: PathBuf,
        /// State the merge ran from: success clears the
        /// form only if the user has not moved on to a
        /// different selection/picks while it exported.
        ids: Vec<String>,
        choices_rev: u64,
        result: Result<FullExportOutcome, Error>,
    },
    /// Merge page: pre-export check of the merged result
    /// (scratch export + folder checker). Keyed by the
    /// state it checked, so a landing after the picks
    /// moved shows as stale, not as current findings.
    MergeValidated {
        folder_mode: bool,
        ids: Vec<String>,
        choices_rev: u64,
        mod_id: String,
        kind: crate::pages::MergePlanKind,
        /// The user cancelled during the build phase: no
        /// scratch export ran and `result` is a placeholder.
        cancelled: bool,
        result: Result<Box<modforge_core::validate::ValidationReport>, Error>,
    },
    /// Merge page: selected mods full-loaded and the mod
    /// merge plan computed on a worker. `plan` is None
    /// when the user cancelled (the loaded mods still swap
    /// back in; the previous plan/picks stay). Keyed by
    /// the selection, pick revision and strategy it ran
    /// from: a landing any of those moved past is stale
    /// and discarded, picks preserved.
    ModMergePlan {
        folder_mode: bool,
        loaded: Vec<ModData>,
        ids: Vec<String>,
        kind: crate::pages::MergePlanKind,
        choices_rev: u64,
        options: modforge_core::mod_merge::MergeOptions,
        plan: Option<Box<modforge_core::mod_merge::ModMergePlan>>,
    },
    /// Merge page: merged mod built on a worker (nothing
    /// written yet — export starts from the landing, so a
    /// cancel or a stale landing leaves no partial
    /// output). Keyed by everything the build read:
    /// selection, picks, strategy, manifest form and
    /// output root; any of those moving while it built
    /// discards the output instead of exporting a merge
    /// the page no longer shows.
    MergeBuilt {
        folder_mode: bool,
        ids: Vec<String>,
        kind: crate::pages::MergePlanKind,
        choices_rev: u64,
        options: modforge_core::mod_merge::MergeOptions,
        meta: modforge_core::mod_merge::MergeMeta,
        output_root: String,
        game_dir: String,
        result: Result<
            Box<modforge_core::mod_merge::MergeOutput>,
            modforge_core::mod_merge::MergeBuildError,
        >,
    },
    /// Merge page: folder-source scan done on a worker.
    /// Root/mask text ride along so a landing whose fields
    /// moved on is dropped, not applied to new text.
    MergeFolderScanned {
        root: String,
        masks: String,
        result: Result<Box<modforge_core::mod_merge::FolderSourceScan>, Error>,
    },
    /// Merge page: pak analysis (reads every source pak) done.
    MergePlanDone(Result<Box<MergePlan>, Error>),
    /// Merge page: merged pak written; dest for the success toast.
    MergeDone(PathBuf, Result<MergeReport, Error>),
    /// Merge page: .pak files found under a picked folder.
    MergeSourcesFound(Vec<PathBuf>),
    /// Audio page: collect .ogg/.wav from a folder/pak/game
    /// Data. Token = source + generation (see LoadGate).
    AudioLoaded(
        crate::pages::LoadToken<crate::pages::PageSource>,
        String,
        Vec<modforge_core::audio::CollectedAudio>,
        usize,
    ),
    /// Audio page: waveform peaks for one file (location,
    /// normalized bars, decoded duration; empty = decode
    /// failed). Sent by a
    /// plain worker thread, not a busy job: it must not block
    /// loads or show the busy spinner.
    AudioWaveform(String, Vec<f32>, Option<std::time::Duration>),
    /// Audio page: one batch of probed durations for the
    /// length filter (probe generation, `(row, duration)`
    /// pairs; `None` duration = unprobeable). Plain worker
    /// threads, not a busy job: probing 300k voiceover rows
    /// must not block loads or show the busy spinner, and
    /// stale generations are dropped on landing.
    AudioDurations(u64, Vec<(usize, Option<std::time::Duration>)>),
    /// Files detail preview parsed on a plain worker thread
    /// (location + detail; stale locations dropped). Not a
    /// busy job: clicking through files must not block loads.
    /// (index target, location, detail)
    FileDetailLoaded(FilesTarget, String, Box<crate::pages::FileDetail>),
    /// Row-kind raw section: containing file resolved on a
    /// plain worker thread (lang resolution reads a whole
    /// localization pak's XML entries). Keyed by the row
    /// identity; stale keys are dropped.
    RowRawResolved(
        crate::app::RowRawKey,
        modforge_core::row_anchor::ContainingFile,
    ),
    /// Single-row raw editor: containing file resolved,
    /// read and scoped-extracted on a plain worker thread
    /// (generation, ready state or named failure); stale
    /// generations are dropped.
    SingleRawLoaded(u64, Result<Box<crate::editors::SingleRawReady>, String>),
    /// DDS preview decoded on a plain worker thread
    /// (location + mip images/note or failure note).
    TexturePreviewLoaded(
        String,
        Result<(Vec<modforge_core::tex::codec::Rgba>, String), String>,
    ),
    /// List thumbnail decoded on a worker (location +
    /// smallest-mip image, `None` = decode failed, cached
    /// as a placeholder).
    TextureThumbLoaded(String, Option<modforge_core::tex::codec::Rgba>),
    /// XSD schema discovered+read on a worker for the
    /// Files-detail form (location, schema display name +
    /// schema or named failure).
    XsdSchemaLoaded(
        String,
        Result<(String, modforge_core::xsd::XsdSchema), String>,
    ),
    /// Texture replace encoded on a worker, awaiting the
    /// confirm modal (plan names every write/removal);
    /// bool = reload the Textures index after applying.
    TextureReplacePlanned(
        Result<Box<modforge_core::tex::replace::ReplacePlan>, String>,
        bool,
    ),
    /// Confirmed texture replace applied (Ok = success
    /// toast); bool = reload the Textures index.
    TextureReplaced(Result<String, String>, bool),
    /// Texture worker progress (done, total) for the
    /// detail pane; cleared on JobDone.
    TextureJobProgress(usize, usize),
    /// Compare decode done: (location, other label,
    /// current set bytes, other set bytes + decode result,
    /// other source index to cache when it was collected).
    /// Bulk texture export finished: summary body for the
    /// report modal (counts + per-file failures/skips).
    TextureBulkDone(String),
    TextureCompareLoaded(
        String,
        String,
        u64,
        u64,
        Result<(Vec<modforge_core::tex::codec::Rgba>, String), String>,
        Option<(
            crate::pages::PageSource,
            std::sync::Arc<Vec<modforge_core::files::IndexedFile>>,
        )>,
    ),
    /// Materials page: collect .mtl from a folder/pak/game
    /// Data. Last field: fingerprint of the dirty state the
    /// user confirmed discarding at spawn (`None` = clean or
    /// unconfirmed); landing applies only if it still matches.
    MaterialsLoaded(
        crate::pages::LoadToken<crate::pages::PageSource>,
        String,
        Vec<crate::pages::MaterialEntryState>,
        usize,
        Option<String>,
    ),
    /// Files/Textures index of a source (names+sizes only);
    /// first field is the index target.
    FilesLoaded(
        FilesTarget,
        crate::pages::LoadToken<crate::pages::PageSource>,
        String,
        Vec<modforge_core::files::IndexedFile>,
        usize,
        Option<String>,
    ),
    /// ADB page: collect .adb from a folder/pak/game Data.
    AdbLoaded(
        crate::pages::LoadToken<crate::pages::PageSource>,
        String,
        Vec<crate::pages::AdbEntryState>,
        usize,
        Option<String>,
    ),
    /// Browser Files model export done: report or error,
    /// plus the Blender executable to launch on success
    /// (`Some` = Open in Blender, `None` = Export GLB…).
    ModelExportDone(
        Result<Box<modforge_core::model_export::ExportReport>, String>,
        Option<PathBuf>,
    ),
    /// Skin page: batch patch done (Ok = summary, Err = failures).
    SkinPatchDone(Result<String, Error>),
    /// Items page: icon image read + BC7 conversion done;
    /// Ok = DDS bytes to store on the mod.
    IconReplaced {
        // By id, not index: a rescan/trash while the worker
        // runs must not land the icon on a different mod.
        mod_id: String,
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
    /// A busy job finished (sent after its result message, if
    /// any). Busy clears here, not on the first result: a
    /// combined job (startup auto-load) sends several results
    /// and must stay busy until the last one is in.
    JobDone,
    /// A worker thread panicked. Without this the channel just
    /// went silent: `busy` stayed set forever and the UI waited
    /// on a job that would never report back.
    Failed(JobFailure),
}

/// Scripts collect result, computed entirely on the worker
/// (collect + entry-point index + missing LoadScript refs +
/// known-path set; entities too when the caller asked).
pub struct ScriptsPayload {
    pub token: crate::pages::LoadToken<crate::pages::PageSource>,
    pub scripts: Vec<modforge_core::lua::LuaScript>,
    pub entry_index: Option<usize>,
    pub missing_refs: Vec<String>,
    pub known_scripts: std::collections::HashSet<String>,
    pub entities: Option<Vec<modforge_core::entities::EntityDef>>,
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
    if result.is_ok() && clears_busy {
        let _ = tx.send(JobMsg::JobDone);
    }
    if let Err(payload) = result {
        let _ = tx.send(JobMsg::Failed(JobFailure {
            job: job_name,
            message: panic_message(&*payload),
            clears_busy,
            restore_forge: recovery == JobRecovery::RestoreForge,
        }));
    }
}

/// Spawn one gated load job: mint the gate token, run
/// `job(token, tx)` on a worker, and restore the superseded
/// token when the spawn is busy-refused (the load actually
/// running stays current). A macro because the gate is an
/// `App` field: `app.spawn_gated(&mut app.materials.load_gate)`
/// would double-borrow. Combined multi-kind jobs begin each
/// gate themselves and restore all on refusal.
macro_rules! spawn_gated {
    ($app:expr, $gate:expr, $source:expr, |$token:ident, $tx:ident| $body:block) => {{
        let ($token, previous) = $gate.begin($source);
        let check = $token.clone();
        let spawned = $app.spawn_job(
            "ui_loading",
            move |$tx: std::sync::mpsc::Sender<crate::jobs::JobMsg>| $body,
        );
        if !spawned {
            $gate.refused(&check, previous);
        }
        spawned
    }};
}
pub(crate) use spawn_gated;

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
            // Never refuse silently: the click did nothing
            // because another job is running, say so.
            self.warn_key("ui_busy", &[]);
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
mod tests;
