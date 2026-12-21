//! Intel Gen7 (Ivy Bridge, HD Graphics 4000 `8086:0166`) PRM-Register & Validator.

pub mod regs;
pub mod validator;

pub use validator::{Gen7BatchValidator, Gen7DryRunReport};
