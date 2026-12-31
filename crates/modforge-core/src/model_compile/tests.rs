use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("modforge-compile-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn chunk(id: i32, payload: &[u8]) -> RawChunk {
    RawChunk {
        chunk_type: 0x1000,
        version: 1,
        id,
        data: payload.to_vec(),
    }
}

/// Fake rc.exe: a python script standing in for the
/// official binary (never a real one in tests). Writes a
/// CrCh model + reversed-order .mtl for FBX/DAE, DDS for
/// texture sources, into /targetdir=.
#[cfg(unix)]
fn fake_rc(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let model = rebuild_chunks(0x746, &[chunk(1, b"mesh-bytes")]);
    let model_hex: String = model.iter().map(|b| format!("{b:02x}")).collect();
    let script = [
        "#!/usr/bin/env python3",
        "import os, sys",
        "args = sys.argv[1:]",
        "if args and args[0].endswith('rc.exe'): args = args[1:]",
        "src = args[0]",
        "target = [a.split('=',1)[1] for a in args if a.startswith('/targetdir=')][0]",
        "os.makedirs(target, exist_ok=True)",
        "stem = os.path.splitext(os.path.basename(src))[0]",
        "ext = os.path.splitext(src)[1].lower()",
        "if ext in ('.fbx', '.dae'):",
        "    out_ext = 'cgf' if ext == '.fbx' else 'skin'",
        &format!("    open(os.path.join(target, stem + '.' + out_ext), 'wb').write(bytes.fromhex('{model_hex}'))"),
        "    open(os.path.join(target, stem + '.mtl'), 'w').write('<Material><SubMaterials><Material Name=\"B\"/><Material Name=\"A\"/></SubMaterials></Material>')",
        "else:",
        "    open(os.path.join(target, stem + '.dds'), 'wb').write(b'DDS ' + bytes(124))",
        "",
    ]
    .join("\n");
    let path = dir.join("rc");
    std::fs::write(&path, script).expect("fake rc");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

#[test]
fn helper_and_proxy_names() {
    assert!(is_helper_name("slt_weapon"));
    assert!(is_helper_name("pck_ir_grip"));
    assert!(is_helper_name("plc_table"));
    assert!(is_helper_name("sharpening_center"));
    assert!(!is_helper_name("blade"));
    assert!(is_physics_proxy_name("$physics_proxy"));
    assert!(!is_physics_proxy_name("blade"));
}

#[test]
fn manifest_parse_and_bad_kind() {
    let manifest = ModelManifest::parse(
        br#"{"kind":"rigged","innerPath":"Objects/armor/body.skin",
             "materials":[{"name":"A","textures":[{"map":"Diffuse","file":"a.tif"}]}],
             "helpers":[{"name":"slt_x","location":[1,2,3]}],
             "skeleton":"Objects/characters/human.chr","futureField":1}"#,
    )
    .expect("manifest");
    assert_eq!(manifest.kind, Some(CompileKind::Rigged));
    assert_eq!(manifest.materials[0].textures[0].1, "a.tif");
    assert_eq!(manifest.helpers[0].location, [1.0, 2.0, 3.0]);
    ModelManifest::parse(br#"{"kind":"weird"}"#).unwrap_err();
    ModelManifest::parse(b"not json").unwrap_err();
}

#[test]
fn addon_source_and_explicit_install() {
    let source = blender_addon_source();
    for needle in [
        "export_scene.fbx",
        "collada_export",
        "slt_",
        "sharpening_center",
        "modforge-model.json",
        "physicsProxies",
        "register",
    ] {
        assert!(source.contains(needle), "addon missing {needle}");
    }
    let dir = temp_dir("addon");
    let installed = install_blender_addon(&dir, false).expect("install");
    assert!(!installed.already_current);
    assert!(installed.path.is_file());
    let again = install_blender_addon(&dir, false).expect("reinstall identical");
    assert!(again.already_current);
    std::fs::write(&installed.path, "# hand edited\n").expect("edit");
    install_blender_addon(&dir, false).unwrap_err();
    install_blender_addon(&dir, true).expect("explicit overwrite");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rc_candidates_cover_steam_and_game_tools() {
    let dirs = rc_candidate_dirs(Some(Path::new("/games/KCD2")), &[PathBuf::from("/steam")]);
    assert!(dirs.iter().any(|d| d.ends_with("KCD2/Tools")));
    assert!(dirs
        .iter()
        .any(|d| d.ends_with("steamapps/common/KCD2 Modding Tools")));
}

#[test]
fn graft_provable_and_unprovable() {
    let compiled = rebuild_chunks(0x746, &[chunk(1, b"mesh")]);
    let base = rebuild_chunks(
        0x746,
        &[chunk(1, b"old mesh"), chunk(7, b"slt_weapon helper")],
    );
    let (bytes, grafted, ungrafted) = graft_helper_chunks(
        &compiled,
        &base,
        &["slt_weapon".into(), "plc_missing".into()],
    );
    assert_eq!(grafted, vec!["slt_weapon".to_owned()]);
    assert_eq!(ungrafted, vec!["plc_missing".to_owned()]);
    let chunks = parse_chunks(&bytes).expect("grafted parses");
    assert!(chunks.iter().any(|c| chunk_contains(c, "slt_weapon")));
    // Already present = grafted, no duplicate chunk.
    let (bytes2, grafted2, _) = graft_helper_chunks(&bytes, &base, &["slt_weapon".into()]);
    assert_eq!(grafted2.len(), 1);
    assert_eq!(parse_chunks(&bytes2).expect("parse").len(), chunks.len());
    // Unprovable base grafts nothing, names everything.
    let (_, grafted3, ungrafted3) =
        graft_helper_chunks(&compiled, b"garbage", &["slt_weapon".into()]);
    assert!(grafted3.is_empty());
    assert_eq!(ungrafted3.len(), 1);
}

#[test]
fn mtl_slot_order_and_cdf() {
    let slots = vec![
        MaterialSlot {
            name: "A".into(),
            textures: vec![("Diffuse".into(), "a.tif".into())],
            ..Default::default()
        },
        MaterialSlot {
            name: "B".into(),
            ..Default::default()
        },
    ];
    let xml = material_file_xml(&slots);
    assert!(xml.find("Name=\"A\"") < xml.find("Name=\"B\""));
    assert!(xml.contains("a.dds"));
    let cdf = cdf_xml("Objects/human.chr", &["Objects/body.skin".into()]);
    assert!(cdf.contains("CA_SKIN") && cdf.contains("human.chr"));
}

#[cfg(unix)]
#[test]
fn compile_static_with_fake_rc() {
    let dir = temp_dir("static");
    let rc = fake_rc(&dir);
    let source = dir.join("sword.fbx");
    std::fs::write(&source, b"fbx").expect("fbx");
    std::fs::write(dir.join("blade.tif"), b"tif").expect("tif");
    let manifest = ModelManifest::parse(
        br#"{"kind":"static","innerPath":"Objects/weapons/sword.cgf",
             "materials":[{"name":"A"},{"name":"B"}],
             "helpers":[{"name":"slt_weapon"}],
             "textures":["blade.tif"]}"#,
    )
    .expect("manifest");
    let base = rebuild_chunks(0x746, &[chunk(9, b"slt_weapon")]);
    let mod_dir = dir.join("mymod");
    let options = CompileOptions {
        base_model: Some(base),
        ..CompileOptions::new(rc)
    };
    let report = compile_model(&source, Some(&manifest), &mod_dir, &options).expect("compile");
    assert_eq!(report.grafted, vec!["slt_weapon".to_owned()]);
    let inners: Vec<&str> = report.written.iter().map(|(i, _)| i.as_str()).collect();
    assert!(inners.contains(&"Objects/weapons/sword.cgf"), "{inners:?}");
    assert!(inners.contains(&"Objects/weapons/sword.mtl"), "{inners:?}");
    assert!(inners.contains(&"Objects/weapons/blade.dds"), "{inners:?}");
    // rc wrote B,A; manifest slot order A,B wins, named.
    let mtl = std::fs::read_to_string(mod_dir.join("Data/Objects/weapons/sword.mtl")).expect("mtl");
    assert!(mtl.find("Name=\"A\"") < mtl.find("Name=\"B\""));
    assert!(report.warnings.iter().any(|w| w.contains("slot order")));
    // No overwrite without the flag.
    compile_model(&source, Some(&manifest), &mod_dir, &options).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn compile_rigged_writes_cdf_and_warns_ungrafted() {
    let dir = temp_dir("rigged");
    let rc = fake_rc(&dir);
    let source = dir.join("body.dae");
    std::fs::write(&source, b"dae").expect("dae");
    let manifest = ModelManifest::parse(
        br#"{"kind":"rigged","innerPath":"Objects/armor/body.skin",
             "skeleton":"Objects/characters/human.chr",
             "helpers":[{"name":"plc_nowhere"}]}"#,
    )
    .expect("manifest");
    let mod_dir = dir.join("mymod");
    let report = compile_model(&source, Some(&manifest), &mod_dir, &CompileOptions::new(rc))
        .expect("compile");
    assert!(mod_dir.join("Data/Objects/armor/body.skin").is_file());
    let cdf = std::fs::read_to_string(mod_dir.join("Data/Objects/armor/body.cdf")).expect("cdf");
    assert!(cdf.contains("human.chr") && cdf.contains("body.skin"));
    assert!(report.warnings.iter().any(|w| w.contains("plc_nowhere")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn exe_rc_off_windows_needs_explicit_wine() {
    if std::env::consts::OS == "windows" {
        return;
    }
    let dir = temp_dir("wine");
    let source = dir.join("sword.fbx");
    std::fs::write(&source, b"fbx").expect("fbx");
    let options = CompileOptions::new(dir.join("rc.exe"));
    let err = compile_model(&source, None, &dir.join("mymod"), &options)
        .expect_err("exe without wine refused");
    assert!(err.to_string().contains("unproven"), "{err}");
    // Fake Wine = fake rc under another name: runs, and
    // the report carries the unproven warning.
    let wine = fake_rc(&dir);
    let options = CompileOptions {
        wine: Some(wine),
        ..CompileOptions::new(dir.join("rc.exe"))
    };
    let report = compile_model(&source, None, &dir.join("mymod"), &options).expect("wine compile");
    assert!(report.via_wine);
    assert!(report.warnings.iter().any(|w| w.contains("Wine")));
    let _ = std::fs::remove_dir_all(&dir);
}
