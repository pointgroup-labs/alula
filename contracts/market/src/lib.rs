#![no_std]

pub mod accrual;
pub mod constants;
pub mod contract;
pub mod error;
pub mod events;
pub mod farms;
pub mod interest_rate;
pub mod interest_rate_model;
pub mod math_utils;
pub mod misc;
pub mod obligation;
pub mod oracle;
pub mod pool;
pub mod processors;
pub mod request;
pub mod storage;
pub mod swap;

#[cfg(feature = "certora")]
extern crate core as std;

#[cfg(feature = "certora")]
#[path = "../../../certora/market/spec/mod.rs"]
pub mod certora_spec;
#[cfg(any(feature = "certora-summaries", feature = "certora-steps"))]
use certora_spec::processor_steps;
#[cfg(feature = "certora-entry")]
use certora_spec::refusals;
#[cfg(feature = "certora-shares")]
use certora_spec::shares;
#[cfg(feature = "certora")]
pub use certora_spec::spec_helpers;
#[cfg(feature = "certora-steps")]
use certora_spec::steps;
#[cfg(feature = "certora-summaries")]
use certora_spec::summaries;
#[cfg(any(
    feature = "certora-summaries",
    feature = "certora-entry",
    feature = "certora-steps"
))]
use certora_summary::summarized;
#[cfg(not(feature = "certora"))]
pub(crate) use soroban_sdk::map as smap;
#[cfg(feature = "certora")]
macro_rules! smap {
    ($env:expr $(,)?) => {
        soroban_sdk::Map::new($env)
    };
    ($env:expr, $(($k:expr, $v:expr $(,)?)),+ $(,)?) => {{
        let mut map = soroban_sdk::Map::new($env);
        $(map.set($k, $v);)+
        map
    }};
}
#[cfg(feature = "certora")]
pub(crate) use smap;
