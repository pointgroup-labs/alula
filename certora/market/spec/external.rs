//! Answers of the contracts the market calls, at the strength of an unresolved call: any well-formed value unless a
//! rule plans or pins it, or trusts the fund to approve nothing negative. Each answer the market reads is drawn
//! typed: decoding the composite result of an unresolved call corrupts the prover's object model.

use cvlr::nondet::nondet;
use insurance_fund_interface::{CoverageStatus, InsuranceFundClient, IssueRequestResult};
use sep_40_oracle::{Asset, PriceData, PriceFeedClient};
use soroban_sdk::{
    Address, ContractExecutable, ConversionError, Env, Error, IntoVal, InvokeError, Symbol, Val,
    Vec as SorobanVec, symbol_short, token::TokenClient,
};

// On the prover a static written inside the call can read back unwritten after it, so a rule that checks the
// market's verdict against the feed's answer plans that answer in storage instead.
const PLANNED: Symbol = symbol_short!("CRTfeed");
const PLANNED_PRICE: Symbol = symbol_short!("CRTfeedp");
const PLANNED_STAMP: Symbol = symbol_short!("CRTfeeds");
const PLANNED_SCALE: Symbol = symbol_short!("CRTscale");
const PLANNED_DECIMALS: Symbol = symbol_short!("CRTdecs");
const PLANNED_COVER: Symbol = symbol_short!("CRTcover");
const PINNED_PRICE: Symbol = symbol_short!("CRTpin");
const PLANNED_PAYOUT: Symbol = symbol_short!("CRTpay");
const SILENT: u32 = 1;
const ANSWERS: u32 = 2;
const PINNED: u32 = 3;

/// `PriceFeedClient::lastprice`: the planned answer, else a Stellar asset's pin stamped now, else any price data or
/// none. The plan is read first and a pin marks it: initial storage is arbitrary, so a pin the rule never set can
/// sit under any asset and must not override the rule's own plan.
pub fn lastprice(feed: &PriceFeedClient, asset: &Asset) -> Option<PriceData> {
    let storage = feed.env.storage().temporary();
    match storage.get::<_, u32>(&PLANNED) {
        Some(SILENT) => return None,
        Some(ANSWERS) => {
            return Some(PriceData {
                price: storage.get(&PLANNED_PRICE).unwrap_or(0),
                timestamp: storage.get(&PLANNED_STAMP).unwrap_or(0),
            });
        }
        _ => {}
    }
    if let Asset::Stellar(address) = asset
        && let Some(price) = storage.get::<_, i128>(&(PINNED_PRICE, address.clone()))
    {
        return Some(PriceData { price, timestamp: feed.env.ledger().timestamp() });
    }
    if nondet::<bool>() { Some(PriceData { price: nondet(), timestamp: nondet() }) } else { None }
}

/// The feed answers `price` for `asset`, stamped at the reading ledger's time, in place of any earlier plan and until
/// a later pin of `asset` or plan replaces it. Rules pin prices because the market's price cache lasts one
/// invocation; the market validates the answer, so a non-positive pin is refused.
pub fn pin_price(e: &Env, asset: &Address, price: i128) {
    let storage = e.storage().temporary();
    storage.set(&PLANNED, &PINNED);
    storage.set(&(PINNED_PRICE, asset.clone()), &price);
}

/// Any answer the feed could give (none, or a price and its timestamp), fixed for the `lastprice` calls that follow
/// until a pin or another plan replaces it, and handed back so the rule can read it.
pub fn plan_any_feed_answer(e: &Env) -> Option<(i128, u64)> {
    let storage = e.storage().temporary();
    if nondet::<bool>() {
        storage.set(&PLANNED, &SILENT);
        return None;
    }
    let (price, stamp): (i128, u64) = (nondet(), nondet());
    storage.set(&PLANNED_PRICE, &price);
    storage.set(&PLANNED_STAMP, &stamp);
    storage.set(&PLANNED, &ANSWERS);
    Some((price, stamp))
}

/// Fixes `decimals`'s answer for this run to one the rule drew: `None` fails the call. The rule must draw it: an
/// answer drawn inside this helper does not read back in `try_decimals` on the prover.
pub fn plan_decimals(e: &Env, answer: Option<u32>) {
    let storage = e.storage().temporary();
    match answer {
        None => storage.set(&PLANNED_SCALE, &SILENT),
        Some(decimals) => {
            storage.set(&PLANNED_DECIMALS, &decimals);
            storage.set(&PLANNED_SCALE, &ANSWERS);
        }
    }
}

/// `PriceFeedClient::try_decimals` at construction: the planned answer, else any decimals or a failed call; the
/// market reads only `Ok(Ok(decimals))`.
#[allow(clippy::type_complexity)]
pub fn try_decimals(
    feed: &PriceFeedClient,
) -> Result<Result<u32, ConversionError>, Result<Error, InvokeError>> {
    let storage = feed.env.storage().temporary();
    match storage.get::<_, u32>(&PLANNED_SCALE) {
        Some(SILENT) => Err(Err(InvokeError::Abort)),
        Some(ANSWERS) => Ok(Ok(storage.get(&PLANNED_DECIMALS).unwrap_or(0))),
        _ if nondet::<bool>() => Ok(Ok(nondet())),
        _ => Err(Err(InvokeError::Abort)),
    }
}

/// Fixes this run's fund to file every cover request, so a rule scopes to `Recorded` by its input rather than
/// by an outcome the market computes.
pub fn plan_a_recorded_cover(e: &Env) {
    e.storage().temporary().set(&PLANNED_COVER, &ANSWERS);
}

/// `InsuranceFundClient::request_coverage`: `Recorded` with any id when planned (`plan_a_recorded_cover`), else
/// `Recorded` or `Immediate` with any value.
pub fn request_coverage(
    fund: &InsuranceFundClient,
    _token: &Address,
    _amount: &i128,
) -> IssueRequestResult {
    let planned = fund.env.storage().temporary().get::<_, u32>(&PLANNED_COVER);
    if planned == Some(ANSWERS) || nondet::<bool>() {
        IssueRequestResult::Recorded(nondet())
    } else {
        IssueRequestResult::Immediate(nondet())
    }
}

/// Set by a rule that trusts the fund never to approve a negative amount: `get_status`'s `Ready` and the modular
/// claim pass's receipt (`modular_risk.rs`) are then non-negative, and any amount unset. A static is arbitrary until
/// a rule writes it, and clearing it only widens what is drawn.
pub static mut FUND_APPROVES_NOTHING_NEGATIVE: bool = false;

/// `InsuranceFundClient::get_status`: none, `Pending`, or `Ready` with any amount, under
/// `FUND_APPROVES_NOTHING_NEGATIVE` a non-negative one.
pub fn get_status(_fund: &InsuranceFundClient, _request_id: &u64) -> Option<CoverageStatus> {
    if nondet::<bool>() {
        None
    } else if nondet::<bool>() {
        Some(CoverageStatus::Pending)
    } else {
        let approved: i128 = nondet();
        if unsafe { FUND_APPROVES_NOTHING_NEGATIVE } {
            cvlr::asserts::cvlr_assume!(approved >= 0);
        }
        Some(CoverageStatus::Ready(approved))
    }
}

/// Whether a farm refuses the stake push; the market only reads `is_err()` of the real answer.
pub fn stake_push_refused() -> bool {
    nondet()
}

/// Fixes whether this run's tolerant fee payouts reach their beneficiaries: every one received, or every
/// one refused. The rule draws `received` and passes it in, as for `plan_decimals`.
pub fn plan_fee_payouts(e: &Env, received: bool) {
    e.storage().temporary().set(&PLANNED_PAYOUT, &if received { ANSWERS } else { SILENT });
}

/// `try_transfer(..).is_err()` of a tolerant fee payout: refused with nothing moved, or the transfer the
/// strict payout makes. Unplanned, either.
pub fn transfer_refused(token: &TokenClient, from: &Address, to: &Address, amount: &i128) -> bool {
    let refused = match token.env.storage().temporary().get::<_, u32>(&PLANNED_PAYOUT) {
        Some(SILENT) => true,
        Some(ANSWERS) => false,
        _ => nondet(),
    };
    if !refused {
        transfer(token, from, to, amount);
    }
    refused
}

/// `TokenClient::transfer`'s host call with its arguments pushed one by one: the client's conversion loop would
/// need a loop bound of three in every rule that pays out.
pub fn transfer(token: &TokenClient, from: &Address, to: &Address, amount: &i128) {
    let e = &token.env;
    let mut args: SorobanVec<Val> = SorobanVec::new(e);
    args.push_back(from.to_val());
    args.push_back(to.to_val());
    args.push_back(amount.into_val(e));
    e.invoke_contract::<()>(&token.address, &symbol_short!("transfer"), args);
}

/// `TokenClient::transfer_from`'s host call, its arguments pushed one by one as for `transfer`.
pub fn transfer_from(
    token: &TokenClient,
    spender: &Address,
    from: &Address,
    to: &Address,
    amount: &i128,
) {
    let e = &token.env;
    let mut args: SorobanVec<Val> = SorobanVec::new(e);
    args.push_back(spender.to_val());
    args.push_back(from.to_val());
    args.push_back(to.to_val());
    args.push_back(amount.into_val(e));
    e.invoke_contract::<()>(&token.address, &Symbol::new(e, "transfer_from"), args);
}

/// `FlashLoanClient::exec_op`'s host call on the receiver, its arguments pushed one by one as for
/// `transfer`.
pub fn exec_op(
    e: &Env,
    receiver: &Address,
    initiator: &Address,
    token: &Address,
    amount: &i128,
    fee: &i128,
) {
    let mut args: SorobanVec<Val> = SorobanVec::new(e);
    args.push_back(initiator.to_val());
    args.push_back(token.to_val());
    args.push_back(amount.into_val(e));
    args.push_back(fee.into_val(e));
    e.invoke_contract::<()>(receiver, &symbol_short!("exec_op"), args);
}

/// `try_add_reserves` of a tolerant payout to the fund, whose answer the market drops: the notice made,
/// or refused with nothing recorded.
pub fn try_add_reserves(fund: &InsuranceFundClient, token: &Address, amount: &i128) {
    if nondet::<bool>() {
        fund.add_reserves(token, amount);
    }
}

/// `Deployer::update_current_contract` as the market calls it, with a Wasm hash: the host call the SDK
/// makes for that arm. The other arm's two host functions are not in the prover's environment.
pub fn update_current_contract(e: &Env, executable: ContractExecutable) {
    match executable {
        #[allow(deprecated)]
        ContractExecutable::Wasm(wasm_hash) => e.deployer().update_current_contract_wasm(wasm_hash),
        ContractExecutable::ExternalRef(_) => unreachable!(),
    }
}
