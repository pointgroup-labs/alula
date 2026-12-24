//! The Data Feeds proxy as typed nondeterministic answers: unplanned, any round or a failure from `any_failure`.
//! A planned round answers every read at the decimals it was planned for, whatever the data id, and fails every
//! other read, so a rule that sees it back proves the adapter asked at those decimals.

use cvlr::nondet::nondet;
use soroban_sdk::{BytesN, ConversionError, I256, InvokeError, Symbol, symbol_short};

use crate::chainlink::{DataFeedsProxyClient, ProxyReadError, Round};

const PLAN: Symbol = symbol_short!("CRTplan");
const PLAN_DECIMALS: Symbol = symbol_short!("CRTdecs");
const PLAN_HI_HI: Symbol = symbol_short!("CRThihi");
const PLAN_HI_LO: Symbol = symbol_short!("CRThilo");
const PLAN_LO_HI: Symbol = symbol_short!("CRTlohi");
const PLAN_LO_LO: Symbol = symbol_short!("CRTlolo");
const PLAN_STAMP: Symbol = symbol_short!("CRTstamp");
const FAILS: u32 = 1;
const ANSWERS: u32 = 2;

pub type RoundAnswer = Result<Result<Round, ConversionError>, Result<ProxyReadError, InvokeError>>;

/// The proxy answers a round of `pieces` (big-endian `I256` pieces) stamped `timestamp` to a read of any
/// data id at `decimals`, and fails any other read, for the rest of the run.
pub fn plan_round(
    e: &soroban_sdk::Env,
    decimals: u32,
    pieces: (i64, u64, u64, u64),
    timestamp: u64,
) {
    let storage = e.storage().temporary();
    storage.set(&PLAN_DECIMALS, &decimals);
    storage.set(&PLAN_HI_HI, &pieces.0);
    storage.set(&PLAN_HI_LO, &pieces.1);
    storage.set(&PLAN_LO_HI, &pieces.2);
    storage.set(&PLAN_LO_LO, &pieces.3);
    storage.set(&PLAN_STAMP, &timestamp);
    storage.set(&PLAN, &ANSWERS);
}

/// Every read fails, each with a failure from `any_failure`.
pub fn plan_failure(e: &soroban_sdk::Env) {
    e.storage().temporary().set(&PLAN, &FAILS);
}

/// `DataFeedsProxyClient::try_latest_round`: as `plan_round` or `plan_failure` set, else any round or a
/// failure from `any_failure`.
pub fn try_latest_round(
    client: &DataFeedsProxyClient,
    _data_id: &BytesN<32>,
    decimals: &u32,
) -> RoundAnswer {
    let e = &client.env;
    let storage = e.storage().temporary();
    match storage.get::<_, u32>(&PLAN) {
        Some(ANSWERS) if storage.get::<_, u32>(&PLAN_DECIMALS) == Some(*decimals) => {
            let answer = I256::from_parts(
                e,
                storage.get(&PLAN_HI_HI).unwrap_or(0),
                storage.get(&PLAN_HI_LO).unwrap_or(0),
                storage.get(&PLAN_LO_HI).unwrap_or(0),
                storage.get(&PLAN_LO_LO).unwrap_or(0),
            );
            Ok(Ok(Round {
                answer,
                round_id: nondet(),
                timestamp: storage.get(&PLAN_STAMP).unwrap_or(0),
            }))
        }
        Some(ANSWERS) | Some(FAILS) => any_failure(),
        _ if nondet::<bool>() => {
            let answer = I256::from_parts(e, nondet(), nondet(), nondet(), nondet());
            Ok(Ok(Round { answer, round_id: nondet(), timestamp: nondet() }))
        }
        _ => any_failure(),
    }
}

/// `DataFeedsProxyClient::latest_round`: the same answer, and a failed read aborts the invocation.
pub fn latest_round(client: &DataFeedsProxyClient, data_id: &BytesN<32>, decimals: &u32) {
    if !matches!(try_latest_round(client, data_id, decimals), Ok(Ok(_))) {
        panic!();
    }
}

/// A conversion error, a proxy error, an abort, or a contract error of code 5 or more. Lower contract codes
/// are assumed away: the adapter treats every failure alike.
fn any_failure() -> RoundAnswer {
    match nondet::<u32>() {
        0 => Ok(Err(ConversionError)),
        1 => Err(Ok(ProxyReadError::NoDataPresent)),
        2 => Err(Ok(ProxyReadError::InvalidDecimals)),
        3 => Err(Ok(ProxyReadError::RoundsToZero)),
        4 => Err(Err(InvokeError::Abort)),
        code => Err(Err(InvokeError::Contract(code))),
    }
}
