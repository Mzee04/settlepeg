use anchor_lang::prelude::*;

pub const MARKET_SEED: &[u8] = b"market";
pub const BOOK_SEED: &[u8] = b"book";
pub const VAULT_SEED: &[u8] = b"vault";
pub const MARGIN_SEED: &[u8] = b"margin";

/// Quantities are in lots; 1 lot = 1/LOTS_PER_BASE of the base asset (0.001 SOL).
pub const LOTS_PER_BASE: u64 = 1_000;
pub const BPS: u64 = 10_000;
pub const MAX_ORDERS_PER_SIDE: usize = 16;
pub const MAX_FILLS: usize = 32;
pub const MAX_OBSERVATIONS: usize = 32;
/// Anti-dust: smallest TAS order is 10 lots (0.01 SOL).
pub const MIN_ORDER_LOTS: u64 = 10;
/// Largest single TAS order is 1,000,000 lots (1,000 SOL).
pub const MAX_ORDER_LOTS: u64 = 1_000_000;
/// Collateral must be a 6-decimal USD-pegged SPL token (USDC-style).
pub const COLLATERAL_DECIMALS: u8 = 6;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Phase {
    /// Two-sided basis book open; the official print does not exist yet.
    Quoting,
    /// Book frozen; observations accumulate inside the declared window.
    Fixing,
    /// Official print published and locked forever; fills convert in sequence.
    Printed,
    /// Every matched fill has been converted into perp positions.
    Converted,
    /// No valid print could be produced; fills are voided and reserves released.
    Aborted,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum OracleMode {
    /// A designated oracle authority signs observations (deterministic tests/demo).
    Authority,
    /// Permissionless crank reads a fully-verified Pyth PriceUpdateV2 account.
    Pyth,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Side {
    /// Buy basis: long the perp at official_print + basis.
    Bid,
    /// Sell basis: short the perp at official_print + basis.
    Ask,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum FillStatus {
    Pending,
    Converted,
    Voided,
}

pub mod abort_reason {
    pub const NONE: u8 = 0;
    pub const FIXING_NEVER_STARTED: u8 = 1;
    pub const INSUFFICIENT_OBSERVATIONS: u8 = 2;
    pub const INSUFFICIENT_INLIERS: u8 = 3;
    pub const PRINT_OUTSIDE_ENVELOPE: u8 = 4;
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub struct Observation {
    pub slot: u64,
    pub ts: i64,
    pub price_e6: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug)]
pub struct MarketParams {
    pub market_id: u64,
    pub base_symbol: [u8; 8],
    pub quote_symbol: [u8; 8],
    pub tick_size_e6: u64,
    pub max_basis_ticks: i64,
    /// Reference price used to derive the settlement envelope.
    pub margin_ref_price_e6: u64,
    /// Max distance of the official print from the reference price; the envelope's upper
    /// bound is what pre-print margin is reserved against.
    pub max_print_move_bps: u16,
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub liquidation_fee_bps: u16,
    /// Share of the liquidation fee routed to the insurance fund.
    pub insurance_fee_share_bps: u16,
    pub fixing_start_ts: i64,
    pub fixing_end_ts: i64,
    pub min_observations: u8,
    pub min_observation_interval_secs: u32,
    pub max_deviation_bps: u16,
    pub oracle_mode: OracleMode,
    pub oracle_authority: Pubkey,
    pub pyth_feed_id: [u8; 32],
    pub max_oracle_age_secs: u32,
    pub max_conf_bps: u16,
    pub max_mark_age_secs: u32,
    pub max_house_exposure_lots: u64,
    /// Number of equal, predetermined buckets the fixing window is divided into.
    /// At most one observation is accepted per bucket, so observations are spread over the
    /// whole window and can never fill the buffer early. min_observations <= buckets <= 32.
    pub observation_buckets: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Market {
    pub authority: Pubkey,
    pub market_id: u64,
    pub base_symbol: [u8; 8],
    pub quote_symbol: [u8; 8],
    pub collateral_mint: Pubkey,
    pub vault: Pubkey,
    pub book: Pubkey,
    pub bump: u8,
    pub vault_bump: u8,

    // Oracle
    pub oracle_mode: OracleMode,
    pub oracle_authority: Pubkey,
    pub pyth_feed_id: [u8; 32],
    pub max_oracle_age_secs: u32,
    pub max_conf_bps: u16,
    pub last_oracle_publish_time: i64,

    // Contract terms
    pub tick_size_e6: u64,
    pub max_basis_ticks: i64,
    pub margin_ref_price_e6: u64,
    pub max_print_move_bps: u16,
    pub min_settlement_price_e6: u64,
    pub max_settlement_price_e6: u64,
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub liquidation_fee_bps: u16,
    pub insurance_fee_share_bps: u16,

    // Lifecycle
    pub phase: Phase,
    pub abort_reason: u8,

    // Fixing config (declared up front, immutable)
    pub fixing_start_ts: i64,
    pub fixing_end_ts: i64,
    pub fixing_started_slot: u64,
    pub min_observations: u8,
    pub min_observation_interval_secs: u32,
    pub max_deviation_bps: u16,
    #[max_len(MAX_OBSERVATIONS)]
    pub observations: Vec<Observation>,

    // Official print (write-once)
    pub official_print_e6: u64,
    pub print_median_e6: u64,
    pub print_slot: u64,
    pub print_ts: i64,
    pub print_inliers: u8,
    pub print_rejected: u8,
    pub window_hash: [u8; 32],

    // Post-print mark for PnL / liquidation
    pub post_print_mark_e6: u64,
    pub mark_ts: i64,
    pub max_mark_age_secs: u32,

    // Counters
    pub next_order_id: u64,
    pub next_fill_id: u64,
    pub next_fill_to_convert: u64,
    pub total_fills: u64,
    pub converted_fills: u64,
    pub voided_fills: u64,
    pub long_open_interest_lots: u64,
    pub short_open_interest_lots: u64,

    // House backstop (counterparty for reduce-only closes), funded by insurance
    pub house_position_lots: i64,
    pub house_entry_price_e6: u64,
    pub max_house_exposure_lots: u64,

    // Solvency accounting (collateral atoms)
    pub insurance_fund: u64,
    pub bad_debt: u64,
    /// Sum of every margin account's collateral_balance.
    pub total_cash: i64,
    /// Sum over all holders (incl. house) of size_lots * entry_price_e6.
    pub sum_size_entry: i128,
    pub total_deposited: u64,
    pub total_withdrawn: u64,

    // Fixing-window buckets (appended for layout stability)
    pub observation_buckets: u8,
    /// Bit i set = bucket i already holds an observation.
    pub observation_bucket_mask: u32,
}

impl Market {
    /// Margin reserved per lot before the print exists, priced at the worst-case settlement
    /// price (top of the envelope) plus max basis.
    pub fn margin_per_lot(&self) -> Result<u64> {
        crate::math::margin_per_lot(
            self.max_settlement_price_e6,
            self.max_basis_ticks,
            self.tick_size_e6,
            self.initial_margin_bps,
        )
    }

    /// Deterministic bucket index of a timestamp inside [fixing_start, fixing_end).
    pub fn observation_bucket(&self, t: i64) -> Option<u8> {
        crate::math::observation_bucket(self.fixing_start_ts, self.fixing_end_ts, self.observation_buckets, t)
    }

    /// True once an independent oracle mark taken strictly after the fixing window exists.
    /// The historical official print is never treated as a live liquidation mark.
    pub fn has_post_print_mark(&self) -> bool {
        self.post_print_mark_e6 > 0 && self.mark_ts > self.fixing_end_ts
    }

    pub fn current_mark(&self) -> u64 {
        if self.post_print_mark_e6 > 0 {
            self.post_print_mark_e6
        } else {
            self.official_print_e6
        }
    }
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct TasOrder {
    pub order_id: u64,
    pub owner: Pubkey,
    /// Signed basis in ticks relative to the not-yet-published official print.
    pub basis_ticks: i64,
    pub qty: u64,
    pub remaining: u64,
    /// FIFO sequence number (time priority).
    pub seq: u64,
    pub ts: i64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, PartialEq, Eq, Debug, InitSpace)]
pub struct MatchedFill {
    pub fill_id: u64,
    pub long_owner: Pubkey,
    pub short_owner: Pubkey,
    pub qty: u64,
    pub basis_ticks: i64,
    pub maker_order_id: u64,
    pub taker_order_id: u64,
    pub status: FillStatus,
    pub entry_price_e6: u64,
}

#[account]
#[derive(InitSpace)]
pub struct OrderBook {
    pub market: Pubkey,
    pub next_seq: u64,
    #[max_len(MAX_ORDERS_PER_SIDE)]
    pub bids: Vec<TasOrder>,
    #[max_len(MAX_ORDERS_PER_SIDE)]
    pub asks: Vec<TasOrder>,
    #[max_len(MAX_FILLS)]
    pub fills: Vec<MatchedFill>,
}

#[account]
#[derive(InitSpace)]
pub struct MarginAccount {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub bump: u8,
    /// Cash balance in collateral atoms incl. realized PnL (negative only transiently before liquidation).
    pub collateral_balance: i64,
    /// Margin reserved for resting orders and matched-but-unconverted fills.
    pub reserved_margin: u64,
    /// Lots reserved for resting orders and unconverted fills.
    pub reserved_lots: u64,
    /// Signed position in lots (+ long, - short).
    pub open_position_size: i64,
    pub entry_price_e6: u64,
    pub realized_pnl: i64,
}
