use anchor_lang::prelude::*;

use crate::state::{OracleMode, Side};

#[event]
pub struct MarketInitialized {
    pub market: Pubkey,
    pub market_id: u64,
    pub oracle_mode: OracleMode,
    pub fixing_start_ts: i64,
    pub fixing_end_ts: i64,
    pub min_settlement_price_e6: u64,
    pub max_settlement_price_e6: u64,
}

#[event]
pub struct CollateralMoved {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub amount: u64,
    pub deposit: bool,
}

#[event]
pub struct InsuranceFunded {
    pub market: Pubkey,
    pub funder: Pubkey,
    pub amount: u64,
    pub bad_debt_repaid: u64,
    pub insurance_fund: u64,
}

#[event]
pub struct TasOrderPlaced {
    pub market: Pubkey,
    pub order_id: u64,
    pub owner: Pubkey,
    pub side: Side,
    pub basis_ticks: i64,
    pub qty: u64,
    pub rested_qty: u64,
}

#[event]
pub struct TasMatched {
    pub market: Pubkey,
    pub fill_id: u64,
    pub maker_order_id: u64,
    pub taker_order_id: u64,
    pub long_owner: Pubkey,
    pub short_owner: Pubkey,
    pub qty: u64,
    pub basis_ticks: i64,
}

#[event]
pub struct TasOrderCancelled {
    pub market: Pubkey,
    pub order_id: u64,
    pub owner: Pubkey,
    pub released_qty: u64,
}

#[event]
pub struct TasOrderReleased {
    pub market: Pubkey,
    pub order_id: u64,
    pub owner: Pubkey,
    pub released_qty: u64,
    pub cranker: Pubkey,
}

#[event]
pub struct FixingStarted {
    pub market: Pubkey,
    pub slot: u64,
    pub ts: i64,
}

#[event]
pub struct ObservationRecorded {
    pub market: Pubkey,
    pub slot: u64,
    pub ts: i64,
    pub price_e6: u64,
    pub index: u8,
    pub from_pyth: bool,
    pub oracle_publish_time: i64,
}

#[event]
pub struct OfficialPrintPublished {
    pub market: Pubkey,
    pub official_print_e6: u64,
    pub median_e6: u64,
    pub observations: u8,
    pub inliers: u8,
    pub rejected: u8,
    pub print_slot: u64,
    pub window_hash: [u8; 32],
}

#[event]
pub struct FixingAborted {
    pub market: Pubkey,
    pub reason: u8,
    pub observations: u8,
    pub ts: i64,
}

#[event]
pub struct FillConverted {
    pub market: Pubkey,
    pub fill_id: u64,
    pub long_owner: Pubkey,
    pub short_owner: Pubkey,
    pub qty: u64,
    pub basis_ticks: i64,
    pub official_print_e6: u64,
    pub entry_price_e6: u64,
}

#[event]
pub struct UndercollateralizedConversion {
    pub market: Pubkey,
    pub fill_id: u64,
    pub owner: Pubkey,
    pub equity: i64,
    pub maintenance_requirement: u64,
}

#[event]
pub struct FillVoided {
    pub market: Pubkey,
    pub fill_id: u64,
    pub long_owner: Pubkey,
    pub short_owner: Pubkey,
    pub qty: u64,
}

#[event]
pub struct MarkUpdated {
    pub market: Pubkey,
    pub mark_e6: u64,
    pub ts: i64,
    pub from_pyth: bool,
}

#[event]
pub struct PositionClosed {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub closed_lots: i64,
    pub mark_e6: u64,
    pub realized_pnl: i64,
    pub house_position_lots: i64,
}

#[event]
pub struct PositionLiquidated {
    pub market: Pubkey,
    pub owner: Pubkey,
    pub liquidator: Pubkey,
    pub size_lots: i64,
    pub mark_e6: u64,
    pub fee: u64,
    pub insurance_fee: u64,
    pub insurance_used: u64,
    pub bad_debt: u64,
}
