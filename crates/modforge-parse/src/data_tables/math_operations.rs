//! `MATH_OPERATIONS` table (split out of `data_tables.rs` so the
//! type definitions stay readable; rows are data, diff them as data).

use super::{BuffOp, MathOperation};

#[rustfmt::skip]
// Rows: (op, constant, symbol, value, name).
pub static MATH_OPERATIONS: &[MathOperation] = &[
    MathOperation::new(BuffOp::Add, "ADD", '+', 0, "AddAbsolute"),
    MathOperation::new(BuffOp::Sub, "SUBTRACT", '-', 1, "SubtractAbsolute"),
    MathOperation::new(BuffOp::Set, "SET", '=', 2, "SetAbsolute"),
    MathOperation::new(BuffOp::Mul, "MULTIPLY", '*', 3, "AddRelativeToBase"),
    MathOperation::new(BuffOp::Percent, "DIVIDE", '%', 4, "MultiplyCurrent"),
    MathOperation::new(BuffOp::Less, "MINIMUM", '<', 5, "Minimum"),
    MathOperation::new(BuffOp::Greater, "MAXIMUM", '>', 6, "Maximum"),
    MathOperation::new(BuffOp::Not, "NEGATE", '!', 7, "NegateRelativeToValue"),
];
