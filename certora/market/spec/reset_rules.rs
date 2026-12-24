//! Controls on `steps::reset`, which steps-build rules run first, since the prover reads a zero-initialized static
//! as arbitrary: after it no processor step or liquidation summary is armed, the processor steps' memos and the
//! liquidation summaries' debt-worth and amount memories hold no answer, and the fund is untrusted.

use cvlr::asserts::*;
use cvlr_macros::rule;

use crate::certora_spec::{external, modular_liquidation, processor_steps, steps::reset};

/// **After a reset no processor step is armed and none of their memos holds an answer.**
#[rule]
pub fn a_reset_leaves_no_processor_step_armed() {
    reset();
    cvlr_assert!(processor_steps::disarmed());
}

/// **After a reset no liquidation summary is armed and neither the debt-worth nor the amount memory holds an answer.**
#[rule]
pub fn a_reset_leaves_no_liquidation_summary_armed() {
    reset();
    cvlr_assert!(modular_liquidation::disarmed());
}

/// **After a reset the insurance fund is not trusted to approve nothing negative.**
#[rule]
pub fn a_reset_leaves_the_fund_untrusted() {
    reset();
    let trusted = unsafe {
        core::ptr::read_volatile(core::ptr::addr_of!(external::FUND_APPROVES_NOTHING_NEGATIVE))
    };
    cvlr_assert!(!trusted);
}
