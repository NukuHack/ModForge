//! App tests, split out of `app.rs` (the file was ~3.9k
//! lines, a quarter of it tests): job-panic recovery and
//! the egui smoke harness over every page.

#[cfg(test)]
mod job_panic_tests {
    use super::super::*;

    #[test]
    fn panicking_job_reports_failed_instead_of_silence() {
        let (tx, rx) = channel();
        run_job_catching(
            &tx,
            "test job".to_owned(),
            true,
            JobRecovery::RestoreForge,
            |_tx| panic!("boom {}", 42),
        );
        match rx.try_recv() {
            Ok(JobMsg::Failed(failure)) => {
                assert_eq!(failure.job, "test job");
                assert_eq!(failure.message, "boom 42");
                assert!(failure.clears_busy);
                assert!(failure.restore_forge);
            }
            _ => panic!("expected JobMsg::Failed"),
        }
    }

    #[test]
    fn successful_job_sends_result_then_done() {
        let (tx, rx) = channel();
        run_job_catching(&tx, "test job".to_owned(), true, JobRecovery::None, |tx| {
            let _ = tx.send(JobMsg::ArchiveDone(Ok("done".to_owned())));
        });
        assert!(matches!(
            rx.try_recv(),
            Ok(JobMsg::ArchiveDone(Ok(text))) if text == "done"
        ));
        assert!(
            matches!(rx.try_recv(), Ok(JobMsg::JobDone)),
            "busy clears on JobDone after the result"
        );
        assert!(rx.try_recv().is_err(), "no spurious failure message");
    }
}

#[cfg(test)]
mod smoke_tests {
    use super::super::*;
    use egui_kittest::Harness;

    fn test_app() -> App {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        install_fonts(&ctx, Vec::new());
        let (tx, rx) = channel();
        let dir = std::env::temp_dir().join(format!("modforge-smoke-{}", std::process::id()));
        let log = modforge_core::log::LogFile::in_config_dir(&dir);
        let mut app = App::blank(&ctx, tx, rx, log);
        app.ensure_ui_language(Language::ENGLISH);
        app.forge = Some(Forge::new(dir));
        app
    }

    fn render(app: App) {
        // Install the app fonts (symbols subset) into the
        // harness context, or glyphs like ▶ panic as missing.
        let mut harness = Harness::builder()
            .with_size(egui::Vec2::new(1280.0, 800.0))
            // Emoji in test data has no glyph in the embedded
            // subsets; accessibility checking stays ON so unnamed
            // widgets fail CI.
            .allow_missing_glyphs()
            .with_context_setup(|ctx| {
                apply_theme(ctx);
                install_fonts(ctx, Vec::new());
            })
            .build_ui_state(|ui, app: &mut App| app.ui_inner(ui), app);
        // Bounded steps, not run(): the splash spinner repaints
        // forever by design. Three frames settle caches/layout.
        harness.run_steps(3);
    }

    #[test]
    fn toasts_cap_and_decay_faster_when_many() {
        assert!((toast_lifetime(1) - 3.5).abs() < f32::EPSILON);
        assert!(toast_lifetime(10) < toast_lifetime(2));
        assert!(toast_lifetime(10) >= 0.4);
        let mut app = test_app();
        for i in 0..30 {
            app.toast(ToastKind::Info, format!("t{i}"));
        }
        assert_eq!(app.toasts.len(), MAX_TOASTS);
        assert_eq!(app.toasts.last().map(|t| t.text.as_str()), Some("t29"));
        // Sticky toasts survive the cap while info ones drop.
        let mut app = test_app();
        app.toast(ToastKind::Error, "keep".to_owned());
        for i in 0..30 {
            app.toast(ToastKind::Info, format!("t{i}"));
        }
        assert_eq!(app.toasts.len(), MAX_TOASTS);
        assert!(app.toasts.iter().any(|t| t.text == "keep"));
    }

    #[test]
    fn warning_toasts_dedupe_per_page_visit() {
        let mut app = test_app();
        app.warn("supports 1.*".to_owned());
        app.warn("supports 1.*".to_owned());
        app.warn("different warning".to_owned());
        app.error("supports 1.*".to_owned());
        app.success("supports 1.*".to_owned());
        assert_eq!(
            app.toasts
                .iter()
                .filter(|t| t.kind == ToastKind::Warning)
                .count(),
            2
        );
        assert_eq!(app.toasts.len(), 4, "errors/success never deduped");
        // Leaving and returning shows it again.
        app.navigate(Page::Mods);
        app.warn("supports 1.*".to_owned());
        assert_eq!(
            app.toasts
                .iter()
                .filter(|t| t.kind == ToastKind::Warning && t.text == "supports 1.*")
                .count(),
            2
        );
        // Identical modal lines dedupe, order kept.
        let lines = ["a".to_owned(), "b".to_owned(), "a".to_owned()];
        assert_eq!(dedupe_lines(lines.iter()), [&lines[0], &lines[1]]);
    }

    #[test]
    fn large_mod_gate_popup_and_session_confirm() {
        let mut app = test_app();
        let mut m = ModData::new("huge", "Huge", "", "me", "1.0", "2026");
        m.load_level = modforge_core::model::ModLoadLevel::Metadata;
        m.pak_bytes = modforge_core::services::HUGE_MOD_BYTES + 1;
        m.largest_pak = Some(("huge.pak".into(), m.pak_bytes));
        app.forge.as_mut().unwrap().mods.push(m);
        let ids = vec!["huge".to_owned()];
        assert!(!app.gate_large_load(&ids, LargeLoadAction::MergeAnalyze));
        assert!(matches!(app.modal, Some(Modal::LargeModLoad { .. })));
        // Cancel: modal cleared by UI, mod stays metadata,
        // gate asks again next action.
        app.modal = None;
        assert!(!app.gate_large_load(&ids, LargeLoadAction::MergeAnalyze));
        // Confirm records id+size; same size proceeds.
        let Some(Modal::LargeModLoad { mods, .. }) = app.modal.take() else {
            panic!("large modal");
        };
        app.large_load_confirmed.extend(mods.iter().cloned());
        assert!(app.gate_large_load(&ids, LargeLoadAction::MergeAnalyze));
        // Grown mod asks again.
        app.forge.as_mut().unwrap().mods[0].pak_bytes += 1;
        assert!(!app.gate_large_load(&ids, LargeLoadAction::MergeAnalyze));
    }

    #[test]
    fn folder_scan_landing_selects_all_and_gates_large() {
        let mut app = test_app();
        assert_eq!(app.merge.folder_masks, "_*, .*");
        app.merge.folder_mode = true;
        app.merge.folder_root = "/downloads".into();
        let mut huge = ModData::new("huge", "Huge", "", "me", "1.0", "2026");
        huge.load_level = modforge_core::model::ModLoadLevel::Metadata;
        huge.pak_bytes = modforge_core::services::HUGE_MOD_BYTES + 1;
        huge.source_folder = Some("/downloads/huge".into());
        let scan = modforge_core::mod_merge::FolderSourceScan {
            root: "/downloads".into(),
            masks: vec!["_*".into(), ".*".into()],
            mods: vec![
                ModData::new("cool_mod", "Cool", "", "me", "1.0", "2026"),
                huge,
            ],
            skipped: vec![modforge_core::mod_merge::SkippedFolder {
                name: "_backup".into(),
                reason: "excluded by mask \"_*\"".into(),
            }],
        };
        // Stale landing (fields moved on) is discarded.
        app.on_merge_folder_scanned("/elsewhere", "_*, .*", Ok(Box::new(scan.clone())));
        assert!(app.merge.folder_scan.is_none());
        app.on_merge_folder_scanned("/downloads", "_*, .*", Ok(Box::new(scan)));
        assert_eq!(app.merge.folder_sel, ["cool_mod", "huge"]);
        // Over-1 GiB folder candidate gates Analyze like
        // an installed mod, even with no installed huge.
        let ids = vec!["huge".to_owned()];
        assert!(!app.gate_large_load(&ids, LargeLoadAction::MergeAnalyze));
        assert!(matches!(app.modal, Some(Modal::LargeModLoad { .. })));
    }

    /// App with two installed mods selected, a plan, one
    /// pick, and the merge form filled — the state an
    /// Analyze/Build landing must preserve or consume.
    fn merge_landing_app() -> App {
        let mut app = test_app();
        for id in ["a", "b"] {
            app.forge
                .as_mut()
                .unwrap()
                .mods
                .push(ModData::new(id, id, "", "me", "1.0", "2026"));
        }
        app.merge.mod_sel = vec!["a".into(), "b".into()];
        app.merge.mod_plan = Some(modforge_core::mod_merge::ModMergePlan::default());
        app.merge.mod_plan_ids = vec!["a".into(), "b".into()];
        app.merge.mod_choices.insert(
            modforge_core::mod_merge::ConflictKey::Config("x".into()),
            modforge_core::mod_merge::Choice::Mod(1),
        );
        app.merge.choices_rev = 7;
        app.merge.mod_name = "Merged".into();
        app.merge.mod_id = "merged".into();
        app
    }

    fn merge_meta_fixture() -> modforge_core::mod_merge::MergeMeta {
        modforge_core::mod_merge::MergeMeta {
            id: "merged".into(),
            name: "Merged".into(),
            description: String::new(),
            author: String::new(),
            version: "1.0".into(),
            created: "2026".into(),
        }
    }

    fn merge_output_fixture() -> Box<modforge_core::mod_merge::MergeOutput> {
        Box::new(modforge_core::mod_merge::MergeOutput {
            data: ModData::new("merged", "Merged", "", "me", "1.0", "2026"),
            loose_overrides_last: false,
            copies: Vec::new(),
            stats: modforge_core::mod_merge::MergeStats::default(),
            provenance: String::new(),
        })
    }

    #[test]
    fn merge_build_cancel_and_stale_landings_write_nothing() {
        use modforge_core::mod_merge::MergeBuildError;
        // Cancelled: plan, picks, selection, form intact;
        // no mod pushed, no export queued.
        let mut app = merge_landing_app();
        app.merge.job = Some(crate::pages::MergeJobState::new(
            crate::pages::MergeJobKind::Build,
            2,
        ));
        app.on_merge_built(
            false,
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            merge_meta_fixture(),
            String::new(),
            String::new(),
            Err(MergeBuildError::Cancelled),
        );
        assert!(app.merge.job.is_none(), "job tracking cleared");
        assert!(app.merge.mod_plan.is_some(), "plan preserved");
        assert_eq!(app.merge.mod_choices.len(), 1, "picks preserved");
        assert_eq!(app.merge.mod_sel, ["a", "b"]);
        assert_eq!(app.forge().mods.len(), 2, "nothing installed");
        assert!(app.merge.pending_export.is_none());

        // Stale (picks moved while building): the finished
        // output is discarded whole, never exported.
        let mut app = merge_landing_app();
        app.on_merge_built(
            false,
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            6, // landing ran from an older pick revision
            modforge_core::mod_merge::MergeOptions::default(),
            merge_meta_fixture(),
            String::new(),
            String::new(),
            Ok(merge_output_fixture()),
        );
        assert!(app.merge.mod_plan.is_some(), "plan preserved");
        assert_eq!(app.merge.mod_choices.len(), 1, "newer picks preserved");
        assert_eq!(app.forge().mods.len(), 2, "stale output not installed");
        assert!(
            app.merge.pending_export.is_none(),
            "stale output not exported"
        );

        // Cancel clicked but the build raced to completion:
        // still discarded.
        let mut app = merge_landing_app();
        let mut job = crate::pages::MergeJobState::new(crate::pages::MergeJobKind::Build, 2);
        job.cancelling = true;
        app.merge.job = Some(job);
        app.on_merge_built(
            false,
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            merge_meta_fixture(),
            String::new(),
            String::new(),
            Ok(merge_output_fixture()),
        );
        assert_eq!(app.forge().mods.len(), 2, "cancelled output not installed");
        assert!(app.merge.pending_export.is_none());
        assert!(app.merge.mod_plan.is_some());
    }

    #[test]
    fn merge_build_success_queues_export_until_busy_frees() {
        // Installed: mod pushed, form cleared, export
        // queued — and it must not start while the build
        // job still owns the busy slot.
        let mut app = merge_landing_app();
        app.busy = Some("Loading".into());
        app.on_merge_built(
            false,
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            merge_meta_fixture(),
            String::new(),
            String::new(),
            Ok(merge_output_fixture()),
        );
        assert_eq!(app.forge().mods.len(), 3, "merged mod installed in list");
        assert!(app.merge.mod_plan.is_none(), "finished merge cleared");
        assert!(app.merge.mod_sel.is_empty());
        assert!(matches!(
            app.merge.pending_export,
            Some(crate::pages::PendingMergeExport::Install { .. })
        ));
        app.start_pending_merge_export();
        assert!(
            app.merge.pending_export.is_some(),
            "busy slot still owned by the build job"
        );
        app.busy = None;
        app.start_pending_merge_export();
        assert!(
            app.merge.pending_export.is_none(),
            "JobDone frees the slot and the export starts (here: warns, no game dir)"
        );

        // Folder output: nothing installed, plan/picks stay
        // until the export itself lands.
        let mut app = merge_landing_app();
        app.merge.mod_output_root = "/tmp/out".into();
        app.on_merge_built(
            false,
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            merge_meta_fixture(),
            "/tmp/out".into(),
            String::new(),
            Ok(merge_output_fixture()),
        );
        assert_eq!(app.forge().mods.len(), 2, "folder merge installs nothing");
        assert!(app.merge.mod_plan.is_some(), "plan stays for export retry");
        assert_eq!(app.merge.mod_choices.len(), 1);
        assert!(matches!(
            app.merge.pending_export,
            Some(crate::pages::PendingMergeExport::Folder { .. })
        ));
    }

    #[test]
    fn merge_analyze_cancel_and_stale_landings_preserve_picks() {
        use modforge_core::mod_merge::ModMergePlan;
        // Cancelled re-analyze: previous plan/picks stay.
        let mut app = merge_landing_app();
        app.on_mod_merge_plan(
            false,
            Vec::new(),
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            None,
        );
        assert!(app.merge.mod_plan.is_some(), "previous plan preserved");
        assert_eq!(app.merge.mod_choices.len(), 1);

        // Picks moved while analyzing: new plan discarded.
        let mut app = merge_landing_app();
        app.merge.mod_plan = None;
        app.on_mod_merge_plan(
            false,
            Vec::new(),
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            6,
            modforge_core::mod_merge::MergeOptions::default(),
            Some(ModMergePlan::default()),
        );
        assert!(app.merge.mod_plan.is_none(), "stale plan discarded");
        assert_eq!(app.merge.mod_choices.len(), 1, "newer picks preserved");

        // Current landing applies (and resets picks, as a
        // fresh analysis always has).
        let mut app = merge_landing_app();
        app.merge.mod_plan = None;
        app.on_mod_merge_plan(
            false,
            Vec::new(),
            vec!["a".into(), "b".into()],
            crate::pages::MergePlanKind::Mods,
            7,
            modforge_core::mod_merge::MergeOptions::default(),
            Some(ModMergePlan::default()),
        );
        assert!(app.merge.mod_plan.is_some(), "fresh plan applied");
        assert_eq!(app.merge.mod_plan_ids, ["a", "b"]);
    }

    #[test]
    fn merge_check_cancel_landing_keeps_plan_and_picks() {
        let mut app = merge_landing_app();
        app.merge.job = Some(crate::pages::MergeJobState::new(
            crate::pages::MergeJobKind::Check,
            2,
        ));
        app.on_merge_validated(
            false,
            vec!["a".into(), "b".into()],
            7,
            "merged".into(),
            crate::pages::MergePlanKind::Mods,
            true,
            Err(modforge_core::error::Error::msg("merge cancelled")),
        );
        assert!(app.merge.job.is_none());
        assert!(
            app.merge.validation.is_none(),
            "no findings from a cancelled check"
        );
        assert!(app.merge.mod_plan.is_some());
        assert_eq!(app.merge.mod_choices.len(), 1);
    }

    #[test]
    fn splash_renders_without_forge() {
        let ctx = egui::Context::default();
        let (tx, rx) = channel();
        let dir = std::env::temp_dir().join(format!("modforge-smoke-{}", std::process::id()));
        let log = modforge_core::log::LogFile::in_config_dir(&dir);
        render(App::blank(&ctx, tx, rx, log));
    }

    #[test]
    fn settings_save_and_reload_without_forge_do_not_panic() {
        // 0.6.8 panic: Save settings with game-dir/icons changed
        // (or Refresh all) took the forge for reload, then the
        // same frame rendered the rest of Settings via forge().
        let mut app = test_app();
        app.page = Page::Settings;
        app.settings = app.forge.as_ref().unwrap().user_config.clone();
        app.settings.user_name = "tester".to_owned();
        // Valid-enough game dir so save validation passes and
        // the icons toggle reaches reload_all.
        let game =
            std::env::temp_dir().join(format!("modforge-reload-game-{}", std::process::id()));
        std::fs::create_dir_all(game.join("Data")).expect("game Data");
        std::fs::create_dir_all(game.join("Localization")).expect("game Localization");
        std::fs::write(game.join("Data/Tables.pak"), b"").expect("Tables.pak");
        app.settings.game_dir = game.display().to_string();
        // Icons toggle alone triggers reload_all on save.
        app.settings.load_all_icons = !app.forge.as_ref().unwrap().user_config.load_all_icons;
        // Render drives the page; then simulate the click paths
        // directly (kittest click needs the translated label).
        render({
            let mut a = test_app();
            a.page = Page::Settings;
            a
        });
        app.save_settings();
        assert!(
            app.forge.is_some(),
            "reload must not take the forge (no splash lock)"
        );
        assert!(app.busy.is_some(), "reload runs as a busy job");
        // Rendering + save paths stay safe while it runs.
        app.save_current_page();
        let _ = app.game_dir_or_warn();
        render(app);
    }

    #[test]
    fn metadata_mod_pool_kinds_are_not_loaded_until_full() {
        let mut app = test_app();
        let mut m = ModData::new("lua_mod", "Lua Mod", "", "me", "1.0", "2026");
        m.load_level = modforge_core::model::ModLoadLevel::Metadata;
        m.content[modforge_core::inventory::ContentKind::Script] = 2;
        app.forge.as_mut().unwrap().mods.push(m);
        app.forge.as_mut().unwrap().mods_loaded = true;
        for kind in [
            BrowserKind::Items,
            BrowserKind::Storm,
            BrowserKind::Localization,
        ] {
            app.browser.kinds[kind].list.pointed = PageSource::from_mod_index(Some(0));
            assert_eq!(
                app.kind_load_state(kind),
                LoadState::NotLoaded,
                "{kind:?} metadata mod must not read as loaded"
            );
        }
        // In-flight full load reads as Loading.
        app.mod_content_loading.insert("lua_mod".to_owned());
        assert!(matches!(
            app.kind_load_state(BrowserKind::Items),
            LoadState::Loading { .. }
        ));
        app.mod_content_loading.clear();
        // Full load lands: pool kinds read as loaded.
        app.forge.as_mut().unwrap().mods[0].load_level = modforge_core::model::ModLoadLevel::Full;
        assert!(app.kind_load_state(BrowserKind::Items).is_loaded());
        assert!(app.kind_load_state(BrowserKind::Storm).is_loaded());
    }

    #[test]
    fn busy_clears_on_job_done_not_first_result() {
        // Combined jobs (startup auto-load) send several
        // results; busy must survive until JobDone so a second
        // job cannot start over the first.
        let mut app = test_app();
        app.busy = Some("Loading".to_owned());
        let ctx = egui::Context::default();
        let (token, _) = app.files.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                token,
                "x".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send result");
        app.poll_jobs(&ctx);
        assert!(app.busy.is_some(), "result alone must not clear busy");
        assert_eq!(app.files.loaded_source, Some(PageSource::BaseGame));
        assert!(
            app.textures.loaded_source.is_none(),
            "Files landing must not load Textures (independent indexes)"
        );
        app.tx.send(JobMsg::JobDone).expect("send done");
        app.poll_jobs(&ctx);
        assert!(app.busy.is_none());
    }

    #[test]
    fn stale_load_token_never_lands() {
        // Same source, two loads: the older collect finishing
        // after a newer one began (or after an unload) must not
        // overwrite state or resurrect the kind.
        let mut app = test_app();
        let ctx = egui::Context::default();
        let (stale, _) = app.files.load_gate.begin(PageSource::BaseGame);
        let (current, _) = app.files.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                stale,
                "stale".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send stale");
        app.poll_jobs(&ctx);
        assert!(app.files.loaded_source.is_none(), "stale landing dropped");
        assert_eq!(app.files.source_label, "");
        // Unload invalidates the current token too.
        app.files.load_gate.invalidate();
        app.tx
            .send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                current,
                "current".to_owned(),
                Vec::new(),
                0,
                None,
            ))
            .expect("send current");
        app.poll_jobs(&ctx);
        assert!(
            app.files.loaded_source.is_none(),
            "unload wins over in-flight load"
        );
        // A refused spawn restores the in-flight token.
        let (in_flight, _) = app.audio.load_gate.begin(PageSource::BaseGame);
        let (refused, previous) = app.audio.load_gate.begin(PageSource::Mod(0));
        app.audio.load_gate.refused(&refused, previous);
        assert!(app.audio.load_gate.accept(&in_flight));
    }

    #[test]
    fn dirty_raw_xml_clones_only_for_its_own_entry() {
        // The raw detail is shared across kinds: dirty
        // edits for file A must clone/extract as A's edited
        // text, but file B clones as B's raw bytes — never
        // A's XML under B's inner path.
        let mut app = test_app();
        let dir = std::env::temp_dir().join(format!("modforge-dirty-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.xml"), "<root a=\"1\"/>").unwrap();
        std::fs::write(dir.join("b.xml"), "<root b=\"2\"/>").unwrap();
        let entry_a = IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "a.xml".to_owned(),
            13,
            Some(dir.join("a.xml")),
        );
        let entry_b = IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "b.xml".to_owned(),
            13,
            Some(dir.join("b.xml")),
        );
        app.files.detail_entry = Some(entry_a.clone());
        app.files.detail = Some(crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"edited\"/>"),
            novel: Vec::new(),
            saved_text: Some("<root a=\"1\"/>".to_owned()),
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        });
        let (_, bytes_a) = app
            .entry_bytes(FilesTarget::Shared, &entry_a)
            .expect("a bytes");
        assert!(
            String::from_utf8_lossy(&bytes_a).contains("edited"),
            "own entry clones edited XML"
        );
        let (_, bytes_b) = app
            .entry_bytes(FilesTarget::Shared, &entry_b)
            .expect("b bytes");
        assert_eq!(bytes_b, b"<root b=\"2\"/>", "other entry clones raw");
        assert!(app.files.dirty(), "edits kept, not consumed by B's clone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_load_applies_and_rebuilds_filter() {
        // Regression: Load scripts froze, then showed nothing —
        // the pre-load empty filtered indices were restored
        // under the same search key after the synchronous
        // reload cleared the cache mid-frame.
        let mut app = test_app();
        app.set_scripts_pointed(PageSource::BaseGame);
        app.browser.kinds[BrowserKind::Scripts].list.search = String::new();
        app.scripts.filtered_cache = Some((String::new(), Default::default()));
        let (token, _) = app.scripts.load_gate.begin(PageSource::BaseGame);
        let payload = ScriptsPayload {
            token,
            scripts: vec![modforge_core::lua::LuaScript {
                inner: "Scripts/a.lua".to_owned(),
                loose: None,
                pak: None,
                held: None,
            }],
            entry_index: None,
            missing_refs: Vec::new(),
            known_scripts: ["scripts/a.lua".to_owned()].into_iter().collect(),
            entities: None,
        };
        app.apply_scripts_loaded(payload);
        assert!(app.scripts_loaded());
        assert!(app.scripts.filtered_cache.is_none());
        app.ensure_scripts_filtered();
        assert_eq!(
            app.scripts.filtered_cache.as_ref().map(|(_, i)| i.len()),
            Some(1),
            "filtered list must contain the loaded script"
        );
    }

    #[test]
    fn scripts_load_keeps_edits_made_while_loading() {
        let mut app = test_app();
        app.set_scripts_pointed(PageSource::BaseGame);
        app.scripts.dirty = true;
        app.scripts.text = "edited while loading".to_owned();
        app.scripts.loading_discard_text = Some("before".to_owned());
        let (token, _) = app.scripts.load_gate.begin(PageSource::BaseGame);
        app.apply_scripts_loaded(ScriptsPayload {
            token,
            scripts: Vec::new(),
            entry_index: None,
            missing_refs: Vec::new(),
            known_scripts: Default::default(),
            entities: None,
        });
        assert!(app.scripts.dirty, "edits during load must survive");
        assert_eq!(app.scripts.text, "edited while loading");
        assert!(!app.scripts_loaded());
    }

    #[test]
    fn export_completion_keeps_edits_made_during_export() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![ModData::new("my_mod", "My", "", "", "1.0", "")];
        app.mark_unexported(0);
        let snapshot = app.unexported_snapshot("my_mod");
        assert!(snapshot.is_some());
        // Edit lands while the export runs: generation moves.
        app.mark_unexported(0);
        let ctx = egui::Context::default();
        app.tx
            .send(JobMsg::Exported(
                "my_mod".to_owned(),
                snapshot,
                Ok(modforge_core::services::FullExportOutcome::default()),
                None,
            ))
            .expect("send exported");
        app.poll_jobs(&ctx);
        assert!(
            app.unexported.contains_key("my_mod"),
            "edits during export must stay unexported"
        );
        // No edit since the snapshot: completion clears.
        let snapshot = app.unexported_snapshot("my_mod");
        app.tx
            .send(JobMsg::Exported(
                "my_mod".to_owned(),
                snapshot,
                Ok(modforge_core::services::FullExportOutcome::default()),
                None,
            ))
            .expect("send exported");
        app.poll_jobs(&ctx);
        assert!(!app.unexported.contains_key("my_mod"));
    }

    #[test]
    fn rescan_preserves_unexported_mods_and_reconciles_flags() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![
            ModData::new("dirty_mod", "Edited", "", "", "1.0", ""),
            ModData::new("clean_mod", "Old", "", "", "1.0", ""),
            ModData::new("new_mod", "Created in memory", "", "", "1.0", ""),
        ];
        forge.mods_loaded = true;
        app.mark_unexported(0);
        app.mark_unexported(2);
        app.unexported.insert("stranded".to_owned(), 999);
        let old = app.mod_ids();
        // Scan sees on-disk versions plus a just-installed mod;
        // the in-memory-only mod is absent.
        app.apply_mods_loaded(
            vec![
                ModData::new("dirty_mod", "On disk", "", "", "1.0", ""),
                ModData::new("clean_mod", "Fresh", "", "", "1.0", ""),
                ModData::new("installed_mod", "Installed", "", "", "1.0", ""),
            ],
            &old,
        );
        let mods = &app.forge.as_ref().expect("forge").mods;
        let name_of = |id: &str| {
            mods.iter()
                .find(|m| m.id == id)
                .map(|m| m.name.as_str())
                .unwrap_or("<missing>")
        };
        assert_eq!(name_of("dirty_mod"), "Edited", "unexported edits preserved");
        assert_eq!(name_of("clean_mod"), "Fresh", "clean mod rescanned");
        assert_eq!(name_of("new_mod"), "Created in memory", "kept despite scan");
        assert_eq!(name_of("installed_mod"), "Installed");
        assert!(app.unexported.contains_key("dirty_mod"));
        assert!(app.unexported.contains_key("new_mod"));
        assert!(
            !app.unexported.contains_key("stranded"),
            "flag for a vanished mod reconciled away"
        );
        assert!(
            app.toasts
                .iter()
                .any(|t| t.text.contains("Kept unexported edits")),
            "preservation is surfaced, not silent"
        );
    }

    #[test]
    fn mod_form_validates_before_applying() {
        let mut app = test_app();
        let forge = app.forge.as_mut().expect("forge");
        forge.mods = vec![
            ModData::new("my_mod", "My", "", "", "1.0", ""),
            ModData::new("other_mod", "Other", "", "", "1.0", ""),
        ];
        app.edit_mod = Some(0);
        app.mod_form = crate::pages::ModForm::from_mod(&app.forge.as_ref().expect("forge").mods[0]);
        // Duplicate id: export and save both refuse, stored
        // mod untouched (export used to write into other_mod).
        app.mod_form.id = "other_mod".to_owned();
        app.export_clicked(0);
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].id, "my_mod");
        assert!(app.modal.is_none(), "no export preview on duplicate id");
        assert!(!app.save_mod(0));
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].id, "my_mod");
        // Invalid supported version: save refuses pre-apply.
        app.mod_form.id = "my_mod".to_owned();
        app.mod_form.supported = vec!["bogus".to_owned()];
        assert!(!app.save_mod(0));
        assert!(
            app.forge.as_ref().expect("forge").mods[0]
                .supports_game_versions
                .is_empty(),
            "rejected form must not mutate the stored mod"
        );
        // No game dir: save refuses pre-apply too.
        app.mod_form.supported = Vec::new();
        app.mod_form.name = "Renamed".to_owned();
        assert!(!app.save_mod(0));
        assert_eq!(app.forge.as_ref().expect("forge").mods[0].name, "My");
        assert!(app.mod_form_dirty(), "form stays dirty for retry");
    }

    #[test]
    fn mod_form_text_mode_unknowns_dirty_and_invalid_blocks_save() {
        let mut app = test_app();
        let dir =
            std::env::temp_dir().join(format!("modforge-manifest-text-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let mod_dir = game.join("Mods/my_mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        std::fs::write(
            mod_dir.join("mod.manifest"),
            "<kcd_mod custom=\"kept\"><info><name>My</name><modid>my_mod</modid>\
             <version>1.0</version><future_field>keep</future_field></info>\
             <supports><version>1.0</version></supports></kcd_mod>",
        )
        .expect("manifest");
        let forge = app.forge.as_mut().expect("forge");
        forge.user_config.game_dir = game.to_string_lossy().into_owned();
        forge.mods = vec![modforge_core::services::load_mod_manifest(&mod_dir)];
        app.edit_mod = Some(0);
        app.mod_form = crate::pages::ModForm::from_mod(&app.forge.as_ref().expect("forge").mods[0]);
        assert!(!app.mod_form_dirty());
        // Entering text mode (seed = current form
        // rendered, unknowns included) and syncing the
        // unedited seed never dirties.
        let seed =
            modforge_core::services::render_manifest(&app.forge.as_ref().expect("forge").mods[0]);
        assert!(seed.contains("future_field"), "{seed}");
        app.mod_form.text = Some(crate::pages::TextBuffer::new(seed.clone()));
        app.mod_form.sync_from_text();
        assert!(!app.mod_form_dirty(), "mode switch alone is clean");
        // Unknown-only text edit is dirty even though
        // every form field is unchanged.
        let edited = seed.replace(
            "</kcd_mod>",
            "  <brand_new flag=\"yes\">added</brand_new>\n</kcd_mod>",
        );
        app.mod_form.text = Some(crate::pages::TextBuffer::new(edited));
        app.mod_form.sync_from_text();
        assert!(app.mod_form_dirty(), "unknown-only edit is dirty");
        assert!(
            app.dirty_reasons()
                .iter()
                .any(|(_, reason)| reason.contains("manifest text")),
            "dirty reason names the manifest text"
        );
        // Invalid XML: dirty, save blocked, stored mod
        // untouched, text intact for fixing.
        app.mod_form.text = Some(crate::pages::TextBuffer::new("<kcd_mod><info>".to_owned()));
        app.mod_form.sync_from_text();
        assert!(app.mod_form.text_error().is_some());
        assert!(app.mod_form_dirty());
        assert!(!app.save_mod(0), "invalid text blocks save");
        assert_eq!(
            app.mod_form.text.as_ref().expect("buffer").text,
            "<kcd_mod><info>",
            "text kept intact"
        );
        let on_disk = std::fs::read_to_string(mod_dir.join("mod.manifest")).expect("manifest");
        assert!(!on_disk.contains("brand_new"), "nothing written: {on_disk}");
        // Fix the text (unknowns included), switch back
        // to the form, edit a field there, save: both
        // the text unknowns and the form edit land.
        let fixed = seed
            .replace(
                "</kcd_mod>",
                "  <brand_new flag=\"yes\">added</brand_new>\n</kcd_mod>",
            )
            .replace("<name>My</name>", "<name>Text Name</name>");
        app.mod_form.text = Some(crate::pages::TextBuffer::new(fixed));
        app.mod_form.sync_from_text();
        assert!(app.mod_form.text_error().is_none());
        app.mod_form.text = None;
        app.mod_form.name = "Form Name".to_owned();
        assert!(app.save_mod(0), "form save after text edit succeeds");
        let on_disk = std::fs::read_to_string(mod_dir.join("mod.manifest")).expect("manifest");
        for kept in [
            "custom=\"kept\"",
            "<future_field>keep</future_field>",
            "<brand_new flag=\"yes\">added</brand_new>",
            "<name>Form Name</name>",
        ] {
            assert!(on_disk.contains(kept), "{kept} in {on_disk}");
        }
        assert!(!app.mod_form_dirty(), "saved form is clean");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_save_without_cfg_creates_no_cfg() {
        // Saving the manifest of a mod that never had a
        // mod.cfg must not invent a header-only one: the
        // save syncs the (empty) config too, and that sync
        // is a no-op without a file or settings.
        let mut app = test_app();
        let dir =
            std::env::temp_dir().join(format!("modforge-manifest-no-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let mod_dir = game.join("Mods/my_mod");
        std::fs::create_dir_all(&mod_dir).expect("mod dir");
        std::fs::write(
            mod_dir.join("mod.manifest"),
            "<kcd_mod><info><name>My</name><modid>my_mod</modid><version>1.0</version></info></kcd_mod>",
        )
        .expect("manifest");
        let forge = app.forge.as_mut().expect("forge");
        forge.user_config.game_dir = game.to_string_lossy().into_owned();
        let mut m = ModData::new("my_mod", "My", "", "", "1.0", "");
        m.source_folder = Some(mod_dir.clone());
        forge.mods = vec![m];
        app.edit_mod = Some(0);
        app.mod_form = crate::pages::ModForm::from_mod(&app.forge.as_ref().expect("forge").mods[0]);
        app.mod_form.name = "Renamed".to_owned();
        assert!(app.save_mod(0), "manifest save succeeds");
        let manifest = std::fs::read_to_string(mod_dir.join("mod.manifest")).expect("manifest");
        assert!(manifest.contains("Renamed"), "{manifest}");
        let cfg_created = std::fs::read_dir(&mod_dir)
            .expect("mod dir")
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("mod.cfg")
            });
        assert!(!cfg_created, "manifest save invented a mod.cfg");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_confirm_clears_dirty_only_after_success() {
        let mut app = test_app();
        // Same-target script re-open prompts instead of
        // silently discarding (no exemption).
        let dir = std::env::temp_dir().join(format!("modforge-discard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let script = dir.join("a.lua");
        std::fs::write(&script, "orig").expect("script");
        app.scripts.scripts = vec![modforge_core::lua::LuaScript {
            inner: "Scripts/a.lua".to_owned(),
            loose: Some(script),
            pak: None,
            held: None,
        }];
        app.select_kind_entry(BrowserKind::Scripts, 0);
        app.scripts.text = "edited".to_owned();
        app.scripts.dirty = true;
        app.scripts_open(0);
        assert!(app.modal.is_some(), "same-target re-open must prompt");
        assert!(app.scripts.dirty && app.scripts.text == "edited");
        app.modal = None;
        app.run_confirm(ConfirmAction::DiscardPending);
        assert_eq!(app.scripts.text, "orig");
        assert!(!app.scripts.dirty);
        assert!(!app.discard_confirmed, "bypass flag reset after action");

        // Busy-refused load: dirty flag survives the confirm.
        app.materials.dirty = true;
        app.busy = Some("Loading".to_owned());
        app.pending_discard = Some(PendingDiscard::LoadMaterials(dir.clone(), "x".to_owned()));
        app.run_confirm(ConfirmAction::DiscardPending);
        assert!(
            app.materials.dirty,
            "refused spawn must not clear dirty before success"
        );
        app.busy = None;
        app.materials.dirty = false;

        // Landing load applies only for the exact dirty
        // state confirmed at spawn.
        let dirty_detail = || crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"1\"/>"),
            novel: Vec::new(),
            saved_text: None,
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        };
        app.files.detail = Some(dirty_detail());
        let fingerprint = app.files.dirty_fingerprint();
        assert!(fingerprint.is_some());
        let ctx = egui::Context::default();
        let (token, _) = app.files.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                token,
                "x".to_owned(),
                Vec::new(),
                0,
                fingerprint,
            ))
            .expect("send files loaded");
        app.poll_jobs(&ctx);
        assert!(app.files.detail.is_none(), "confirmed discard applied");
        assert_eq!(app.files.loaded_source, Some(PageSource::BaseGame));
        // A stale fingerprint (edits changed since confirm)
        // keeps the dirty detail.
        app.files.detail = Some(dirty_detail());
        let (token, _) = app.files.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::FilesLoaded(
                FilesTarget::Shared,
                token,
                "y".to_owned(),
                Vec::new(),
                0,
                Some("detail:\0<other/>".to_owned()),
            ))
            .expect("send files loaded");
        app.poll_jobs(&ctx);
        assert!(app.files.dirty(), "changed edits kept over landing load");
        assert_eq!(app.files.source_label, "x", "landing refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_button_edits_are_undoable() {
        // Regression: delete/comment-out/add/set-value/clear-
        // duplicates buttons mutated the cfg document without
        // checkpointing, so they never entered undo history.
        use modforge_core::cfg::CfgDocument;
        let mut app = test_app();
        let original = "a=1\nb=2\na=3\n; c=4\nd=5\nd=6\n";
        app.config.doc = Some(CfgDocument::parse(original));
        app.config.history = crate::editors::History::new(app.config.doc.clone().expect("doc set"));
        let render = |app: &App| {
            app.config
                .doc
                .as_ref()
                .expect("doc set")
                .lines
                .iter()
                .map(modforge_core::cfg::CfgLine::render)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let before = render(&app);
        // Comment out, delete, add, set value, clear duplicates:
        // each is one forced undo step.
        assert!(app.config_edit(|doc| doc.comment_out(1)));
        assert!(app.config_edit(|doc| {
            doc.lines.remove(0);
            true
        }));
        app.config_push_line(modforge_core::cfg::CfgLine::Raw("; added".to_owned()));
        app.config_set_line_value(1, "9");
        app.config_clear_duplicates();
        assert!(app.config.history.can_undo());
        assert_ne!(render(&app), before);
        // Undo every step back to the original document.
        let mut steps = 0;
        while let Some(doc) = app.config.history.undo() {
            app.config.doc = Some(doc);
            steps += 1;
            assert!(steps <= 10, "undo loop runaway");
        }
        assert_eq!(steps, 5, "expected one step per button edit, got {steps}");
        assert_eq!(render(&app), before);
        // Redo reapplies.
        assert!(app.config.history.can_redo());
        // A no-op edit adds no step.
        let mut app = test_app();
        app.config.doc = Some(CfgDocument::parse(original));
        app.config.history = crate::editors::History::new(app.config.doc.clone().expect("doc set"));
        assert!(!app.config_edit(|doc| doc.comment_out(3)));
        app.config_set_line_value(0, "1");
        assert!(!app.config.history.can_undo());
    }

    #[test]
    fn dirty_sources_matrix_drives_quit_recovery_and_discard() {
        // Each source alone: quit guard fires, recovery dump
        // names it, and no other source leaks in. This is the
        // matrix the old has_unsaved/recovery_dirty split
        // failed (materials/files/etc. guarded quit only).
        let dirty_detail = || crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"1\"/>"),
            novel: Vec::new(),
            saved_text: None,
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        };
        type MakeDirty = Box<dyn Fn(&mut App)>;
        let cases: Vec<(DirtySource, &str, &str, MakeDirty)> = vec![
            (
                DirtySource::Unexported,
                "Mods",
                "not exported to disk for mod(s) 'my_mod'",
                Box::new(|app| {
                    app.unexported.insert("my_mod".to_owned(), 1);
                }),
            ),
            (
                DirtySource::ItemEditor,
                "Item Edit",
                "Perk 'p1'",
                Box::new(|app| {
                    let entry = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
                    app.open_item_editor(
                        ModItem::new(entry, "p1", "Tables.pak:Libs/Tables/perk.xml"),
                        None,
                    );
                    app.item_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::LangEditor,
                "Localization Edit",
                "'k'",
                Box::new(|app| {
                    app.open_lang_editor_standalone("k".to_owned(), "v".to_owned());
                    app.lang_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::StormEditor,
                "Storm",
                "STORM 'my_storm'",
                Box::new(|app| {
                    let mut items = Vec::new();
                    modforge_core::services::read_items_from_xml(
                        br#"<storm><rules><rule name="r"/></rules></storm>"#,
                        "x.pak:storm.xml",
                        &mut items,
                    );
                    app.open_item_editor(items.remove(0), None);
                    app.storm_editor.as_mut().unwrap().item.id = "my_storm".to_owned();
                    app.storm_editor.as_mut().unwrap().dirty = true;
                }),
            ),
            (
                DirtySource::SingleRawEditor,
                "Single-row raw",
                "Perk 'p1'",
                Box::new(|app| {
                    let entry = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
                    app.single_raw_editor = Some(crate::editors::SingleRawEditor {
                        generation: 1,
                        target: crate::editors::SingleRawTarget::Item {
                            item: ModItem::new(entry, "p1", "Tables.pak:Libs/Tables/perk.xml"),
                            source: None,
                            occurrence: 0,
                        },
                        state: crate::editors::SingleRawState::Loading,
                        text_mode: true,
                        dirty: true,
                        clone_mod: None,
                        history: crate::editors::History::default(),
                    });
                }),
            ),
            (
                DirtySource::Scripts,
                "Browser / Scripts (Lua)",
                "'Scripts/Mods/my_mod.lua' (mod 'my_mod')",
                Box::new(|app| {
                    app.scripts.mod_id = "my_mod".to_owned();
                    app.scripts.scripts = vec![modforge_core::lua::LuaScript {
                        inner: "Scripts/Mods/my_mod.lua".to_owned(),
                        loose: None,
                        pak: None,
                        held: None,
                    }];
                    app.browser.kinds[BrowserKind::Scripts].list.selected_index = Some(0);
                    app.scripts.dirty = true;
                }),
            ),
            (
                DirtySource::Materials,
                "Browser / Materials",
                "no dirty entry recorded",
                Box::new(|app| app.materials.dirty = true),
            ),
            (
                DirtySource::Files,
                "Browser / Files",
                "'Libs/Tables/perk.xml' (loose)",
                Box::new(move |app| {
                    app.files.detail_entry = Some(IndexedFile::from_parts(
                        None,
                        "loose".to_owned(),
                        "Libs/Tables/perk.xml".to_owned(),
                        1,
                        None,
                    ));
                    app.files.detail = Some(dirty_detail());
                }),
            ),
            (
                DirtySource::Textures,
                "Browser / Textures",
                "'Libs/UI/Textures/Icons/perk.dds' (Icons.pak)",
                Box::new(move |app| {
                    app.textures.detail_entry = Some(IndexedFile::from_parts(
                        None,
                        "Icons.pak".to_owned(),
                        "Libs/UI/Textures/Icons/perk.dds".to_owned(),
                        1,
                        None,
                    ));
                    app.textures.detail = Some(dirty_detail());
                }),
            ),
            (
                DirtySource::Adb,
                "Browser / ADB",
                "no dirty entry recorded",
                Box::new(|app| app.adb.dirty = true),
            ),
            (
                DirtySource::Config,
                "Config (.cfg)",
                "'/tmp/user.cfg'",
                Box::new(|app| {
                    app.config.doc = Some(modforge_core::cfg::CfgDocument::parse("a=1\n"));
                    app.config.path = Some(PathBuf::from("/tmp/user.cfg"));
                    app.config.dirty = true;
                }),
            ),
            (
                DirtySource::ModForm,
                "Edit Mods",
                "mod 'my_mod' (My): name changed",
                Box::new(|app| {
                    app.forge.as_mut().unwrap().mods =
                        vec![ModData::new("my_mod", "My", "", "", "1.0", "")];
                    app.edit_mod = Some(0);
                    app.mod_form =
                        crate::pages::ModForm::from_mod(&app.forge.as_ref().unwrap().mods[0]);
                    app.mod_form.name = "Renamed".to_owned();
                }),
            ),
            (
                DirtySource::Loadouts,
                "Loadouts",
                "Savefile 1 — not saved (Save)",
                Box::new(|app| {
                    app.loadouts
                        .add(modforge_core::mods::LoadoutSlot::Save1, "my_mod");
                }),
            ),
            (
                DirtySource::Settings,
                "Settings",
                "user name changed",
                Box::new(|app| {
                    app.settings = app.forge.as_ref().unwrap().user_config.clone();
                    app.settings.user_name = "someone".to_owned();
                }),
            ),
        ];
        assert_eq!(cases.len(), DirtySource::ALL.len(), "matrix covers ALL");
        for (source, page_label, detail, make_dirty) in cases {
            let mut app = test_app();
            // Settings form starts as a clone in a real session;
            // test_app's default may differ from forge config.
            app.settings = app.forge.as_ref().unwrap().user_config.clone();
            assert!(app.dirty_sources().is_empty(), "clean baseline: {source:?}");
            assert!(!app.has_unsaved());
            assert!(app.dirty_reasons().is_empty(), "clean = no reasons");
            assert!(
                !app.unsaved_confirm_body(false).contains('•'),
                "clean popup body has no reason lines"
            );
            make_dirty(&mut app);
            let dirty = app.dirty_sources();
            assert_eq!(
                dirty.iter().collect::<Vec<_>>(),
                vec![source],
                "exactly one source"
            );
            assert!(app.has_unsaved(), "quit guard: {source:?}");
            assert_eq!(app.editors_dirty(), source.is_editor(), "{source:?}");
            // Exact reason: page label + specific detail,
            // verbatim in both popup body and recovery dump.
            let reasons = app.dirty_reasons();
            assert_eq!(reasons.len(), 1, "one reason line: {source:?}");
            assert_eq!(reasons[0].0, source);
            let reason = &reasons[0].1;
            assert!(
                reason.contains(page_label) && reason.contains(detail),
                "reason names page + detail for {source:?}: {reason}"
            );
            assert!(
                app.unsaved_confirm_body(false).contains(reason.as_str()),
                "quit popup lists the reason: {source:?}"
            );
            assert_eq!(
                app.unsaved_confirm_body(true).contains(reason.as_str()),
                source.is_editor(),
                "navigate-back body lists editor reasons only: {source:?}"
            );
            let dump = app.recovery_snapshot_text();
            assert!(
                dump.contains(reason.as_str()),
                "recovery dump reuses the popup wording for {source:?}: {dump}"
            );
            // Discard clearing touches editors only.
            app.discard_editor_sources();
            if source.is_editor() {
                assert!(app.dirty_sources().is_empty(), "editor discarded");
            } else {
                assert!(app.dirty_sources().contains(source), "kept: {source:?}");
            }
        }
    }

    #[test]
    fn dirty_reasons_name_loadout_slot_and_half_and_stack() {
        use modforge_core::mods::LoadoutSlot;
        let mut app = test_app();
        app.settings = app.forge.as_ref().unwrap().user_config.clone();
        assert!(app.dirty_reasons().is_empty(), "clean = no reasons");
        // Both halves outstanding on Savefile 1: changed since
        // the applied baseline and not saved either.
        app.loadout_order_baselines
            .push((LoadoutSlot::Save1, Vec::new()));
        app.loadouts.add(LoadoutSlot::Save1, "my_mod");
        // Saved but not applied on Savefile 2.
        app.loadouts.add(LoadoutSlot::Save2, "other_mod");
        let mut saved = Loadouts::default();
        saved.add(LoadoutSlot::Save2, "other_mod");
        app.loadouts_saved = saved;
        app.loadout_order_baselines
            .push((LoadoutSlot::Save2, Vec::new()));
        // An unrelated source stacks as its own line.
        app.unexported.insert("my_mod".to_owned(), 1);
        let body = app.unsaved_confirm_body(false);
        assert!(
            body.contains("Savefile 1 — not saved (Save) and load order not applied (Apply)"),
            "{body}"
        );
        assert!(
            body.contains("Savefile 2 — saved, but load order not applied (Apply)"),
            "{body}"
        );
        assert!(
            body.contains("not exported to disk for mod(s) 'my_mod'"),
            "{body}"
        );
        assert_eq!(
            app.dirty_reasons().len(),
            3,
            "one line per slot + unexported"
        );
    }

    #[test]
    fn request_close_clean_closes_dirty_asks_first() {
        // Clean: closes immediately, no modal.
        let mut app = test_app();
        app.settings = app.forge.as_ref().unwrap().user_config.clone();
        assert!(!app.has_unsaved());
        app.request_close();
        assert_eq!(app.close_state, CloseState::Closing);
        assert!(app.modal.is_none());

        // Dirty: same confirm as window close, still open;
        // only confirming (QuitAnyway) closes.
        let mut app = test_app();
        app.settings = app.forge.as_ref().unwrap().user_config.clone();
        app.unexported.insert("my_mod".to_owned(), 1);
        app.request_close();
        assert_eq!(app.close_state, CloseState::Open);
        let Some(Modal::Confirm { body, action, .. }) = app.modal.take() else {
            panic!("dirty close must open the confirm modal");
        };
        assert!(matches!(action, ConfirmAction::QuitAnyway));
        assert!(
            body.contains("not exported to disk for mod(s) 'my_mod'"),
            "popup lists the exact reason: {body}"
        );
        app.run_confirm(action);
        assert_eq!(app.close_state, CloseState::Closing);
    }

    #[test]
    fn remap_covers_modals_and_icon_target_verified_by_id() {
        let mut app = test_app();
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("a_mod", "A", "", "", "1.0", ""),
            ModData::new("b_mod", "B", "", "", "1.0", ""),
            ModData::new("c_mod", "C", "", "", "1.0", ""),
        ];
        app.modal = Some(Modal::ExportPreview {
            mod_index: 2,
            body: String::new(),
        });
        app.edit_mod = Some(1);
        // Reorder + drop b_mod: modal follows c_mod, edit clears.
        let old_ids = app.mod_ids();
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("c_mod", "C", "", "", "1.0", ""),
            ModData::new("a_mod", "A", "", "", "1.0", ""),
        ];
        app.remap_after_rescan(&old_ids);
        assert!(matches!(
            app.modal,
            Some(Modal::ExportPreview { mod_index: 0, .. })
        ));
        assert_eq!(app.edit_mod, None);
        // Target vanishes: modal closes instead of retargeting.
        let old_ids = app.mod_ids();
        app.forge.as_mut().expect("forge").mods =
            vec![ModData::new("a_mod", "A", "", "", "1.0", "")];
        app.remap_after_rescan(&old_ids);
        assert!(app.modal.is_none());

        // IconReplaced lands on the id-matched mod after a
        // reorder, and nowhere (no success state) when gone.
        app.forge.as_mut().expect("forge").mods = vec![
            ModData::new("x_mod", "X", "", "", "1.0", ""),
            ModData::new("y_mod", "Y", "", "", "1.0", ""),
        ];
        let ctx = egui::Context::default();
        app.tx
            .send(JobMsg::IconReplaced {
                mod_id: "y_mod".to_owned(),
                icon_id: "apple".to_owned(),
                result: Ok(b"DDS".to_vec()),
            })
            .expect("send icon");
        app.poll_jobs(&ctx);
        let forge = app.forge.as_ref().expect("forge");
        assert!(forge.mods[0].icons().is_empty());
        assert_eq!(forge.mods[1].icons().len(), 1);
        assert!(app.unexported.contains_key("y_mod"));
        app.tx
            .send(JobMsg::IconReplaced {
                mod_id: "gone_mod".to_owned(),
                icon_id: "apple".to_owned(),
                result: Ok(b"DDS".to_vec()),
            })
            .expect("send icon");
        app.poll_jobs(&ctx);
        assert!(!app.unexported.contains_key("gone_mod"));
        assert_eq!(
            app.forge.as_ref().expect("forge").mods[1].icons().len(),
            1,
            "gone target: nothing applied"
        );

        // Trash landing remaps indices instead of shifting them.
        app.edit_mod = Some(1);
        app.tx
            .send(JobMsg::ModTrashed {
                id: "x_mod".to_owned(),
                result: Ok(None),
            })
            .expect("send trashed");
        app.poll_jobs(&ctx);
        assert_eq!(app.mod_ids(), vec!["y_mod".to_owned()]);
        assert_eq!(app.edit_mod, Some(0), "edit follows y_mod");
    }

    #[test]
    fn every_page_renders_empty() {
        for page in Page::ALL {
            let mut app = test_app();
            app.page = page;
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || render(app)));
            assert!(result.is_ok(), "page {page:?} failed to render");
        }
    }

    fn populated_app() -> App {
        let mut app = test_app();
        let perk = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        let mut m = ModData::new(
            "smoke_mod",
            "Smoke Mod ő🐾",
            "desc",
            "tester",
            "1.0",
            "2026",
        );
        m.add_item(ModItem::new(
            perk,
            "smoke_perk",
            "data.pak:Libs/Tables/perk__smoke_mod.xml",
        ));
        if let Some(forge) = &mut app.forge {
            forge.mods.push(m);
            forge.game.add_item(ModItem::new(
                perk,
                "base_perk",
                "Tables.pak:Libs/Tables/perk.xml",
            ));
        }
        // Populated ADB page: one parsed database selected.
        let db = modforge_core::adb::AnimDb::parse_str(
            "<AnimDB FragDef=\"f.xml\" TagDef=\"t.xml\"><FragmentList><Idle><Fragment Tags=\"x\"><AnimLayer><Animation name=\"idle_01\" /></AnimLayer></Fragment></Idle></FragmentList></AnimDB>",
        )
        .expect("smoke adb parses");
        app.adb
            .entries
            .push(AdbEntryState::new(modforge_core::adb::CollectedAdb {
                inner: "Animations/Mannequin/ADB/smoke.adb".to_owned(),
                source: "Animations.pak".to_owned(),
                loose: None,
                pak: None,
                held: None,
                size: 128,
                db,
                lossy: Vec::new(),
            }));
        app.select_kind_entry(BrowserKind::Adb, 0);
        app.adb.loaded_source = Some(PageSource::BaseGame);
        app.adb.source_label = "smoke".to_owned();
        // Populated Audio page: one pak entry selected.
        app.audio.entries.push(CollectedAudio {
            inner: "Localization/Dialog/smoke.ogg".to_owned(),
            source: "English.pak".to_owned(),
            pak: Some(PathBuf::from("English.pak")),
            loose: None,
            size: 2048,
            localization: true,
            held: None,
        });
        app.select_kind_entry(BrowserKind::Audio, 0);
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.audio.source_label = "smoke".to_owned();
        // Populated Files/Textures kinds: a loose folder with
        // a real (complete) DDS selected, so the Textures
        // preview decode + texture upload render too. Unique
        // dir per call: tests run in parallel.
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("modforge-smoke-files-{}-{n}", std::process::id()));
        std::fs::create_dir_all(dir.join("Objects")).expect("smoke files dir");
        let pixels: Vec<u8> = (0..16 * 16).flat_map(|_| [200, 100, 50, 255]).collect();
        let dds = modforge_core::tex::codec::encode_dds(
            &pixels,
            16,
            16,
            modforge_core::tex::codec::Target::Bc3,
            true,
        )
        .expect("smoke dds encodes");
        std::fs::write(dir.join("Objects/smoke_dif.dds"), dds).expect("smoke dds");
        std::fs::write(dir.join("Objects/smoke.xml"), b"<database/>").expect("smoke xml");
        let (entries, skipped) = modforge_core::files::collect_file_index(&dir);
        assert_eq!(skipped, 0);
        let dds_pos = entries.iter().position(|e| e.extension() == "dds");
        // Files and Textures are independent indexes: populate
        // both so the Textures DDS preview render is covered.
        app.textures.entries = entries.clone();
        app.files.entries = entries;
        if let Some(pos) = dds_pos {
            app.select_kind_entry(BrowserKind::Files, pos);
            app.select_kind_entry(BrowserKind::Textures, pos);
        }
        app.files.loaded_source = Some(PageSource::BaseGame);
        app.files.source_label = "smoke".to_owned();
        app.textures.loaded_source = Some(PageSource::BaseGame);
        app.textures.source_label = "smoke".to_owned();
        app
    }

    #[test]
    fn browser_kinds_render_populated_and_empty() {
        // Every kind: populated fixture (items/audio/adb
        // rows) and empty app (Load-button states).
        for kind in BrowserKind::ALL {
            let mut app = populated_app();
            app.page = Page::Browser;
            app.set_browser(kind);
            render(app);
            let mut app = test_app();
            app.page = Page::Browser;
            app.set_browser(kind);
            render(app);
        }
    }

    #[test]
    fn browser_raw_sections_render_expanded() {
        // Phase 3 parity: every kind's detail carries a
        // raw section (row kinds: containing-file note),
        // expanded here so the lazy worker load, placeholder
        // and raw body all render. Collapsed is the default
        // and loads nothing (kind_spec_table_and_load_state).
        for kind in BrowserKind::ALL {
            let mut app = populated_app();
            app.page = Page::Browser;
            for state_kind in BrowserKind::ALL {
                app.browser.kinds[state_kind].raw_expanded = true;
            }
            app.set_browser(kind);
            render(app);
        }
        // Files typed previews: DDS (populated selection)
        // plus an audio file and a material selected in
        // the Files list.
        let mut app = populated_app();
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Files);
        render(app);
    }

    #[test]
    fn row_raw_resolution_lands_and_stale_key_drops() {
        // Phase 4: containing-file resolution runs on a
        // worker keyed by row identity + source; a stale
        // key (another row expanded meanwhile) is dropped,
        // never applied to the wrong row.
        let mut app = populated_app();
        let ctx = egui::Context::default();
        let item = app.forge.as_ref().expect("forge").game.items[0].clone();
        let key = RowRawKey::item(BrowserKind::Items, None, &item);
        app.browser.row_raw = Some(RowRawState::new(
            key.clone(),
            modforge_core::row_anchor::RowAnchor::for_item(&item),
        ));
        let entry = IndexedFile::from_parts(
            Some(PathBuf::from("Tables.pak")),
            "Tables.pak".to_owned(),
            "Libs/Tables/perk.xml".to_owned(),
            42,
            None,
        );
        // Stale: different row identity.
        let stale = RowRawKey::item(
            BrowserKind::Items,
            None,
            &ModItem::new(item.entry, "other", "Tables.pak:Libs/Tables/perk.xml"),
        );
        app.tx
            .send(JobMsg::RowRawResolved(
                stale,
                ContainingFile::Found(Box::new(entry.clone())),
            ))
            .expect("send stale");
        app.poll_jobs(&ctx);
        assert!(
            app.browser
                .row_raw
                .as_ref()
                .is_some_and(|state| state.entry().is_none()),
            "stale resolution dropped"
        );
        app.tx
            .send(JobMsg::RowRawResolved(
                key.clone(),
                ContainingFile::Found(Box::new(entry)),
            ))
            .expect("send resolution");
        app.poll_jobs(&ctx);
        assert_eq!(
            app.browser
                .row_raw
                .as_ref()
                .and_then(|state| state.entry())
                .map(|entry| entry.inner.as_str()),
            Some("Libs/Tables/perk.xml")
        );
        // Dirty raw edits: typed warning says saved version
        // while the row is present, removal when it is not.
        let entry = app
            .browser
            .row_raw
            .as_ref()
            .and_then(|state| state.entry().cloned())
            .expect("resolved entry");
        app.files.detail_entry = Some(entry);
        app.files.detail = Some(crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str(
                "<database><perks><perk perk_id=\"base_perk\"/></perks></database>",
            ),
            novel: Vec::new(),
            saved_text: Some("<database/>".to_owned()),
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        });
        if let Some(state) = &mut app.browser.row_raw {
            state.check = Some(modforge_core::row_anchor::RowCheck::Present);
        }
        assert!(
            app.row_raw_typed_warning(&key)
                .is_some_and(|w| w.contains("saved version")),
            "present row: typed shows saved version"
        );
        if let Some(state) = &mut app.browser.row_raw {
            state.check = Some(modforge_core::row_anchor::RowCheck::Missing);
        }
        assert!(
            app.row_raw_typed_warning(&key)
                .is_some_and(|w| w.contains("remove or rename")),
            "missing row: typed error, raw edits preserved"
        );
        assert!(app.files.dirty(), "raw edits not discarded");
    }

    #[test]
    fn row_raw_save_in_place_refreshes_item_pool() {
        // Phase 4 acceptance: edit raw -> save once -> typed
        // pool reflects it, both sections clean; renaming
        // the row in raw clears the selection with a warning
        // instead of silently keeping a stale row.
        for (edited, kept) in [
            (
                "<database><perks><perk perk_id=\"base_perk\" perk_name=\"Edited\"/></perks></database>",
                true,
            ),
            (
                "<database><perks><perk perk_id=\"renamed\"/></perks></database>",
                false,
            ),
        ] {
            let mut app = populated_app();
            let dir = std::env::temp_dir().join(format!(
                "modforge-row-raw-save-{}-{kept}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("dir");
            let loose = dir.join("perk.xml");
            std::fs::write(&loose, b"<database/>").expect("loose");
            let item = app.forge.as_ref().expect("forge").game.items[0].clone();
            app.page = Page::Browser;
            app.set_browser(BrowserKind::Items);
            app.set_selected_item(Some(item.clone()));
            let key = RowRawKey::item(BrowserKind::Items, None, &item);
            let entry = IndexedFile::from_parts(
                None,
                "loose".to_owned(),
                "Libs/Tables/perk.xml".to_owned(),
                edited.len() as u64,
                Some(loose),
            );
            let mut state = RowRawState::new(
                key,
                modforge_core::row_anchor::RowAnchor::for_item(&item),
            );
            state.resolution = RowRawResolution::Found(entry.clone());
            app.browser.row_raw = Some(state);
            app.files.detail_entry = Some(entry);
            app.files.detail = Some(crate::pages::FileDetail {
                preview: crate::pages::FilePreview::Note("x".to_owned()),
                xml: modforge_core::files::GenericXml::parse_str(edited),
                novel: Vec::new(),
                saved_text: Some("<database/>".to_owned()),
                dirty: true,
                show_raw: false,
                text: None,
                hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
            });
            app.save_file_xml(FilesTarget::Shared);
            assert!(!app.files.dirty(), "raw section clean after save");
            let pool = &app.forge.as_ref().expect("forge").game.items;
            if kept {
                assert_eq!(
                    app.selected_item().map(|i| i.id.as_str()),
                    Some("base_perk"),
                    "selection re-selected from refreshed pool"
                );
                assert!(
                    pool.iter().any(|i| i.id == "base_perk"
                        && i.attr_string("perk_name").as_deref() == Some("Edited")),
                    "typed pool reflects raw edit: {pool:?}"
                );
            } else {
                assert!(app.selected_item().is_none(), "renamed row clears selection");
                assert!(pool.iter().any(|i| i.id == "renamed"));
                assert!(
                    app.toasts
                        .iter()
                        .any(|t| t.text.contains("no longer in the saved file")),
                    "removal reported, not silent"
                );
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn row_raw_save_in_place_refreshes_lang_pool() {
        let mut app = populated_app();
        let dir =
            std::env::temp_dir().join(format!("modforge-row-raw-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let loose = dir.join("text.xml");
        std::fs::write(&loose, b"<Table/>").expect("loose");
        if let Some(forge) = &mut app.forge {
            forge
                .game
                .localizations
                .entry(Language::ENGLISH)
                .or_default()
                .insert("k1".to_owned(), "old".to_owned());
        }
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Localization);
        app.set_lang_selected(Some(("k1".to_owned(), "old".to_owned(), Vec::new())));
        let key = RowRawKey::Lang {
            source: None,
            language: Language::ENGLISH,
            key: "k1".to_owned(),
        };
        let entry = IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "Localization/English/text.xml".to_owned(),
            64,
            Some(loose),
        );
        let mut state = RowRawState::new(
            key,
            modforge_core::row_anchor::RowAnchor::for_lang_key("k1"),
        );
        state.resolution = RowRawResolution::Found(entry.clone());
        app.browser.row_raw = Some(state);
        app.files.detail_entry = Some(entry);
        app.files.detail = Some(crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str(
                "<Table><Row><Cell>k1</Cell><Cell>k1</Cell><Cell>new</Cell></Row></Table>",
            ),
            novel: Vec::new(),
            saved_text: Some("<Table/>".to_owned()),
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        });
        app.save_file_xml(FilesTarget::Shared);
        assert!(!app.files.dirty());
        assert_eq!(
            app.forge.as_ref().expect("forge").game.localizations[&Language::ENGLISH]["k1"],
            "new",
            "typed pool reflects raw edit"
        );
        assert_eq!(
            app.lang_selected().map(|(_, value, _)| value.as_str()),
            Some("new"),
            "selected value refreshed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Build a ready single-row raw editor over a loose
    /// containing file, the way the worker landing does.
    fn single_raw_ready_editor(
        target: crate::editors::SingleRawTarget,
        entry: IndexedFile,
        bytes: &[u8],
    ) -> crate::editors::SingleRawEditor {
        use modforge_core::row_anchor::RowAnchor;
        use modforge_core::single_raw::Occurrence;
        let (anchor, occurrence) = match &target {
            crate::editors::SingleRawTarget::Item {
                item, occurrence, ..
            } => (RowAnchor::for_item(item), Occurrence::Nth(*occurrence)),
            crate::editors::SingleRawTarget::Lang { key, .. } => {
                (RowAnchor::for_lang_key(key), Occurrence::Last)
            }
        };
        let scoped = modforge_core::single_raw::extract_scoped(bytes, &anchor, occurrence).unwrap();
        let text = scoped.text();
        let (form, baseline_row) = match &target {
            crate::editors::SingleRawTarget::Item { item, .. } => {
                let validated =
                    modforge_core::single_raw::validate_item_text(&text, item, &scoped).unwrap();
                (
                    crate::editors::SingleRawForm::Item(validated.item),
                    validated.row,
                )
            }
            crate::editors::SingleRawTarget::Lang { .. } => {
                let validated =
                    modforge_core::single_raw::validate_lang_text(&text, &scoped).unwrap();
                (
                    crate::editors::SingleRawForm::Lang {
                        key: validated.key,
                        value: validated.value,
                    },
                    validated.row,
                )
            }
        };
        crate::editors::SingleRawEditor {
            generation: 1,
            target,
            state: crate::editors::SingleRawState::Ready(Box::new(
                crate::editors::SingleRawReady {
                    entry,
                    scoped,
                    original_text: text.clone(),
                    buffer: crate::pages::TextBuffer::new(text.clone()),
                    form,
                    baseline_row,
                    anchor,
                    occurrence,
                    stale_note: None,
                },
            )),
            text_mode: true,
            dirty: false,
            clone_mod: None,
            history: crate::editors::History::new(text),
        }
    }

    #[test]
    fn single_raw_save_in_place_splices_and_refreshes_pool() {
        let mut app = populated_app();
        let dir =
            std::env::temp_dir().join(format!("modforge-single-raw-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let loose = dir.join("perk.xml");
        let table = "<database>\n  <perks>\n    \
            <perk perk_id=\"base_perk\" perk_name=\"Old\"/>\n    \
            <perk perk_id=\"sibling\" perk_name=\"Keep\"/>\n  \
            </perks>\n</database>\n";
        std::fs::write(&loose, table).expect("loose");
        let item = app.forge.as_ref().expect("forge").game.items[0].clone();
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Items);
        app.set_selected_item(Some(item.clone()));
        let entry = IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "Libs/Tables/perk.xml".to_owned(),
            table.len() as u64,
            Some(loose.clone()),
        );
        app.single_raw_editor = Some(single_raw_ready_editor(
            crate::editors::SingleRawTarget::Item {
                item,
                source: None,
                occurrence: 0,
            },
            entry,
            table.as_bytes(),
        ));
        // Scoped text: wrapper shown, sibling absent.
        let editor = app.single_raw_editor.as_mut().unwrap();
        let crate::editors::SingleRawState::Ready(ready) = &mut editor.state else {
            panic!("ready");
        };
        assert!(ready.buffer.text.contains("<database>"));
        assert!(ready.buffer.text.contains("<perks>"));
        assert!(!ready.buffer.text.contains("sibling"));
        ready.buffer.text = ready.buffer.text.replace("Old", "Edited");
        editor.sync_from_text();
        assert!(editor.dirty);
        // Undo restores the loaded text (clean), redo the edit.
        editor.history_step(true);
        assert!(!editor.dirty, "undo to loaded text is clean");
        editor.history_step(false);
        assert!(editor.dirty, "redo restores the edit");
        app.save_single_raw();
        assert!(
            !app.single_raw_editor.as_ref().unwrap().dirty,
            "clean after save"
        );
        assert_eq!(
            std::fs::read_to_string(&loose).unwrap(),
            table.replace("Old", "Edited"),
            "siblings/headers byte-identical"
        );
        let pool = &app.forge.as_ref().expect("forge").game.items;
        assert!(
            pool.iter()
                .any(|i| i.id == "base_perk"
                    && i.attr_string("perk_name").as_deref() == Some("Edited")),
            "typed pool reflects scoped save"
        );
        assert_eq!(
            app.selected_item().map(|i| i.id.as_str()),
            Some("base_perk"),
            "selection re-selected from refreshed pool"
        );
        // Invalid text blocks save, text and file intact.
        let editor = app.single_raw_editor.as_mut().unwrap();
        let crate::editors::SingleRawState::Ready(ready) = &mut editor.state else {
            panic!("ready");
        };
        ready.buffer.text =
            "<database><perks><perk perk_id=\"base_perk\"></perks></database>".to_owned();
        editor.sync_from_text();
        assert!(editor.dirty, "invalid text is unsaved work");
        app.save_single_raw();
        assert!(app.single_raw_editor.as_ref().unwrap().dirty);
        assert_eq!(
            std::fs::read_to_string(&loose).unwrap(),
            table.replace("Old", "Edited"),
            "invalid save wrote nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_raw_lang_save_in_place_refreshes_pool() {
        let mut app = populated_app();
        let dir =
            std::env::temp_dir().join(format!("modforge-single-raw-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let loose = dir.join("text.xml");
        let table = "<Table>\n  \
            <Row><Cell>k1</Cell><Cell>k1</Cell><Cell>old</Cell></Row>\n  \
            <Row><Cell>k2</Cell><Cell>k2</Cell><Cell>keep</Cell></Row>\n\
            </Table>\n";
        std::fs::write(&loose, table).expect("loose");
        if let Some(forge) = &mut app.forge {
            forge
                .game
                .localizations
                .entry(Language::ENGLISH)
                .or_default()
                .insert("k1".to_owned(), "old".to_owned());
        }
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Localization);
        app.set_lang_selected(Some(("k1".to_owned(), "old".to_owned(), Vec::new())));
        let entry = IndexedFile::from_parts(
            None,
            "loose".to_owned(),
            "text__test.xml".to_owned(),
            table.len() as u64,
            Some(loose.clone()),
        );
        app.single_raw_editor = Some(single_raw_ready_editor(
            crate::editors::SingleRawTarget::Lang {
                key: "k1".to_owned(),
                value: "old".to_owned(),
                language: Language::ENGLISH,
                source: None,
            },
            entry,
            table.as_bytes(),
        ));
        let editor = app.single_raw_editor.as_mut().unwrap();
        let crate::editors::SingleRawState::Ready(ready) = &mut editor.state else {
            panic!("ready");
        };
        assert!(ready.buffer.text.contains("<Table>"));
        assert!(!ready.buffer.text.contains("keep"), "no siblings");
        ready.buffer.text = ready.buffer.text.replace("old", "new");
        editor.sync_from_text();
        app.save_single_raw();
        assert_eq!(
            std::fs::read_to_string(&loose).unwrap(),
            table.replace("old", "new")
        );
        assert_eq!(
            app.forge.as_ref().expect("forge").game.localizations[&Language::ENGLISH]["k1"],
            "new"
        );
        assert_eq!(
            app.lang_selected().map(|(_, value, _)| value.as_str()),
            Some("new")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_raw_landing_stale_generation_drops() {
        let mut app = test_app();
        let entry = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        app.single_raw_editor = Some(crate::editors::SingleRawEditor {
            generation: 2,
            target: crate::editors::SingleRawTarget::Item {
                item: ModItem::new(entry, "p1", "Tables.pak:Libs/Tables/perk.xml"),
                source: None,
                occurrence: 0,
            },
            state: crate::editors::SingleRawState::Loading,
            text_mode: false,
            dirty: false,
            clone_mod: None,
            history: crate::editors::History::default(),
        });
        app.on_single_raw_loaded(1, Err("stale".to_owned()));
        assert!(
            matches!(
                app.single_raw_editor.as_ref().unwrap().state,
                crate::editors::SingleRawState::Loading
            ),
            "stale landing dropped"
        );
        app.on_single_raw_loaded(2, Err("not on disk".to_owned()));
        assert!(
            matches!(
                &app.single_raw_editor.as_ref().unwrap().state,
                crate::editors::SingleRawState::Failed(message) if message == "not on disk"
            ),
            "current landing applied"
        );
    }

    #[test]
    fn single_raw_page_renders_form_and_text() {
        for text_mode in [false, true] {
            let mut app = populated_app();
            let item = app.forge.as_ref().expect("forge").game.items[0].clone();
            let table = "<database><perks>\
                <perk perk_id=\"base_perk\" perk_name=\"Old\"/>\
                </perks></database>";
            let entry = IndexedFile::from_parts(
                Some(PathBuf::from("Tables.pak")),
                "Tables.pak".to_owned(),
                "Libs/Tables/perk.xml".to_owned(),
                table.len() as u64,
                None,
            );
            let mut editor = single_raw_ready_editor(
                crate::editors::SingleRawTarget::Item {
                    item,
                    source: None,
                    occurrence: 0,
                },
                entry,
                table.as_bytes(),
            );
            editor.text_mode = text_mode;
            app.single_raw_editor = Some(editor);
            app.page = Page::SingleRaw;
            render(app);
            // Same for a localisation entry (key/value form).
            let mut app = populated_app();
            let table = "<Table>\
                <Row><Cell>k1</Cell><Cell>k1</Cell><Cell>old</Cell></Row>\
                </Table>";
            let entry = IndexedFile::from_parts(
                None,
                "loose".to_owned(),
                "text__test.xml".to_owned(),
                table.len() as u64,
                None,
            );
            let mut editor = single_raw_ready_editor(
                crate::editors::SingleRawTarget::Lang {
                    key: "k1".to_owned(),
                    value: "old".to_owned(),
                    language: Language::ENGLISH,
                    source: None,
                },
                entry,
                table.as_bytes(),
            );
            editor.text_mode = text_mode;
            app.single_raw_editor = Some(editor);
            app.page = Page::SingleRaw;
            render(app);
        }
    }

    #[test]
    fn single_raw_occurrence_tells_duplicates_apart() {
        let entry = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        let row = |name: &str| {
            let mut item = ModItem::new(entry, "dup", "Tables.pak:Libs/Tables/perk.xml");
            if let Some(attrs) = item.attributes_mut() {
                attrs.push(modforge_core::model::Attribute::string("perk_name", name));
            }
            item
        };
        let pool = vec![row("first"), row("second")];
        assert_eq!(crate::editors::single_raw_occurrence(&pool, &pool[0]), 0);
        assert_eq!(crate::editors::single_raw_occurrence(&pool, &pool[1]), 1);
    }

    #[test]
    fn navigate_browser_lands_on_kind_without_legacy_pages() {
        // Phase 5 decision: legacy per-kind Page variants
        // deleted; kinds are reached via navigate_browser /
        // goto. Page::Storm stays (STORM editor page).
        let mut app = test_app();
        for kind in BrowserKind::ALL {
            app.navigate_browser(kind);
            assert_eq!(app.page, Page::Browser);
            assert_eq!(app.browser.kind, kind);
        }
        // Each kind's search/type/selection is its own and
        // switches restore it instead of overwriting. Only
        // Textures gets a first-visit type-filter preset.
        app.set_browser(BrowserKind::Scripts);
        assert_eq!(app.browser.kinds[BrowserKind::Scripts].list.type_filter, "");
        app.browser.kinds[BrowserKind::Scripts].list.search = "quest".to_owned();
        app.browser.kinds[BrowserKind::Scripts].list.type_filter = "lua".to_owned();
        app.set_browser(BrowserKind::Textures);
        // Textures has its own state/index, independent of Files.
        assert_eq!(
            app.browser.kinds[BrowserKind::Textures].list.type_filter,
            modforge_core::files::TEXTURES_TYPE_FILTER
        );
        assert_eq!(app.browser.kinds[BrowserKind::Textures].list.search, "");
        app.browser.kinds[BrowserKind::Textures].list.search = "icon".to_owned();
        // Re-selecting the current kind changes nothing.
        app.set_browser(BrowserKind::Textures);
        assert_eq!(
            app.browser.kinds[BrowserKind::Textures].list.type_filter,
            modforge_core::files::TEXTURES_TYPE_FILTER
        );
        assert_eq!(app.browser.kinds[BrowserKind::Textures].list.search, "icon");
        app.set_browser(BrowserKind::Files);
        assert_eq!(app.browser.kinds[BrowserKind::Files].list.type_filter, "");
        assert_eq!(app.browser.kinds[BrowserKind::Files].list.search, "");
        // Back to Textures/Scripts: their own state returns,
        // Files state was never modified by visiting them.
        app.set_browser(BrowserKind::Textures);
        assert_eq!(app.browser.kinds[BrowserKind::Textures].list.search, "icon");
        app.set_browser(BrowserKind::Scripts);
        assert_eq!(app.browser.kinds[BrowserKind::Scripts].list.search, "quest");
        assert_eq!(
            app.browser.kinds[BrowserKind::Scripts].list.type_filter,
            "lua"
        );
        // Items vs Storm: separate search/type state.
        app.set_browser(BrowserKind::Items);
        app.browser.kinds[BrowserKind::Items].list.search = "sword".to_owned();
        app.set_browser(BrowserKind::Storm);
        assert!(app
            .item_type_filter()
            .is_some_and(modforge_core::model::ItemEntry::is_storm));
        assert_eq!(app.browser.kinds[BrowserKind::Storm].list.search, "");
        app.browser.kinds[BrowserKind::Storm].list.search = "rain".to_owned();
        app.set_browser(BrowserKind::Items);
        assert!(app.item_type_filter().is_none());
        assert_eq!(app.browser.kinds[BrowserKind::Items].list.search, "sword");
        app.set_browser(BrowserKind::Storm);
        assert_eq!(app.browser.kinds[BrowserKind::Storm].list.search, "rain");
        // Dirty state survives kind switches untouched.
        app.scripts.dirty = true;
        app.materials.dirty = true;
        app.set_browser(BrowserKind::Audio);
        app.set_browser(BrowserKind::Files);
        assert!(app.scripts.dirty && app.materials.dirty);
    }

    // ── Browser rework Phase 0: characterization ─────────────
    // Pin the behavior the scaffold/state rework must preserve
    // (plan: modforge-browser-rework-plan.md §8 Phase 0).
    // Where current behavior is a known bug, the test asserts
    // the target behavior and is ignored with the phase that
    // un-ignores it, instead of pinning the bug as spec.

    fn audio_entry(inner: &str) -> CollectedAudio {
        CollectedAudio {
            inner: inner.to_owned(),
            source: "English.pak".to_owned(),
            pak: Some(PathBuf::from("English.pak")),
            loose: None,
            size: 1,
            localization: false,
            held: None,
        }
    }

    #[test]
    fn browser_kind_state_isolation_all_kinds() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.page = Page::Browser;
        // One list per kind. Set user's
        // search/type/selection/source on each.
        for kind in BrowserKind::ALL {
            app.set_browser(kind);
            let list = &mut app.browser.kinds[kind].list;
            list.search = format!("kind-{kind:?}");
            list.type_filter = format!("type-{kind:?}");
            list.set_selection(
                SelectionId::file(&format!("{kind:?}.xml"), "Tables.pak"),
                kind as usize,
            );
            list.pointed = PageSource::Mod(kind as usize);
        }
        for kind in BrowserKind::ALL {
            app.set_browser(kind);
            let list = &app.browser.kinds[kind].list;
            assert_eq!(list.search, format!("kind-{kind:?}"), "{kind:?} search");
            assert_eq!(
                list.type_filter,
                format!("type-{kind:?}"),
                "{kind:?} type filter"
            );
            assert_eq!(
                list.selected_index,
                Some(kind as usize),
                "{kind:?} selection"
            );
            assert_eq!(
                list.pointed,
                PageSource::Mod(kind as usize),
                "{kind:?} source"
            );
        }
        // Kind extras/snapshots: switching through every
        // kind must not rewrite any of it.
        app.set_lang_source(Some(1));
        app.browser.kinds[BrowserKind::Localization].list.search = "lang-q".to_owned();
        app.set_lang_selected(Some((
            "lang_key_x".to_owned(),
            "value".to_owned(),
            Vec::new(),
        )));
        let perk = modforge_core::model::ItemEntry::by_class("Perk").expect("Perk entry");
        app.set_browser(BrowserKind::Items);
        app.browser.kinds[BrowserKind::Items].list.search = "sword".to_owned();
        app.set_item_source_for(BrowserKind::Items, Some(1));
        app.set_selected_item_for(
            BrowserKind::Items,
            Some(ModItem::new(perk, "item_sel", "Tables.pak:x.xml")),
        );
        app.set_browser(BrowserKind::Storm);
        app.browser.kinds[BrowserKind::Storm].list.search = "rain".to_owned();
        app.set_item_source_for(BrowserKind::Storm, Some(2));
        app.set_selected_item_for(
            BrowserKind::Storm,
            Some(ModItem::new(perk, "storm_sel", "Tables.pak:y.xml")),
        );
        for kind in BrowserKind::ALL {
            app.set_browser(kind);
        }
        assert_eq!(
            app.browser.kinds[BrowserKind::Localization].list.search,
            "lang-q"
        );
        assert_eq!(app.lang_source(), Some(1));
        assert_eq!(
            app.lang_selected().map(|(k, _, _)| k.as_str()),
            Some("lang_key_x")
        );
        app.set_browser(BrowserKind::Items);
        assert_eq!(app.browser.kinds[BrowserKind::Items].list.search, "sword");
        assert_eq!(app.item_source(), Some(1));
        assert_eq!(app.selected_item().map(|i| i.id.as_str()), Some("item_sel"));
        app.set_browser(BrowserKind::Storm);
        assert_eq!(app.browser.kinds[BrowserKind::Storm].list.search, "rain");
        assert_eq!(app.item_source(), Some(2));
        assert_eq!(
            app.selected_item().map(|i| i.id.as_str()),
            Some("storm_sel")
        );
        // No swapping: mutating current kind leaves others.
        app.browser.kinds[BrowserKind::Storm].list.search = "changed".to_owned();
        assert_eq!(app.browser.kinds[BrowserKind::Items].list.search, "sword");
    }

    #[test]
    fn browser_kind_switch_preserves_list_state() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.page = Page::Browser;
        for (kind, search, selected) in [
            (BrowserKind::Audio, "song", 2),
            (BrowserKind::Materials, "wood", 3),
            (BrowserKind::Adb, "idle", 4),
            (BrowserKind::Scripts, "quest", 5),
            (BrowserKind::Textures, "icon", 6),
        ] {
            let list = &mut app.browser.kinds[kind].list;
            list.search = search.to_owned();
            list.selected_index = Some(selected);
            list.pointed = PageSource::Mod(1);
            app.browser.kinds[kind].raw_expanded = true;
            app.set_browser(kind);
            // Away and back: list/search/selection/source
            // and raw-section expansion are exactly as left.
            app.set_browser(BrowserKind::Files);
            app.set_browser(kind);
            assert_eq!(app.browser.kinds[kind].list.search, search, "{kind:?}");
            assert_eq!(app.selected_index(kind), Some(selected));
            assert_eq!(
                app.browser.kinds[kind].list.pointed,
                PageSource::Mod(1),
                "{kind:?} source"
            );
            assert!(app.browser.kinds[kind].raw_expanded, "{kind:?} raw");
        }
    }

    #[test]
    fn row_kinds_keep_their_own_list() {
        // No Files-list fallback for row kinds: their one
        // list keeps search/type/selection across switches,
        // no xml type preset is applied, and raw-section
        // expansion is remembered per kind.
        let mut app = test_app();
        app.page = Page::Browser;
        for kind in [
            BrowserKind::Items,
            BrowserKind::Storm,
            BrowserKind::Localization,
        ] {
            app.set_browser(kind);
            app.browser.kinds[kind].list.search = "sword".to_owned();
            app.browser.kinds[kind].raw_expanded = true;
            app.set_browser(BrowserKind::Files);
            app.set_browser(kind);
            assert_eq!(app.browser.kinds[kind].list.search, "sword", "{kind:?}");
            assert_eq!(
                app.browser.kinds[kind].list.type_filter, "",
                "{kind:?} no Files preset"
            );
            assert!(app.browser.kinds[kind].raw_expanded, "{kind:?} raw");
            assert!(
                !app.browser.kinds[BrowserKind::Files].raw_expanded,
                "raw expansion is per kind"
            );
        }
    }

    #[test]
    fn browser_switch_source_change_and_relation_load_nothing() {
        use crate::pages::{AttrLink, PageSource};
        let mut app = test_app();
        app.page = Page::Browser;
        let assert_unloaded = |app: &App| {
            assert!(app.busy.is_none(), "no job spawned");
            assert!(app.files.loaded_source.is_none());
            assert!(app.textures.loaded_source.is_none());
            assert!(app.audio.loaded_source.is_none());
            assert!(app.materials.loaded_source.is_none());
            assert!(app.adb.loaded_source.is_none());
            assert!(!app.scripts_loaded());
            assert!(!app.files.load_gate.is_loading());
            assert!(!app.textures.load_gate.is_loading());
            assert!(!app.audio.load_gate.is_loading());
            assert!(!app.materials.load_gate.is_loading());
            assert!(!app.adb.load_gate.is_loading());
            assert!(!app.scripts.load_gate.is_loading());
            assert!(
                !app.forge.as_ref().expect("forge").game_data_loaded,
                "game data not autoloaded"
            );
        };
        for kind in BrowserKind::ALL {
            app.set_browser(kind);
        }
        assert_unloaded(&app);
        // Selector changes only point at a source.
        for kind in BrowserKind::ALL {
            app.browser.kinds[kind].list.pointed = PageSource::Mod(0);
        }
        for kind in BrowserKind::ALL {
            app.set_browser(kind);
        }
        assert_unloaded(&app);
        // Relation jumps preset search/selection only; the
        // target kind's Load button is the next click.
        app.set_item_source_for(BrowserKind::Items, Some(0));
        app.browser.last_item_kind = BrowserKind::Items;
        for (link, kind) in [
            (AttrLink::Item("perk_x".to_owned()), BrowserKind::Items),
            (
                AttrLink::Localization("lang_key_x".to_owned()),
                BrowserKind::Localization,
            ),
            (
                AttrLink::Texture("Icons/icon.dds".to_owned()),
                BrowserKind::Textures,
            ),
            (
                AttrLink::File("Objects/model.cgf".to_owned()),
                BrowserKind::Files,
            ),
            (AttrLink::Audio("music.ogg".to_owned()), BrowserKind::Audio),
            (
                AttrLink::Script("quest.lua".to_owned()),
                BrowserKind::Scripts,
            ),
            (
                AttrLink::Material("wood.mtl".to_owned()),
                BrowserKind::Materials,
            ),
            (AttrLink::Adb("idle.adb".to_owned()), BrowserKind::Adb),
        ] {
            app.goto_relation(&link);
            assert_eq!(app.browser.kind, kind, "{link:?}");
            assert_eq!(app.page, Page::Browser);
            assert_unloaded(&app);
        }
    }

    #[test]
    fn dirty_unload_refuses_and_kinds_unload_independently() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.materials.dirty = true;
        app.materials.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Materials));
        assert!(app.materials.dirty, "dirty materials kept");
        assert_eq!(app.materials.loaded_source, Some(PageSource::BaseGame));
        app.adb.dirty = true;
        app.adb.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Adb));
        assert!(app.adb.dirty && app.adb.loaded_source.is_some());
        app.scripts.dirty = true;
        app.set_scripts_pointed(PageSource::BaseGame);
        app.scripts.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Scripts));
        assert!(app.scripts.dirty && app.scripts_loaded());
        let dirty_detail = || crate::pages::FileDetail {
            preview: crate::pages::FilePreview::Note("x".to_owned()),
            xml: modforge_core::files::GenericXml::parse_str("<root a=\"edited\"/>"),
            novel: Vec::new(),
            saved_text: Some("<root a=\"1\"/>".to_owned()),
            dirty: true,
            show_raw: false,
            text: None,
            hex_only: false,
            movie: None,
            crch: None,
            binary_note: None,
        };
        app.files.detail = Some(dirty_detail());
        app.files.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Files));
        assert!(app.files.dirty(), "dirty files detail kept");
        assert!(app.files.loaded_source.is_some());
        app.textures.detail = Some(dirty_detail());
        app.textures.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Textures));
        assert!(app.textures.dirty() && app.textures.loaded_source.is_some());
        assert!(
            app.toasts.iter().any(|t| t.text.contains("Unload refused")),
            "refusal is reported, not silent"
        );
        // Clean unload frees only its own kind: Files and
        // Textures indexes are independent both ways.
        let mut app = test_app();
        app.files.loaded_source = Some(PageSource::BaseGame);
        app.textures.loaded_source = Some(PageSource::BaseGame);
        app.materials.loaded_source = Some(PageSource::BaseGame);
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Files));
        assert!(app.files.loaded_source.is_none());
        assert!(app.textures.loaded_source.is_some(), "textures stay loaded");
        app.unload_kind(UnloadTarget::Kind(BrowserKind::Textures));
        assert!(app.textures.loaded_source.is_none());
        assert!(
            app.materials.loaded_source.is_some(),
            "materials stay loaded"
        );
    }

    #[test]
    fn pending_selection_waits_for_load_then_lands() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.browser.pending_selection = Some(PendingSelection {
            kind: BrowserKind::Audio,
            identity: GotoIdentity::InnerExact("Music/b.ogg".to_owned()),
            source: PageSource::BaseGame,
        });
        app.apply_pending_selection();
        assert!(
            app.browser.pending_selection.is_some(),
            "not loaded yet: jump waits, selects nothing"
        );
        assert_eq!(app.selected_index(BrowserKind::Audio), None);
        app.audio.entries = vec![audio_entry("Music/a.ogg"), audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.apply_pending_selection();
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            Some(1),
            "lands on the named row"
        );
        assert!(app.browser.pending_selection.is_none());
        // Loaded but absent: jump clears, selection untouched
        // (never a namesake / different row).
        app.browser.pending_selection = Some(PendingSelection {
            kind: BrowserKind::Audio,
            identity: GotoIdentity::InnerExact("Music/missing.ogg".to_owned()),
            source: PageSource::BaseGame,
        });
        app.apply_pending_selection();
        assert!(app.browser.pending_selection.is_none());
        assert_eq!(app.selected_index(BrowserKind::Audio), Some(1));
    }

    #[test]
    fn pending_selection_never_selects_wrong_source_namesake() {
        use crate::pages::PageSource;
        let mut app = test_app();
        // Entries are the base game's; the jump points at a
        // mod source that has not loaded yet.
        app.audio.entries = vec![audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.browser.kinds[BrowserKind::Audio].list.pointed = PageSource::Mod(0);
        app.browser.pending_selection = Some(PendingSelection {
            kind: BrowserKind::Audio,
            identity: GotoIdentity::InnerExact("Music/b.ogg".to_owned()),
            source: PageSource::Mod(0),
        });
        app.apply_pending_selection();
        assert!(app.browser.pending_selection.is_some(), "jump still waits");
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            None,
            "no wrong-source namesake"
        );
    }

    #[test]
    fn pending_selection_not_found_is_reported() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.audio.entries = vec![audio_entry("Music/a.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.browser.pending_selection = Some(PendingSelection {
            kind: BrowserKind::Audio,
            identity: GotoIdentity::InnerExact("Music/missing.ogg".to_owned()),
            source: PageSource::BaseGame,
        });
        app.apply_pending_selection();
        assert!(
            app.toasts.iter().any(|t| t.text.contains("missing.ogg")),
            "not-found jump must say so"
        );
    }

    #[test]
    fn goto_relation_never_loads_and_pending_lands_after_load() {
        use crate::pages::PageSource;
        // Relation (Never): unloaded target keeps pending
        // selection + Load button, selects nothing, loads
        // nothing; deliberate load landing selects the row.
        let mut app = test_app();
        app.page = Page::Browser;
        app.goto_relation(&crate::pages::AttrLink::Audio("Music/b.ogg".to_owned()));
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        assert!(app.browser.pending_selection.is_some(), "pending waits");
        assert_eq!(app.selected_index(BrowserKind::Audio), None);
        assert!(app.audio.loaded_source.is_none(), "relation loaded nothing");
        app.audio.entries = vec![audio_entry("Music/a.ogg"), audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.apply_pending_selection();
        assert_eq!(app.selected_index(BrowserKind::Audio), Some(1));
        assert!(app.browser.pending_selection.is_none());
    }

    #[test]
    fn texture_used_by_searches_only_loaded_kinds_and_jumps() {
        use crate::pages::PageSource;
        // Back-links: item IconId + material File= referrers
        // of one texture, from loaded kinds only; unloaded
        // scope is named, never silently "unused".
        let mut app = test_app();
        let perk = modforge_core::data_tables::ItemEntry::by_class("Perk").unwrap();
        let mut row = ModItem::new(perk, "icon_perk", "Tables.pak:Libs/Tables/perk.xml");
        *row.attributes_mut().unwrap() = vec![modforge_core::model::Attribute::string(
            "icon_id",
            "speech_icon",
        )];
        if let Some(forge) = &mut app.forge {
            forge.game.add_item(row);
            // Game data not loaded yet: items not searched.
        }
        app.browser.kinds[BrowserKind::Textures].list.pointed = PageSource::BaseGame;
        app.ensure_texture_refs();
        let cache = app.texture_refs_cache.as_ref().expect("cache built");
        assert!(cache.items_scope.is_none(), "unloaded items not searched");
        assert!(cache.items_missing.contains("base game"));
        assert!(cache.materials_scope.is_none(), "unloaded materials");
        assert!(cache
            .items
            .referrers("Libs/UI/Textures/Icons/speech_icon.dds")
            .is_empty());

        // Load game data + materials: both searched, both
        // referrers found (material .tif ref matches .dds).
        if let Some(forge) = &mut app.forge {
            forge.game_data_loaded = true;
        }
        app.items_generation += 1;
        let file = modforge_core::material::MaterialFile::parse_str(
            "<Material><Textures>\
             <Texture Map=\"Diffuse\" File=\"libs/ui/textures/icons/speech_icon.tif\"/>\
             </Textures></Material>",
        )
        .expect("material parses");
        app.materials.entries.push(MaterialEntryState::new(
            modforge_core::material::CollectedMaterial {
                inner: "Materials/speech.mtl".to_owned(),
                source: "Materials.pak".to_owned(),
                loose: None,
                pak: None,
                held: None,
                size: 64,
                file,
                lossy: Vec::new(),
            },
        ));
        app.materials.loaded_source = Some(PageSource::BaseGame);
        app.materials.generation += 1;
        app.ensure_texture_refs();
        let cache = app.texture_refs_cache.as_ref().expect("cache rebuilt");
        assert_eq!(cache.items_scope.as_deref(), Some("base game"));
        assert!(cache.items_missing.is_empty());
        let items = cache
            .items
            .referrers("Libs/UI/Textures/Icons/speech_icon.dds");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].attr, "icon_id");
        let materials = cache
            .materials
            .referrers("Libs/UI/Textures/Icons/speech_icon.dds");
        assert_eq!(materials.len(), 1);
        assert_eq!(materials[0].map.as_deref(), Some("Diffuse"));

        // Material row jump lands on the exact entry
        // (inner + origin), loading nothing.
        app.page = Page::Browser;
        app.goto(
            BrowserKind::Materials,
            GotoIdentity::FileRow {
                inner: "Materials/speech.mtl".to_owned(),
                origin: "Materials.pak".to_owned(),
            },
            PageSource::BaseGame,
            LoadPolicy::Never,
        );
        assert_eq!(app.browser.kind, BrowserKind::Materials);
        assert_eq!(app.selected_index(BrowserKind::Materials), Some(0));
    }

    #[test]
    fn goto_item_relation_falls_back_to_base_and_reports_missing() {
        // Item relation: origin mod first, then base game;
        // absent everywhere (game data loaded) is reported.
        let mut app = populated_app();
        app.page = Page::Browser;
        if let Some(forge) = &mut app.forge {
            forge.game_data_loaded = true;
        }
        app.set_item_source(Some(0));
        app.goto_relation(&crate::pages::AttrLink::Item("base_perk".to_owned()));
        assert_eq!(
            app.selected_item().map(|i| i.id.as_str()),
            Some("base_perk"),
            "base-game fallback row selected"
        );
        assert_eq!(app.item_source(), None, "source moves with the row");
        app.goto_relation(&crate::pages::AttrLink::Item("no_such_item".to_owned()));
        assert!(
            app.toasts
                .iter()
                .any(|t| t.text.contains("Not found") && t.text.contains("no_such_item")),
            "missing relation reported: {:?}",
            app.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        assert_eq!(
            app.selected_item().map(|i| i.id.as_str()),
            Some("base_perk"),
            "selection untouched on not-found"
        );
    }

    #[test]
    fn goto_lang_relation_selects_key_when_loaded() {
        let mut app = populated_app();
        app.page = Page::Browser;
        if let Some(forge) = &mut app.forge {
            forge
                .game
                .localizations
                .entry(Language::ENGLISH)
                .or_default()
                .insert("nm_sword".to_owned(), "Sword".to_owned());
        }
        app.goto_relation(&crate::pages::AttrLink::Localization("nm_sword".to_owned()));
        assert_eq!(app.browser.kind, BrowserKind::Localization);
        assert_eq!(
            app.lang_selected()
                .map(|(k, v, _)| (k.as_str(), v.as_str())),
            Some(("nm_sword", "Sword")),
            "key selected, not just search preset"
        );
    }

    #[test]
    fn show_in_files_lands_on_exact_inner() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Audio);
        app.files.entries = vec![
            IndexedFile::from_parts(
                Some(PathBuf::from("Data.pak")),
                "Data.pak".to_owned(),
                "Music/a.ogg".to_owned(),
                1,
                None,
            ),
            IndexedFile::from_parts(
                Some(PathBuf::from("Data.pak")),
                "Data.pak".to_owned(),
                "Music/b.ogg".to_owned(),
                1,
                None,
            ),
        ];
        app.files.loaded_source = Some(PageSource::BaseGame);
        app.show_in_files("Music/b.ogg", PageSource::BaseGame);
        assert_eq!(app.browser.kind, BrowserKind::Files);
        assert_eq!(app.selected_index(BrowserKind::Files), Some(1));
        assert!(app.browser.pending_selection.is_none());
    }

    #[test]
    fn nav_history_restores_selection_identity_across_kinds() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.page = Page::Browser;
        // Audio row selected + recorded (list click path).
        app.set_browser(BrowserKind::Audio);
        app.audio.entries = vec![audio_entry("Music/a.ogg"), audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.select_kind_entry(BrowserKind::Audio, 1);
        app.record_nav();
        // Files row selected + recorded.
        app.set_browser(BrowserKind::Files);
        app.files.entries = vec![IndexedFile::from_parts(
            Some(PathBuf::from("Data.pak")),
            "Data.pak".to_owned(),
            "Libs/Tables/perk.xml".to_owned(),
            1,
            None,
        )];
        app.files.loaded_source = Some(PageSource::BaseGame);
        app.select_kind_entry(BrowserKind::Files, 0);
        app.record_nav();
        // Move selections away, then walk back: rows restore.
        app.clear_kind_selection(BrowserKind::Audio);
        app.clear_kind_selection(BrowserKind::Files);
        // Kind-switch entries sit between selection entries.
        app.navigate_history(-1);
        app.navigate_history(-1);
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            Some(1),
            "audio row restored by identity"
        );
        app.navigate_history(1);
        app.navigate_history(1);
        assert_eq!(app.browser.kind, BrowserKind::Files);
        assert_eq!(
            app.selected_index(BrowserKind::Files),
            Some(0),
            "files row restored by identity"
        );
        // Gone row: entry drops, walking continues to Audio.
        app.audio.entries = vec![audio_entry("Music/a.ogg")];
        app.navigate_history(-1);
        app.navigate_history(-1);
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            None,
            "gone row not replaced by a namesake"
        );
    }

    #[test]
    fn nav_history_unloaded_kind_waits_with_pending_selection() {
        use crate::pages::PageSource;
        let mut app = test_app();
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Audio);
        app.audio.entries = vec![audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.select_kind_entry(BrowserKind::Audio, 0);
        app.record_nav();
        app.set_browser(BrowserKind::Files);
        // Unload audio: history back lands on the kind with
        // the selection pending, loading nothing.
        app.audio.loaded_source = None;
        app.audio.entries.clear();
        app.clear_kind_selection(BrowserKind::Audio);
        app.navigate_history(-1);
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        assert!(
            app.browser.pending_selection.is_some(),
            "selection pending for the Load button"
        );
        assert!(app.audio.loaded_source.is_none(), "history loaded nothing");
        // Deliberate load lands it.
        app.audio.entries = vec![audio_entry("Music/b.ogg")];
        app.audio.loaded_source = Some(PageSource::BaseGame);
        app.apply_pending_selection();
        assert_eq!(app.selected_index(BrowserKind::Audio), Some(0));
    }

    #[test]
    fn selection_identity_survives_reload_reorder() {
        use crate::pages::PageSource;
        let mut app = test_app();
        let ctx = egui::Context::default();
        app.audio.entries = vec![audio_entry("Music/a.ogg"), audio_entry("Music/b.ogg")];
        app.select_kind_entry(BrowserKind::Audio, 1);
        app.audio.loaded_source = Some(PageSource::BaseGame);
        // Reload lands reordered with a new row first: the
        // selected track is now at index 2.
        let (token, _) = app.audio.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::AudioLoaded(
                token,
                "x".to_owned(),
                vec![
                    audio_entry("Music/a.ogg"),
                    audio_entry("Music/c.ogg"),
                    audio_entry("Music/b.ogg"),
                ],
                0,
            ))
            .expect("send audio");
        app.poll_jobs(&ctx);
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            Some(2),
            "selection follows b.ogg"
        );
        // Reload without it: selection clears.
        let (token, _) = app.audio.load_gate.begin(PageSource::BaseGame);
        app.tx
            .send(JobMsg::AudioLoaded(
                token,
                "x".to_owned(),
                vec![audio_entry("Music/a.ogg")],
                0,
            ))
            .expect("send audio");
        app.poll_jobs(&ctx);
        assert_eq!(
            app.selected_index(BrowserKind::Audio),
            None,
            "gone selection clears"
        );
    }

    #[test]
    fn nav_history_restores_kind_and_item() {
        let mut app = populated_app();
        app.page = Page::Browser;
        app.set_browser(BrowserKind::Items);
        let item = app.forge.as_ref().expect("forge").game.items[0].clone();
        app.set_selected_item(Some(item));
        app.record_nav();
        app.set_browser(BrowserKind::Audio);
        app.set_browser(BrowserKind::Textures);
        app.navigate_history(-1);
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        app.navigate_history(-1);
        assert_eq!(app.browser.kind, BrowserKind::Items);
        assert_eq!(
            app.selected_item().map(|i| i.id.as_str()),
            Some("base_perk"),
            "history restores the row, not just the kind"
        );
        app.navigate_history(1);
        assert_eq!(app.browser.kind, BrowserKind::Audio);
        // Session-only: history lives in memory on App and is
        // cleared when forge data (re)loads; nothing here
        // writes it to disk.
        assert!(!app.nav_history.is_empty());
    }

    #[test]
    fn nav_history_covers_all_pages_in_memory() {
        let mut app = test_app();
        app.record_nav(); // initial Home
        app.navigate(Page::Mods);
        app.navigate(Page::Browser);
        app.set_browser(BrowserKind::Audio);
        app.navigate(Page::Settings);
        assert!(app.can_nav_back() && !app.can_nav_forward());
        app.navigate_history(-1);
        assert_eq!(
            (app.page, app.browser.kind),
            (Page::Browser, BrowserKind::Audio)
        );
        app.navigate_history(-1);
        assert_eq!(app.page, Page::Browser);
        app.navigate_history(-1);
        assert_eq!(app.page, Page::Mods);
        app.navigate_history(1);
        assert_eq!(app.page, Page::Browser);
        // New navigation truncates forward entries.
        app.navigate(Page::Config);
        assert!(!app.can_nav_forward());
        assert_eq!(app.page, Page::Config);
    }

    #[test]
    fn nav_history_restores_scroll_position() {
        let mut app = test_app();
        app.record_nav(); // initial Home
        app.navigate(Page::Mods);
        // Scrolled down the Mods list, then open a mod edit.
        app.page_scroll_offset = 640.0;
        app.navigate(Page::ModEdit);
        assert_eq!(app.pending_scroll_restore, Some((0.0, 10)));
        app.page_scroll_offset = 120.0;
        // History back returns to Mods at its scroll place;
        // forward returns to the edit page at its place.
        app.navigate_history(-1);
        assert_eq!(app.page, Page::Mods);
        assert_eq!(app.pending_scroll_restore, Some((640.0, 10)));
        app.page_scroll_offset = 640.0;
        app.navigate_history(1);
        assert_eq!(app.page, Page::ModEdit);
        assert_eq!(app.pending_scroll_restore, Some((120.0, 10)));
        // In-page Back to the history source is a history
        // step too (Mods example), not a fresh navigation.
        app.source_page = Page::Mods;
        app.navigate_back();
        assert_eq!(app.page, Page::Mods);
        assert_eq!(app.pending_scroll_restore, Some((640.0, 10)));
        assert!(app.can_nav_forward());
    }

    #[test]
    fn kind_spec_table_and_load_state() {
        use crate::pages::PageSource;
        assert_eq!(KIND_SPECS.len(), BrowserKind::ALL.len());
        let fresh = test_app();
        let app_kind_raw_expanded = |kind: BrowserKind| fresh.browser.kinds[kind].raw_expanded;
        for (i, kind) in BrowserKind::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, i);
            assert_eq!(kind.spec().title_key, kind.title_key());
            // Raw section collapsed by default, every kind.
            assert!(!app_kind_raw_expanded(kind), "{kind:?} raw collapsed");
            // File-backed kinds open a folder/pak/file
            // directly; pool kinds take base game/mod only.
            let want_custom = matches!(
                kind,
                BrowserKind::Files
                    | BrowserKind::Textures
                    | BrowserKind::Audio
                    | BrowserKind::Materials
                    | BrowserKind::Adb
            );
            assert_eq!(kind.spec().custom_source, want_custom, "{kind:?}");
        }
        let pointed = PageSource::Mod(1);
        assert_eq!(
            LoadState::derive(&pointed, None, None),
            LoadState::NotLoaded
        );
        assert_eq!(
            LoadState::derive(&pointed, None, Some(&pointed)),
            LoadState::Loading {
                source: pointed.clone()
            }
        );
        assert!(LoadState::derive(&pointed, Some(&pointed), None).is_loaded());
        assert_eq!(
            LoadState::derive(&pointed, Some(&PageSource::BaseGame), None),
            LoadState::PointedElsewhere {
                loaded: PageSource::BaseGame,
                pointed: pointed.clone(),
            }
        );
        // Defaults: raw collapsed, scripts unchosen, lang English.
        let app = test_app();
        for kind in BrowserKind::ALL {
            assert!(!app.browser.kinds[kind].raw_expanded);
            assert!(!app.browser.kinds[kind].visited);
        }
        assert!(!app.scripts_source_chosen());
        assert_eq!(app.lang_choice(), Language::ENGLISH);
        assert!(app.scripts_tab() == crate::pages::ScriptsTab::Scripts);
    }

    #[test]
    fn selection_id_reresolve_reorder_gone_duplicate() {
        let mut list = ListState::default();
        list.set_selection(SelectionId::file("b.xml", "Tables.pak"), 1);
        let entries = [
            ("a.xml", "Tables.pak"),
            ("c.xml", "Tables.pak"),
            ("b.xml", "Tables.pak"),
        ];
        assert!(list.reresolve(&entries, |sel, (inner, origin)| {
            sel.matches_file(inner, origin)
        }));
        assert_eq!(list.selected_index, Some(2));
        assert!(!list.reresolve(&entries[..1], |sel, (inner, origin)| {
            sel.matches_file(inner, origin)
        }));
        assert_eq!(list.selected_index, None);
        assert!(list.selection.is_none());
        // Duplicate identity: cached instance kept while it matches.
        list.set_selection(SelectionId::file("b.xml", "Tables.pak"), 1);
        let dup = [("b.xml", "Tables.pak"), ("b.xml", "Tables.pak")];
        assert!(list.reresolve(&dup, |sel, (inner, origin)| {
            sel.matches_file(inner, origin)
        }));
        assert_eq!(list.selected_index, Some(1));
    }

    #[test]
    fn pages_render_populated() {
        for page in Page::ALL {
            let mut app = populated_app();
            app.page = page;
            render(app);
        }
        let mut app = populated_app();
        app.page = Page::Mods;
        app.modal = Some(Modal::Confirm {
            title: "Sure?".to_owned(),
            body: "Really sure ő🐾".to_owned(),
            action: ConfirmAction::EmptyTrash,
        });
        render(app);
    }
}

#[cfg(test)]
mod load_queue_tests {
    use super::super::*;

    fn kind(kind: BrowserKind) -> QueuedLoad {
        QueuedLoad::kind(kind, PageSource::BaseGame)
    }

    #[test]
    fn fifo_order_and_states() {
        let mut q = LoadQueue::default();
        assert_eq!(q.enqueue(QueuedLoad::GameData), EnqueueOutcome::Queued);
        assert_eq!(
            q.enqueue(kind(BrowserKind::Textures)),
            EnqueueOutcome::Queued
        );
        assert_eq!(q.enqueue(QueuedLoad::Mods), EnqueueOutcome::Queued);
        assert_eq!(q.state(&QueuedLoad::GameData), LoadQueueState::Queued(1));
        assert_eq!(q.state(&QueuedLoad::Mods), LoadQueueState::Queued(3));
        // One at a time, click order.
        assert_eq!(q.take_next(), Some(QueuedLoad::GameData));
        assert_eq!(q.state(&QueuedLoad::GameData), LoadQueueState::Running);
        assert_eq!(q.take_next(), None);
        q.finish_running();
        assert_eq!(q.take_next(), Some(kind(BrowserKind::Textures)));
        q.finish_running();
        assert_eq!(q.take_next(), Some(QueuedLoad::Mods));
        q.finish_running();
        assert!(q.is_empty());
        assert_eq!(q.take_next(), None);
    }

    #[test]
    fn dedupe_is_per_kind_and_source() {
        let mut q = LoadQueue::default();
        q.enqueue(kind(BrowserKind::Files));
        // Same kind, another source: a different load.
        assert_eq!(
            q.enqueue(QueuedLoad::kind(BrowserKind::Files, PageSource::Mod(2))),
            EnqueueOutcome::Queued
        );
        assert_eq!(q.take_next(), Some(kind(BrowserKind::Files)));
        // Running click dedupes: no second load queued.
        assert_eq!(
            q.enqueue(kind(BrowserKind::Files)),
            EnqueueOutcome::AlreadyRunning
        );
        // Queued click cancels only that source's load.
        assert_eq!(
            q.enqueue(QueuedLoad::kind(BrowserKind::Files, PageSource::Mod(2))),
            EnqueueOutcome::Cancelled
        );
        q.finish_running();
        assert!(q.is_empty());
    }

    #[test]
    fn failed_start_continues_queue() {
        // Pump loop shape: a load that cannot start is
        // finished and the next is taken, never dropped.
        let mut q = LoadQueue::default();
        q.enqueue(QueuedLoad::GameData);
        q.enqueue(kind(BrowserKind::Audio));
        q.enqueue(QueuedLoad::ReloadAll);
        let mut started = Vec::new();
        while let Some(load) = q.take_next() {
            if load != kind(BrowserKind::Audio) {
                started.push(load);
            }
            q.finish_running();
        }
        assert_eq!(started, [QueuedLoad::GameData, QueuedLoad::ReloadAll]);
        assert!(q.is_empty());
    }

    #[test]
    fn unload_cancels_only_queued() {
        let mut q = LoadQueue::default();
        q.enqueue(kind(BrowserKind::Files));
        q.enqueue(QueuedLoad::kind(BrowserKind::Files, PageSource::Mod(1)));
        assert_eq!(q.take_next(), Some(kind(BrowserKind::Files)));
        // Unload cancels the kind's queued loads, any
        // source; the running one is untouched.
        q.cancel_queued_matching(
            |load| matches!(load, QueuedLoad::Kind { kind: k, .. } if *k == BrowserKind::Files),
        );
        assert_eq!(q.state(&kind(BrowserKind::Files)), LoadQueueState::Running);
        assert_eq!(
            q.state(&QueuedLoad::kind(BrowserKind::Files, PageSource::Mod(1))),
            LoadQueueState::Idle
        );
    }
}
