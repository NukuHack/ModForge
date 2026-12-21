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
