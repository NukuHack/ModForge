use super::*;

#[test]
fn eula_copy_if_found_never_fabricates() {
    let root = crate::util::temp_dir("eula");
    let game = root.join("KingdomComeDeliverance2");
    let tools = root.join("KCD2 Modding Tools");
    let config = root.join("config");
    let mod_folder = game.join("Mods/new_mod");
    std::fs::create_dir_all(&mod_folder).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    // No source anywhere: named missing, nothing written.
    assert_eq!(
        copy_eula_to_mod(&mod_folder, &game, &config).unwrap(),
        EulaCopy::SourceMissing
    );
    assert!(!mod_folder.join(EULA_FILE).exists());
    // Sibling modding-tools install is found, copied verbatim.
    std::fs::create_dir_all(tools.join("Generator")).unwrap();
    std::fs::write(tools.join("Generator/modding_eula.txt"), b"EULA TEXT").unwrap();
    let outcome = copy_eula_to_mod(&mod_folder, &game, &config).unwrap();
    assert!(matches!(outcome, EulaCopy::Copied { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read(mod_folder.join(EULA_FILE)).unwrap(),
        b"EULA TEXT"
    );
    // Identical re-copy is a no-op; differing refuses.
    assert!(matches!(
        copy_eula_to_mod(&mod_folder, &game, &config).unwrap(),
        EulaCopy::AlreadyIdentical { .. }
    ));
    std::fs::write(mod_folder.join(EULA_FILE), b"mine").unwrap();
    copy_eula_to_mod(&mod_folder, &game, &config).unwrap_err();
    assert_eq!(std::fs::read(mod_folder.join(EULA_FILE)).unwrap(), b"mine");
    let _ = std::fs::remove_dir_all(&root);
}
