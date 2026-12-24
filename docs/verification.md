# Formal verification

The market contract and the Chainlink and RedStone SEP-40 adapters carry a Certora Sunbeam suite: rules written in
Rust against the compiled wasm, each assertion rule with a native twin that runs the same claim against the real
code. This page states what the suite covers, how it runs, which prover defects it exposed and what it assumes. The
rules themselves are the specification: each rule's doc comment states its claim, and a rule name in backticks below
points at it.

## Scope

The suite covers three contracts.

- `market`: its 48 entry points, the 44 of the `Market` trait and `__constructor`, `update_pool_status`,
  `propose_new_admin` and `accept_proposed_admin`.
- `chainlink_sep_40_adapter`: `__constructor`, `lastprice`, `price` and `prices`.
- `redstone_sep_40_adapter`: `__constructor`, `lastprice`, `price`, `prices`, `add_feed`, `set_resolution`,
  `propose_admin` and `accept_admin`.

Rules drive each market entry point, or the processor or storage accessor it delegates to, with one exception:
`distribute_all_pools_fees`, which calls `process_distribute_pool_fees` once per listed pool exactly as
`distribute_pool_fees` does for one, has no rule of its own.

Out of scope:

- The other contracts of the repository: `market_manager`, `farms`, `aggregated-oracle`, `controlled_insurance_fund`,
  `soroswap_sep_40_adapter`, the swap providers and the mocks.
- The behaviour of every contract the market calls: tokens, price feeds, the insurance fund, the farms contract, swap
  providers and flash-loan receivers. Each call answers any well-typed value, or one a rule fixes
  (`certora/market/spec/external.rs`).
- A swap request past its input gate; the provider is chosen by the caller and its effects are not modeled.
- Properties that quantify over every stored obligation: that `total_j_tokens` and `total_d_tokens` equal the sums
  over all obligations. The fuzz harness in `tests/src/lib.rs` asserts them.
- The balance bridge between a pool's accounting and the market's token holdings, which needs the token's `balance`.
  The fuzz harness asserts it.
- The market's events and storage lifetimes: under the `certora` features every publisher in its `events.rs` and
  every TTL bumper in its `storage.rs` returns at once.
- Batches of more than two requests on the money paths; the batch authorization rule takes up to three.
- On the adapters: the Chainlink data id the proxy is asked for, the RedStone constructor's duplicate-feed refusal,
  and which `Asset` `add_feed` appends. Their native twins check these.

## Method

1. Rules are `#[rule]` functions (`cvlr`) in `certora/market/spec` and `certora/*_adapter/spec`, compiled into a
   prover-only build of the contract and run on that wasm by CertoraProver 8.22.0 with the patches in
   `certora/prover/`.
2. Each market rule runs on one of seven builds, cargo features stacked on `certora` (table below); each adapter has
   one. `certora/scripts/check_artifacts.py` builds them all and checks on the bytes that every rule is in its
   build's artifact (the modeled and entry rules in the default prover one), that no steps, shares or modular rule
   is in a build below its own, and that no rule name is in a deploy artifact.
3. Every assertion rule has a native twin, `prop_<rule>`, in `tests/src/certora_properties.rs` or
   `tests/src/certora_props_*.rs` (the adapters' in their own `src/certora_props.rs`) that replays its claim on
   concrete inputs against the code built without `certora`. A restatement over a summarized build shares the twin
   of the rule it restates.
4. Reachability witnesses (`cvlr_satisfy!`, almost all named `*_is_reachable`) show that the paths the assertion
   rules speak about exist; all 71 are also replayed natively, 64 in `tests/src/certora_witnesses.rs` and the rest
   beside the twins.
5. Every assertion conf runs `rule_sanity: advanced`, so a VERIFIED comes with a vacuity check; witness confs run
   `none`. `multi_assert_check` is off in every conf and `optimistic_loop` in all but two
   (`pool_accrual-sanity`, `summaries-bin-pow-induction`), so an under-unrolled loop is a reported failure.

| Build (feature) | Replaces | Confs |
|---|---|---|
| prover (`certora`) | nothing in the logic; the hooks listed under Assumptions | 119 |
| modeled (`certora-oracle-model`) | the oracle's `decimals()` read, by one value per run | 17 |
| summarized (`certora-summaries`) | pass-through functions, by summaries checked against originals | 24 |
| entry (`certora-entry`) | the batch, position, flash-loan and liquidation processors, by `InternalError`, and the pool read, by no pool, for rules on the authorization record | 2 |
| steps (`certora-steps`) | pool and obligation storage, by a record of the run; loops, by steps | 34 |
| shares (`certora-shares`) | as steps, and the four share conversions, by their zero and refusal cases | 14 |
| modular (`certora-modular`) | as shares, and whole money operations, by summaries | 82 |

On the steps builds the pool and obligation accruals, the valuations, the health sums and limit, and the fee payout
pass are summaries over that record. Each fact a summary grants is a rule over the code it replaces, named in the
summary's doc, unless that doc says the fact is read from the code (see Assumptions).

## Properties

The market suite holds 1,265 rules, counting each restatement over a summarized build, each rule stated in parts and
71 reachability witnesses; the Chainlink adapter holds 6 and the RedStone adapter 57. A selection, by class; each
line paraphrases its rule within that rule's inputs, seeding and assumptions:

### Access control

- `only_the_owner_can_withdraw_from_an_obligation`: a withdrawal needs the obligation owner's authorization.
- `only_the_borrower_can_draw_a_new_debt`: borrowing against an obligation needs its owner's signature.
- `only_the_obligation_owner_can_submit_a_batch`: a batch of up to three requests runs only under its obligation
  owner's authorization, which covers its withdraw, borrow and remove-collateral legs.
- `a_code_replacement_needs_the_deployer_and_the_admin`: `upgrade` demands both the deployer's and the admin's
  authorization, shown for an all-zero wasm hash.
- `the_insurance_fund_cannot_move_an_admin_protected_status`: `fund_update_market_status` is refused whenever the
  stored or the requested status is admin-protected.

### Accounting and conservation

- `a_deposit_never_lowers_the_share_rate`: a deposit into a pool with shares never lowers `supply / shares`, stated
  without division.
- `a_deposit_moves_the_depositors_shares_one_for_one_with_the_pool`: the supply shares the obligation gains are the
  shares the pool issues, at any fee.
- `a_liquidation_moves_supply_shares_without_minting_or_burning_them`: the pool's share total holds and the
  borrower's loss is the liquidator's gain.
- `the_shares_burned_for_a_withdrawal_are_worth_at_least_the_withdrawal`: the shares a withdrawal burns, valued
  down, are worth at least what leaves the pool.
- `cash_lifts_a_backed_supply_by_exactly_its_amount_whatever_the_fee_claim`: the fee claim nets against cash and debt
  together, so a deposit cannot fill a hidden deficit.

### Solvency and liquidation

- `a_healthy_obligation_is_spared_at_any_liability_factor_and_floor`: the health gate refuses with
  `ObligationIsHealthy` exactly when the obligation is healthy, at any liability factor, positive floor and number
  of positions.
- `an_underwater_obligation_can_take_on_no_debt`: with collateral in a pool and a debt of at least as many tokens
  there, an obligation's borrowing headroom is zero.
- `the_liquidation_seizure_takes_no_more_than_the_repaid_value_with_its_incentive`: a seizure takes no more than
  the position holds, nor than the repaid value buys at the full incentive.
- `a_landed_liquidation_seizure_leaves_no_remainder_below_the_floor`: a liquidation clears the debt, clears the
  collateral, or leaves both worth at least the floor.
- `a_settled_cover_never_credits_more_than_the_debt`: a bad-debt settlement raises a pool's cash by at most the
  borrower's debt and never lowers it, trusting the fund never to approve a negative amount.

### Interest and fees

- `a_pool_accrual_never_shrinks_a_non_negative_debt`: accrual never lowers a non-negative debt.
- `the_rate_modifier_never_leaves_its_band`: an accrual from inside the controller's band, ×0.1 to ×10, stays
  inside it.
- `the_rate_modifier_rises_above_target_and_falls_below_it`: at or above the target utilization the modifier never
  falls, and below it never rises.
- `the_take_rate_bucket_grows_by_no_more_than_the_interest`: the protocol's cut comes out of interest, never
  principal.
- `distributing_fees_leaves_the_lenders_claim_alone`: a fee payout leaves the pool's supply and share total as they
  were, whether or not each beneficiary can receive.

### Oracle handling

- `a_price_from_the_feed_is_cached_only_after_it_is_validated`: only the feed's own fresh, positive price reaches the
  price cache; a refusal leaves it empty.
- `a_price_is_read_once_per_invocation_and_never_served_to_the_next`: a cached price serves only the invocation that
  read it.
- `a_borrowers_deposit_is_refused_while_its_pool_has_no_price`: an obligation with a borrow cannot deposit into a
  pool whose price read fails; a debt-free one is not refused for that reason.
- `a_stale_or_future_redstone_price_is_none`: RedStone answers no price for a stamp in the future or older than the
  resolution.
- `a_chainlink_round_outside_the_positive_i128_range_is_none`: a Chainlink round of zero, below zero or beyond
  `i128` answers no price.

### Batch and flash composition

- `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate`: two supply-side requests of any of the five kinds
  on one pool never lower its share rate unless the first leaves no supply shares.
- `no_request_after_a_flash_borrow_draws_on_the_reserved_principal`: the pool's cash ends the batch at no less than
  the flashed amount.
- `a_batch_that_flashes_alongside_any_kind_leaves_no_reservation`: a flash borrow followed by a request of any of
  the four other supply-side kinds leaves no reservation behind.
- `a_second_flash_borrow_on_the_same_pool_is_refused`: one pool carries at most one outstanding flash borrow.
- `a_liquidation_in_a_batch_credits_the_batchs_own_obligation`: a batched liquidation credits the seized shares to
  the batch's own obligation, not to the liquidator's plain one.

### Admin timelock

- `a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed`: before the delay has passed an apply is refused and
  the set stays queued; after, it lands unless the pool's accrual refuses.
- `a_queue_period_outside_its_bounds_is_refused`: the constructor refuses a queue period outside its bounds, so no
  timelock is shorter than `MIN_UPDATE_IN_QUEUE_SECONDS`.
- `an_apply_replays_the_admins_queued_config_exactly_once`: `apply_pool_set`, which takes no signature, lands a
  queued config once; a repeat is refused.
- `a_status_written_after_the_queue_survives_the_apply`: a pool status written after a default config is queued is
  carried into the set, so a ripe apply cannot revert a freeze.
- `a_fee_map_written_while_a_set_is_queued_is_carried_into_it`: likewise a fee redirection; the kept stamp restarts
  no delay.

## Results

This version of the suite is published ahead of its verdicts. One run of every rule on its artifacts will be added
here, with the artifact hashes, the rules left without a verdict and the reason for each.

A rule counts as verified when the prover returns VERIFIED for it, or for a restatement of it over a summarized
build (`*_over_steps`, `*_over_modular`, `*_over_bin_pows_summary`), and its vacuity check finds a path. A rule
whose doc says it is proved in parts counts when every part does. The three market-data rules count by the
induction below. A witness counts when it is found on a build that runs the code's own path.

## Prover issues found and fixed

The suite found the following defects in CertoraProver. Each could make a rule read VERIFIED, or not vacuous,
when it is neither, or kept a true rule from closing. Verdicts need 8.22.0 and the three patches in
`certora/prover/`, applied in order.

1. **`__muloti4` high word.** The summary of the signed 128-bit multiply computed the high word by a division that
   truncates toward zero, so a negative product whose low word is not zero came back positive:
   `1.checked_mul(-1) == Some(2^64 - 1)` verified. With `overflow-checks` on, every `i128` multiplication lowers to
   `__muloti4`. Fixed upstream in 8.21.0 ([`085c335`][085c335]). Controls:
   `a_negative_product_divides_back_to_its_factor`, `the_controllers_error_below_target_is_its_exact_product`.
2. **Bit-vector multiply-overflow check.** The check defined "no overflow" as `(x*y)/y == x`, so a product by zero
   read as an overflow and its paths were dropped, and `MIN * -1` passed. Fixed upstream in 8.22.0
   ([`84ad040`][84ad040]). Control: `a_zero_amount_has_no_value`, vacuous in bit-vector mode before the fix.
3. **`obj_cmp` result.** `obj_cmp` did not return −1 as a wasm `i64`. Fixed upstream in 8.21.0
   ([`b577b6d`][b577b6d]).
4. **Wasm memory model.** Memory kept one value per address, with the width only as metadata, so a value stored in
   pieces read back as one of them, and a false rule about a struct moved out of a `Result` verified. With the patch
   a sized store covers only its own bytes, so no load reads a store of another width or offset as its own; it also
   sign-extends signed narrow loads, fills a `memset` with its value's low byte, and orders `I256` objects by value.
   Carried as `01-soroban-memory-model.patch`; [Certora/CertoraProver#93][93] reports the same root at byte width.
5. **`i256_rem_euclid`.** The host function was mapped to the truncating signed remainder, so `-7 rem_euclid 2`
   read `-1` instead of `1`. Carried in `01-soroban-memory-model.patch`. `i256_model.rs` tests a remainder only
   for zero, which both readings agree on; control: `the_i256_models_floor_of_a_negative_product_rounds_down`.
6. **Vacuity check settings.** A wasm rule's vacuity check ignored the `-sanity*` options and inherited the rule's
   split depth and solver portfolio, so it could run for hours unfinished. Carried as
   `02-vacuity-check-sanity-settings.patch`. A vacuity check could also reach its end only through a bitwise
   operation the integer encoding over-approximates; `03-vacuity-check-precise-bitwise.patch` adds
   `-sanityPreciseBitwiseOps`, which solves the check alone with exact bitwise operations.

8.22.0 also fixes an unsound `bwor` mask axiom ([`8ba478e`][8ba478e]) present in earlier releases.

[085c335]: https://github.com/Certora/CertoraProver/commit/085c335489
[84ad040]: https://github.com/Certora/CertoraProver/commit/84ad04027e
[b577b6d]: https://github.com/Certora/CertoraProver/commit/b577b6d471
[8ba478e]: https://github.com/Certora/CertoraProver/commit/8ba478e86e
[93]: https://github.com/Certora/CertoraProver/issues/93

## Assumptions

The prover builds differ from the shipped code in the following ways, each stated where it is made.

- **Oracle scale.** On the modeled build, and on modular rules that arm `DECIMALS_MODEL`, the oracle's `decimals()`
  is one value per run: drawn at the first read, assumed at most 38 and stored for every later read. Modular rules
  that arm `DECIMALS_ANY` take one answer of any size and check the refusal above 38. Nothing is claimed about a
  feed whose scale changes within a transaction; elsewhere the read is an unresolved call.
- **Events.** Under the `certora` features every publisher in the market's `events.rs` returns at once.
- **Storage keys.** The market's `DataKey` is encoded by a numeric tag and its payload instead of the derived
  symbols (`storage.rs`), assumed as injective as the derived encoder. Its unit keys reach the encoder as constants
  in `.rodata`; a read there that the prover cannot resolve answers any tag, which adds paths, so it can yield a
  spurious counterexample but cannot turn a violated rule into a verified one.
- **TTLs.** The market's `extend_instance`, `extend_individual` and `extend_shared` return at once; a TTL changes no
  stored value.
- **Market status.** The status is stored by its index and decoded by `TryFrom<u32>`, since the prover leaves
  `symbol_index_in_strs` unimplemented; `a_stored_market_status_reads_back_as_written` checks the round trip.
- **RedStone keys.** The adapter's `DataKey` is encoded by tag and payload, since the derived encoder reads its
  symbols from `.rodata`, and carries an empty `Drop` that keeps each key off `.rodata`.
- **`I256` arithmetic.** `i256`, `narrow`, `scaled_mul_floor`, `scaled_mul_ceil` and `i256_fixed_div_ceil` go
  through `certora/market/spec/i256_model.rs`, which works on the 64-bit pieces the prover models. Its agreement
  with the SDK and `soroban-fixed-point-math` is tested natively on the 4,096 triples of 16 corner operands
  (`make certora`), not proved.
- **Powers of ten.** On the steps and modeled builds `pow10` is a table of 39 entries that panics beyond 38, as
  `10_i128.pow` does under `overflow-checks`; `the_power_table_is_the_power` states it equal to the power up to 38.
- **Shipped builds.** `check_artifacts.py` builds the deploy artifact with `stellar contract build` and no feature,
  and fails if any rule name appears in it or in an adapter's deploy artifact. The market's `deploy` feature, which
  release builds set, gates no market code, and the deploy build does not depend on `cvlr`.
- **Batch decoding.** The shipped batch decodes its `Vec<Request>` in the host, which the prover answers with an
  arbitrary request kind. The batch money-path rules therefore run the batch's own body,
  `process_submit_requests_batch_of`, over requests they build; it expands the same `submit_requests_batch!` macro
  over at most two requests.
- **Default obligation.** On the steps builds `Obligation::get_or_new` builds its default lazily, where the shipped
  code builds it eagerly; `Obligation::new` allocates three empty maps and writes nothing, so the two agree.
- **External answers.** Every contract the market calls answers any well-typed value or one a rule fixes, and cannot
  write the market's storage: the host forbids re-entry, which `tests/src/certora_props_flash_loan.rs` measures and
  no rule proves. Rules that set `FUND_APPROVES_NOTHING_NEGATIVE` trust the insurance fund never to approve a
  negative amount.
- **Steps record.** The steps builds hold up to four pools and four obligations, fewer in some modular rules; a run
  that needs one more fails its rule.
- **Ledger clock.** Rules over a queued change at a bounded delay assume a ledger time at most
  `u64::MAX - MAX_UPDATE_IN_QUEUE_SECONDS`;
  `a_pool_set_queued_in_this_ledger_is_refused_early_or_as_an_overflow_over_modular` covers the unbounded case.
- **Compilation.** Prover builds are compiled by cargo with the `name` section kept, with LLVM's store merging,
  switch lookup tables and common-code sinking off, with cargo's home mapped to `/cargo` and `rust-src` to
  `/rustc/<commit>`, and decode structs with `map_unpack_to_slice` through `certora/vendor/soroban-sdk-macros`.
  The verdicts are about those artifacts, not the deploy bytes.
- **Facts read from the code.** A few summary facts are read from the code rather than proved, and each summary's doc
  says which (`steps.rs`, `modular_admin.rs`, `modular_ceilings.rs`, `modular_cover.rs`, `modular_fee_record.rs`,
  `memo_fact_rules.rs`).
- **Config conversions.** On the modular and summarized builds the conversions of `PoolConfig`, `PoolHealthConfig`,
  `KinkedIRConfig`, `PoolFeeConfig` and `PoolData` are summaries whose round trips `conversion_fact_rules.rs` states.

## The market-data induction

`get_market_data` reads the pool list once, runs one pass per listed address in list order, stops at the first
refusal, and then reads the global state and the oracle's decimals. The list has no bound, so no unrolling covers
the three `view_rules.rs` rules that admit any pools listed before their own:
`the_market_data_reports_every_pool_the_market_lists`,
`the_market_data_reports_each_pool_at_the_address_it_is_listed_under` and
`assembling_the_market_data_moves_no_pool_total`. On a prover build one pass is the function
`contract::market_data_pass`; it and the shipped loop expand the same macro, `misc::market_data_pass_body`.

**Invariant: every listed pool has a stored entry.** A market starts with no list. Construction keeps the list and
every entry (`constructing_a_market_neither_adds_a_pool_nor_queues_a_change`,
`constructing_a_market_removes_no_pool_entry`); creation stores and appends the new pool or refuses and keeps every
listed pool at its index (`creating_a_pool_writes_the_created_pool_and_lists_it_or_refuses_an_existing_one`,
`creating_a_pool_keeps_every_listed_pool_where_it_was`); a pool write keeps every stored pool
(`writing_a_pool_keeps_every_stored_pool_stored`). That these are the only writers, and that nothing removes an
entry or the list, is the native source scan `a_pool_entry_and_the_pool_list_are_written_only_by_their_accessors`
(`tests/src/certora_props_views.rs`).

**Base.** `the_market_data_of_a_market_listing_no_pool_reports_none_and_writes_nothing`: over no list, the call
answers with no entry and writes no pool.

**Step.** Each rule takes any address and any vector of pool data, of any length.

- `a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code`: a pass that answers appends one entry
  reporting the address it was given; a refusal is `InternalError` only for an address with no stored pool, and
  otherwise a code of `is_a_market_data_refusal`. It is also proved in parts, by answer, by vector length and by the
  pool's share state (the `a_market_data_pass_*` rules of `modular_admin_rules.rs`).
- `a_market_data_pass_keeps_the_pools_data_before_it`, over the slot read-back
  `a_market_data_pass_that_answers_keeps_every_slot_before_its_push`: a pass that answers keeps every earlier entry.
- `a_market_data_pass_writes_no_pool_and_leaves_the_pool_list`: a pass, answering or not, writes no pool and leaves
  the list.

**Composition.** By induction on the number of passes, after `k` answering passes the vector holds `k` entries,
entry `i` reporting the `i`-th listed address, no pool has been written and the pool list is unchanged. The code
after the loop reads no pool
and not the list, so it answers as in the base rule. By the invariant no pass refuses with `InternalError`. So the
call either answers with one entry per listed pool, each at its listed index, or refuses with an
`is_a_market_data_refusal` code, which are the first two rules; and it writes no pool, which is the third. Each
entry reports the pool stored under its address by `writing_a_pool_stores_it_under_its_own_address`.

Read from the code rather than proved: the loop's shape, that the code after it reads no pool entry, and that the
shipped loop and `market_data_pass` expand one macro. The step rules run on the modular build with price reads
served from the cache first; a pass reads one price, and no claim needs two reads to agree. Bounded forms of the
three rules run directly on the modular build: `the_market_data_of_a_two_pool_market_reports_both_pools`,
`the_market_data_of_a_two_or_three_pool_market_reports_each_at_its_listed_address` and
`assembling_the_market_data_of_a_one_pool_market_moves_no_pool_total`.

## Reproducing

`certora/README.md` lists what each directory holds, how to build CertoraProver 8.22.0 with the patches, and the
commands that build the artifacts, run the confs and run the native twins.
