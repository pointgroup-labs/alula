//! The prover's authorization oracle. Sound only if the prover summarizes `require_auth` with the
//! same hook.

use soroban_sdk::Address;

unsafe extern "C" {
    fn CERTORA_SOROBAN_is_auth(address: u64) -> u64;
}

/// Whether the prover's authorization oracle holds `address` to have authorized this invocation.
pub fn is_auth(address: &Address) -> bool {
    unsafe { CERTORA_SOROBAN_is_auth(address.to_val().get_payload()) != 0 }
}
