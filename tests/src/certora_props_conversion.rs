//! Native twins of the per-branch conversion rules (`conversion_rules.rs`): share valuation, borrow
//! and deposit rounding on each conversion branch, and the host-math lemmas the branches rest on.

#![cfg(test)]

use market::pool::{Pool, PoolConfig};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env, I256, String as SorobanString, testutils::Address as _};

/// Pools and pairs of holdings, some of whose products with the pool's tokens reach past `i128`.
fn pairs() -> Vec<(i128, i128, i128, i128)> {
    let totals = [1i128, 7, i64::MAX as i128, 1 << 100, i128::MAX];
    let mut out = Vec::new();
    for &total_shares in &totals {
        for &total_tokens in &[0i128, 3, i64::MAX as i128, 1 << 100, i128::MAX] {
            let holdings =
                [0, 1, total_shares / 3, total_shares / 2, total_shares - 1, total_shares];
            for &fewer in &holdings {
                for &more in &holdings {
                    if 0 <= fewer && fewer <= more && more <= total_shares {
                        out.push((total_shares, total_tokens, fewer, more));
                    }
                }
            }
        }
    }
    out
}

/// `more_is_worth_no_less` over the pairs `case` selects; at least one, so the case is not vacuous.
fn more_is_worth_no_less_where(case: impl Fn(i128, i128, i128) -> bool) {
    let e = Env::default();
    let mut seen = 0;
    for (total_shares, total_tokens, fewer, more) in pairs() {
        if !case(total_tokens, fewer, more) {
            continue;
        }
        seen += 1;
        let value_fewer =
            Pool::compute_tokens_from_shares_floor(&e, fewer, total_shares, total_tokens).unwrap();
        let value_more =
            Pool::compute_tokens_from_shares_floor(&e, more, total_shares, total_tokens).unwrap();
        assert!(
            value_fewer <= value_more,
            "{fewer} worth {value_fewer} but {more} worth {value_more} of {total_shares}"
        );
    }
    assert!(seen > 0, "no pair in this branch");
}

#[test]
fn prop_more_shares_are_worth_no_less_where_both_products_fit() {
    more_is_worth_no_less_where(|tokens, _, more| more.checked_mul(tokens).is_some());
}

#[test]
fn prop_more_shares_are_worth_no_less_where_only_the_larger_product_overflows() {
    more_is_worth_no_less_where(|tokens, fewer, more| {
        more.checked_mul(tokens).is_none() && fewer.checked_mul(tokens).is_some()
    });
}

#[test]
fn prop_more_shares_are_worth_no_less_where_both_products_overflow() {
    more_is_worth_no_less_where(|tokens, fewer, more| {
        more.checked_mul(tokens).is_none() && fewer.checked_mul(tokens).is_none()
    });
}

fn pool_with(e: &Env, j_tokens: i128, d_tokens: i128, available: i128, borrowed: i128) -> Pool {
    let address = Address::generate(e);
    Pool {
        pool_address: address.clone(),
        token_address: address,
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: borrowed,
        total_d_tokens: d_tokens,
        total_j_tokens: j_tokens,
        total_available: available,
        total_collateral: 0,
        name: SorobanString::from_str(e, "N"),
        config: PoolConfig::default(),
        last_accrual_timestamp: 0,
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        operation_fees_sum: 0,
        take_rate_fees_sum: 0,
        interest_rate_modifier_bps: 0,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    }
}

/// `nondet_priced_pool`'s ranges at their corners: shares and tokens up to `i64::MAX`, so an issue
/// against a near-empty pool takes the 256-bit path.
const CORNERS: [i128; 6] = [0, 1, 3, 1_000_003, 999_999_999, i64::MAX as i128];

/// The borrow rule over the corners whose issue `case` selects; at least one.
fn a_borrow_records_no_less_where(case: impl Fn(i128, i128) -> bool) {
    let e = Env::default();
    let mut seen = 0;
    for d_tokens in CORNERS {
        for borrowed in CORNERS {
            let pool = pool_with(&e, 0, d_tokens, 0, borrowed);
            for amount in CORNERS {
                let Ok((issued, debt_recorded)) =
                    pool.compute_d_tokens_from_tokens_ceil(&e, amount)
                else {
                    continue;
                };
                if !case(issued, borrowed + amount) {
                    continue;
                }
                seen += 1;
                assert!(
                    debt_recorded >= amount,
                    "borrowing {amount} against {d_tokens}/{borrowed} recorded {debt_recorded}"
                );
            }
        }
    }
    assert!(seen > 0, "no borrow in this branch");
}

#[test]
fn prop_a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed_where_the_product_fits() {
    a_borrow_records_no_less_where(|issued, debt| issued.checked_mul(debt).is_some());
}

#[test]
fn prop_a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed_where_the_product_overflows() {
    a_borrow_records_no_less_where(|issued, debt| issued.checked_mul(debt).is_none());
}

/// Every issue over the corners whose product with the debt after it `case` selects; at least one.
fn each_borrow_where(
    case: impl Fn(i128, i128) -> bool,
    check: impl Fn(i128, i128, i128, i128) -> bool,
) {
    let e = Env::default();
    let mut seen = 0;
    for d_tokens in CORNERS {
        for borrowed in CORNERS {
            let pool = pool_with(&e, 0, d_tokens, 0, borrowed);
            for amount in CORNERS {
                let Ok((issued, _)) = pool.compute_d_tokens_from_tokens_ceil(&e, amount) else {
                    continue;
                };
                if !case(issued, borrowed + amount) {
                    continue;
                }
                seen += 1;
                assert!(
                    check(d_tokens, borrowed, amount, issued),
                    "borrowing {amount} against {d_tokens}/{borrowed} issued {issued}"
                );
            }
        }
    }
    assert!(seen > 0, "no borrow in this branch");
}

#[test]
fn prop_a_borrow_issues_at_least_the_debt_shares_its_amount_buys() {
    each_borrow_where(
        |_, _| true,
        |d_tokens, borrowed, amount, issued| match (
            issued.checked_mul(borrowed),
            d_tokens.checked_mul(amount),
        ) {
            (Some(covered), Some(bought)) => covered >= bought,
            _ => false,
        },
    );
}

#[test]
fn prop_a_ceiling_share_count_buys_at_least_its_amount() {
    for shares in CORNERS {
        for amount in CORNERS {
            for total in CORNERS.into_iter().filter(|&t| t > 0) {
                let count = FixedPoint::fixed_div_ceil(shares, total, amount).unwrap();
                let (covered, bought) =
                    (count.checked_mul(total).unwrap(), shares.checked_mul(amount).unwrap());
                assert!(covered >= bought, "⌈{shares}·{amount} / {total}⌉ = {count}");
            }
        }
    }
}

#[test]
fn prop_a_borrows_debt_shares_cover_its_amount_at_the_totals_it_leaves_where_the_product_fits() {
    each_borrow_where(
        |issued, debt| issued.checked_mul(debt).is_some(),
        |d_tokens, borrowed, amount, issued| match (
            amount.checked_mul(d_tokens + issued),
            issued.checked_mul(borrowed + amount),
        ) {
            (Some(owed), Some(recorded)) => owed <= recorded,
            _ => false,
        },
    );
}

/// The deposit rule over the corners whose issue `case` selects, shares outstanding; at least one.
fn a_deposit_is_credited_no_more_where(case: impl Fn(i128, i128) -> bool) {
    let e = Env::default();
    let mut seen = 0;
    for j_tokens in CORNERS.into_iter().filter(|&j| j > 0) {
        for available in CORNERS {
            let pool = pool_with(&e, j_tokens, 0, available, 0);
            for amount in CORNERS {
                let Ok((issued, supply_recorded)) =
                    pool.compute_j_tokens_from_tokens_floor(&e, amount)
                else {
                    continue;
                };
                if !case(issued, pool.total_supply().unwrap() + amount) {
                    continue;
                }
                seen += 1;
                assert!(
                    supply_recorded <= amount,
                    "depositing {amount} into {j_tokens}/{available} credited {supply_recorded}"
                );
            }
        }
    }
    assert!(seen > 0, "no deposit in this branch");
}

#[test]
fn prop_a_deposit_is_credited_no_more_than_the_amount_supplied_where_the_product_fits() {
    a_deposit_is_credited_no_more_where(|issued, supply| issued.checked_mul(supply).is_some());
}

#[test]
fn prop_a_deposit_is_credited_no_more_than_the_amount_supplied_where_the_product_overflows() {
    a_deposit_is_credited_no_more_where(|issued, supply| issued.checked_mul(supply).is_none());
}

/// Every issue over the corners whose product with the supply after it `case` selects, shares
/// outstanding; at least one.
fn each_deposit_where(
    case: impl Fn(i128, i128) -> bool,
    check: impl Fn(i128, i128, i128, i128) -> bool,
) {
    let e = Env::default();
    let mut seen = 0;
    for j_tokens in CORNERS.into_iter().filter(|&j| j > 0) {
        for available in CORNERS {
            let pool = pool_with(&e, j_tokens, 0, available, 0);
            let supply = pool.total_supply().unwrap();
            for amount in CORNERS {
                let Ok((issued, _)) = pool.compute_j_tokens_from_tokens_floor(&e, amount) else {
                    continue;
                };
                if !case(issued, supply + amount) {
                    continue;
                }
                seen += 1;
                assert!(
                    check(j_tokens, supply, amount, issued),
                    "depositing {amount} into {j_tokens}/{supply} issued {issued}"
                );
            }
        }
    }
    assert!(seen > 0, "no deposit in this branch");
}

#[test]
fn prop_a_deposit_issues_at_most_the_shares_its_amount_buys() {
    each_deposit_where(
        |_, _| true,
        |j_tokens, supply, amount, issued| match (
            issued.checked_mul(supply),
            j_tokens.checked_mul(amount),
        ) {
            (Some(credited), Some(bought)) => credited <= bought,
            _ => false,
        },
    );
}

#[test]
fn prop_a_deposits_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits()
 {
    each_deposit_where(
        |issued, supply| issued.checked_mul(supply).is_some(),
        |j_tokens, supply, amount, issued| match issued.checked_mul(supply + amount) {
            Some(credited) => {
                amount.checked_mul(j_tokens + issued).is_none_or(|paid| credited <= paid)
            }
            None => false,
        },
    );
}

/// A factor, then its products with a sum and with the sum's two addends, each where it fits.
type ProductOfASum = (i128, Option<i128>, Option<i128>, Option<i128>);

/// Factors `a` and non-negative addends `b`, `c` whose sum fits, as `ProductOfASum`s, where `case` selects.
fn products_of_sums_where(case: impl Fn(i128, i128, i128) -> bool) -> Vec<ProductOfASum> {
    let amounts = [0i128, 1, 3, 7, i64::MAX as i128, 1 << 64, 1 << 100, i128::MAX / 3, i128::MAX];
    let mut factors: Vec<i128> = amounts.iter().flat_map(|&v| [v, -v]).collect();
    factors.push(i128::MIN);
    let mut out = Vec::new();
    for &a in &factors {
        for &b in &amounts {
            for &c in &amounts {
                if let Some(sum) = b.checked_add(c)
                    && case(a, b, c)
                {
                    out.push((a, a.checked_mul(sum), a.checked_mul(b), a.checked_mul(c)));
                }
            }
        }
    }
    out
}

/// The spec's split of a factor: negative, past `i64::MAX`, or within a word.
fn a_negative_factor(a: i128, _: i128, _: i128) -> bool {
    a < 0
}

fn a_factor_past_a_word(a: i128, _: i128, _: i128) -> bool {
    a > i64::MAX as i128
}

fn a_factor_within_a_word(a: i128, _: i128, _: i128) -> bool {
    (0..=i64::MAX as i128).contains(&a)
}

/// Whether adding `b` and `c` carries out of their low 64 bits, as the spec's `the_low_words_carry`.
fn the_low_words_carry(b: i128, c: i128) -> bool {
    (b as u64).overflowing_add(c as u64).1
}

/// Each product with a sum that fits and is not negative, beside the two products: they fit, and `check`
/// holds of the three.
fn each_fitting_product_of_a_sum(check: impl Fn(i128, i128, i128) -> bool) {
    each_fitting_product_of_a_sum_where(|_, _, _| true, check);
}

/// `each_fitting_product_of_a_sum` over the factors and addends `case` selects; at least one.
fn each_fitting_product_of_a_sum_where(
    case: impl Fn(i128, i128, i128) -> bool,
    check: impl Fn(i128, i128, i128) -> bool,
) {
    let mut seen = 0;
    for (a, whole, x, y) in products_of_sums_where(case) {
        let Some(whole) = whole.filter(|&w| w >= 0) else {
            continue;
        };
        let (Some(x), Some(y)) = (x, y) else {
            panic!("{a}: the products of a fitting product's addends overflow");
        };
        seen += 1;
        assert!(check(whole, x, y), "{a}: {whole} against {x} + {y}");
    }
    assert!(seen > 0);
}

/// The addends and factors of `products_of_sums_where`, with their negatives.
fn host_operands() -> Vec<i128> {
    let amounts = [0i128, 1, 3, 7, i64::MAX as i128, 1 << 64, 1 << 100, i128::MAX / 3, i128::MAX];
    let mut out: Vec<i128> = amounts.iter().flat_map(|&v| [v, -v]).collect();
    out.push(i128::MIN);
    out
}

#[test]
fn prop_a_product_that_fits_is_its_host_product() {
    let e = Env::default();
    let mut seen = 0;
    for a in host_operands().into_iter().filter(|&a| a >= 0) {
        for b in host_operands() {
            if let Some(x) = a.checked_mul(b).filter(|&x| x >= 0) {
                seen += 1;
                let host = I256::from_i128(&e, a).mul(&I256::from_i128(&e, b));
                assert_eq!(I256::from_i128(&e, x), host, "{a}·{b}");
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_wide_product_divides_back_to_its_other_factor() {
    let e = Env::default();
    let mut wide = 0;
    for a in host_operands().into_iter().filter(|&a| a > 0) {
        for b in host_operands().into_iter().filter(|&b| b >= 0) {
            wide += usize::from(a.checked_mul(b).is_none());
            let (wide_a, wide_b) = (I256::from_i128(&e, a), I256::from_i128(&e, b));
            assert_eq!(wide_a.mul(&wide_b).div(&wide_a), wide_b, "{a}·{b}");
        }
    }
    assert!(wide > 0, "no product left i128, so the 256-bit case never ran");
}

/// The crate's 256-bit floor `⌊x·y / z⌋` where it narrows to an `i128`; past that the predicates claim nothing.
fn wide_floor(e: &Env, x: i128, y: i128, z: i128) -> Option<i128> {
    let wide = |v: i128| I256::from_i128(e, v);
    soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_floor(&wide(x), e, &wide(y), &wide(z))
        .to_i128()
}

#[test]
fn prop_a_wide_floors_cover_is_at_most_a_larger_product_as_host_math() {
    let e = Env::default();
    let mut wide = 0;
    let positive = || host_operands().into_iter().filter(|&v| v > 0);
    for fewer in positive() {
        for more in positive().filter(|&m| m >= fewer) {
            for tokens in host_operands().into_iter().filter(|&t| t >= 0) {
                for shares in positive() {
                    let Some(q) = wide_floor(&e, fewer, tokens, shares) else { continue };
                    wide += usize::from(fewer.checked_mul(tokens).is_none());
                    let cover = I256::from_i128(&e, q).mul(&I256::from_i128(&e, shares));
                    let larger = I256::from_i128(&e, more).mul(&I256::from_i128(&e, tokens));
                    assert!(cover <= larger, "⌊{fewer}·{tokens} / {shares}⌋ = {q} against {more}");
                }
            }
        }
    }
    assert!(wide > 0, "no product left i128, so the 256-bit case never ran");
}

#[test]
fn prop_a_wide_floor_reaches_any_count_its_product_covers_as_host_math() {
    let e = Env::default();
    let mut wide = 0;
    for x in host_operands().into_iter().filter(|&x| x > 0) {
        for y in host_operands().into_iter().filter(|&y| y >= 0) {
            for z in host_operands().into_iter().filter(|&z| z > 0) {
                let Some(q) = wide_floor(&e, x, y, z) else { continue };
                let zi = I256::from_i128(&e, z);
                let product = I256::from_i128(&e, x).mul(&I256::from_i128(&e, y));
                let near = [q.checked_sub(1), Some(q), q.checked_add(1)];
                for count in host_operands().into_iter().chain(near.into_iter().flatten()) {
                    if I256::from_i128(&e, count).mul(&zi) <= product {
                        wide += usize::from(x.checked_mul(y).is_none());
                        assert!(q >= count, "⌊{x}·{y} / {z}⌋ = {q} against {count}");
                    }
                }
            }
        }
    }
    assert!(wide > 0, "no covered count past i128, so the 256-bit case never ran");
}

#[test]
fn prop_a_sum_that_fits_is_its_host_sum() {
    let e = Env::default();
    let mut seen = 0;
    for b in host_operands().into_iter().filter(|&b| b >= 0) {
        for c in host_operands().into_iter().filter(|&c| c >= 0) {
            if let Some(sum) = b.checked_add(c) {
                seen += 1;
                let host = I256::from_i128(&e, b).add(&I256::from_i128(&e, c));
                assert_eq!(I256::from_i128(&e, sum), host, "{b} + {c}");
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_quotient_that_is_defined_is_its_host_quotient() {
    let e = Env::default();
    let mut seen = 0;
    for r in host_operands() {
        for d in host_operands() {
            if let Some(q) = r.checked_div(d) {
                seen += 1;
                let host = I256::from_i128(&e, r).div(&I256::from_i128(&e, d));
                assert_eq!(I256::from_i128(&e, q), host, "{r} / {d}");
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_non_negative_integers_remainder_is_its_host_remainder() {
    let e = Env::default();
    let mut seen = 0;
    for r in host_operands().into_iter().filter(|&r| r >= 0) {
        for d in host_operands() {
            if let Some(m) = r.checked_rem_euclid(d) {
                seen += 1;
                let host = I256::from_i128(&e, r).rem_euclid(&I256::from_i128(&e, d));
                assert_eq!(I256::from_i128(&e, m), host, "{r} mod {d}");
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_equal_host_values_come_from_equal_integers() {
    let e = Env::default();
    for w in host_operands() {
        for z in host_operands() {
            assert_eq!(I256::from_i128(&e, w) == I256::from_i128(&e, z), w == z, "{w} against {z}");
        }
    }
}

#[test]
fn prop_a_product_with_a_sum_is_the_sum_of_the_products() {
    each_fitting_product_of_a_sum(|whole, x, y| x.checked_add(y) == Some(whole));
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products() {
    each_fitting_product_of_a_sum(at_most_the_sum_of_the_products);
}

#[test]
fn prop_a_product_with_a_sum_is_at_least_the_sum_of_the_products() {
    each_fitting_product_of_a_sum(|whole, x, y| {
        x.checked_add(y).is_some_and(|parts| whole >= parts)
    });
}

fn at_most_the_sum_of_the_products(whole: i128, x: i128, y: i128) -> bool {
    x.checked_add(y).is_some_and(|parts| whole <= parts)
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_negative_factor() {
    each_fitting_product_of_a_sum_where(a_negative_factor, at_most_the_sum_of_the_products);
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_past_a_word() {
    each_fitting_product_of_a_sum_where(a_factor_past_a_word, at_most_the_sum_of_the_products);
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry()
 {
    each_fitting_product_of_a_sum_where(
        |a, b, c| a_factor_within_a_word(a, b, c) && the_low_words_carry(b, c),
        at_most_the_sum_of_the_products,
    );
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry()
 {
    each_fitting_product_of_a_sum_where(
        |a, b, c| a_factor_within_a_word(a, b, c) && !the_low_words_carry(b, c),
        at_most_the_sum_of_the_products,
    );
}

/// Whether `a·b + a·c` wraps where both fit, as the spec's `the_products_sum_wraps`.
fn the_products_sum_wraps(a: i128, b: i128, c: i128) -> bool {
    matches!((a.checked_mul(b), a.checked_mul(c)), (Some(x), Some(y)) if x.wrapping_add(y) < x)
}

/// Where `case` selects and `a·b + a·c` wraps, `a·(b + c)` does not fit non-negative; at least one case.
fn no_fitting_product_of_a_sum_where(case: impl Fn(i128, i128, i128) -> bool) {
    let cases = products_of_sums_where(|a, b, c| case(a, b, c) && the_products_sum_wraps(a, b, c));
    assert!(!cases.is_empty());
    for (a, whole, x, y) in cases {
        assert!(whole.is_none_or(|w| w < 0), "{a}: {whole:?} fits beside {x:?} + {y:?}");
    }
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry_where_that_sum_wraps()
 {
    no_fitting_product_of_a_sum_where(|a, b, c| {
        a_factor_within_a_word(a, b, c) && the_low_words_carry(b, c)
    });
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry_where_that_sum_fits()
 {
    each_fitting_product_of_a_sum_where(
        |a, b, c| {
            a_factor_within_a_word(a, b, c)
                && the_low_words_carry(b, c)
                && !the_products_sum_wraps(a, b, c)
        },
        at_most_the_sum_of_the_products,
    );
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry_where_that_sum_wraps()
 {
    no_fitting_product_of_a_sum_where(|a, b, c| {
        a_factor_within_a_word(a, b, c) && !the_low_words_carry(b, c)
    });
}

#[test]
fn prop_a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry_where_that_sum_fits()
 {
    each_fitting_product_of_a_sum_where(
        |a, b, c| {
            a_factor_within_a_word(a, b, c)
                && !the_low_words_carry(b, c)
                && !the_products_sum_wraps(a, b, c)
        },
        at_most_the_sum_of_the_products,
    );
}

/// Where `case` selects and `a·b`, `a·c ≥ 0` and their sum fit, `a·(b + c)` fits and is that sum; at least one
/// case.
fn each_product_of_a_sum_with_fitting_parts_where(case: impl Fn(i128, i128, i128) -> bool) {
    let mut seen = 0;
    for (a, whole, x, y) in products_of_sums_where(case) {
        if let (Some(x), Some(y)) = (x, y)
            && y >= 0
            && let Some(parts) = x.checked_add(y)
        {
            seen += 1;
            assert_eq!(whole, Some(parts), "{a}: {x} + {y}");
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_negative_factor() {
    each_product_of_a_sum_with_fitting_parts_where(a_negative_factor);
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word() {
    each_product_of_a_sum_with_fitting_parts_where(a_factor_past_a_word);
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word_with_a_carry()
 {
    let cases = products_of_sums_where(|a, b, c| {
        a_factor_past_a_word(a, b, c) && the_low_words_carry(b, c)
    });
    assert!(!cases.is_empty());
    for (a, whole, x, y) in cases {
        let parts = x.zip(y).and_then(|(x, y)| x.checked_add(y));
        assert!(parts.is_none() && whole.is_none(), "{a}: {x:?} + {y:?} fits");
    }
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word_without_a_carry()
 {
    each_product_of_a_sum_with_fitting_parts_where(|a, b, c| {
        a_factor_past_a_word(a, b, c) && !the_low_words_carry(b, c)
    });
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_within_a_word() {
    each_product_of_a_sum_with_fitting_parts_where(a_factor_within_a_word);
}

#[test]
fn prop_a_product_with_a_sum_fits_where_the_products_and_their_sum_do() {
    each_product_of_a_sum_with_fitting_parts_where(|_, _, _| true);
}

/// Totals and issues for the issue lemmas, reaching past a word.
const ISSUE_CORNERS: [i128; 7] = [0, 1, 3, 1_000_003, i64::MAX as i128, 1 << 100, i128::MAX / 3];

/// Every issue over the corners with its first rounding `n·T` against `N·t`, its totals after, and whether the
/// valuation's product `n·(T + t)` fits.
fn issues(e: &Env) -> Vec<(i128, i128, i128, i128, I256, bool)> {
    let mut out = Vec::new();
    for tokens in ISSUE_CORNERS {
        for amount in ISSUE_CORNERS.into_iter().filter(|&t| t <= i64::MAX as i128) {
            for shares in ISSUE_CORNERS {
                for issued in ISSUE_CORNERS {
                    let (Some(by_issue), Some(by_amount)) =
                        (issued.checked_mul(tokens), shares.checked_mul(amount))
                    else {
                        continue;
                    };
                    let (Some(y), Some(z)) =
                        (tokens.checked_add(amount), shares.checked_add(issued))
                    else {
                        continue;
                    };
                    if y <= 0 || z <= 0 {
                        continue;
                    }
                    let slack = I256::from_i128(e, by_amount).sub(&I256::from_i128(e, by_issue));
                    out.push((issued, y, z, amount, slack, issued.checked_mul(y).is_some()));
                }
            }
        }
    }
    out
}

#[test]
fn prop_an_issue_records_at_most_its_amount_past_the_product_bound_on_any_totals() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, fits) in issues(&e) {
        if fits || slack.to_i128().is_none_or(|s| s < 0) {
            continue;
        }
        seen += 1;
        let cover = I256::from_i128(&e, t).mul(&I256::from_i128(&e, z));
        assert_eq!(I256::from_i128(&e, x).mul(&I256::from_i128(&e, y)).add(&slack), cover);
        let q = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_floor(&x, &e, &y, &z);
        assert!(0 <= q && q <= t, "⌊{x}·{y} / {z}⌋ = {q} against {t}");
    }
    assert!(seen > 0);
}

/// `an_issue_records_at_least_its_amount` over the issues on the path `fits` selects.
fn an_issue_records_at_least_its_amount_where(fits: bool) {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, path) in issues(&e) {
        let Some(s) = slack.to_i128() else { continue };
        if path != fits || x <= 0 || t <= 0 || s > 0 {
            continue;
        }
        seen += 1;
        let below =
            I256::from_i128(&e, t - 1).mul(&I256::from_i128(&e, z)).add(&I256::from_i128(&e, z));
        assert_eq!(I256::from_i128(&e, x).mul(&I256::from_i128(&e, y)), below.sub(&slack));
        let c = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_ceil(&x, &e, &y, &z);
        assert!(c > t - 1, "⌈{x}·{y} / {z}⌉ = {c} against {t}");
    }
    assert!(seen > 0);
}

#[test]
fn prop_an_issue_records_at_least_its_amount_past_the_product_bound() {
    an_issue_records_at_least_its_amount_where(false);
}

#[test]
fn prop_an_issue_records_at_least_its_amount_where_the_product_fits() {
    an_issue_records_at_least_its_amount_where(true);
}

#[test]
fn prop_an_issues_floor_cover_holds_as_host_math() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, _) in issues(&e) {
        if slack.to_i128().is_none_or(|s| s < 0) {
            continue;
        }
        seen += 1;
        let cover = I256::from_i128(&e, t).mul(&I256::from_i128(&e, z));
        assert_eq!(I256::from_i128(&e, x).mul(&I256::from_i128(&e, y)).add(&slack), cover);
    }
    assert!(seen > 0);
}

#[test]
fn prop_an_issues_ceiling_cover_holds_as_host_math() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, _) in issues(&e) {
        let Some(s) = slack.to_i128() else { continue };
        if x <= 0 || t <= 0 || s > 0 {
            continue;
        }
        seen += 1;
        let below =
            I256::from_i128(&e, t - 1).mul(&I256::from_i128(&e, z)).add(&I256::from_i128(&e, z));
        assert_eq!(I256::from_i128(&e, x).mul(&I256::from_i128(&e, y)), below.sub(&slack));
    }
    assert!(seen > 0);
}

#[test]
fn prop_an_issues_full_cover_holds_as_host_math() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, _) in issues(&e) {
        let Some(s) = slack.to_i128() else { continue };
        if x <= 0 || t <= 0 || s > 0 {
            continue;
        }
        seen += 1;
        let full = I256::from_i128(&e, t).mul(&I256::from_i128(&e, z)).sub(&slack);
        assert_eq!(full, I256::from_i128(&e, x).mul(&I256::from_i128(&e, y)));
    }
    assert!(seen > 0);
}

#[test]
fn prop_an_issues_floor_quotient_is_at_most_its_amount_past_the_product_bound() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, slack, fits) in issues(&e) {
        if fits || slack.to_i128().is_none_or(|s| s < 0) {
            continue;
        }
        seen += 1;
        let q = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_floor(&x, &e, &y, &z);
        assert!(q <= t, "⌊{x}·{y} / {z}⌋ = {q} against {t}");
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_cover_one_amount_short_adds_up_to_the_full_cover() {
    let e = Env::default();
    for t in ISSUE_CORNERS.into_iter().filter(|&t| 1 <= t && t <= i64::MAX as i128) {
        for z in ISSUE_CORNERS.into_iter().chain([i128::MAX]).filter(|&z| z > 0) {
            let zi = I256::from_i128(&e, z);
            let short = I256::from_i128(&e, t - 1).mul(&zi).add(&zi);
            assert_eq!(short, I256::from_i128(&e, t).mul(&zi), "{t}, {z}");
        }
    }
}

#[test]
fn prop_a_fitting_ceiling_is_never_negative() {
    let e = Env::default();
    let mut seen = 0;
    for x in ISSUE_CORNERS.into_iter().chain([i128::MAX]) {
        for y in ISSUE_CORNERS.into_iter().chain([i128::MAX]) {
            for z in ISSUE_CORNERS.into_iter().chain([i128::MAX]).filter(|&z| z > 0) {
                if x.checked_mul(y).is_none() {
                    continue;
                }
                seen += 1;
                let c = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_ceil(&x, &e, &y, &z);
                assert!(c >= 0, "⌈{x}·{y} / {z}⌉ = {c}");
            }
        }
    }
    assert!(seen > 0);
}

/// The issues with a positive amount and count whose first rounding leaves a non-negative slack `n·T − N·t`.
fn covered_issues(e: &Env) -> Vec<(i128, i128, i128, i128, i128, bool)> {
    issues(e)
        .into_iter()
        .filter_map(|(x, y, z, t, slack, fits)| {
            let s = slack.to_i128()?.checked_neg()?;
            (x > 0 && t > 0 && s >= 0).then_some((x, y, z, t, s, fits))
        })
        .collect()
}

#[test]
fn prop_a_covered_quotient_is_at_least_its_amount_as_host_math() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, s, _) in covered_issues(&e) {
        let zi = I256::from_i128(&e, z);
        let product = I256::from_i128(&e, x).mul(&I256::from_i128(&e, y));
        let below = I256::from_i128(&e, t - 1).mul(&zi).add(&zi);
        assert_eq!(product, below.add(&I256::from_i128(&e, s)));
        // The predicate reads the quotient back as an `i128`; past that it claims nothing.
        let Some(q) = product.div(&zi).to_i128() else { continue };
        seen += 1;
        assert!(q >= t, "⌊{x}·{y} / {z}⌋ = {q} against {t}");
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_covered_ceiling_passes_its_amount_short_where_the_product_fits() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, _, fits) in covered_issues(&e) {
        if !fits {
            continue;
        }
        seen += 1;
        let c = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_ceil(&x, &e, &y, &z);
        assert!(c > t - 1, "⌈{x}·{y} / {z}⌉ = {c} against {t}");
    }
    assert!(seen > 0);
}

#[test]
fn prop_an_issues_ceiling_quotient_is_at_least_its_amount_past_the_product_bound() {
    let e = Env::default();
    let mut seen = 0;
    for (x, y, z, t, _, fits) in covered_issues(&e) {
        if fits {
            continue;
        }
        let product = I256::from_i128(&e, x).mul(&I256::from_i128(&e, y));
        let Some(q) = product.div(&I256::from_i128(&e, z)).to_i128() else { continue };
        seen += 1;
        assert!(q >= t, "⌊{x}·{y} / {z}⌋ = {q} against {t}");
    }
    assert!(seen > 0);
}
