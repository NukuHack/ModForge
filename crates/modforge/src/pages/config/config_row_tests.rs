//! Tests for `config` (split out of `config.rs` for readability).

use super::config_row_widths;

#[test]
fn row_columns_sum_to_same_span_for_every_line_kind() {
    for row_width in [700.0, 1100.0, 1600.0, 2400.0] {
        let spacing = 8.0;
        let w = config_row_widths(row_width, spacing);
        // Outer: line number + fields + actions + spacings.
        let outer = 44.0 + w.fields + w.actions + spacing * 2.0;
        assert!(
            (outer - w.inner).abs() < 0.01,
            "{row_width}: {outer} vs {}",
            w.inner
        );
        // Setting fields.
        let setting = w.key + 12.0 + w.value + w.comment + spacing * 3.0;
        assert!(
            (setting - w.fields).abs() < 0.01,
            "{row_width}: setting {setting}"
        );
        // Bind fields span the same total.
        let bind = w.key + w.command + w.comment + spacing * 2.0;
        assert!((bind - w.fields).abs() < 0.01, "{row_width}: bind {bind}");
        // Raw spans fields exactly (by construction).
        assert!(w.comment >= 40.0 && w.command >= 40.0);
    }
}
