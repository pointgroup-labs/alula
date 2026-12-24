#![no_std]

mod chainlink;
pub mod contract;

#[cfg(feature = "certora")]
extern crate core as std;

#[cfg(feature = "certora")]
#[path = "../../../certora/chainlink_sep_40_adapter/spec/mod.rs"]
pub mod certora_spec;

#[cfg(test)]
mod certora_props;
#[cfg(test)]
mod tests;
