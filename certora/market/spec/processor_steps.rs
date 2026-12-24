//! Steps inside the money processors, summarized so a processor body runs as code around them.
//!
//! On the `certora-modular` build more steps behind withdraw, borrow and deposit are summaries too: the pool read
//! (`pool_try_get`, exact) and the operation fees (`modular_money::operation_fees`) for every rule, the others here
//! only for a rule that arms them (`arm`), every other rule running their originals so the build's other rules keep
//! the determinism they compare with. The facts of the four conversion steps, the headroom and the borrow are rules
//! of `modular_steps_rules.rs` on the originals, the memos' of `memo_fact_rules.rs` (the quotient's none: it is
//! pure); every other arm names its source, only asserts a shape or only widens.

use cvlr::nondet::*;
use soroban_sdk::Address;

#[cfg(feature = "certora-modular")]
pub use self::armed::*;
use crate::{farms::FarmKind, obligation::Obligation};

/// `farms::farm_stake`: any stake. The original only reads the obligation, and prover builds push no stake and
/// publish no event, so its value is dead there; the summary drops its bad-debt key loop, which would still run.
pub fn farm_stake(_obligation: &Obligation, _pool_address: &Address, _kind: FarmKind) -> i128 {
    nondet()
}

/// The bound the share issue's facts hold under: a sane pool's share and token totals.
pub const ISSUE_BOUND: i128 = i64::MAX as i128;

/// The premise of a share issue's two facts: a positive amount and share total, each within `ISSUE_BOUND`, and a
/// supply within twice it.
pub fn issue_premise(tokens: i128, total_shares: i128, supply: i128) -> bool {
    0 < tokens
        && tokens <= ISSUE_BOUND
        && 0 < total_shares
        && total_shares <= ISSUE_BOUND
        && 0 <= supply
        && supply <= 2 * ISSUE_BOUND
}

/// Shares the amount pays for: `shares · supply ≤ tokens · total_shares`, the product fitting an `i128`.
pub fn bought_within_the_amount(
    shares: i128,
    tokens: i128,
    total_shares: i128,
    supply: i128,
) -> bool {
    shares.checked_mul(supply).is_some_and(|cost| cost <= tokens * total_shares)
}

/// A recorded deposit between nothing and the amount.
pub fn recorded_within_the_amount(recorded: i128, tokens: i128) -> bool {
    0 <= recorded && recorded <= tokens
}

#[cfg(feature = "certora-modular")]
mod armed {
    use cvlr::{asserts::*, nondet::*};
    use soroban_sdk::{Address, Env};

    use super::{bought_within_the_amount, issue_premise, recorded_within_the_amount};
    use crate::{
        certora_spec::{modular_money, steps, summaries::LAST_POOL_READ},
        error::MCError,
        obligation::{BorrowResult, Obligation, OperationFees},
        oracle::Prices,
        pool::{Pool, PoolFeeConfig},
        storage,
    };

    /// `Pool::try_get`, exactly, noting what it read, a pool or none, in `summaries::LAST_POOL_READ`, so the rules
    /// about the pool a step read run here too.
    pub fn pool_try_get(e: &Env, pool_address: &Address) -> Result<Pool, MCError> {
        let read = storage::get_pool(e, pool_address);
        unsafe { LAST_POOL_READ = read.clone() };
        read.ok_or(MCError::PoolDoesNotExist)
    }

    /// `Pool::compute_j_tokens_from_tokens_ceil`.
    pub const J_CEIL: u32 = 1;
    /// `Pool::compute_tokens_from_j_tokens_ceil`.
    pub const J_WORTH_CEIL: u32 = 2;
    /// `Pool::compute_d_tokens_from_tokens_ceil`.
    pub const D_CEIL: u32 = 4;
    /// `Pool::compute_available_utilization_ratio_capped_borrow`.
    pub const UR_CAP: u32 = 8;
    /// `Pool::compute_tokens_from_j_tokens_floor`.
    pub const J_WORTH_FLOOR: u32 = 16;
    /// `Obligation::borrow`.
    pub const BORROW: u32 = 32;
    /// `Pool::compute_tokens_from_shares_floor` answering as on the shares build: a withdrawal's new basis.
    pub const BASIS: u32 = 64;
    /// The facts of `J_WORTH_FLOOR`'s answer, for a rule about the share rate.
    pub const J_WORTH_COVERED: u32 = 128;
    /// The cover fact of `J_CEIL`'s answer, for a rule about the share rate.
    pub const J_CEIL_COVERS: u32 = 256;
    /// The obligation's accrual step (`steps.rs`) visits the record's first slot only, the others asserted
    /// unfilled: for a rule that records one pool.
    pub const ACCRUE_ONE: u32 = 512;
    /// The same over the first two slots: for a rule that records two pools.
    pub const ACCRUE_TWO: u32 = 1024;
    /// The same over the first three slots: for a rule that records three pools.
    pub const ACCRUE_THREE: u32 = 2048;

    /// `compute_operation_fees` answers the referrer-free question it last answered the same way again.
    pub const FEES_MEMO: u32 = 4096;
    /// `compute_j_tokens_from_tokens_floor` answers the amount, share total and supply it last answered the same
    /// way again.
    pub const J_ISSUE_MEMO: u32 = 16384;
    /// The referrer-free operation fees answer the question they last answered the same way again, across
    /// processors (`modular_fee_record.rs`).
    pub const FEES_RECORDED: u32 = 32768;
    /// The scarcity fee charges nothing where `modular_brake.rs` finds a withdrawal cannot be charged: under
    /// `pinned_premise`, one that does not tip the pool or stays inside the free headroom.
    pub const BRAKE_PINNED: u32 = 65536;
    /// The scarcity fee's two refusals where `modular_brake.rs` finds a pinned withdrawal tips the pool over, as the
    /// four tipping facts of `modular_brake_rules.rs` state them: a rule arming it holds only given those facts.
    pub const BRAKE_EXACT: u32 = 131072;
    /// The share conversions' exact quotient answers the question it last answered the same way again
    /// (`shares::shares_from_tokens_floor`, `shares::shares_from_tokens_ceil`): a rule pricing what a processor
    /// priced reads its answer, not a second product and quotient.
    pub const QUOTIENT_MEMO: u32 = 1048576;
    /// The obligation's accrual step asserts each pool it visits stamped with this ledger, where its accrual is a
    /// no-op, and skips that accrual: for a rule that seeds its pools so.
    pub const ACCRUE_FRESH: u32 = 8192;
    /// `compute_j_tokens_from_tokens_floor` as a step: any issue or a refusal by its codes, within its amount where
    /// `issue_premise` holds (`share_issue_fact_rules.rs`).
    pub const J_ISSUE: u32 = 262144;
    /// `Pool::compute_tokens_from_shares_ceil` past the product bound answers between nothing and the pool's tokens
    /// for shares the pool has issued, instead of any amount (`shares.rs`).
    pub const CEIL_WITHIN_THE_POOL: u32 = 524288;
    /// `Pool::compute_shares_from_tokens_floor` of a negative amount at positive totals answers a negative count
    /// or an overflow, instead of any count (`shares.rs`).
    pub const NEGATIVE_FLOOR: u32 = 2097152;
    /// With `QUOTIENT_MEMO`, a question other than the last is answered by any quotient or none, not the exact one,
    /// which only widens it: a rule comparing a processor's price with its own question then reads one answer and
    /// no product. `steps::reset` clears it like every arm, and every rule reaching a share conversion resets.
    pub const QUOTIENT_FREE: u32 = 4194304;
    /// `Pool::accrue_interest`'s summary asserts the pool stamped with this ledger, where it returns at once: for a
    /// rule whose seeding stamps the pool a setter accrues before it writes.
    pub const POOL_FRESH: u32 = 8388608;
    /// The pool record keeps one slot: every write asserts it holds that pool or none, so a rule over one
    /// pool's address walks no other slot, and a second address fails its rule.
    pub const POOL_ONE: u32 = 16777216;
    /// The pool record keeps its first two slots: every write asserts it holds that pool or none, the first
    /// slot taken first, so a rule over two pools' addresses walks no third slot, and a third address fails it.
    pub const POOL_TWO: u32 = 33554432;
    /// The obligation record keeps its first two slots the same way: for a rule over two obligation keys.
    pub const OBLIGATION_TWO: u32 = 67108864;
    /// A pool read the record cannot answer fails the rule, its draw left out: for a rule whose filled slots
    /// already fail any third address.
    pub const RECORDED_READS: u32 = 134217728;

    /// Whether this rule armed `ACCRUE_FRESH`.
    #[inline(always)]
    pub fn accrues_fresh_pools_only() -> bool {
        armed(ACCRUE_FRESH)
    }

    /// The record slots the obligation's accrual step visits.
    #[inline(always)]
    pub fn accrual_slots() -> u32 {
        if armed(ACCRUE_ONE) {
            1
        } else if armed(ACCRUE_TWO) {
            2
        } else if armed(ACCRUE_THREE) {
            3
        } else {
            4
        }
    }

    const EMPTY: u32 = 0x0e11;
    const FULL: u32 = 0x0f11;
    // The floor worth's last question and answer: the original is a function, so an equal question gets the
    // same answer, which a rule pricing a position before its withdrawal relies on.
    static mut WORTH_TAG: u32 = EMPTY;
    static mut WORTH_MEMO: (i128, i128, i128, i128) = (0, 0, 0, 0);
    // The utilization headroom's last pool and answer, for the same reason: the cash, debt, fee claim and limit it
    // reads.
    static mut HEADROOM_TAG: u32 = EMPTY;
    static mut HEADROOM_MEMO: (i128, i128, i128, i128, bool, i128) = (0, 0, 0, 0, false, 0);

    // The operation fees' last question without a referrer and their answer: without one the original is a function
    // of the amount and the rate alone.
    static mut FEES_TAG: u32 = EMPTY;
    static mut FEES_MEMO_VALUE: (i128, u32, bool, i128, i128) = (0, 0, false, 0, 0);

    // The share issue's last question and answer: the original is a function of the amount, the share total and
    // the supply. The answer's kind: 0 shares, 1 an overflow, 2 an internal error.
    static mut ISSUE_TAG: u32 = EMPTY;
    static mut ISSUE_MEMO: (i128, i128, i128, u32, i128, i128) = (0, 0, 0, 0, 0, 0);

    // The exact quotient's last question and answer: `shares::quotient` is a function of its operands.
    static mut QUOTIENT_TAG: u32 = EMPTY;
    static mut QUOTIENT_MEMO_VALUE: (i128, i128, i128, bool, bool, i128) =
        (0, 0, 0, false, false, 0);

    // Zero-initialized, it still starts arbitrary on the prover: `steps::reset` clears it before any rule arms.
    static mut ARMED: u32 = 0;

    /// Arms the steps in `mask` for this rule, first thing: a static the rule writes starts arbitrary.
    #[inline(always)]
    pub fn arm(mask: u32) {
        unsafe {
            core::ptr::write_volatile(core::ptr::addr_of_mut!(ARMED), mask);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(WORTH_TAG), EMPTY);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(HEADROOM_TAG), EMPTY);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(FEES_TAG), EMPTY);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(ISSUE_TAG), EMPTY);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(QUOTIENT_TAG), EMPTY);
        }
    }

    /// Whether this rule armed `step`.
    #[inline(always)]
    pub fn armed(step: u32) -> bool {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!(ARMED)) & step != 0 }
    }

    /// Whether no step is armed and no memo holds an answer, as `steps::reset` leaves them.
    pub fn disarmed() -> bool {
        let empty = |tag: *const u32| unsafe { core::ptr::read_volatile(tag) } == EMPTY;
        !armed(u32::MAX)
            && empty(core::ptr::addr_of!(WORTH_TAG))
            && empty(core::ptr::addr_of!(HEADROOM_TAG))
            && empty(core::ptr::addr_of!(FEES_TAG))
            && empty(core::ptr::addr_of!(ISSUE_TAG))
            && empty(core::ptr::addr_of!(QUOTIENT_TAG))
    }

    /// The bound the steps' facts hold under: a sane pool's share and token totals.
    pub const STEP_BOUND: i128 = i64::MAX as i128;

    /// `compute_j_tokens_from_tokens_ceil`, armed: the pool's supply first, as the original reads it, then nothing
    /// for nothing, the tokens themselves while no share exists, and otherwise an overflow or any count, at least one
    /// under `covers_the_tokens_premise` and, with `J_CEIL_COVERS` armed too, one that `covers_the_tokens`.
    pub fn j_tokens_from_tokens_ceil(pool: &Pool, tokens_amount: i128) -> Result<i128, MCError> {
        if !armed(J_CEIL) {
            return pool.compute_j_tokens_from_tokens_ceil_unsummarized(tokens_amount);
        }
        let supply = pool.total_supply()?;
        let total_shares = pool.total_j_tokens;
        if tokens_amount == 0 {
            return Ok(0);
        }
        if total_shares == 0 {
            return Ok(tokens_amount);
        }
        if nondet::<bool>() {
            return Err(MCError::OverOrUnderflow);
        }
        let shares: i128 = nondet();
        if covers_the_tokens_premise(tokens_amount, total_shares, supply) {
            cvlr_assume!(1 <= shares);
            if armed(J_CEIL_COVERS) {
                cvlr_assume!(covers_the_tokens(shares, tokens_amount, total_shares, supply));
            }
        }
        Ok(shares)
    }

    /// `compute_j_tokens_from_tokens_floor`: the original; with `J_ISSUE` armed, `share_issue`; with `J_ISSUE_MEMO`
    /// armed, the same answer again for the amount, share total and supply it last answered
    /// (`a_share_issue_is_a_function_of_its_key`).
    pub fn j_tokens_from_tokens_floor(
        pool: &Pool,
        e: &Env,
        tokens_amount: i128,
    ) -> Result<(i128, i128), MCError> {
        if armed(J_ISSUE) {
            return share_issue(pool, tokens_amount);
        }
        if !armed(J_ISSUE_MEMO) {
            return pool.compute_j_tokens_from_tokens_floor_unsummarized(e, tokens_amount);
        }
        let supply = pool.total_supply()?;
        let key = (tokens_amount, pool.total_j_tokens, supply);
        let (tag, (t, s, p, kind, shares, tokens)) = unsafe {
            (
                core::ptr::read_volatile(core::ptr::addr_of!(ISSUE_TAG)),
                core::ptr::read_volatile(core::ptr::addr_of!(ISSUE_MEMO)),
            )
        };
        if tag == FULL && (t, s, p) == key {
            return match kind {
                0 => Ok((shares, tokens)),
                1 => Err(MCError::OverOrUnderflow),
                _ => Err(MCError::InternalError),
            };
        }
        let answer = pool.compute_j_tokens_from_tokens_floor_unsummarized(e, tokens_amount);
        let (kind, shares, tokens) = match answer {
            Ok((shares, tokens)) => (0, shares, tokens),
            Err(MCError::OverOrUnderflow) => (1, 0, 0),
            Err(MCError::InternalError) => (2, 0, 0),
            Err(_) => return answer,
        };
        unsafe {
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(ISSUE_MEMO),
                (key.0, key.1, key.2, kind, shares, tokens),
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!(ISSUE_TAG), FULL);
        }
        answer
    }

    /// The share issue as a step: the pool's supply first, as the original reads it, then a refusal by an overflow or
    /// an internal error, or any shares and recorded deposit, within the amount where `issue_premise` holds.
    fn share_issue(pool: &Pool, tokens_amount: i128) -> Result<(i128, i128), MCError> {
        let supply = pool.total_supply()?;
        match nondet::<u8>() {
            0 => return Err(MCError::OverOrUnderflow),
            1 => return Err(MCError::InternalError),
            _ => {}
        }
        let (shares, recorded): (i128, i128) = (nondet(), nondet());
        if issue_premise(tokens_amount, pool.total_j_tokens, supply) {
            cvlr_assume!(bought_within_the_amount(
                shares,
                tokens_amount,
                pool.total_j_tokens,
                supply
            ));
            cvlr_assume!(recorded_within_the_amount(recorded, tokens_amount));
        }
        Ok((shares, recorded))
    }

    /// The premise of `covers_the_tokens`: a positive amount and share total within `STEP_BOUND`, and a positive
    /// supply within twice it.
    pub fn covers_the_tokens_premise(tokens: i128, total_shares: i128, supply: i128) -> bool {
        0 < tokens
            && tokens <= STEP_BOUND
            && 0 < total_shares
            && total_shares <= STEP_BOUND
            && 0 < supply
            && supply <= 2 * STEP_BOUND
    }

    /// At least one share, and `shares · supply ≥ tokens · total_shares`, the product fitting an `i128`.
    pub fn covers_the_tokens(shares: i128, tokens: i128, total_shares: i128, supply: i128) -> bool {
        1 <= shares
            && shares.checked_mul(supply).is_some_and(|worth| worth >= tokens * total_shares)
    }

    /// `compute_tokens_from_j_tokens_ceil`, armed: the pool's supply first, as the original reads it, then any
    /// amount or a refusal by `InternalError` or an overflow. The withdrawal reads it only to refuse on.
    pub fn tokens_from_j_tokens_ceil(
        pool: &Pool,
        e: &Env,
        j_tokens_amount: i128,
    ) -> Result<i128, MCError> {
        if !armed(J_WORTH_CEIL) {
            return pool.compute_tokens_from_j_tokens_ceil_unsummarized(e, j_tokens_amount);
        }
        pool.total_supply()?;
        any_answer_or(MCError::InternalError)
    }

    /// `compute_tokens_from_j_tokens_floor`, armed: the pool's supply first, as the original reads it, then nothing
    /// for no shares, `InternalError` for more than the total, and otherwise any amount, the same again for the
    /// question it last answered (`a_floor_worth_of_shares_is_a_function_of_its_key`); with `J_WORTH_COVERED` armed
    /// too, one that is `covered_by_the_shares` where `within_the_shares` holds.
    pub fn tokens_from_j_tokens_floor(
        pool: &Pool,
        e: &Env,
        j_tokens_amount: i128,
    ) -> Result<i128, MCError> {
        if !armed(J_WORTH_FLOOR) {
            return pool.compute_tokens_from_j_tokens_floor_unsummarized(e, j_tokens_amount);
        }
        let supply = pool.total_supply()?;
        if j_tokens_amount == 0 {
            return Ok(0);
        }
        let total_shares = pool.total_j_tokens;
        if total_shares < j_tokens_amount {
            return Err(MCError::InternalError);
        }
        let (tag, (j, s, t, memo)) = unsafe {
            (
                core::ptr::read_volatile(core::ptr::addr_of!(WORTH_TAG)),
                core::ptr::read_volatile(core::ptr::addr_of!(WORTH_MEMO)),
            )
        };
        if tag == FULL && (j, s, t) == (j_tokens_amount, total_shares, supply) {
            return Ok(memo);
        }
        let worth: i128 = nondet();
        if armed(J_WORTH_COVERED) && within_the_shares(j_tokens_amount, total_shares, supply) {
            cvlr_assume!(covered_by_the_shares(worth, j_tokens_amount, total_shares, supply));
        }
        unsafe {
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(WORTH_MEMO),
                (j_tokens_amount, total_shares, supply, worth),
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!(WORTH_TAG), FULL);
        }
        Ok(worth)
    }

    /// The premise of `covered_by_the_shares`: `0 < j_tokens ≤ total_shares ≤ STEP_BOUND`, a supply within twice it.
    pub fn within_the_shares(j_tokens: i128, total_shares: i128, supply: i128) -> bool {
        0 < j_tokens
            && j_tokens <= total_shares
            && total_shares <= STEP_BOUND
            && 0 <= supply
            && supply <= 2 * STEP_BOUND
    }

    /// Between nothing and the supply, and `worth · total_shares ≤ j_tokens · supply`.
    pub fn covered_by_the_shares(
        worth: i128,
        j_tokens: i128,
        total_shares: i128,
        supply: i128,
    ) -> bool {
        0 <= worth && worth <= supply && worth * total_shares <= j_tokens * supply
    }

    /// `compute_d_tokens_from_tokens_ceil`, armed: any shares and amount, or a refusal by `InternalError` or an
    /// overflow.
    pub fn d_tokens_from_tokens_ceil(
        pool: &Pool,
        e: &Env,
        tokens_amount: i128,
    ) -> Result<(i128, i128), MCError> {
        if !armed(D_CEIL) {
            return pool.compute_d_tokens_from_tokens_ceil_unsummarized(e, tokens_amount);
        }
        let shares = any_answer_or(MCError::InternalError)?;
        Ok((shares, nondet()))
    }

    /// `compute_available_utilization_ratio_capped_borrow`, armed: any amount or an overflow, the same again for a
    /// pool with the cash, debt, fee claim and limit it last answered
    /// (`the_utilization_headroom_is_a_function_of_its_key`).
    pub fn utilization_capped_borrow(pool: &Pool, e: &Env) -> Result<i128, MCError> {
        if !armed(UR_CAP) {
            return pool.compute_available_utilization_ratio_capped_borrow_unsummarized(e);
        }
        let key = (
            pool.total_available,
            pool.total_borrowed,
            pool.take_rate_fees_sum,
            pool.config.health_config.utilization_ratio_limit_bps,
        );
        let (tag, (a, b, f, l, refused, memo)) = unsafe {
            (
                core::ptr::read_volatile(core::ptr::addr_of!(HEADROOM_TAG)),
                core::ptr::read_volatile(core::ptr::addr_of!(HEADROOM_MEMO)),
            )
        };
        if tag == FULL && (a, b, f, l) == key {
            return if refused { Err(MCError::OverOrUnderflow) } else { Ok(memo) };
        }
        let refused: bool = nondet();
        let headroom: i128 = nondet();
        unsafe {
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(HEADROOM_MEMO),
                (key.0, key.1, key.2, key.3, refused, headroom),
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!(HEADROOM_TAG), FULL);
        }
        if refused { Err(MCError::OverOrUnderflow) } else { Ok(headroom) }
    }

    /// Every code `Obligation::borrow` refuses with (`a_borrow_refuses_only_with_its_codes`): its health limit's as
    /// `steps::health_limit` answers, the borrow gates', a position's, a conversion's and an overflow.
    pub fn is_borrow_refusal(code: &MCError) -> bool {
        matches!(
            code,
            MCError::InternalError
                | MCError::OracleDoesNotKnowAssetPrice
                | MCError::NonPositiveOraclePrice
                | MCError::OracleStalePrice
                | MCError::OracleDecimalsUnsupported
                | MCError::OverOrUnderflow
                | MCError::UnhealthyOperation
                | MCError::PoolUtilizationRatioCapExceeded
                | MCError::NotEnoughPoolFunds
                | MCError::TooManyPositions
                | MCError::NonPositiveSharesAmount
        )
    }

    fn any_borrow_refusal() -> MCError {
        match nondet::<u8>() {
            0 => MCError::InternalError,
            1 => MCError::OracleDoesNotKnowAssetPrice,
            2 => MCError::NonPositiveOraclePrice,
            3 => MCError::OracleStalePrice,
            4 => MCError::OverOrUnderflow,
            5 => MCError::UnhealthyOperation,
            6 => MCError::PoolUtilizationRatioCapExceeded,
            7 => MCError::NotEnoughPoolFunds,
            8 => MCError::TooManyPositions,
            9 => MCError::OracleDecimalsUnsupported,
            _ => MCError::NonPositiveSharesAmount,
        }
    }

    /// `Obligation::borrow`, armed: any obligation, and a refusal by one of the borrow's codes
    /// (`a_borrow_refuses_only_with_its_codes`) or a result whose new debt is no more than the pool's reducible cash
    /// and its utilization headroom, each as the code reads them
    /// (`a_borrow_takes_no_more_than_the_reducible_cash_and_the_headroom`). The prices map, a per-call cache, is left
    /// without the prices the original caches: no rule arming `BORROW` reads a price after its one borrow, and a later
    /// read would ask the feed again, which can repeat each (`steps.rs`).
    pub fn obligation_borrow(
        obligation: &mut Obligation,
        e: &Env,
        prices: &mut Prices,
        pool: &Pool,
        original_amount: i128,
        referrer: &Option<Address>,
    ) -> Result<BorrowResult, MCError> {
        if !armed(BORROW) {
            return obligation.borrow_unsummarized(e, prices, pool, original_amount, referrer);
        }
        let _ = prices;
        *obligation = steps::any_stored_obligation(e);
        if nondet::<bool>() {
            return Err(any_borrow_refusal());
        }
        let new_debt: i128 = nondet();
        cvlr_assume!(within_the_cash_and_the_headroom(e, pool, new_debt));
        Ok(BorrowResult {
            d_tokens_to_issue: nondet(),
            borrower_new_debt: new_debt,
            borrower_to_receive: nondet(),
            operation_fees: OperationFees { fee_sum: nondet(), referrer_fee: nondet() },
        })
    }

    /// No more than the pool's reducible cash and its utilization headroom, as far as each reads.
    pub fn within_the_cash_and_the_headroom(e: &Env, pool: &Pool, new_debt: i128) -> bool {
        let cash = pool.reducible_available(e);
        let headroom = pool.compute_available_utilization_ratio_capped_borrow(e);
        !matches!(cash, Ok(cash) if new_debt > cash)
            && !matches!(headroom, Ok(headroom) if new_debt > headroom)
    }

    /// `compute_operation_fees`: `modular_money::operation_fees`, and with `FEES_MEMO` armed, the same answer again
    /// for the referrer-free amount and rate it last answered
    /// (`operation_fees_without_a_referrer_are_a_function_of_their_key`).
    pub fn operation_fees(
        original_amount: i128,
        fee_bps: u32,
        referrer: &Option<Address>,
        pool_fee_config: &PoolFeeConfig,
    ) -> Result<OperationFees, MCError> {
        if !(armed(FEES_MEMO) && referrer.is_none()) {
            return modular_money::operation_fees(
                original_amount,
                fee_bps,
                referrer,
                pool_fee_config,
            );
        }
        let (tag, (amount, bps, refused, fee_sum, referrer_fee)) = unsafe {
            (
                core::ptr::read_volatile(core::ptr::addr_of!(FEES_TAG)),
                core::ptr::read_volatile(core::ptr::addr_of!(FEES_MEMO_VALUE)),
            )
        };
        if tag == FULL && (amount, bps) == (original_amount, fee_bps) {
            return if refused {
                Err(MCError::OverOrUnderflow)
            } else {
                Ok(OperationFees { fee_sum, referrer_fee })
            };
        }
        let answer =
            modular_money::operation_fees(original_amount, fee_bps, referrer, pool_fee_config);
        let memo = match &answer {
            Ok(fees) => (original_amount, fee_bps, false, fees.fee_sum, fees.referrer_fee),
            Err(MCError::OverOrUnderflow) => (original_amount, fee_bps, true, 0, 0),
            Err(_) => return answer,
        };
        unsafe {
            core::ptr::write_volatile(core::ptr::addr_of_mut!(FEES_MEMO_VALUE), memo);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(FEES_TAG), FULL);
        }
        answer
    }

    /// `shares::quotient`, and with `QUOTIENT_MEMO` armed, the same answer again for the question it last answered;
    /// with `QUOTIENT_FREE` armed too, any other question answers any quotient or none.
    pub fn memo_quotient(a: i128, b: i128, z: i128, ceil: bool) -> Option<i128> {
        if !armed(QUOTIENT_MEMO) {
            return crate::certora_spec::shares::quotient(a, b, z, ceil);
        }
        let (tag, (a0, b0, z0, ceil0, some, q)) = unsafe {
            (
                core::ptr::read_volatile(core::ptr::addr_of!(QUOTIENT_TAG)),
                core::ptr::read_volatile(core::ptr::addr_of!(QUOTIENT_MEMO_VALUE)),
            )
        };
        if tag == FULL && (a0, b0, z0, ceil0) == (a, b, z, ceil) {
            return some.then_some(q);
        }
        let answer = if armed(QUOTIENT_FREE) {
            nondet::<bool>().then_some(nondet::<i128>())
        } else {
            crate::certora_spec::shares::quotient(a, b, z, ceil)
        };
        unsafe {
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(QUOTIENT_MEMO_VALUE),
                (a, b, z, ceil, answer.is_some(), answer.unwrap_or(0)),
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!(QUOTIENT_TAG), FULL);
        }
        answer
    }

    fn any_answer_or(other: MCError) -> Result<i128, MCError> {
        match nondet::<u8>() {
            0 => Err(MCError::OverOrUnderflow),
            1 => Err(other),
            _ => Ok(nondet()),
        }
    }
}
