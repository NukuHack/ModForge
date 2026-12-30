//! Corpus round-trip harness (perfect round-trip stages
//! 1-5): parse -> serialize -> parse must be a semantic
//! identity for every parseable entry, with byte diffs and
//! lossy shapes counted instead of hidden. Stage 2 adds
//! the trivia tree: every entry it accepts must render
//! byte-identical with a matching semantic projection;
//! entries only the forgiving loader accepts (invalid
//! `--` in comments and friends) count as trivia fallback,
//! never as silent passes. Stage 3 adds the typed models
//! (.mtl/.adb/Prefab/.cdf/blend/commands incl. rootless
//! fragments): a trivia-carrying typed model must
//! serialize unedited byte-identical, and typed fallback
//! is counted per format by name. Stages 4-5 add table
//! XML/STORM, localization, manifest, Skald, GameXml and
//! animation JSON the same way (table/localization at
//! document level; the single-file export conditions are
//! unit-tested in services).
//!
//! The synthetic test always runs (harness logic in CI).
//! The real-corpus test is ignored and reads archives from
//! `MODFORGE_CORPUS_DIR` (uploaded zips/paks, never
//! committed):
//!
//! ```text
//! MODFORGE_CORPUS_DIR=~/workspace/user/files \
//!   cargo test -p modforge-core --test corpus_round_trip \
//!   -- --ignored --nocapture
//! ```
//!
//! Nested `.pak`/`.zip` entries recurse (bounded depth and
//! entry size), so a mod zip containing paks is covered
//! whole. Failures are collected with bounded examples and
//! reported at the end; the harness never weakens itself to
//! make a corpus pass.

use modforge_core::adb::AnimDb;
use modforge_core::cfg::CfgDocument;
use modforge_core::entities::EntityDef;
use modforge_core::files::GenericXml;
use modforge_core::formats::{
    AnimJson, BlendSpace, CharacterDefinition, CommandList, GameXml, Prefab, SkaldDatabase,
};
use modforge_core::material::MaterialFile;
use modforge_core::storm::Storm;
use modforge_core::xml::lossy_shapes;
use modforge_core::xml::trivia::{TriviaDoc, TypedTrivia};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 3;
const MAX_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const MAX_EXAMPLES: usize = 20;

const XML_EXTS: &[&str] = &[
    "xml",
    "ent",
    "mtl",
    "adb",
    "manifest",
    "ui",
    "bspace",
    "comb",
    "chrparams",
    "cdf",
    "prefab",
    "animevents",
    "xsd",
];

#[derive(Default)]
struct Stats {
    archives: usize,
    entries: usize,
    nested_archives: usize,
    skipped_large: usize,
    unreadable_archives: usize,
    /// ext -> (checked, byte-identical, semantic failures,
    /// unparseable)
    per_ext: BTreeMap<String, (usize, usize, usize, usize)>,
    /// Lossy shape category -> entry count.
    lossy: BTreeMap<String, usize>,
    /// Trivia tree: entries rendering byte-identical, and
    /// entries the forgiving loader accepts but the trivia
    /// parser refuses by name (fallback to semantic model).
    trivia_identical: usize,
    trivia_fallback: usize,
    /// Typed format -> (trivia-carried entries
    /// serializing byte-identical, canonical-fallback
    /// entries). Fallback is named, never a silent pass.
    typed_trivia: BTreeMap<String, (usize, usize)>,
    failures: Vec<String>,
}

impl Stats {
    fn fail(&mut self, origin: &str, what: &str) {
        if self.failures.len() < MAX_EXAMPLES {
            self.failures.push(format!("{origin}: {what}"));
        }
    }
    fn report(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "archives={} entries={} nested={} skipped_large={} unreadable_archives={}",
            self.archives,
            self.entries,
            self.nested_archives,
            self.skipped_large,
            self.unreadable_archives
        );
        for (ext, (checked, identical, failed, unparseable)) in &self.per_ext {
            let _ = writeln!(
                out,
                ".{ext}: checked={checked} byte_identical={identical} \
                 byte_diff={} semantic_failures={failed} unparseable={unparseable}",
                checked.saturating_sub(identical + failed + unparseable)
            );
        }
        let _ = writeln!(
            out,
            "trivia byte_identical={} fallback={}",
            self.trivia_identical, self.trivia_fallback
        );
        for (format, (identical, fallback)) in &self.typed_trivia {
            let _ = writeln!(
                out,
                "typed {format}: trivia_byte_identical={identical} fallback={fallback}"
            );
        }
        for (shape, count) in &self.lossy {
            let _ = writeln!(out, "lossy {shape}: {count} entries");
        }
        for failure in &self.failures {
            let _ = writeln!(out, "FAIL {failure}");
        }
        out
    }
    fn semantic_failures(&self) -> usize {
        self.per_ext.values().map(|(_, _, f, _)| f).sum()
    }
}

fn ext_of(name: &str) -> String {
    name.rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map_or_else(String::new, |(_, e)| e.to_ascii_lowercase())
}

const fn shape_category(shape: &modforge_core::xml::LossyShape) -> &'static str {
    use modforge_core::xml::LossyShape as S;
    match shape {
        S::Comments(_) => "comments",
        S::ProcessingInstructions(_) => "processing_instructions",
        S::Doctype => "doctype",
        S::CDataSections(_) => "cdata",
        S::MixedText(_) => "mixed_text",
        S::TextWhitespace(_) => "text_whitespace",
        S::OutsideRootText => "outside_root_text",
        S::AttributeWhitespace(_) => "attribute_whitespace",
        S::EntityReferences(_) => "entity_references",
        S::DeclarationEncoding(_) => "declaration_encoding",
        S::Bom => "bom",
        S::Utf16 => "utf16",
        S::Crlf => "crlf",
    }
}

/// Typed check: semantic identity always, byte
/// identity required when the model carries trivia,
/// fallback counted by format name.
fn check_typed(
    origin: &str,
    format: &str,
    preserves_trivia: bool,
    serialized: &[u8],
    original: &[u8],
    semantic_ok: bool,
    stats: &mut Stats,
) {
    {
        let slot = stats.typed_trivia.entry(format.to_owned()).or_default();
        if preserves_trivia && serialized == original {
            slot.0 += 1;
        } else if !preserves_trivia {
            slot.1 += 1;
        }
    }
    if preserves_trivia && serialized != original {
        stats.fail(
            origin,
            &format!("typed {format} trivia serialize not byte-identical"),
        );
    }
    if !semantic_ok {
        let ext = ext_of(origin);
        if let Some(per_ext) = stats.per_ext.get_mut(&ext) {
            per_ext.2 += 1;
        }
        stats.fail(origin, &format!("typed {format} round-trip differs"));
    }
}

/// Stage-4 typed checks by root shape: STORM, table,
/// localization, manifest, Skald, GameXml registry.
fn check_stage4_xml(
    origin: &str,
    name: &str,
    bytes: &[u8],
    semantic_root: &modforge_core::xml::XmlNode,
    stats: &mut Stats,
) {
    let root_tag = semantic_root.tag.as_str();
    if root_tag.eq_ignore_ascii_case("storm") {
        let storm = Storm::parse_bytes(bytes);
        check_typed(
            origin,
            "storm",
            storm.preserves_trivia(),
            &storm.serialize_bytes(),
            bytes,
            Storm::parse_bytes(&storm.serialize_bytes()) == storm,
            stats,
        );
    } else if root_tag.eq_ignore_ascii_case("Table") {
        let entries = modforge_core::localization::parse_table(bytes);
        let rendered = TypedTrivia::parse_bytes_exact(bytes)
            .and_then(|trivia| modforge_core::localization::render_table_trivia(&trivia, &entries));
        let serialized = rendered
            .clone()
            .unwrap_or_else(|| modforge_core::localization::render_table(&entries).into_bytes());
        check_typed(
            origin,
            "localization",
            rendered.is_some(),
            &serialized,
            bytes,
            modforge_core::localization::parse_table(&serialized) == entries,
            stats,
        );
    } else if root_tag == "kcd_mod" {
        if let Some(manifest) = modforge_core::services::parse_manifest(bytes) {
            let serialized = modforge_core::services::render_manifest(&manifest).into_bytes();
            let semantic_ok =
                modforge_core::services::parse_manifest(&serialized).is_some_and(|again| {
                    again.id == manifest.id
                        && again.name == manifest.name
                        && again.supports_game_versions == manifest.supports_game_versions
                        && modforge_core::services::manifest_unknowns_equal(
                            again.manifest_tree.as_ref(),
                            manifest.manifest_tree.as_ref(),
                        )
                });
            check_typed(
                origin,
                "manifest",
                // Trivia render materializes missing
                // known fields (patch behavior), so a
                // manifest missing fields renders patched,
                // not byte-identical: counted fallback.
                manifest.manifest_trivia.is_some() && serialized == bytes,
                &serialized,
                bytes,
                semantic_ok,
                stats,
            );
        }
    } else if let Some(db) = SkaldDatabase::parse(bytes) {
        check_typed(
            origin,
            "skald",
            db.preserves_trivia(),
            &db.serialize_bytes(),
            bytes,
            SkaldDatabase::parse(&db.serialize_bytes()).as_ref() == Some(&db),
            stats,
        );
    } else if root_tag == "database" || name.to_ascii_lowercase().contains("libs/tables/") {
        // Table document level: exact backing renders
        // byte-identical; the single-file staging
        // condition is unit-tested in services.
        // Mirror the load gate: exact backing only when
        // the trivia projection accounts for the semantic
        // model (forgiving-loader repairs fall back).
        let backing = TypedTrivia::parse_bytes_exact(bytes)
            .filter(|trivia| trivia.projection().as_ref() == Some(semantic_root));
        let serialized = backing
            .as_ref()
            .and_then(|trivia| {
                let projection = trivia.projection()?;
                trivia
                    .render_exact(&projection, |_| true)
                    .map(|(_, bytes)| bytes)
            })
            .unwrap_or_else(|| bytes.to_vec());
        check_typed(
            origin,
            "table",
            backing.is_some(),
            &serialized,
            bytes,
            true,
            stats,
        );
    } else if let Some(doc) = GameXml::parse(bytes) {
        check_typed(
            origin,
            "gamexml",
            doc.preserves_trivia(),
            &doc.serialize_bytes(),
            bytes,
            GameXml::parse(&doc.serialize_bytes()).as_ref() == Some(&doc),
            stats,
        );
    }
}

/// One entry: the round-trip identity for its kind. Returns
/// nothing; counts and failures land in `stats`.
fn check_entry(origin: &str, name: &str, bytes: &[u8], stats: &mut Stats) {
    let ext = ext_of(name);
    if ext == "json" {
        // Only the animation-JSON shape is typed; other
        // JSON is not this harness's round-trip claim.
        let Some(doc) = AnimJson::parse(bytes) else {
            return;
        };
        stats.per_ext.entry(ext).or_default().0 += 1;
        check_typed(
            origin,
            "anim-json",
            doc.preserves_trivia(),
            &doc.serialize_bytes(),
            bytes,
            AnimJson::parse(&doc.serialize_bytes()).as_ref() == Some(&doc),
            stats,
        );
        return;
    }
    let is_xml = XML_EXTS.contains(&ext.as_str());
    if !is_xml && !matches!(ext.as_str(), "lua" | "cfg") {
        return;
    }
    let slot = stats.per_ext.entry(ext.clone()).or_default();
    slot.0 += 1;
    if is_xml {
        for shape in lossy_shapes(bytes) {
            *stats
                .lossy
                .entry(shape_category(&shape).to_owned())
                .or_default() += 1;
        }
        let Some(doc) = GenericXml::parse(bytes) else {
            // Rootless command fragments are not documents;
            // the typed model is their round-trip check.
            if let Some(commands) = CommandList::parse(bytes).filter(|c| c.rootless) {
                check_typed(
                    origin,
                    "commands-fragment",
                    commands.preserves_trivia(),
                    &commands.serialize_bytes(),
                    bytes,
                    CommandList::parse(&commands.serialize_bytes()).as_ref() == Some(&commands),
                    stats,
                );
                return;
            }
            stats.per_ext.get_mut(&ext).expect("slot").3 += 1;
            return;
        };
        // Stage 2: trivia tree byte identity + projection
        // identity against the semantic model.
        match TriviaDoc::parse_bytes(bytes) {
            Ok(trivia) => {
                if trivia.render_bytes() != bytes {
                    stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
                    stats.fail(origin, "trivia render not byte-identical");
                } else if trivia
                    .root()
                    .is_none_or(|root| root.to_xml_node() != doc.root)
                {
                    // Forgiving-loader-only shape: the
                    // semantic parser repaired something
                    // the trivia tree carries verbatim, so
                    // typed backing refuses and canonical
                    // serialization + warnings own it.
                    // Semantic identity is still checked
                    // below on the generic serialize.
                    stats.trivia_fallback += 1;
                } else {
                    stats.trivia_identical += 1;
                }
            }
            Err(_) => stats.trivia_fallback += 1,
        }
        let serialized = doc.serialize();
        if serialized.as_bytes() == bytes {
            stats.per_ext.get_mut(&ext).expect("slot").1 += 1;
        }
        match GenericXml::parse(serialized.as_bytes()) {
            Some(again)
                if again.root == doc.root && again.has_declaration == doc.has_declaration => {}
            Some(_) => {
                stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
                stats.fail(origin, "generic XML parse-serialize-parse differs");
            }
            None => {
                stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
                stats.fail(origin, "serialized generic XML does not reparse");
            }
        }
        // Typed models where they exist: same identity on
        // the typed projection.
        match ext.as_str() {
            "mtl" => match MaterialFile::parse(bytes) {
                Some(file) => check_typed(
                    origin,
                    "mtl",
                    file.preserves_trivia(),
                    &file.serialize_bytes(),
                    bytes,
                    MaterialFile::parse(&file.serialize_bytes()).as_ref() == Some(&file),
                    stats,
                ),
                None => {
                    stats.per_ext.get_mut(&ext).expect("slot").3 += 1;
                }
            },
            "adb" => match AnimDb::parse(bytes) {
                Some(db) => check_typed(
                    origin,
                    "adb",
                    db.preserves_trivia(),
                    &db.serialize_bytes(),
                    bytes,
                    AnimDb::parse(&db.serialize_bytes()).as_ref() == Some(&db),
                    stats,
                ),
                None => {
                    stats.per_ext.get_mut(&ext).expect("slot").3 += 1;
                }
            },
            "cdf" => {
                if let Some(cdf) = CharacterDefinition::parse(bytes) {
                    check_typed(
                        origin,
                        "cdf",
                        cdf.preserves_trivia(),
                        &cdf.serialize_bytes(),
                        bytes,
                        CharacterDefinition::parse(&cdf.serialize_bytes()).as_ref() == Some(&cdf),
                        stats,
                    );
                }
            }
            "bspace" | "comb" => {
                if let Some(blend) = BlendSpace::parse(bytes) {
                    check_typed(
                        origin,
                        "blend",
                        blend.preserves_trivia(),
                        &blend.serialize_bytes(),
                        bytes,
                        BlendSpace::parse(&blend.serialize_bytes()).as_ref() == Some(&blend),
                        stats,
                    );
                }
            }
            "prefab" => {
                if let Some(prefab) = Prefab::parse(bytes) {
                    check_typed(
                        origin,
                        "prefab",
                        prefab.preserves_trivia(),
                        &prefab.serialize_bytes(),
                        bytes,
                        Prefab::parse(&prefab.serialize_bytes()).as_ref() == Some(&prefab),
                        stats,
                    );
                }
            }
            "xml" => {
                // Prefab/Commands roots ride .xml names.
                if let Some(prefab) = Prefab::parse(bytes) {
                    check_typed(
                        origin,
                        "prefab",
                        prefab.preserves_trivia(),
                        &prefab.serialize_bytes(),
                        bytes,
                        Prefab::parse(&prefab.serialize_bytes()).as_ref() == Some(&prefab),
                        stats,
                    );
                } else if let Some(commands) = CommandList::parse(bytes).filter(|c| !c.rootless) {
                    check_typed(
                        origin,
                        "commands",
                        commands.preserves_trivia(),
                        &commands.serialize_bytes(),
                        bytes,
                        CommandList::parse(&commands.serialize_bytes()).as_ref() == Some(&commands),
                        stats,
                    );
                } else {
                    check_stage4_xml(origin, name, bytes, &doc.root, stats);
                }
            }
            "manifest" => check_stage4_xml(origin, name, bytes, &doc.root, stats),
            "ent" => {
                if let Some(text) = modforge_core::xml::decode_bytes(bytes) {
                    match EntityDef::parse(&text, name.to_owned(), None, None) {
                        Some(def) => {
                            if def.render() != text {
                                stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
                                stats.fail(origin, "unedited .ent render not byte-exact");
                            }
                        }
                        None => {
                            stats.per_ext.get_mut(&ext).expect("slot").3 += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    } else if ext == "lua" {
        // Strict UTF-8 read + byte write is the editor's
        // unedited save; identity is exact or refused.
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                if text.as_bytes() == bytes {
                    stats.per_ext.get_mut(&ext).expect("slot").1 += 1;
                }
            }
            Err(_) => {
                stats.per_ext.get_mut(&ext).expect("slot").3 += 1;
            }
        }
    } else if ext == "cfg" {
        // Unedited save writes the original bytes (snapshot);
        // the normalized rendering must reparse to the same
        // lines.
        let doc = CfgDocument::load(&write_temp(bytes));
        if !doc.is_unedited() {
            stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
            stats.fail(origin, "freshly loaded cfg is not unedited");
        }
        let rendered = doc.to_string();
        if CfgDocument::parse(&rendered).lines != doc.lines {
            stats.per_ext.get_mut(&ext).expect("slot").2 += 1;
            stats.fail(origin, "cfg render-reparse lines differ");
        } else if rendered.as_bytes() == bytes {
            stats.per_ext.get_mut(&ext).expect("slot").1 += 1;
        }
    }
}

fn write_temp(bytes: &[u8]) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "modforge-corpus-cfg-{}-{}.cfg",
        std::process::id(),
        bytes.len()
    ));
    std::fs::write(&path, bytes).expect("temp cfg");
    path
}

fn check_archive(path: &Path, origin: &str, depth: usize, stats: &mut Stats) {
    let Ok(entries) = modforge_core::pak::read_entries(path) else {
        stats.unreadable_archives += 1;
        return;
    };
    for entry in entries {
        stats.entries += 1;
        let entry_origin = format!("{origin}:{}", entry.name);
        if entry.data.len() > MAX_ENTRY_BYTES {
            stats.skipped_large += 1;
            continue;
        }
        let ext = ext_of(&entry.name);
        if matches!(ext.as_str(), "pak" | "zip") && depth < MAX_DEPTH {
            stats.nested_archives += 1;
            let tmp = std::env::temp_dir().join(format!(
                "modforge-corpus-nested-{}-{}.pak",
                std::process::id(),
                stats.nested_archives
            ));
            if std::fs::write(&tmp, &entry.data).is_ok() {
                check_archive(&tmp, &entry_origin, depth + 1, stats);
                let _ = std::fs::remove_file(&tmp);
            } else {
                stats.unreadable_archives += 1;
            }
            continue;
        }
        check_entry(&entry_origin, &entry.name, &entry.data, stats);
    }
}

fn run_corpus(dir: &Path) -> Stats {
    let mut stats = Stats::default();
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("corpus dir readable")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("zip" | "pak")
            )
        })
        .collect();
    archives.sort();
    for archive in archives {
        stats.archives += 1;
        let origin = archive
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        check_archive(&archive, &origin, 0, &mut stats);
    }
    stats
}

#[test]
fn synthetic_corpus_round_trip() {
    let dir = modforge_core::util::temp_dir("corpus-synth");
    // Nested pak inside the outer archive.
    let nested = dir.join("nested.pak");
    modforge_core::pak::write_pak(
        &nested,
        &[(
            "Libs/Tables/rpg/perk.xml".to_owned(),
            b"<!-- c --><database><perks><perk perk_id=\"p1\"/></perks></database>".to_vec(),
        )],
    )
    .expect("corpus harness setup");
    let nested_bytes = std::fs::read(&nested).expect("corpus harness setup");
    std::fs::remove_file(&nested).expect("corpus harness setup");
    modforge_core::pak::write_pak(
        &dir.join("outer.zip"),
        &[
            (
                "Materials/x.mtl".to_owned(),
                b"<?xml version=\"1.0\" encoding=\"us-ascii\"?>\n<Material Shader=\"Illum\" />\n"
                    .to_vec(),
            ),
            (
                "Entities/Area.ent".to_owned(),
                b"<!-- helper -->\r\n<Entity Name=\"Area\" Invisible=\"true\"/>".to_vec(),
            ),
            (
                "Scripts/x.lua".to_owned(),
                "\u{feff}print('hi')\r\n".as_bytes().to_vec(),
            ),
            ("user.cfg".to_owned(), b"foo = 1 ; note\r\n".to_vec()),
            ("Data/Tables.pak".to_owned(), nested_bytes),
            (
                "shapes.xml".to_owned(),
                b"<?xml version=\"1.0\" encoding=\"windows-1250\"?>\n<!DOCTYPE root><!-- c --><root>pre<a x='1'/><![CDATA[<raw>]]><?pi d?>post</root><!-- tail -->"
                    .to_vec(),
            ),
            (
                "utf16.xml".to_owned(),
                {
                    let mut bytes = vec![0xFF, 0xFE];
                    for unit in "<root a=\"1\"><!-- c --></root>".encode_utf16() {
                        bytes.extend_from_slice(&unit.to_le_bytes());
                    }
                    bytes
                },
            ),
            (
                "crlf.xml".to_owned(),
                b"<root>\r\n\t<a b = '2' />\r\n</root>\r\n".to_vec(),
            ),
            // Forgiving-loader-only shape: invalid `--` in a
            // comment. Semantic parse succeeds, trivia
            // refuses by name -> counted fallback.
            (
                "fallback.xml".to_owned(),
                b"<!-- a -- b --><root/>".to_vec(),
            ),
            ("broken.xml".to_owned(), b"<a><b></a>".to_vec()),
            // Stage-3 typed formats, one trivia-carried
            // entry each plus a named .mtl fallback.
            (
                "Animations/db.adb".to_owned(),
                b"<AnimDB><!-- c --><FragmentList><Door><Fragment GUID=\"g\"/></Door></FragmentList></AnimDB>".to_vec(),
            ),
            (
                "hero.cdf".to_owned(),
                b"<CharacterDefinition><!-- c --><Model File=\"h.chr\"/></CharacterDefinition>".to_vec(),
            ),
            (
                "walk.bspace".to_owned(),
                b"<ParaGroup><!-- c --><Dimensions><Param Name=\"s\"/></Dimensions></ParaGroup>".to_vec(),
            ),
            (
                "house.prefab".to_owned(),
                b"<Prefab Id=\"h\"><!-- c --><Objects><Object Name=\"o\"/></Objects></Prefab>".to_vec(),
            ),
            (
                "cmds.xml".to_owned(),
                b"<Commands><!-- c --><Wait seconds=\"1\"/></Commands>".to_vec(),
            ),
            (
                "fragment.xml".to_owned(),
                b"<Wait seconds=\"1\"/>\n<!-- pause -->\n<Console command=\"x\"/>\n".to_vec(),
            ),
            (
                "fallback.mtl".to_owned(),
                b"<!-- a -- b --><Material Shader=\"Illum\"/>".to_vec(),
            ),
            ("mesh.cgf".to_owned(), vec![0u8; 16]),
            // Stage-4/5 typed formats, one trivia-carried
            // entry each plus a duplicate-key JSON fallback.
            // (The nested perk.xml above is the table entry.)
            (
                "Libs/Storm/storm__x.xml".to_owned(),
                b"<storm category=\"clothes\"><!-- c --><common><source path=\"a.xml\"/></common><tasks><task name=\"t\" class=\"C\"><source path=\"x\"/></task></tasks><rules><rule name=\"r1\"><conditions><hasName name=\"n\"/></conditions><operations><setUnderwear name=\"u\"/></operations></rule></rules></storm>".to_vec(),
            ),
            (
                "Localization/English_xml/text__x.xml".to_owned(),
                b"<Table><!-- c --><Row><Cell>k</Cell><Cell>unused</Cell><Cell>v</Cell></Row></Table>".to_vec(),
            ),
            (
                "mod.manifest".to_owned(),
                b"<!-- c --><kcd_mod><info><name>X</name><description>d</description><author>a</author><version>1.0</version><created_on>2026-01-01</created_on><modid>x</modid><modifies_level>false</modifies_level></info><supports><version>1.0</version></supports></kcd_mod>".to_vec(),
            ),
            (
                "Quests/db.xml".to_owned(),
                b"<Database Name=\"q\"><!-- c --><Skald><Quest name=\"q1\"/></Skald></Database>".to_vec(),
            ),
            (
                "AI/trees.xml".to_owned(),
                b"<BehaviorTrees><!-- c --><BehaviorTree name=\"a\"><Root id=\"1\"/></BehaviorTree></BehaviorTrees>".to_vec(),
            ),
            (
                "Animations/presets.json".to_owned(),
                b"{\"entries\": [{\"path\": \"a.dba\", \"weight\": 1.50,},],}".to_vec(),
            ),
            (
                "Animations/dup.json".to_owned(),
                b"{\"entries\": [], \"entries\": [{\"name\": \"x\"}]}".to_vec(),
            ),
        ],
    )
    .expect("corpus harness setup");
    let stats = run_corpus(&dir);
    let report = stats.report();
    assert_eq!(stats.archives, 1, "{report}");
    assert_eq!(stats.nested_archives, 1, "{report}");
    assert_eq!(stats.semantic_failures(), 0, "{report}");
    // The broken XML is counted unparseable, not a failure.
    assert_eq!(stats.per_ext["xml"].3, 1, "{report}");
    assert!(stats.lossy.contains_key("comments"), "{report}");
    assert!(stats.lossy.contains_key("crlf"), "{report}");
    // Trivia: nested perk.xml, x.mtl, Area.ent, shapes,
    // utf16, crlf, the stage-3 typed entries (adb, cdf,
    // bspace, prefab, cmds) and the stage-4 XML entries
    // (storm, localization, manifest, skald, gamexml)
    // render byte-identical; fallback.xml and
    // fallback.mtl are the named refusals. The rootless
    // fragment is not a document and counts only in the
    // typed stats below.
    assert_eq!(stats.trivia_identical, 16, "{report}");
    assert_eq!(stats.trivia_fallback, 2, "{report}");
    // Stage-3 typed stats: every format carried trivia
    // except the named .mtl fallback.
    assert_eq!(stats.typed_trivia["mtl"], (1, 1), "{report}");
    assert_eq!(stats.typed_trivia["adb"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["cdf"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["blend"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["prefab"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["commands"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["commands-fragment"], (1, 0), "{report}");
    // Stage-4/5 typed stats: every format carried trivia
    // except the duplicate-key JSON fallback.
    assert_eq!(stats.typed_trivia["table"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["storm"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["localization"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["manifest"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["skald"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["gamexml"], (1, 0), "{report}");
    assert_eq!(stats.typed_trivia["anim-json"], (1, 1), "{report}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs MODFORGE_CORPUS_DIR with real archives"]
fn real_corpus_round_trip() {
    let dir = std::env::var("MODFORGE_CORPUS_DIR")
        .expect("set MODFORGE_CORPUS_DIR to the uploaded archives folder");
    let stats = run_corpus(Path::new(&dir));
    println!("{}", stats.report());
    assert_eq!(
        stats.semantic_failures(),
        0,
        "semantic round-trip failures in corpus (see report above)"
    );
}
