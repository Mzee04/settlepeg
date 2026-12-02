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

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Phase {
    /// Two-sided basis book open; the official print does not exist yet.
    Quoting,
    /// Quoting frozen; observations accumulate inside the declared window.
    Fixing,
    /// Official print published and locked forever.
    Printed,
    /// Every matched fill has been converted into perp positions.
    Converted,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum Side {
    /// Buy basis: long the perp at official_print + basis.
    Bid,
    /// Sell basis: short the perp at official_print + basis.
    Ask,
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
    pub margin_ref_price_e6: u64,
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub liquidation_fee_bps: u16,
    pub fixing_start_ts: i64,
    pub fixing_end_ts: i64,
    pub min_observations: u8,
    pub max_deviation_bps: u16,
    pub oracle_authority: Pubkey,
}

#[account]
#[derive(InitSpace)]
pub struct Market {
    pub authority: Pubkey,
    pub oracle_authority: Pubkey,
    pub market_id: u64,
    pub base_symbol: [u8; 8],
    pub quote_symbol: [u8; 8],
    pub collateral_mint: Pubkey,
    pub collateral_decimals: u8,
    pub vault: Pubkey,
    pub book: Pubkey,
    pub bump: u8,
    pub vault_bump: u8,

    // Contract terms
    pub tick_size_e6: u64,
    pub max_basis_ticks: i64,
    pub margin_ref_price_e6: u64,
    pub initial_margin_bps: u16,
    pub maintenance_margin_bps: u16,
    pub liquidation_fee_bps: u16,

    // Lifecycle
    pub phase: Phase,

    // Fixing config (declared up front, immutable)
    pub fixing_start_ts: i64,
    pub fixing_end_ts: i64,
    pub fixing_started_slot: u64,
    pub min_observations: u8,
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

    // Counters
    pub next_order_id: u64,
    pub next_fill_id: u64,
    pub total_fills: u64,
    pub converted_fills: u64,
    pub open_interest_lots: u64,
    pub bad_debt: u64,
}

impl Market {
    /// Margin reserved per lot before the print exists: priced conservatively at
    /// (reference price + max basis) * initial margin.
    pub fn margin_per_lot(&self) -> Result<u64> {
        crate::math::margin_per_lot(
            self.margin_ref_price_e6,
            self.max_basis_ticks,
            self.tick_size_e6,
            self.initial_margin_bps,
        )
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
    pub converted: bool,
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
    /// Cash balance in collateral atoms, including realized PnL (can go negative before bad-debt handling).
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
