//! Tests for `editors` (split out of `editors.rs` for readability).

use super::History;

#[test]
fn undo_redo_and_branch() {
    let mut h = History::new(0);
    assert!(!h.can_undo());
    h.checkpoint(&1, true, PartialEq::eq);
    h.checkpoint(&2, true, PartialEq::eq);
    assert_eq!(h.undo(), Some(1));
    assert_eq!(h.undo(), Some(0));
    assert_eq!(h.undo(), None);
    assert_eq!(h.redo(), Some(1));
    // New checkpoint clears the redo branch.
    h.checkpoint(&5, true, PartialEq::eq);
    assert!(!h.can_redo());
    assert_eq!(h.undo(), Some(1));
}

#[test]
fn coalescing_and_cap() {
    let mut h = History::new(0);
    h.checkpoint(&1, false, PartialEq::eq);
    // Within 800 ms and past the initial state: replaces top.
    h.checkpoint(&2, false, PartialEq::eq);
    assert_eq!(h.undo(), Some(0));
    let mut h = History::new(0);
    for i in 1..=150 {
        h.checkpoint(&i, true, PartialEq::eq);
    }
    let mut steps = 0;
    while h.undo().is_some() {
        steps += 1;
    }
    assert_eq!(steps, 99);
}
