//! Certora Sunbeam rules for the RedStone SEP-40 adapter. A rule counts as proved only
//! with a recorded prover verdict against the artifact's hash.

// A plain conjunction keeps the SMT encoding free of a generic `contains`, as in the market's spec.
#![allow(clippy::manual_range_contains)]

pub mod adapter_rules;
pub mod external;
