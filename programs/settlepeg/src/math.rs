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
/// ceil((worst_settlement + |max_basis| * tick) * im_bps / (BPS * LOTS_PER_BASE))
pub fn margin_per_lot(worst_settlement_e6: u64, max_basis_ticks: i64, tick_size_e6: u64, im_bps: u16) -> Result<u64> {
    let worst = (worst_settlement_e6 as u128)
        .checked_add((max_basis_ticks.unsigned_abs() as u128).checked_mul(tick_size_e6 as u128).ok_or_else(ovf)?)
        .ok_or_else(ovf)?;
    let num = worst.checked_mul(im_bps as u128).ok_or_else(ovf)?;
    let den = (BPS as u128) * (LOTS_PER_BASE as u128);
    to_u64(num.div_ceil(den))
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

/// Solvency identity with conservative rounding:
/// (vault + bad_debt) * LOTS >= (total_cash + insurance) * LOTS - sum(size * entry)
/// (since sum(size) == 0, total unrealized PnL at any mark is -sum(size*entry)/LOTS).
pub fn is_solvent(vault: u64, bad_debt: u64, total_cash: i64, insurance: u64, sum_size_entry: i128) -> bool {
    let k = LOTS_PER_BASE as i128;
    let lhs = (vault as i128 + bad_debt as i128) * k;
    let rhs = (total_cash as i128 + insurance as i128) * k - sum_size_entry;
    lhs >= rhs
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
        // worst settlement 150 USD, max basis 500 ticks * 0.01 = 5 USD, IM 10% -> 0.0155 per lot
        assert_eq!(margin_per_lot(150_000_000, 500, 10_000, 1_000).unwrap(), 15_500);
    }

    #[test]
    fn envelope_and_reserve_cover_extreme_print() {
        let (lo, hi) = settlement_envelope(150_000_000, 2_000).unwrap();
        assert_eq!((lo, hi), (120_000_000, 180_000_000));
        // Reserve is priced at the top of the envelope, so a print at the cap still has IM.
        let per_lot = margin_per_lot(hi, 500, 10_000, 1_000).unwrap();
        let need_at_cap = position_requirement(1_000, hi + 5_000_000, 1_000).unwrap();
        assert!(per_lot * 1_000 >= need_at_cap);
        assert!(settlement_envelope(1, 10_000).is_err());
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
    fn oi_and_solvency_identity() {
        assert_eq!(oi_change(0, 500), (500, 0));
        assert_eq!(oi_change(500, -200), (-500, 200));
        assert_eq!(oi_change(-200, 0), (0, -200));
        // two traders: long 1000 @150, short 1000 @150 -> sum(size*entry)=0
        assert!(is_solvent(200, 0, 200, 0, 0));
        assert!(!is_solvent(199, 0, 200, 0, 0));
        assert!(is_solvent(199, 1, 200, 0, 0));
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
