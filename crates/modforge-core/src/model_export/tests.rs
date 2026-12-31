//! Tests for `model_export`: synthetic staging/resolution/
//! discovery with a fake converter script (no real
//! Cryengine Converter or Blender exists in the sandbox —
//! real-model/Blender verification is 🖥️, see ROADMAP).

use super::*;
use std::path::PathBuf;

fn glb_bytes(meshes: usize) -> Vec<u8> {
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"fake\"}},\"meshes\":[{}]}}",
        vec!["{}"; meshes].join(",")
    );
    let mut json = json.into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len();
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out
}

/// GLB with one primitive: POSITION count `vertices`, no
/// TEXCOORD_0 (the converter build that drops skin UVs).
fn glb_without_uv(vertices: usize) -> Vec<u8> {
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\"accessors\":[{{\"componentType\":5126,\"count\":{vertices},\"type\":\"VEC3\"}}],\"buffers\":[{{\"byteLength\":0}}]}}"
    );
    let mut json = json.into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len();
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out
}

/// A `.skin` chunk table: one mesh chunk (vertex count at
/// header offset 8, UV chunk id referenced at offset 36,
/// colors id slot at 40) plus a headed UV chunk.
fn skin_with_uvs(uvs: &[(f32, f32)]) -> Vec<u8> {
    let mut mesh = vec![0u8; 64];
    mesh[8..12].copy_from_slice(&(uvs.len() as i32).to_le_bytes());
    mesh[36..40].copy_from_slice(&9i32.to_le_bytes()); // UV chunk id
    let mut uv_payload = Vec::new();
    for value in [0, 3, uvs.len() as i32, 8, 0, 0] {
        uv_payload.extend_from_slice(&value.to_le_bytes());
    }
    for (u, v) in uvs {
        uv_payload.extend_from_slice(&u.to_le_bytes());
        uv_payload.extend_from_slice(&v.to_le_bytes());
    }
    let chunks: [(i16, i32, Vec<u8>); 2] = [(0x1000, 1, mesh), (0x1017, 9, uv_payload)];
    let table_end = 16 + chunks.len() * 16;
    let mut out = Vec::new();
    out.extend_from_slice(b"CrCh");
    out.extend_from_slice(&0x746i32.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as i32).to_le_bytes());
    out.extend_from_slice(&16i32.to_le_bytes());
    let mut offset = table_end;
    for (chunk_type, id, payload) in &chunks {
        out.extend_from_slice(&chunk_type.to_le_bytes());
        out.extend_from_slice(&0x800i16.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        out.extend_from_slice(&(offset as i32).to_le_bytes());
        offset += payload.len();
    }
    for (_, _, payload) in &chunks {
        out.extend_from_slice(payload);
    }
    out
}

/// A `CrCh` model with one MtlName chunk carrying `name`.
fn model_with_mtl_name(name: &str) -> Vec<u8> {
    let mut payload = name.as_bytes().to_vec();
    payload.resize(128, 0);
    let mut out = Vec::new();
    out.extend_from_slice(b"CrCh");
    out.extend_from_slice(&0x746i32.to_le_bytes()); // version
    out.extend_from_slice(&1i32.to_le_bytes()); // chunk count
    out.extend_from_slice(&16i32.to_le_bytes()); // table offset
    out.extend_from_slice(&0x1012i16.to_le_bytes()); // MtlName
    out.extend_from_slice(&0x800i16.to_le_bytes());
    out.extend_from_slice(&7i32.to_le_bytes()); // id
    out.extend_from_slice(&(payload.len() as i32).to_le_bytes());
    out.extend_from_slice(&32i32.to_le_bytes()); // payload offset
    out.extend_from_slice(&payload);
    out
}

#[test]
fn model_kinds_and_companions() {
    assert_eq!(model_kind("Objects/rock.cgf"), Some(ModelKind::Static));
    assert_eq!(model_kind("Objects/rock.CGA"), Some(ModelKind::Static));
    assert_eq!(model_kind("Objects/hero.skin"), Some(ModelKind::Rigged));
    assert_eq!(model_kind("Objects/hero.chr"), Some(ModelKind::Rigged));
    assert_eq!(model_kind("Objects/hero.cdf"), Some(ModelKind::Character));
    // Companions are staged, never standalone exports.
    assert_eq!(model_kind("Objects/rock.cgfm"), None);
    assert_eq!(model_kind("Objects/hero.skina"), None);
    assert!(is_model_companion("Objects/rock.cgfm"));
    assert!(is_model_companion("Objects/hero.SKINA"));
    assert!(!is_model_companion("Objects/rock.cgf"));
    assert_eq!(model_kind("Objects/rock.mtl"), None);
}

#[test]
fn embedded_material_name_chunk_and_fallback() {
    let model = model_with_mtl_name("objects/rock/rock_mat");
    assert_eq!(
        embedded_material_name(&model).as_deref(),
        Some("objects/rock/rock_mat")
    );
    // No chunk table: a .mtl path string still resolves.
    let mut loose = vec![0u8; 64];
    loose.extend_from_slice(b"objects/rock/other.mtl\0");
    assert_eq!(
        embedded_material_name(&loose).as_deref(),
        Some("objects/rock/other.mtl")
    );
    assert_eq!(embedded_material_name(&[0u8; 32]), None);
    // Corrupt chunk table: no panic, no name.
    let mut corrupt = model_with_mtl_name("x");
    corrupt[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
    assert_eq!(embedded_material_name(&corrupt), None);
}

fn mtl(texture: &str) -> Vec<u8> {
    format!(
        "<Material><SubMaterials><Material Name=\"a\"><Textures>\
         <Texture Map=\"Diffuse\" File=\"{texture}\"/></Textures></Material>\
         </SubMaterials></Material>"
    )
    .into_bytes()
}

#[test]
fn material_resolution_order_and_missing() {
    // Embedded name wins over same-stem.
    let mut source = MapModelSource::new();
    source.insert("Objects/rock/rock.mtl", mtl("textures/a.tif"));
    source.insert("Objects/rock/rock_mat.mtl", mtl("textures/b.tif"));
    let model = model_with_mtl_name("objects/rock/rock_mat");
    let resolved = resolve_material(&source, "Objects/rock/rock.cgf", &model).unwrap();
    assert_eq!(resolved.inner, "Objects/rock/rock_mat.mtl");
    assert_eq!(resolved.how, MaterialHow::EmbeddedName);

    // Embedded name unresolvable -> same-stem.
    let model = model_with_mtl_name("objects/elsewhere/gone");
    let resolved = resolve_material(&source, "Objects/rock/rock.cgf", &model).unwrap();
    assert_eq!(resolved.how, MaterialHow::SameStem);

    // No embedded, no same-stem, one folder .mtl -> that one.
    let mut source = MapModelSource::new();
    source.insert("Objects/rock/only.mtl", mtl("textures/a.tif"));
    let resolved = resolve_material(&source, "Objects/rock/rock.cgf", &[0u8; 8]).unwrap();
    assert_eq!(resolved.how, MaterialHow::OnlyInFolder);

    // Ambiguous folder: named, none chosen.
    source.insert("Objects/rock/other.mtl", mtl("textures/a.tif"));
    let err = resolve_material(&source, "Objects/rock/rock.cgf", &[0u8; 8]).unwrap_err();
    assert!(
        err.contains("only.mtl") && err.contains("other.mtl"),
        "{err}"
    );

    // Missing entirely: the searched shapes are named.
    let source = MapModelSource::new();
    let err = resolve_material(&source, "Objects/rock/rock.cgf", &model).unwrap_err();
    assert!(err.contains("gone"), "{err}");
    assert!(err.contains("Objects/rock/rock.mtl"), "{err}");
}

#[test]
fn glb_validation_corrupt_cases() {
    let good = glb_bytes(2);
    let info = validate_glb(&good).unwrap();
    assert_eq!(info.meshes, 2);
    assert_eq!(info.generator.as_deref(), Some("fake"));

    let mut bad_magic = good.clone();
    bad_magic[0] = b'X';
    assert!(validate_glb(&bad_magic)
        .unwrap_err()
        .to_string()
        .contains("magic"));

    let mut bad_version = good.clone();
    bad_version[4..8].copy_from_slice(&1u32.to_le_bytes());
    assert!(validate_glb(&bad_version)
        .unwrap_err()
        .to_string()
        .contains("version 1"));

    let truncated = &good[..good.len() - 4];
    assert!(validate_glb(truncated)
        .unwrap_err()
        .to_string()
        .contains("declared length"));

    let mut padded = good.clone();
    padded.extend_from_slice(&[0; 4]);
    validate_glb(&padded).unwrap_err();

    let mut bad_json = good.clone();
    let at = bad_json.len() - 6;
    bad_json[at] = b'!';
    validate_glb(&bad_json).unwrap_err();

    validate_glb(&[]).unwrap_err();
    validate_glb(b"glTF").unwrap_err();
}

fn make_executable(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"fake").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn discovery_configured_tools_path_and_missing() {
    let dir = crate::util::temp_dir("model-discovery");
    let tools = dir.join("tools");
    // Toolkit-shaped nesting: converter two folders deep.
    let nested = tools.join("KCD2-Blender-Toolkit").join("bin");
    make_executable(&nested.join("KCD2-Convertor.exe"));
    make_executable(&nested.join("KCD2-Convertor"));
    let discovery = ToolDiscovery {
        configured: None,
        tools_dirs: vec![tools.clone()],
        path_var: Some(std::ffi::OsString::new()),
    };
    let found = discover_tool_for(ToolKind::Converter, &discovery, "windows").unwrap();
    assert!(found.ends_with("KCD2-Convertor.exe"), "{}", found.display());
    let found = discover_tool_for(ToolKind::Converter, &discovery, "linux").unwrap();
    assert!(found.ends_with("KCD2-Convertor"), "{}", found.display());

    // Configured folder containing the tool.
    let discovery = ToolDiscovery {
        configured: Some(tools.clone()),
        ..Default::default()
    };
    discover_tool_for(ToolKind::Converter, &discovery, "linux").unwrap();

    // Configured but missing: error names path + setting,
    // no silent fall-through to the tools folder.
    let discovery = ToolDiscovery {
        configured: Some(dir.join("nope.exe")),
        tools_dirs: vec![tools],
        path_var: None,
    };
    let err = discover_tool_for(ToolKind::Converter, &discovery, "windows").unwrap_err();
    let err = err.to_string();
    assert!(
        err.contains("nope.exe") && err.contains("converterPath"),
        "{err}"
    );

    // PATH search with OS-correct names.
    let bin = dir.join("bin");
    make_executable(&bin.join("blender.exe"));
    make_executable(&bin.join("blender"));
    let discovery = ToolDiscovery {
        configured: None,
        tools_dirs: Vec::new(),
        path_var: Some(bin.into_os_string()),
    };
    assert!(discover_tool_for(ToolKind::Blender, &discovery, "windows")
        .unwrap()
        .ends_with("blender.exe"));
    assert!(discover_tool_for(ToolKind::Blender, &discovery, "macos")
        .unwrap()
        .ends_with("blender"));

    // Missing everywhere: searched places named.
    let discovery = ToolDiscovery {
        configured: None,
        tools_dirs: vec![dir.join("empty-tools")],
        path_var: Some(std::ffi::OsString::new()),
    };
    let err = discover_tool_for(ToolKind::Blender, &discovery, "linux")
        .unwrap_err()
        .to_string();
    assert!(err.contains("Blender not found"), "{err}");
    assert!(err.contains("blenderPath"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn blender_script_escapes_windows_paths() {
    let script = blender_import_script(Path::new(r"C:\Users\a b\rock.glb"));
    assert!(
        script.contains(r"filepath='C:\\Users\\a b\\rock.glb'"),
        "{script}"
    );
    assert!(script.contains("bpy.ops.import_scene.gltf"));
}

/// Fake converter: records argv + staged tree to `record`,
/// then behaves per `mode`. Unix-only (shebang script); the
/// Windows spawn path is the same `run_bounded` code.
#[cfg(unix)]
fn fake_converter(dir: &Path, mode: &str, record: &Path) -> PathBuf {
    let script = dir.join("fake-converter.py");
    let glb = glb_bytes(1);
    let glb_literal = format!("bytes({glb:?})");
    let uv_glb = glb_without_uv(3);
    std::fs::write(
        &script,
        format!(
            "#!/usr/bin/env python3\n\
             import os, sys, time\n\
             UVGLB = {uv_glb:?}\n\
             record = {record:?}\n\
             staged = []\n\
             for root, _dirs, files in os.walk(os.getcwd()):\n\
             \x20   for name in files:\n\
             \x20       path = os.path.join(root, name)\n\
             \x20       staged.append(os.path.relpath(path) + ':' + str(os.path.getsize(path)))\n\
             with open(record, 'a') as f:\n\
             \x20   f.write('argv=' + repr(sys.argv[1:]) + '\\n')\n\
             \x20   f.write('staged=' + repr(sorted(staged)) + '\\n')\n\
             mode = {mode:?}\n\
             if mode == 'fail':\n\
             \x20   print('converter exploded', file=sys.stderr); sys.exit(3)\n\
             if mode == 'sleep':\n\
             \x20   time.sleep(30)\n\
             model = sys.argv[1]\n\
             out = os.path.splitext(model)[0] + '.glb'\n\
             if mode == 'ok':\n\
             \x20   open(out, 'wb').write({glb_literal})\n\
             elif mode == 'uvglb':\n\
             \x20   open(out, 'wb').write(bytes(UVGLB))\n\
             elif mode == 'garbage':\n\
             \x20   open(out, 'wb').write(b'not a glb at all........')\n\
             elif mode == 'noglb':\n\
             \x20   pass\n\
             print('fake converter done')\n",
            record = record.display().to_string(),
            mode = mode,
            uv_glb = uv_glb,
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// A split-DDS set (main + .1) whose combined form is a
/// real encoded DDS, plus the combined bytes.
fn split_dds() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let rgba: Vec<u8> = (0..16 * 16).flat_map(|i| [i as u8, 64, 128, 255]).collect();
    let full =
        crate::tex::codec::encode_dds(&rgba, 16, 16, crate::tex::codec::Target::Bc7, true).unwrap();
    let header_len = if &full[84..88] == b"DX10" { 148 } else { 128 };
    let payload = &full[header_len..];
    let split = payload.len() / 2;
    let mut main = full[..header_len].to_vec();
    main.extend_from_slice(&payload[split..]);
    (main, payload[..split].to_vec(), full)
}

#[cfg(unix)]
fn staged_source() -> MapModelSource {
    let mut source = MapModelSource::new();
    source.insert(
        "Objects/rock/rock.cgf",
        model_with_mtl_name("objects/rock/rock_mat"),
    );
    source.insert("Objects/rock/rock.cgfm", b"companion".to_vec());
    source.insert(
        "Objects/rock/rock_mat.mtl",
        mtl("textures/rock/rock_dif.tif"),
    );
    let (main, chunk, _full) = split_dds();
    source.insert("textures/rock/rock_dif.dds", main);
    source.insert("textures/rock/rock_dif.dds.1", chunk);
    source
}

#[cfg(unix)]
#[test]
fn export_stages_companion_material_combined_texture() {
    let dir = crate::util::temp_dir("model-export-ok");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "ok", &record);
    let staging_parent = dir.join("staging");
    std::fs::create_dir_all(&staging_parent).unwrap();
    let output = dir.join("rock.glb");
    let options = ExportOptions {
        staging_parent: Some(staging_parent.clone()),
        ..ExportOptions::new(converter)
    };
    let report = export_glb(
        &staged_source(),
        "Objects/rock/rock.cgf",
        None,
        &output,
        &options,
    )
    .unwrap();
    assert_eq!(report.glb.meshes, 1);
    assert_eq!(
        report.material,
        Some((
            "Objects/rock/rock_mat.mtl".to_owned(),
            MaterialHow::EmbeddedName
        ))
    );
    assert!(
        report.missing_textures.is_empty(),
        "{:?}",
        report.missing_textures
    );
    for want in [
        "Objects/rock/rock.cgf",
        "Objects/rock/rock.cgfm",
        "Objects/rock/rock_mat.mtl",
        "textures/rock/rock_dif.dds",
    ] {
        assert!(
            report.staged.iter().any(|s| s == want),
            "{want} in {:?}",
            report.staged
        );
    }
    // Combined texture staged at the full DDS size (main +
    // chunk), not the split main size.
    let (_main, _chunk, full) = split_dds();
    let record_text = std::fs::read_to_string(&record).unwrap();
    assert!(
        record_text.contains(&format!("rock_dif.dds:{}", full.len())),
        "{record_text}"
    );
    assert!(record_text.contains("-glb"), "{record_text}");
    assert!(record_text.contains("-objectdir"), "{record_text}");
    assert!(record_text.contains("-embedtextures"), "{record_text}");
    assert!(record_text.contains("-material"), "{record_text}");
    assert!(output.is_file());
    // Staging cleaned up after itself.
    assert_eq!(std::fs::read_dir(&staging_parent).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn export_missing_material_and_texture_are_named() {
    let dir = crate::util::temp_dir("model-export-missing");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "ok", &record);
    let mut source = MapModelSource::new();
    source.insert("Objects/rock/rock.cgf", model_with_mtl_name("gone_mat"));
    let output = dir.join("rock.glb");
    let report = export_glb(
        &source,
        "Objects/rock/rock.cgf",
        None,
        &output,
        &ExportOptions::new(converter),
    )
    .unwrap();
    assert!(report.material.is_none());
    assert!(
        report.warnings.iter().any(|w| w.contains("gone_mat")),
        "{:?}",
        report.warnings
    );

    // Material present, texture missing: named, still exports.
    let record2 = dir.join("record2.txt");
    let converter = fake_converter(&dir, "ok", &record2);
    let mut source = MapModelSource::new();
    source.insert("Objects/rock/rock.cgf", vec![0u8; 8]);
    source.insert("Objects/rock/rock.mtl", mtl("textures/rock/nope_dif.tif"));
    let output2 = dir.join("rock2.glb");
    let report = export_glb(
        &source,
        "Objects/rock/rock.cgf",
        None,
        &output2,
        &ExportOptions::new(converter),
    )
    .unwrap();
    assert_eq!(report.missing_textures, vec!["textures/rock/nope_dif.tif"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn export_failure_timeout_garbage_and_cleanup() {
    let dir = crate::util::temp_dir("model-export-fail");
    let staging_parent = dir.join("staging");
    std::fs::create_dir_all(&staging_parent).unwrap();
    for (mode, want) in [
        ("fail", "converter exploded"),
        ("garbage", "not a valid GLB"),
        ("noglb", "produced no .glb"),
    ] {
        let record = dir.join(format!("record-{mode}.txt"));
        let converter = fake_converter(&dir, mode, &record);
        let options = ExportOptions {
            staging_parent: Some(staging_parent.clone()),
            ..ExportOptions::new(converter)
        };
        let err = export_glb(
            &staged_source(),
            "Objects/rock/rock.cgf",
            None,
            &dir.join(format!("{mode}.glb")),
            &options,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(want), "{mode}: {err}");
        assert_eq!(
            std::fs::read_dir(&staging_parent).unwrap().count(),
            0,
            "{mode}: staging leaked"
        );
    }
    // Timeout: killed, named, staging cleaned.
    let record = dir.join("record-sleep.txt");
    let converter = fake_converter(&dir, "sleep", &record);
    let options = ExportOptions {
        timeout: Duration::from_millis(300),
        staging_parent: Some(staging_parent.clone()),
        ..ExportOptions::new(converter)
    };
    let err = export_glb(
        &staged_source(),
        "Objects/rock/rock.cgf",
        None,
        &dir.join("sleep.glb"),
        &options,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("timed out"), "{err}");
    assert_eq!(std::fs::read_dir(&staging_parent).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn export_overwrite_refusal_and_companion_rejection() {
    let dir = crate::util::temp_dir("model-export-overwrite");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "ok", &record);
    let output = dir.join("rock.glb");
    std::fs::write(&output, b"user file").unwrap();
    let err = export_glb(
        &staged_source(),
        "Objects/rock/rock.cgf",
        None,
        &output,
        &ExportOptions::new(converter.clone()),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("refusing to overwrite"), "{err}");
    assert_eq!(std::fs::read(&output).unwrap(), b"user file");
    assert!(!record.exists(), "converter must not run on refusal");

    // Explicit overwrite goes through.
    let options = ExportOptions {
        overwrite: true,
        ..ExportOptions::new(converter.clone())
    };
    export_glb(
        &staged_source(),
        "Objects/rock/rock.cgf",
        None,
        &output,
        &options,
    )
    .unwrap();
    validate_glb(&std::fs::read(&output).unwrap()).unwrap();

    // Companion as standalone: refused by name.
    let err = export_glb(
        &staged_source(),
        "Objects/rock/rock.cgfm",
        None,
        &dir.join("x.glb"),
        &ExportOptions::new(converter),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("never exported alone"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn export_carried_bytes_and_rigged_warning() {
    let dir = crate::util::temp_dir("model-export-carried");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "ok", &record);
    // Model only in carried bytes; companion/material in source.
    let carried = vec![crate::model::CarriedEntry::new(
        "Data/Objects/hero/hero.skin".into(),
        Some("Data/Models.pak".into()),
        vec![1u8; 16],
    )];
    let source = MapModelSource::from_carried(&carried);
    let output = dir.join("hero.glb");
    let report = export_glb(
        &source,
        "Objects/hero/hero.skin",
        None,
        &output,
        &ExportOptions::new(converter),
    )
    .unwrap();
    assert_eq!(report.kind, ModelKind::Rigged);
    // No skeleton in the source and no provable UVs: both
    // named, and the explicit import script is written.
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("no skeleton resolved")),
        "{:?}",
        report.warnings
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("UV")),
        "{:?}",
        report.warnings
    );
    let script = report.blender_script.expect("rigged script written");
    let text = std::fs::read_to_string(&script).unwrap();
    assert!(text.contains("ModForge Proxies"), "{text}");
    assert!(text.contains("hero.glb"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn indexed_source_loose_wins_and_folder_listing() {
    let dir = crate::util::temp_dir("model-indexed");
    let loose = dir.join("rock.mtl");
    std::fs::write(&loose, b"loose").unwrap();
    let entries = vec![
        crate::files::IndexedFile::from_parts(
            Some(dir.join("Data.pak")),
            "Data.pak".into(),
            "Objects/rock/rock.mtl".into(),
            3,
            None,
        ),
        crate::files::IndexedFile::from_parts(
            None,
            "loose".into(),
            "Objects/rock/rock.mtl".into(),
            5,
            Some(loose),
        ),
        crate::files::IndexedFile::from_parts(
            None,
            "loose".into(),
            "Objects/rock/rock.cgf".into(),
            5,
            Some(dir.join("rock.cgf")),
        ),
    ];
    std::fs::write(dir.join("rock.cgf"), b"model").unwrap();
    let source = IndexedModelSource::new(&entries);
    let (inner, bytes) = source.read("objects/ROCK/rock.MTL").unwrap();
    assert_eq!(inner, "Objects/rock/rock.mtl");
    assert_eq!(bytes, b"loose");
    let mut folder = source.folder_inners("Objects/rock");
    folder.sort();
    assert_eq!(folder.len(), 3);
    assert!(source.read("Objects/rock/absent.mtl").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cdf_parse_parts_skeleton_and_skipped() {
    let info = parse_cdf(
        b"<CharacterDefinition><Model File=\"Objects/hero/hero.chr\" Material=\"hero_mat\"/>          <AttachmentList>          <Attachment Type=\"CA_SKIN\" AName=\"body\" Binding=\"Objects/hero/body.skin\" Material=\"body_mat\"/>          <Attachment Type=\"CA_BONE\" AName=\"hat\" Binding=\"Objects/hat.cgf\"/>          <Attachment Type=\"CA_SKIN\" AName=\"head\"/>          </AttachmentList></CharacterDefinition>",
    )
    .unwrap();
    assert_eq!(info.skeleton_ref.as_deref(), Some("Objects/hero/hero.chr"));
    assert_eq!(info.attachments.len(), 3);
    assert_eq!(info.skin_parts().count(), 2);
    assert_eq!(info.attachments[0].material.as_deref(), Some("body_mat"));
    parse_cdf(b"<NotACharacter/>").unwrap_err();
    parse_cdf(b"not xml").unwrap_err();
}

#[test]
fn skeleton_resolution_order_and_ambiguity() {
    // .chr is its own skeleton.
    let source = MapModelSource::new();
    let found = resolve_skeleton(&source, "Objects/hero/hero.chr", b"chr");
    assert_eq!(found.found.unwrap().2, SkeletonHow::Itself);

    // Same-stem .chr.
    let mut source = MapModelSource::new();
    source.insert("Objects/hero/body.chr", b"chr".to_vec());
    let found = resolve_skeleton(&source, "Objects/hero/body.skin", b"skin");
    assert_eq!(found.found.unwrap().2, SkeletonHow::SameStem);

    // Folder .cdf referencing the skin -> its Model.
    let mut source = MapModelSource::new();
    source.insert(
        "Objects/hero/hero.cdf",
        b"<CharacterDefinition><Model File=\"Objects/hero/skeleton.chr\"/>          <AttachmentList><Attachment Type=\"CA_SKIN\" AName=\"body\"           Binding=\"Objects/hero/body.skin\"/></AttachmentList></CharacterDefinition>"
            .to_vec(),
    );
    source.insert("Objects/hero/skeleton.chr", b"chr".to_vec());
    let found = resolve_skeleton(&source, "Objects/hero/body.skin", b"skin");
    let (inner, _, how) = found.found.unwrap();
    assert_eq!(inner, "Objects/hero/skeleton.chr");
    assert_eq!(how, SkeletonHow::CharacterDefinition);

    // Only .chr in folder; two .chr is ambiguous, named.
    let mut source = MapModelSource::new();
    source.insert("Objects/hero/only.chr", b"chr".to_vec());
    let found = resolve_skeleton(&source, "Objects/hero/body.skin", b"skin");
    assert_eq!(found.found.unwrap().2, SkeletonHow::OnlyInFolder);
    source.insert("Objects/hero/other.chr", b"chr".to_vec());
    let found = resolve_skeleton(&source, "Objects/hero/body.skin", b"skin");
    assert!(found.found.is_none());
    assert!(
        found
            .warnings
            .iter()
            .any(|w| w.contains("only.chr") && w.contains("other.chr")),
        "{:?}",
        found.warnings
    );
}

#[test]
fn skin_uv_proof_and_glb_injection() {
    let skin = skin_with_uvs(&[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)]);
    assert_eq!(skin_uvs(&skin).unwrap().len(), 3);
    // All-zero UVs are padding, not proof.
    skin_uvs(&skin_with_uvs(&[(0.0, 0.0), (0.0, 0.0)])).unwrap_err();
    // No chunk table: named, not guessed.
    assert!(skin_uvs(b"junk").unwrap_err().contains("chunk"));

    let glb = glb_without_uv(3);
    let (injected, outcome, warning) = inject_skin_uvs(&glb, &skin);
    assert_eq!(outcome, UvOutcome::Injected { vertices: 3 });
    assert!(warning.is_none());
    validate_glb(&injected).unwrap();
    let text = String::from_utf8_lossy(&injected);
    assert!(text.contains("TEXCOORD_0"), "{text}");
    // Injecting again sees the UVs already present.
    let (_, outcome, _) = inject_skin_uvs(&injected, &skin);
    assert_eq!(outcome, UvOutcome::AlreadyPresent);
    // Vertex-count mismatch: unproven, original kept.
    let (kept, outcome, warning) = inject_skin_uvs(&glb_without_uv(4), &skin);
    assert_eq!(outcome, UvOutcome::Unproven);
    assert_eq!(kept, glb_without_uv(4));
    assert!(warning.unwrap().contains("3 UVs"));
}

#[test]
fn blender_rigged_script_segregates_and_merges() {
    let script = blender_rigged_script(
        &["body__body.glb".to_owned(), "head__head.glb".to_owned()],
        Some("Objects/hero/hero.chr"),
        &["part 'hat' not converted".to_owned()],
    );
    assert!(script.contains("body__body.glb"), "{script}");
    assert!(script.contains("ModForge Proxies"), "{script}");
    assert!(script.contains("hide_render"), "{script}");
    assert!(script.contains("bone set differs"), "{script}");
    assert!(script.contains("Objects/hero/hero.chr"), "{script}");
    assert!(script.contains("part 'hat' not converted"), "{script}");
}

#[cfg(unix)]
#[test]
fn character_export_converts_each_skin_part() {
    let dir = crate::util::temp_dir("model-character");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "uvglb", &record);
    let mut source = MapModelSource::new();
    let cdf = b"<CharacterDefinition><Model File=\"Objects/hero/hero.chr\"/>        <AttachmentList>        <Attachment Type=\"CA_SKIN\" AName=\"body\" Binding=\"Objects/hero/body.skin\" Material=\"body_mat\"/>        <Attachment Type=\"CA_SKIN\" AName=\"head\" Binding=\"Objects/hero/head.skin\"/>        <Attachment Type=\"CA_BONE\" AName=\"hat\" Binding=\"Objects/hat.cgf\"/>        <Attachment Type=\"CA_SKIN\" AName=\"gone\" Binding=\"Objects/hero/gone.skin\"/>        </AttachmentList></CharacterDefinition>"
        .to_vec();
    source.insert("Objects/hero/hero.cdf", cdf.clone());
    source.insert("Objects/hero/hero.chr", vec![2u8; 16]);
    let skin = skin_with_uvs(&[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
    source.insert("Objects/hero/body.skin", skin.clone());
    source.insert("Objects/hero/head.skin", skin);
    source.insert(
        "Objects/hero/body_mat.mtl",
        mtl("textures/hero/body_dif.tif"),
    );
    let output = dir.join("hero.glb");
    let report = export_glb(
        &source,
        "Objects/hero/hero.cdf",
        Some(cdf),
        &output,
        &ExportOptions::new(converter.clone()),
    )
    .unwrap();
    assert_eq!(report.kind, ModelKind::Character);
    assert_eq!(report.output, dir.join("hero"));
    assert_eq!(report.parts.len(), 2);
    assert_eq!(
        report.skeleton,
        Some(("Objects/hero/hero.chr".to_owned(), SkeletonHow::CdfModel))
    );
    for part in &report.parts {
        assert!(part.output.is_file(), "{}", part.output.display());
        assert_eq!(part.uv, UvOutcome::Injected { vertices: 3 });
        validate_glb(&std::fs::read(&part.output).unwrap()).unwrap();
    }
    assert_eq!(
        report.parts[0].material,
        Some((
            "Objects/hero/body_mat.mtl".to_owned(),
            MaterialHow::AttachmentMaterial
        ))
    );
    // Skipped/unresolved attachments named, never silent.
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("'hat'") && w.contains("CA_BONE")),
        "{:?}",
        report.warnings
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("'gone'")),
        "{:?}",
        report.warnings
    );
    // Skeleton + .cdf staged beside each part conversion.
    let record_text = std::fs::read_to_string(&record).unwrap();
    assert!(record_text.contains("hero.chr"), "{record_text}");
    assert!(record_text.contains("hero.cdf"), "{record_text}");
    assert_eq!(record_text.matches("argv=").count(), 2, "{record_text}");
    // Explicit script inside the folder, importing both parts.
    let script = report.blender_script.expect("script written");
    assert_eq!(script, dir.join("hero/modforge-import.py"));
    let text = std::fs::read_to_string(&script).unwrap();
    assert!(text.contains("body.glb"), "{text}");
    assert!(text.contains("head.glb"), "{text}");
    // Non-empty folder refuses without overwrite; with it, a
    // stale GLB is named and left in place.
    let err = export_glb(
        &source,
        "Objects/hero/hero.cdf",
        None,
        &output,
        &ExportOptions::new(converter.clone()),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("refusing to overwrite"), "{err}");
    std::fs::write(dir.join("hero/stale.glb"), b"old").unwrap();
    let options = ExportOptions {
        overwrite: true,
        ..ExportOptions::new(converter)
    };
    let report = export_glb(&source, "Objects/hero/hero.cdf", None, &output, &options).unwrap();
    assert!(
        report.warnings.iter().any(|w| w.contains("stale.glb")),
        "{:?}",
        report.warnings
    );
    assert_eq!(std::fs::read(dir.join("hero/stale.glb")).unwrap(), b"old");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn rigged_skin_export_stages_skeleton_and_injects_uvs() {
    let dir = crate::util::temp_dir("model-rigged-skin");
    let record = dir.join("record.txt");
    let converter = fake_converter(&dir, "uvglb", &record);
    let mut source = MapModelSource::new();
    source.insert(
        "Objects/hero/body.skin",
        skin_with_uvs(&[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]),
    );
    source.insert("Objects/hero/body.chr", vec![3u8; 16]);
    let output = dir.join("body.glb");
    let report = export_glb(
        &source,
        "Objects/hero/body.skin",
        None,
        &output,
        &ExportOptions::new(converter),
    )
    .unwrap();
    assert_eq!(
        report.skeleton,
        Some(("Objects/hero/body.chr".to_owned(), SkeletonHow::SameStem))
    );
    assert_eq!(report.parts[0].uv, UvOutcome::Injected { vertices: 3 });
    assert!(report.staged.iter().any(|s| s == "Objects/hero/body.chr"));
    let record_text = std::fs::read_to_string(&record).unwrap();
    assert!(record_text.contains("body.chr"), "{record_text}");
    let _ = std::fs::remove_dir_all(&dir);
}
