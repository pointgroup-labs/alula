//! The referrer-free operation fees' last question and its answer, for a rule that arms `FEES_RECORDED` because it
//! asks one question twice, as a simulated withdrawal and the real one do. Sound because without a referrer the fees
//! answer an equal amount and rate equally under any two fee configs
//! (`operation_fees_without_a_referrer_answer_an_equal_question_equally`). Kept in temporary storage, which the host
//! models as a map.

use soroban_sdk::{Env, Symbol, symbol_short};

const FEES_ASKED: Symbol = symbol_short!("fr_oq");
const FEES_ANSWER: Symbol = symbol_short!("fr_oa");

/// Forgets the answer: the prover's initial storage is arbitrary.
pub fn forget_fee_records(e: &Env) {
    e.storage().temporary().remove(&FEES_ANSWER);
}

/// The last recorded answer since `forget_fee_records`, if it was to this amount and rate: `Some(None)` for an
/// overflow, `Some(Some(sum))` for the fee sum. `None` when nothing is recorded or the last question differs.
pub fn recorded_operation_fees(e: &Env, amount: i128, fee_bps: u32) -> Option<Option<i128>> {
    let record = e.storage().temporary();
    let answer: (bool, i128) = record.get(&FEES_ANSWER)?;
    (record.get::<_, (i128, u32)>(&FEES_ASKED) == Some((amount, fee_bps)))
        .then_some(answer.0.then_some(answer.1))
}

/// Records the referrer-free operation fees' answer to this amount and rate in place of the last one.
pub fn record_operation_fees(e: &Env, amount: i128, fee_bps: u32, fee_sum: Option<i128>) {
    let record = e.storage().temporary();
    record.set(&FEES_ASKED, &(amount, fee_bps));
    record.set(&FEES_ANSWER, &(fee_sum.is_some(), fee_sum.unwrap_or(0)));
}
