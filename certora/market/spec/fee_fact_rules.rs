//! The bounds the `certora-steps` fee payout pass grants at a share it does not take by case.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;

use crate::{certora_spec::steps::FEE_SHARE_BOUND, constants::BPS_FACTOR};

/// **For a bucket in `0..=FEE_SHARE_BOUND` the truncated product is at least zero, and at most the bucket at a share
/// within 100 %**: the bounds `steps::pay_fee_beneficiary` grants, with `FEE_SHARES_BY_CASE` armed, at any share but
/// the four it computes. The product is the floored share
/// (`a_fee_share_inside_the_share_bound_is_the_truncated_product`).
#[rule]
pub fn a_fee_share_inside_the_share_bound_lies_between_nothing_and_the_bucket() {
    let (bucket, share_bps): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(0 <= bucket && bucket <= FEE_SHARE_BOUND);

    let amount = bucket.wrapping_mul(share_bps as i128) / BPS_FACTOR;

    cvlr_assert!(0 <= amount);
    cvlr_assert!(share_bps as i128 > BPS_FACTOR || amount <= bucket);
}
