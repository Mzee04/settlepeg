//! Pure, deterministic math shared by the program and its tests.
use anchor_lang::prelude::*;

use crate::error::SettlePegError;
use crate::state::{BPS, LOTS_PER_BASE};

fn ovf() -> Error {
    error!(SettlePegError::MathOverflow)
}

fn to_u64(v: u128) -> Result<u64> {
    u64::try_from(v).map_err(|_| ovf())
}

fn to_i64(v: i128) -> Result<i64> {
    i64::try_from(v).map_err(|_| ovf())
}

/// Collateral atoms reserved per lot while the print is unknown.
///
/// A TAS fill converts at `entry = print + basis`, but is then marked at the print, so a
/// trader who paid the maximum adverse basis starts with an immediate unrealized loss of
/// `|max_basis| * tick` per base unit. The reserve therefore covers BOTH:
///   * initial margin on the worst-case notional (envelope cap + max basis), and
///   * the full worst-case adverse basis loss,
/// so that after conversion at any publishable print, equity >= initial margin:
///
/// ceil(((cap + |max_basis|*tick) * im_bps + |max_basis|*tick * BPS) / (BPS * LOTS_PER_BASE))
pub fn margin_per_lot(worst_settlement_e6: u64, max_basis_ticks: i64, tick_size_e6: u64, im_bps: u16) -> Result<u64> {
    let basis_px = (max_basis_ticks.unsigned_abs() as u128).checked_mul(tick_size_e6 as u128).ok_or_else(ovf)?;
    let worst = (worst_settlement_e6 as u128).checked_add(basis_px).ok_or_else(ovf)?;
    let im_part = worst.checked_mul(im_bps as u128).ok_or_else(ovf)?;
    let basis_loss = basis_px.checked_mul(BPS as u128).ok_or_else(ovf)?;
    let num = im_part.checked_add(basis_loss).ok_or_else(ovf)?;
    let den = (BPS as u128) * (LOTS_PER_BASE as u128);
    to_u64(num.div_ceil(den))
}

/// Deterministic bucket of `t` when [start, end) is split into `buckets` equal parts.
/// Returns None outside the window or for a degenerate config.
pub fn observation_bucket(start: i64, end: i64, buckets: u8, t: i64) -> Option<u8> {
    if buckets == 0 || end <= start || t < start || t >= end {
        return None;
    }
    let len = (end - start) as u128;
    let idx = ((t - start) as u128) * (buckets as u128) / len;
    u8::try_from(idx).ok().filter(|i| *i < buckets)
}

/// Settlement envelope around the reference price: [floor(ref*(1-m)), ceil(ref*(1+m))].
pub fn settlement_envelope(ref_e6: u64, max_move_bps: u16) -> Result<(u64, u64)> {
    require!((max_move_bps as u64) < BPS, SettlePegError::InvalidConfig);
    let r = ref_e6 as u128;
    let lo = r * (BPS as u128 - max_move_bps as u128) / BPS as u128;
    let hi = (r * (BPS as u128 + max_move_bps as u128)).div_ceil(BPS as u128);
    Ok((to_u64(lo)?, to_u64(hi)?))
}

/// Open-interest change when a holder's size moves from `old` to `new`: (d_long, d_short).
pub fn oi_change(old: i64, new: i64) -> (i128, i128) {
    let l = |x: i64| (x.max(0)) as i128;
    let s = |x: i64| (x.min(0) as i128).abs();
    (l(new) - l(old), s(new) - s(old))
}

/// ACCOUNTING CONSERVATION (not solvency). Checked onchain after every state change.
///
/// (vault + bad_debt) * LOTS >= (total_cash + insurance) * LOTS - sum(size * entry)
///
/// Since sum(size) == 0, aggregate unrealized PnL at any mark is -sum(size*entry)/LOTS, so this
/// says every recorded balance is accounted for. Note `bad_debt` sits on the asset side: a
/// market can satisfy this identity while being insolvent (bad debt is a hole, not cash).
/// Use `protocol_is_actually_solvent` for the economic question.
pub fn accounting_invariant_holds(vault: u64, bad_debt: u64, total_cash: i64, insurance: u64, sum_size_entry: i128) -> bool {
    let k = LOTS_PER_BASE as i128;
    let lhs = (vault as i128 + bad_debt as i128) * k;
    let rhs = (total_cash as i128 + insurance as i128) * k - sum_size_entry;
    lhs >= rhs
}

/// Result of an economic solvency check at a given mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolvencyReport {
    /// Realizable collateral held by the vault.
    pub vault: u64,
    /// Sum of positive trader equities + positive insurance equity (house PnL included).
    pub claims: i128,
    /// Accounts whose equity at the mark is negative (losses not yet realized/socialized).
    pub insolvent_accounts: u32,
    /// Sum of those negative equities (as a positive number).
    pub hidden_shortfall: i128,
    /// Insurance fund plus the house's unrealized PnL at the mark.
    pub insurance_equity: i128,
    pub solvent: bool,
}

/// ACTUAL PROTOCOL SOLVENCY at a mark. Off-chain/monitoring view (needs every account).
///
/// Solvent iff the vault's realizable collateral covers every positive claim: each trader's
/// positive equity plus the insurance fund's equity (insurance + house unrealized PnL), with
/// bad debt NOT counted as an asset, AND there are no hidden insolvent accounts (negative equity
/// that has not yet been liquidated) and the insurance/house book is not itself underwater.
pub fn protocol_is_actually_solvent(
    vault: u64,
    insurance: u64,
    house_size: i64,
    house_entry_e6: u64,
    mark_e6: u64,
    trader_equities: &[i64],
) -> Result<SolvencyReport> {
    let house_upnl = unrealized_pnl(house_size, house_entry_e6, mark_e6)? as i128;
    let insurance_equity = (insurance as i128).checked_add(house_upnl).ok_or_else(ovf)?;
    let mut claims: i128 = insurance_equity.max(0);
    let mut insolvent_accounts = 0u32;
    let mut hidden_shortfall: i128 = 0;
    for &e in trader_equities {
        if e >= 0 {
            claims = claims.checked_add(e as i128).ok_or_else(ovf)?;
        } else {
            insolvent_accounts = insolvent_accounts.saturating_add(1);
            hidden_shortfall = hidden_shortfall.checked_add((e as i128).abs()).ok_or_else(ovf)?;
        }
    }
    let solvent = (vault as i128) >= claims && insolvent_accounts == 0 && insurance_equity >= 0;
    Ok(SolvencyReport { vault, claims, insolvent_accounts, hidden_shortfall, insurance_equity, solvent })
}

/// HOUSE MARGIN HEALTH. The insurance fund is the house's only capital, so the house's equity
/// (insurance + house unrealized PnL at the mark) must cover initial margin on its exposure
/// plus a stress loss of `stress_bps` on that notional.
pub fn house_margin_healthy(
    insurance: u64,
    house_size: i64,
    house_entry_e6: u64,
    mark_e6: u64,
    im_bps: u16,
    stress_bps: u16,
) -> Result<bool> {
    if house_size == 0 {
        return Ok(true);
    }
    let equity = (insurance as i128).checked_add(unrealized_pnl(house_size, house_entry_e6, mark_e6)? as i128).ok_or_else(ovf)?;
    let im = position_requirement(house_size, mark_e6, im_bps)? as i128;
    let stress = position_requirement(house_size, mark_e6, stress_bps)? as i128;
    Ok(equity >= im.checked_add(stress).ok_or_else(ovf)?)
}

/// Entry price of a TAS fill once the print exists: official_print + basis * tick.
pub fn tas_entry_price(official_print_e6: u64, basis_ticks: i64, tick_size_e6: u64) -> Result<u64> {
    let px = (official_print_e6 as i128)
        .checked_add((basis_ticks as i128).checked_mul(tick_size_e6 as i128).ok_or_else(ovf)?)
        .ok_or_else(ovf)?;
    require!(px > 0, SettlePegError::NonPositiveEntry);
    to_u64(px as u128)
}

/// Result of the manipulation-resistant fixing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintResult {
    pub official_print_e6: u64,
    pub median_e6: u64,
    pub inliers: u8,
    pub rejected: u8,
}

/// Official print = mean of observations within `max_deviation_bps` of the window median.
/// A single-slot spike cannot move the median, and any observation too far from it is
/// excluded from the average entirely.
pub fn compute_official_print(prices: &[u64], max_deviation_bps: u16, min_inliers: u8) -> Result<PrintResult> {
    require!(!prices.is_empty(), SettlePegError::NotEnoughObservations);
    let mut sorted: Vec<u64> = prices.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median: u128 = if n % 2 == 1 {
        sorted[n / 2] as u128
    } else {
        (sorted[n / 2 - 1] as u128 + sorted[n / 2] as u128) / 2
    };
    let mut sum: u128 = 0;
    let mut count: u128 = 0;
    for &p in &sorted {
        let p = p as u128;
        let diff = p.abs_diff(median);
        if diff * (BPS as u128) <= median * (max_deviation_bps as u128) {
            sum = sum.checked_add(p).ok_or_else(ovf)?;
            count = count.checked_add(1).ok_or_else(ovf)?;
        }
    }
    require!(count >= min_inliers.max(1) as u128, SettlePegError::NotEnoughObservations);
    let print = (sum + count / 2) / count;
    Ok(PrintResult {
        official_print_e6: to_u64(print)?,
        median_e6: to_u64(median)?,
        inliers: count as u8,
        rejected: (n as u128 - count) as u8,
    })
}

/// Notional in collateral atoms: lots * price / LOTS_PER_BASE.
pub fn notional(lots: u64, price_e6: u64) -> Result<u64> {
    to_u64((lots as u128) * (price_e6 as u128) / (LOTS_PER_BASE as u128))
}

/// Margin requirement on a position: ceil(notional * bps / BPS).
pub fn position_requirement(size_lots: i64, mark_e6: u64, bps: u16) -> Result<u64> {
    let n = (size_lots.unsigned_abs() as u128) * (mark_e6 as u128);
    let num = n.checked_mul(bps as u128).ok_or_else(ovf)?;
    to_u64(num.div_ceil((LOTS_PER_BASE as u128) * (BPS as u128)))
}

pub fn unrealized_pnl(size_lots: i64, entry_e6: u64, mark_e6: u64) -> Result<i64> {
    if size_lots == 0 {
        return Ok(0);
    }
    let diff = mark_e6 as i128 - entry_e6 as i128;
    // Floor toward -inf: rounding never favours the trader.
    to_i64(((size_lots as i128) * diff).div_euclid(LOTS_PER_BASE as i128))
}

pub fn equity(cash: i64, size_lots: i64, entry_e6: u64, mark_e6: u64) -> Result<i64> {
    cash.checked_add(unrealized_pnl(size_lots, entry_e6, mark_e6)?).ok_or_else(ovf)
}

/// Apply a signed trade of `delta` lots at `price` to a position.
/// Returns (new_size, new_entry, realized_pnl).
pub fn apply_fill(size: i64, entry_e6: u64, delta: i64, price_e6: u64) -> Result<(i64, u64, i64)> {
    if delta == 0 {
        return Ok((size, entry_e6, 0));
    }
    if size == 0 || (size > 0) == (delta > 0) {
        let a = size.unsigned_abs() as u128;
        let b = delta.unsigned_abs() as u128;
        let num = a * entry_e6 as u128 + b * price_e6 as u128;
        // Adverse rounding: longs round entry up, shorts round entry down.
        let new_entry = if delta > 0 { num.div_ceil(a + b) } else { num / (a + b) };
        let new_size = size.checked_add(delta).ok_or_else(ovf)?;
        return Ok((new_size, to_u64(new_entry)?, 0));
    }
    // Opposite direction: close (part of) the position.
    let close = size.unsigned_abs().min(delta.unsigned_abs()) as i128;
    let dir: i128 = if size > 0 { 1 } else { -1 };
    let realized = to_i64((close * dir * (price_e6 as i128 - entry_e6 as i128)).div_euclid(LOTS_PER_BASE as i128))?;
    let new_size = size.checked_add(delta).ok_or_else(ovf)?;
    let new_entry = if new_size == 0 {
        0
    } else if (new_size > 0) == (size > 0) {
        entry_e6
    } else {
        price_e6
    };
    Ok((new_size, new_entry, realized))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margin_per_lot_is_conservative() {
        // worst settlement 150, max basis 500 ticks * 0.01 = 5 USD, IM 10%:
        // IM on 155 = 15.5 + adverse basis 5 = 20.5 USD per base -> 0.0205 per lot
        assert_eq!(margin_per_lot(150_000_000, 500, 10_000, 1_000).unwrap(), 20_500);
    }

    #[test]
    fn envelope_and_reserve_cover_extreme_print() {
        let (lo, hi) = settlement_envelope(150_000_000, 2_000).unwrap();
        assert_eq!((lo, hi), (120_000_000, 180_000_000));
        let per_lot = margin_per_lot(hi, 500, 10_000, 1_000).unwrap();
        let reserve = per_lot * 1_000;
        // Every print in the envelope, every basis in range, both sides: after conversion the
        // trader's equity (reserve + immediate basis PnL at the print) covers INITIAL margin.
        for print in [lo, 150_000_000, hi] {
            for basis in [-500i64, -1, 0, 1, 500] {
                let entry = tas_entry_price(print, basis, 10_000).unwrap();
                for size in [1_000i64, -1_000] {
                    let eq = equity(reserve as i64, size, entry, print).unwrap();
                    let im = position_requirement(size, print, 1_000).unwrap();
                    assert!(eq >= im as i64, "print {print} basis {basis} size {size}: eq {eq} < im {im}");
                }
            }
        }
        assert!(settlement_envelope(1, 10_000).is_err());
    }

    #[test]
    fn old_reserve_formula_would_fail_initial_margin() {
        // Regression for the review finding: IM-only reserve (no basis-loss term).
        let (_, hi) = settlement_envelope(150_000_000, 2_000).unwrap();
        let old_reserve = ((hi as u128 + 5_000_000) * 1_000).div_ceil(10_000 * 1_000) as i64 * 1_000;
        let entry = tas_entry_price(hi, 500, 10_000).unwrap(); // long pays max basis
        let eq = equity(old_reserve, 1_000, entry, hi).unwrap();
        let im = position_requirement(1_000, hi, 1_000).unwrap() as i64;
        assert!(eq < im, "old formula left the long below IM at conversion");
        let new_reserve = margin_per_lot(hi, 500, 10_000, 1_000).unwrap() as i64 * 1_000;
        assert!(equity(new_reserve, 1_000, entry, hi).unwrap() >= im);
    }

    #[test]
    fn observation_buckets_cover_window_deterministically() {
        // 300s window, 10 buckets of 30s
        assert_eq!(observation_bucket(1_000, 1_300, 10, 999), None);
        assert_eq!(observation_bucket(1_000, 1_300, 10, 1_000), Some(0));
        assert_eq!(observation_bucket(1_000, 1_300, 10, 1_029), Some(0));
        assert_eq!(observation_bucket(1_000, 1_300, 10, 1_030), Some(1));
        assert_eq!(observation_bucket(1_000, 1_300, 10, 1_299), Some(9));
        assert_eq!(observation_bucket(1_000, 1_300, 10, 1_300), None);
        // uneven window: 75s / 8 buckets still maps every second to exactly one bucket
        let mut seen = [0u32; 8];
        for t in 0..75 {
            seen[observation_bucket(0, 75, 8, t).unwrap() as usize] += 1;
        }
        assert!(seen.iter().all(|c| *c >= 9 && *c <= 10), "{seen:?}");
        assert_eq!(observation_bucket(0, 75, 0, 10), None);
        assert_eq!(observation_bucket(0, 0, 8, 0), None);
    }

    #[test]
    fn rounding_never_favours_trader() {
        // 1 lot long, price diff 0.000999 -> exact 0.000000999 rounds down to 0
        assert_eq!(unrealized_pnl(1, 100_000_000, 100_000_999).unwrap(), 0);
        // 1 lot long losing 0.000001 -> floors to -1 atom, not 0
        assert_eq!(unrealized_pnl(1, 100_000_001, 100_000_000).unwrap(), -1);
        assert_eq!(unrealized_pnl(-1, 100_000_000, 100_000_001).unwrap(), -1);
        // averaging: long entry rounds up, short entry rounds down
        assert_eq!(apply_fill(1, 100, 2, 101).unwrap().1, 101); // (100+202)/3=100.67 -> 101
        assert_eq!(apply_fill(-1, 100, -2, 101).unwrap().1, 100);
        // realized on close floors
        assert_eq!(apply_fill(1, 100_000_000, -1, 99_999_999).unwrap().2, -1);
    }

    #[test]
    fn oi_and_accounting_identity() {
        assert_eq!(oi_change(0, 500), (500, 0));
        assert_eq!(oi_change(500, -200), (-500, 200));
        assert_eq!(oi_change(-200, 0), (0, -200));
        // two traders: long 1000 @150, short 1000 @150 -> sum(size*entry)=0
        assert!(accounting_invariant_holds(200, 0, 200, 0, 0));
        assert!(!accounting_invariant_holds(199, 0, 200, 0, 0));
        assert!(accounting_invariant_holds(199, 1, 200, 0, 0));
    }

    #[test]
    fn conservation_vs_solvency_vs_house_health() {
        // Bad debt: conservation holds (bad debt is booked on the asset side) but the
        // protocol is NOT solvent: the vault cannot pay every positive claim.
        assert!(accounting_invariant_holds(190, 10, 200, 0, 0));
        let r = protocol_is_actually_solvent(190, 0, 0, 0, 150_000_000, &[200]).unwrap();
        assert!(!r.solvent);
        assert_eq!(r.claims, 200);

        // Hidden insolvency: an unliquidated account with negative equity. Conservation holds
        // and the vault even covers the positive claims, but the protocol is not solvent.
        // long 1000 @150 with 10 cash, short 1000 @150 with 100 cash; mark 135.
        let long_eq = equity(10_000_000, 1_000, 150_000_000, 135_000_000).unwrap(); // -5
        let short_eq = equity(100_000_000, -1_000, 150_000_000, 135_000_000).unwrap(); // 115
        assert!(accounting_invariant_holds(110_000_000, 0, 110_000_000, 0, 0));
        let r = protocol_is_actually_solvent(110_000_000, 0, 0, 0, 135_000_000, &[long_eq, short_eq]).unwrap();
        assert_eq!((r.insolvent_accounts, r.hidden_shortfall), (1, 5_000_000));
        assert!(!r.solvent);
        // After liquidation + 5 USDC insurance top-up the same book is solvent.
        let r = protocol_is_actually_solvent(115_000_000, 0, 0, 0, 135_000_000, &[0, short_eq]).unwrap();
        assert!(r.solvent, "{r:?}");

        // House: insurance 10 USDC backing a 1 SOL house long @150 at mark 150:
        // IM 10% = 15 > 10 -> unhealthy even though accounting and solvency are fine.
        assert!(!house_margin_healthy(10_000_000, 1_000, 150_000_000, 150_000_000, 1_000, 2_000).unwrap());
        // 50 USDC covers IM 15 + 20% stress 30 = 45
        assert!(house_margin_healthy(50_000_000, 1_000, 150_000_000, 150_000_000, 1_000, 2_000).unwrap());
        // house losing at the mark eats into its equity: long @150 marked at 140 -> -10
        assert!(!house_margin_healthy(50_000_000, 1_000, 150_000_000, 140_000_000, 1_000, 2_000).unwrap());
        assert!(house_margin_healthy(0, 0, 0, 140_000_000, 1_000, 2_000).unwrap());
        // House underwater -> protocol view flags it too.
        let r = protocol_is_actually_solvent(1_000_000_000, 5_000_000, 1_000, 150_000_000, 140_000_000, &[]).unwrap();
        assert_eq!(r.insurance_equity, -5_000_000);
        assert!(!r.solvent);
    }

    /// Tiny deterministic PRNG so the property test needs no extra crates.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn range(&mut self, lo: i64, hi: i64) -> i64 {
            lo + (self.next() % ((hi - lo + 1) as u64)) as i64
        }
    }

    #[test]
    fn property_random_trading_conserves_oi_and_cash() {
        // Randomized long/short trading between N traders and the house at random prices.
        // After every trade: net size == 0, long OI == short OI, cash moved == realized PnL,
        // and the accounting identity holds against a vault that only received deposits.
        for seed in 1..=64u64 {
            let mut rng = Lcg(seed);
            const N: usize = 5;
            let mut size = [0i64; N + 1]; // last slot = house
            let mut entry = [0u64; N + 1];
            let mut cash = [0i64; N + 1];
            let deposits: i64 = 1_000_000_000;
            for c in cash.iter_mut().take(N) {
                *c = deposits;
            }
            let vault: u64 = (deposits as u64) * N as u64;
            let (mut long_oi, mut short_oi) = (0i128, 0i128);
            // Upper bound on value destroyed by adverse rounding so far (in e6*lots units).
            let mut slack: i128 = 0;
            let k = LOTS_PER_BASE as i128;
            for _ in 0..200 {
                let a = rng.range(0, N as i64) as usize;
                let mut b = rng.range(0, N as i64) as usize;
                if a == b {
                    b = (b + 1) % (N + 1);
                }
                let qty = rng.range(10, 5_000);
                let px = rng.range(100_000_000, 200_000_000) as u64;
                for (who, d) in [(a, qty), (b, -qty)] {
                    let (ns, ne, r) = apply_fill(size[who], entry[who], d, px).unwrap();
                    let (dl, ds) = oi_change(size[who], ns);
                    long_oi += dl;
                    short_oi += ds;
                    // floor on realized PnL (< 1 unit) + VWAP entry rounding (< 1 per lot held)
                    slack += k + ns.unsigned_abs() as i128;
                    size[who] = ns;
                    entry[who] = ne;
                    cash[who] += r;
                }
                assert_eq!(size.iter().sum::<i64>(), 0, "seed {seed}: net size");
                assert_eq!(long_oi, short_oi, "seed {seed}: OI");
                let total_cash: i64 = cash[..N].iter().sum();
                let insurance = cash[N]; // house PnL -> insurance (may go negative in this model)
                let sse: i128 = (0..=N).map(|i| size[i] as i128 * entry[i] as i128).sum();
                // Cash + aggregate open PnL (= -sse/LOTS at ANY mark since net size is 0) is
                // conserved; rounding only ever destroys value, never creates it.
                let value = (total_cash as i128 + insurance as i128 - vault as i128) * k - sse;
                assert!(value <= 0, "seed {seed}: value created from nothing {value}");
                assert!(value >= -slack, "seed {seed}: value leak {value} beyond rounding bound {slack}");
                // Identity with house PnL folded into insurance (bad debt absorbs a negative fund).
                let (ins, bad) = if insurance >= 0 { (insurance as u64, 0) } else { (0, insurance.unsigned_abs()) };
                assert!(accounting_invariant_holds(vault, bad, total_cash, ins, sse), "seed {seed}: accounting");
            }
        }
    }

    #[test]
    fn entry_is_print_plus_basis() {
        assert_eq!(tas_entry_price(150_000_000, 25, 10_000).unwrap(), 150_250_000);
        assert_eq!(tas_entry_price(150_000_000, -40, 10_000).unwrap(), 149_600_000);
        assert!(tas_entry_price(100, -1, 10_000).is_err());
    }

    #[test]
    fn one_slot_spike_cannot_move_print() {
        let clean = [150_000_000u64, 150_100_000, 149_900_000, 150_050_000, 149_950_000];
        let base = compute_official_print(&clean, 200, 3).unwrap();
        let mut spiked = clean.to_vec();
        spiked[2] = 300_000_000; // 2x outlier in one slot
        let r = compute_official_print(&spiked, 200, 3).unwrap();
        assert_eq!(r.rejected, 1);
        assert_eq!(r.inliers, 4);
        // print stays within 0.05% of the clean print
        assert!(r.official_print_e6.abs_diff(base.official_print_e6) * 10_000 <= base.official_print_e6 * 5);
        assert_eq!(base.official_print_e6, 150_000_000);
    }

    #[test]
    fn too_few_inliers_fails() {
        let p = [100_000_000u64, 300_000_000, 500_000_000];
        assert!(compute_official_print(&p, 100, 2).is_err());
    }

    #[test]
    fn netting_and_realized_pnl() {
        // long 1000 lots (1 SOL) at 150, add 1000 at 152 -> entry 151
        let (s, e, r) = apply_fill(1_000, 150_000_000, 1_000, 152_000_000).unwrap();
        assert_eq!((s, e, r), (2_000, 151_000_000, 0));
        // sell 500 at 155 -> realize 0.5 * 4 = 2 USD
        let (s, e, r) = apply_fill(s, e, -500, 155_000_000).unwrap();
        assert_eq!((s, e, r), (1_500, 151_000_000, 2_000_000));
        // flip: sell 2000 at 150 -> close 1500 (-1.5 USD), open short 500 at 150
        let (s, e, r) = apply_fill(s, e, -2_000, 150_000_000).unwrap();
        assert_eq!((s, e, r), (-500, 150_000_000, -1_500_000));
    }

    #[test]
    fn requirement_and_equity() {
        assert_eq!(position_requirement(-2_000, 150_000_000, 500).unwrap(), 15_000_000);
        assert_eq!(equity(10_000_000, -2_000, 150_000_000, 155_000_000).unwrap(), 0);
    }
}
