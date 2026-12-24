#![no_std]

mod constants;
pub mod contract;
mod error;
pub mod events;
mod redstone;
mod storage;

#[cfg(feature = "certora")]
extern crate core as std;

#[cfg(feature = "certora")]
#[path = "../../../certora/redstone_sep_40_adapter/spec/mod.rs"]
pub mod certora_spec;

#[cfg(test)]
mod certora_props;
#[cfg(test)]
mod tests;
