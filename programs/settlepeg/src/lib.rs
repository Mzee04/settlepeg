//! SettlePeg: a fully onchain Trade-at-Settlement (TAS) book for Solana perps.
//!
//! Traders quote a two-sided book in signed *basis ticks* around an official print
//! that does not exist yet. Matching is price-time priority, onchain. After a declared
//! fixing window, a manipulation-resistant official print is published once and locked;
//! every fill then converts into isolated-margin perp positions at
//! `official_print + basis_ticks * tick_size`.
pub mod error;
pub mod events;
pub mod instructions;
pub mod math;
pub mod state;

use anchor_lang::prelude::*;

pub use instructions::*;
pub use state::*;

declare_id!("DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP");

#[program]
pub mod settlepeg {
    use super::*;

    pub fn initialize_market(ctx: Context<InitializeMarket>, params: MarketParams) -> Result<()> {
        instructions::handle_initialize_market(ctx, params)
    }

    pub fn open_margin_account(ctx: Context<OpenMarginAccount>) -> Result<()> {
        instructions::handle_open_margin_account(ctx)
    }

    pub fn deposit_collateral(ctx: Context<MoveCollateral>, amount: u64) -> Result<()> {
        instructions::handle_deposit(ctx, amount)
    }

    pub fn withdraw_collateral(ctx: Context<MoveCollateral>, amount: u64) -> Result<()> {
        instructions::handle_withdraw(ctx, amount)
    }

    pub fn place_tas_order(ctx: Context<PlaceTasOrder>, side: Side, basis_ticks: i64, qty: u64) -> Result<()> {
        instructions::handle_place_tas_order(ctx, side, basis_ticks, qty)
    }

    pub fn cancel_tas_order(ctx: Context<CancelTasOrder>, order_id: u64) -> Result<()> {
        instructions::handle_cancel_tas_order(ctx, order_id)
    }

    pub fn start_fixing(ctx: Context<StartFixing>) -> Result<()> {
        instructions::handle_start_fixing(ctx)
    }

    pub fn record_observation(ctx: Context<RecordObservation>, price_e6: u64) -> Result<()> {
        instructions::handle_record_observation(ctx, price_e6)
    }

    pub fn publish_official_print(ctx: Context<PublishOfficialPrint>) -> Result<()> {
        instructions::handle_publish_official_print(ctx)
    }

    pub fn convert_fill(ctx: Context<ConvertFill>, fill_id: u64) -> Result<()> {
        instructions::handle_convert_fill(ctx, fill_id)
    }

    pub fn update_post_print_mark(ctx: Context<UpdateMark>, mark_e6: u64) -> Result<()> {
        instructions::handle_update_post_print_mark(ctx, mark_e6)
    }

    pub fn liquidate_position(ctx: Context<LiquidatePosition>) -> Result<()> {
        instructions::handle_liquidate_position(ctx)
    }
}
