//! Tests for `lua_api` (split out of `lua_api.rs` for readability).

use super::*;

#[test]
fn table_is_sorted_and_searchable() {
    assert!(API_FUNCTIONS
        .windows(2)
        .all(|w| (w[0].table, w[0].name) < (w[1].table, w[1].name)));
    assert!(api_tables().contains(&"System"));
    assert!(table_functions("System")
        .iter()
        .any(|f| f.name == "LogAlways"));
    assert!(table_functions("Nope").is_empty());
    assert!(table_functions("System")[0].takes_args());
    assert!(function_name_count("LogAlways") >= 1);
    assert_eq!(function_name_count("NoSuchFunction"), 0);
}

#[test]
fn script_bind_coverage_and_signatures() {
    // script_bind_2025_01_14 + lua_dump_state + vanilla call sites,
    // up from 436 functions / 56 tables (vanilla only). Exact counts
    // pin the generated table; regeneration updates them deliberately.
    assert_eq!(API_FUNCTIONS.len(), 2313);
    assert_eq!(api_tables().len(), 86);
    assert_eq!(API_FUNCTIONS.iter().filter(|f| f.confirmed).count(), 1304);
    // Tables vanilla never calls are present now.
    assert!(api_tables().contains(&"QuestSystem"));
    assert!(table_functions("QuestSystem")
        .iter()
        .any(|f| f.name == "ActivateQuest"));
    // Documented parameter names replace inferred hints, and the
    // vanilla colon form survives for object methods.
    let add_buff = table_functions("Soul")
        .iter()
        .find(|f| f.name == "AddBuff")
        .expect("Soul.AddBuff documented");
    assert_eq!(add_buff.signature, "soul:AddBuff(buff_id[, perk_id])");
    assert!(add_buff.confirmed);
    // Dump-only global, confirmed by the state dump alone.
    let quit = table_functions("System")
        .iter()
        .find(|f| f.name == "Quit")
        .expect("System.Quit in dump");
    assert!(quit.confirmed && !quit.takes_args());
}
