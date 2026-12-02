//! Minimal, dependency-free reader for Pyth Solana Receiver `PriceUpdateV2` accounts.
//!
//! Layout (Anchor/Borsh):
//! `disc[8] | write_authority[32] | verification_level(Partial{u8}=0|Full=1) |
//!  feed_id[32] | price i64 | conf u64 | exponent i32 | publish_time i64 |
//!  prev_publish_time i64 | ema_price i64 | ema_conf u64 | posted_slot u64`
use anchor_lang::prelude::*;

use crate::error::SettlePegError;

/// Pyth Solana Receiver program (same address on mainnet and devnet).
pub const PYTH_RECEIVER_ID: Pubkey = pubkey!("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
/// sha256("account:PriceUpdateV2")[..8]
pub const PRICE_UPDATE_V2_DISC: [u8; 8] = [34, 241, 35, 99, 157, 126, 244, 205];
/// Largest tolerated clock skew between a Pyth publish time and the cluster clock.
/// Anything published further in the future is rejected instead of being treated as age 0.
pub const MAX_FUTURE_DRIFT_SECS: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PythPrice {
    pub price_e6: u64,
    pub conf_e6: u64,
    pub publish_time: i64,
}

fn rd<const N: usize>(d: &[u8], o: &mut usize) -> Result<[u8; N]> {
    let end = o.checked_add(N).ok_or(SettlePegError::InvalidOracleAccount)?;
    let s = d.get(*o..end).ok_or(SettlePegError::InvalidOracleAccount)?;
    *o = end;
    let mut a = [0u8; N];
    a.copy_from_slice(s);
    Ok(a)
}

/// Scale `v * 10^expo` into 1e6 fixed point, flooring.
fn to_e6(v: u64, expo: i32) -> Result<u64> {
    let shift = 6i32.checked_add(expo).ok_or(SettlePegError::MathOverflow)?;
    let v = v as u128;
    let out = if shift >= 0 {
        let m = 10u128.checked_pow(shift as u32).ok_or(SettlePegError::MathOverflow)?;
        v.checked_mul(m).ok_or(SettlePegError::MathOverflow)?
    } else {
        let d = 10u128.checked_pow(shift.unsigned_abs()).ok_or(SettlePegError::MathOverflow)?;
        v / d
    };
    u64::try_from(out).map_err(|_| error!(SettlePegError::MathOverflow))
}

/// Parse and validate a PriceUpdateV2 account's data (owner checked by caller).
pub fn parse_price_update(
    data: &[u8],
    expected_feed_id: &[u8; 32],
    now: i64,
    max_age_secs: u32,
    max_conf_bps: u16,
) -> Result<PythPrice> {
    let mut o = 0usize;
    let disc: [u8; 8] = rd(data, &mut o)?;
    require!(disc == PRICE_UPDATE_V2_DISC, SettlePegError::InvalidOracleAccount);
    let _write_authority: [u8; 32] = rd(data, &mut o)?;
    let [level]: [u8; 1] = rd(data, &mut o)?;
    match level {
        0 => return err!(SettlePegError::OracleNotFullyVerified),
        1 => {}
        _ => return err!(SettlePegError::InvalidOracleAccount),
    }
    let feed: [u8; 32] = rd(data, &mut o)?;
    require!(&feed == expected_feed_id, SettlePegError::OracleFeedMismatch);
    let price = i64::from_le_bytes(rd(data, &mut o)?);
    let conf = u64::from_le_bytes(rd(data, &mut o)?);
    let expo = i32::from_le_bytes(rd(data, &mut o)?);
    let publish_time = i64::from_le_bytes(rd(data, &mut o)?);
    require!(price > 0, SettlePegError::InvalidPrice);
    require!(publish_time > 0, SettlePegError::InvalidOracleAccount);
    require!(
        publish_time <= now.saturating_add(MAX_FUTURE_DRIFT_SECS),
        SettlePegError::OracleFromFuture
    );
    // Within the drift tolerance a slightly-ahead publish time counts as age 0.
    let age = now.saturating_sub(publish_time).max(0);
    require!(age <= max_age_secs as i64, SettlePegError::StaleOracle);
    let p = price as u64;
    require!(
        (conf as u128) * 10_000 <= (max_conf_bps as u128) * (p as u128),
        SettlePegError::OracleConfidenceTooWide
    );
    let price_e6 = to_e6(p, expo)?;
    require!(price_e6 > 0, SettlePegError::InvalidPrice);
    Ok(PythPrice { price_e6, conf_e6: to_e6(conf, expo)?, publish_time })
}

/// Validate owner + data of a Pyth price account.
pub fn read_price(
    acct: &AccountInfo,
    expected_feed_id: &[u8; 32],
    now: i64,
    max_age_secs: u32,
    max_conf_bps: u16,
) -> Result<PythPrice> {
    require_keys_eq!(*acct.owner, PYTH_RECEIVER_ID, SettlePegError::InvalidOracleOwner);
    let data = acct.try_borrow_data()?;
    parse_price_update(&data, expected_feed_id, now, max_age_secs, max_conf_bps)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const SOL_FEED: [u8; 32] = [
        0xef, 0x0d, 0x8b, 0x6f, 0xda, 0x2c, 0xeb, 0xa4, 0x1d, 0xa1, 0x5d, 0x40, 0x95, 0xd1, 0xda, 0x39, 0x2a, 0x0d,
        0x2f, 0x8e, 0xd0, 0xc6, 0xc7, 0xbc, 0x0f, 0x4c, 0xfa, 0xc8, 0xc2, 0x80, 0xb5, 0x6d,
    ];

    pub fn build(level: Option<u8>, feed: [u8; 32], price: i64, conf: u64, expo: i32, publish_time: i64) -> Vec<u8> {
        let mut d = PRICE_UPDATE_V2_DISC.to_vec();
        d.extend_from_slice(&[7u8; 32]);
        match level {
            None => d.push(1),
            Some(n) => {
                d.push(0);
                d.push(n);
            }
        }
        d.extend_from_slice(&feed);
        d.extend_from_slice(&price.to_le_bytes());
        d.extend_from_slice(&conf.to_le_bytes());
        d.extend_from_slice(&expo.to_le_bytes());
        d.extend_from_slice(&publish_time.to_le_bytes());
        d.extend_from_slice(&(publish_time - 1).to_le_bytes());
        d.extend_from_slice(&price.to_le_bytes());
        d.extend_from_slice(&conf.to_le_bytes());
        d.extend_from_slice(&1u64.to_le_bytes());
        d
    }

    #[test]
    fn parses_live_shaped_update() {
        // Shape of the live devnet SOL/USD update: price 72.34591001, conf 0.03366312, expo -8
        let d = build(None, SOL_FEED, 7_234_591_001, 3_366_312, -8, 1_000);
        let p = parse_price_update(&d, &SOL_FEED, 1_010, 60, 100).unwrap();
        assert_eq!(p.price_e6, 72_345_910);
        assert_eq!(p.conf_e6, 33_663);
    }

    #[test]
    fn rejects_stale() {
        let d = build(None, SOL_FEED, 7_234_591_001, 3_366_312, -8, 1_000);
        assert!(parse_price_update(&d, &SOL_FEED, 1_061, 60, 100).is_err());
    }

    #[test]
    fn rejects_wide_confidence() {
        // conf = 2% of price, limit 1%
        let d = build(None, SOL_FEED, 10_000_000_000, 200_000_000, -8, 1_000);
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_err());
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 300).is_ok());
    }

    #[test]
    fn rejects_wrong_feed_partial_and_bad_disc() {
        let other = [1u8; 32];
        let d = build(None, other, 7_234_591_001, 1, -8, 1_000);
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_err());
        let partial = build(Some(3), SOL_FEED, 7_234_591_001, 1, -8, 1_000);
        assert!(parse_price_update(&partial, &SOL_FEED, 1_000, 60, 100).is_err());
        let mut bad = build(None, SOL_FEED, 7_234_591_001, 1, -8, 1_000);
        bad[0] ^= 0xff;
        assert!(parse_price_update(&bad, &SOL_FEED, 1_000, 60, 100).is_err());
        assert!(parse_price_update(&bad[..40], &SOL_FEED, 1_000, 60, 100).is_err());
    }

    #[test]
    fn rejects_future_dated_beyond_drift() {
        let d = build(None, SOL_FEED, 7_234_591_001, 3_366_312, -8, 1_000 + MAX_FUTURE_DRIFT_SECS);
        // exactly at the tolerance: accepted, age clamps to 0
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_ok());
        let d = build(None, SOL_FEED, 7_234_591_001, 3_366_312, -8, 1_000 + MAX_FUTURE_DRIFT_SECS + 1);
        let e = parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).unwrap_err();
        assert_eq!(e, error!(SettlePegError::OracleFromFuture));
        // far-future (e.g. year 2100) must never look "fresh"
        let d = build(None, SOL_FEED, 7_234_591_001, 3_366_312, -8, 4_102_444_800);
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_err());
    }

    #[test]
    fn rejects_non_positive_price() {
        let d = build(None, SOL_FEED, 0, 0, -8, 1_000);
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_err());
        let d = build(None, SOL_FEED, -5, 0, -8, 1_000);
        assert!(parse_price_update(&d, &SOL_FEED, 1_000, 60, 100).is_err());
    }
}
