use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, TransferChecked};
use solana_sha256_hasher::hashv;

use crate::error::SettlePegError;
use crate::events::*;
use crate::math;
use crate::pyth;
use crate::state::*;

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

#[derive(Accounts)]
#[instruction(params: MarketParams)]
pub struct InitializeMarket<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        init,
        payer = authority,
        space = 8 + Market::INIT_SPACE,
        seeds = [MARKET_SEED, params.market_id.to_le_bytes().as_ref()],
        bump
    )]
    pub market: Box<Account<'info, Market>>,
    #[account(
        init,
        payer = authority,
        space = 8 + OrderBook::INIT_SPACE,
        seeds = [BOOK_SEED, market.key().as_ref()],
        bump
    )]
    pub book: Box<Account<'info, OrderBook>>,
    pub collateral_mint: Box<Account<'info, Mint>>,
    #[account(
        init,
        payer = authority,
        token::mint = collateral_mint,
        token::authority = market,
        seeds = [VAULT_SEED, market.key().as_ref()],
        bump
    )]
    pub vault: Box<Account<'info, TokenAccount>>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct OpenMarginAccount<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    pub market: Box<Account<'info, Market>>,
    #[account(
        init,
        payer = owner,
        space = 8 + MarginAccount::INIT_SPACE,
        seeds = [MARGIN_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump
    )]
    pub margin_account: Account<'info, MarginAccount>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct MoveCollateral<'info> {
    pub owner: Signer<'info>,
    #[account(mut, has_one = vault, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        mut,
        seeds = [MARGIN_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump = margin_account.bump,
        has_one = owner,
        has_one = market
    )]
    pub margin_account: Account<'info, MarginAccount>,
    pub collateral_mint: Box<Account<'info, Mint>>,
    #[account(mut)]
    pub vault: Box<Account<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint)]
    pub user_token: Box<Account<'info, TokenAccount>>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct FundInsurance<'info> {
    pub funder: Signer<'info>,
    #[account(mut, has_one = vault, has_one = collateral_mint)]
    pub market: Box<Account<'info, Market>>,
    pub collateral_mint: Box<Account<'info, Mint>>,
    #[account(mut)]
    pub vault: Box<Account<'info, TokenAccount>>,
    #[account(mut, token::mint = collateral_mint)]
    pub funder_token: Box<Account<'info, TokenAccount>>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct PlaceTasOrder<'info> {
    pub owner: Signer<'info>,
    #[account(mut, has_one = book)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut)]
    pub book: Box<Account<'info, OrderBook>>,
    #[account(
        mut,
        seeds = [MARGIN_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump = margin_account.bump,
        has_one = owner,
        has_one = market
    )]
    pub margin_account: Account<'info, MarginAccount>,
}

#[derive(Accounts)]
pub struct CancelTasOrder<'info> {
    pub owner: Signer<'info>,
    #[account(has_one = book)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut)]
    pub book: Box<Account<'info, OrderBook>>,
    #[account(
        mut,
        seeds = [MARGIN_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump = margin_account.bump,
        has_one = owner,
        has_one = market
    )]
    pub margin_account: Account<'info, MarginAccount>,
}

#[derive(Accounts)]
pub struct ReleaseOrder<'info> {
    /// Permissionless crank: returns a dead order's reserve to its owner.
    pub cranker: Signer<'info>,
    #[account(has_one = book)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut)]
    pub book: Box<Account<'info, OrderBook>>,
    #[account(mut, has_one = market)]
    pub margin_account: Account<'info, MarginAccount>,
}

#[derive(Accounts)]
pub struct StartFixing<'info> {
    /// Permissionless crank once the declared fixing start time has passed.
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct RecordObservation<'info> {
    pub oracle_authority: Signer<'info>,
    #[account(mut, has_one = oracle_authority @ SettlePegError::Unauthorized)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct RecordPythObservation<'info> {
    /// Permissionless crank: the price comes from a verified Pyth account, not the signer.
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    /// CHECK: owner (Pyth receiver), discriminator, full verification, feed id, age and
    /// confidence are all validated in `pyth::read_price`.
    pub price_update: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct PublishOfficialPrint<'info> {
    /// Permissionless: the print is a deterministic function of the onchain window.
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct AbortFixing<'info> {
    /// Permissionless: only succeeds when no valid print can exist.
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct ConvertFill<'info> {
    /// Permissionless crank.
    pub cranker: Signer<'info>,
    #[account(mut, has_one = book, has_one = vault)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut)]
    pub book: Box<Account<'info, OrderBook>>,
    #[account(mut, has_one = market)]
    pub long_account: Account<'info, MarginAccount>,
    #[account(mut, has_one = market)]
    pub short_account: Account<'info, MarginAccount>,
    pub vault: Box<Account<'info, TokenAccount>>,
}

#[derive(Accounts)]
pub struct VoidFill<'info> {
    /// Permissionless crank after an abort.
    pub cranker: Signer<'info>,
    #[account(mut, has_one = book)]
    pub market: Box<Account<'info, Market>>,
    #[account(mut)]
    pub book: Box<Account<'info, OrderBook>>,
    #[account(mut, has_one = market)]
    pub long_account: Account<'info, MarginAccount>,
    #[account(mut, has_one = market)]
    pub short_account: Account<'info, MarginAccount>,
}

#[derive(Accounts)]
pub struct UpdateMark<'info> {
    pub oracle_authority: Signer<'info>,
    #[account(mut, has_one = oracle_authority @ SettlePegError::Unauthorized)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct UpdateMarkFromPyth<'info> {
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
    /// CHECK: validated in `pyth::read_price`.
    pub price_update: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct ClosePosition<'info> {
    pub owner: Signer<'info>,
    #[account(mut, has_one = vault)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        mut,
        seeds = [MARGIN_SEED, market.key().as_ref(), owner.key().as_ref()],
        bump = margin_account.bump,
        has_one = owner,
        has_one = market
    )]
    pub margin_account: Account<'info, MarginAccount>,
    pub vault: Box<Account<'info, TokenAccount>>,
}

#[derive(Accounts)]
pub struct LiquidatePosition<'info> {
    pub liquidator: Signer<'info>,
    #[account(mut, has_one = vault)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        mut,
        seeds = [MARGIN_SEED, market.key().as_ref(), liquidator.key().as_ref()],
        bump = liquidator_account.bump,
        constraint = liquidator_account.owner == liquidator.key() @ SettlePegError::Unauthorized,
        has_one = market
    )]
    pub liquidator_account: Account<'info, MarginAccount>,
    #[account(mut, has_one = market)]
    pub target_account: Account<'info, MarginAccount>,
    pub vault: Box<Account<'info, TokenAccount>>,
}

// ---------------------------------------------------------------------------
// Checked-arithmetic helpers
// ---------------------------------------------------------------------------

fn ovf() -> Error {
    error!(SettlePegError::MathOverflow)
}
fn i64_of(v: u64) -> Result<i64> {
    i64::try_from(v).map_err(|_| ovf())
}
fn add_i64(a: i64, b: i64) -> Result<i64> {
    a.checked_add(b).ok_or_else(ovf)
}
fn add_u64(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or_else(ovf)
}
fn sub_u64(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or_else(ovf)
}
fn apply_delta_u64(v: u64, d: i128) -> Result<u64> {
    u64::try_from((v as i128).checked_add(d).ok_or_else(ovf)?).map_err(|_| ovf())
}

fn now() -> Result<(i64, u64)> {
    let c = Clock::get()?;
    Ok((c.unix_timestamp, c.slot))
}

/// Equity minus everything that must stay locked (position IM at mark + order/fill reserves).
fn free_margin(market: &Market, acct: &MarginAccount) -> Result<i64> {
    let mark = market.current_mark();
    let eq = math::equity(acct.collateral_balance, acct.open_position_size, acct.entry_price_e6, mark)?;
    let im = math::position_requirement(acct.open_position_size, mark, market.initial_margin_bps)?;
    let locked = (im as i128).checked_add(acct.reserved_margin as i128).ok_or_else(ovf)?;
    i64::try_from((eq as i128).checked_sub(locked).ok_or_else(ovf)?).map_err(|_| ovf())
}

/// Mark-dependent actions (liquidation, house close, withdraw with an open position) need an
/// independent oracle mark taken strictly AFTER the fixing window. The official print is a
/// historical settlement price and is never accepted as a live liquidation mark.
fn require_fresh_mark(m: &Market, ts: i64) -> Result<()> {
    require!(m.has_post_print_mark(), SettlePegError::PostPrintMarkRequired);
    let age = ts.checked_sub(m.mark_ts).ok_or_else(ovf)?;
    require!(age <= m.max_mark_age_secs as i64, SettlePegError::StaleMark);
    Ok(())
}

/// Move a holder's position by `delta` lots at `price`, maintaining OI and sum(size*entry).
fn move_position(m: &mut Market, size: &mut i64, entry: &mut u64, delta: i64, price: u64) -> Result<i64> {
    let (ns, ne, realized) = math::apply_fill(*size, *entry, delta, price)?;
    let (dl, ds) = math::oi_change(*size, ns);
    m.long_open_interest_lots = apply_delta_u64(m.long_open_interest_lots, dl)?;
    m.short_open_interest_lots = apply_delta_u64(m.short_open_interest_lots, ds)?;
    let old_se = (*size as i128).checked_mul(*entry as i128).ok_or_else(ovf)?;
    let new_se = (ns as i128).checked_mul(ne as i128).ok_or_else(ovf)?;
    m.sum_size_entry = m
        .sum_size_entry
        .checked_sub(old_se)
        .and_then(|v| v.checked_add(new_se))
        .ok_or_else(ovf)?;
    *size = ns;
    *entry = ne;
    Ok(realized)
}

fn credit_cash(m: &mut Market, acct: &mut MarginAccount, delta: i64) -> Result<()> {
    acct.collateral_balance = add_i64(acct.collateral_balance, delta)?;
    m.total_cash = add_i64(m.total_cash, delta)?;
    Ok(())
}

fn trade_account(m: &mut Market, acct: &mut MarginAccount, delta: i64, price: u64) -> Result<i64> {
    let mut s = acct.open_position_size;
    let mut e = acct.entry_price_e6;
    let r = move_position(m, &mut s, &mut e, delta, price)?;
    acct.open_position_size = s;
    acct.entry_price_e6 = e;
    acct.realized_pnl = add_i64(acct.realized_pnl, r)?;
    credit_cash(m, acct, r)?;
    Ok(r)
}

/// Insurance absorbs a signed P&L; any loss beyond the fund becomes bad debt.
/// Returns (insurance_used, new_bad_debt).
fn apply_insurance(m: &mut Market, pnl: i64) -> Result<(u64, u64)> {
    if pnl >= 0 {
        m.insurance_fund = add_u64(m.insurance_fund, pnl as u64)?;
        return Ok((0, 0));
    }
    let loss = pnl.unsigned_abs();
    let used = loss.min(m.insurance_fund);
    m.insurance_fund = sub_u64(m.insurance_fund, used)?;
    let debt = sub_u64(loss, used)?;
    m.bad_debt = add_u64(m.bad_debt, debt)?;
    Ok((used, debt))
}

fn trade_house(m: &mut Market, delta: i64, price: u64) -> Result<i64> {
    let mut s = m.house_position_lots;
    let mut e = m.house_entry_price_e6;
    let r = move_position(m, &mut s, &mut e, delta, price)?;
    m.house_position_lots = s;
    m.house_entry_price_e6 = e;
    apply_insurance(m, r)?;
    Ok(r)
}

/// Global ACCOUNTING invariants checked after every collateral or position change.
/// This is conservation of recorded balances, not economic solvency: see
/// `math::protocol_is_actually_solvent` (off-chain view) and `math::house_margin_healthy`.
fn assert_invariants(m: &Market, vault_amount: u64) -> Result<()> {
    require!(
        m.long_open_interest_lots == m.short_open_interest_lots,
        SettlePegError::AccountingInvariantViolation
    );
    require!(
        math::accounting_invariant_holds(vault_amount, m.bad_debt, m.total_cash, m.insurance_fund, m.sum_size_entry),
        SettlePegError::AccountingInvariantViolation
    );
    Ok(())
}

fn release_reserve(acct: &mut MarginAccount, lots: u64, margin_per_lot: u64) -> Result<()> {
    let release = lots.checked_mul(margin_per_lot).ok_or_else(ovf)?;
    acct.reserved_margin = sub_u64(acct.reserved_margin, release)?;
    acct.reserved_lots = sub_u64(acct.reserved_lots, lots)?;
    Ok(())
}

fn remove_order(book: &mut OrderBook, order_id: u64) -> Result<TasOrder> {
    if let Some(i) = book.bids.iter().position(|o| o.order_id == order_id) {
        Ok(book.bids.remove(i))
    } else if let Some(i) = book.asks.iter().position(|o| o.order_id == order_id) {
        Ok(book.asks.remove(i))
    } else {
        err!(SettlePegError::OrderNotFound)
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub fn handle_initialize_market(ctx: Context<InitializeMarket>, p: MarketParams) -> Result<()> {
    let (ts, _) = now()?;
    require!(
        ctx.accounts.collateral_mint.decimals == COLLATERAL_DECIMALS,
        SettlePegError::UnsupportedCollateralDecimals
    );
    require!(p.tick_size_e6 > 0 && p.max_basis_ticks > 0, SettlePegError::InvalidConfig);
    require!(p.margin_ref_price_e6 > 0, SettlePegError::InvalidConfig);
    require!(p.max_print_move_bps > 0 && (p.max_print_move_bps as u64) < BPS, SettlePegError::InvalidConfig);
    require!(
        p.maintenance_margin_bps > 0
            && p.initial_margin_bps > p.maintenance_margin_bps
            && (p.initial_margin_bps as u64) <= BPS,
        SettlePegError::InvalidConfig
    );
    require!(p.liquidation_fee_bps < p.maintenance_margin_bps, SettlePegError::InvalidConfig);
    require!((p.insurance_fee_share_bps as u64) <= BPS, SettlePegError::InvalidConfig);
    require!(p.fixing_start_ts > ts, SettlePegError::FixingWindowInPast);
    require!(p.fixing_end_ts > p.fixing_start_ts, SettlePegError::InvalidConfig);
    require!(
        p.min_observations >= 3 && (p.min_observations as usize) <= MAX_OBSERVATIONS,
        SettlePegError::InvalidConfig
    );
    let needed_span = (p.min_observations as i64 - 1)
        .checked_mul(p.min_observation_interval_secs as i64)
        .ok_or_else(ovf)?;
    require!(needed_span < p.fixing_end_ts - p.fixing_start_ts, SettlePegError::InvalidConfig);
    // Predetermined buckets: enough of them to reach min_observations, at most one per second
    // of window, and never more than the observation buffer.
    require!(
        p.observation_buckets >= p.min_observations
            && (p.observation_buckets as usize) <= MAX_OBSERVATIONS
            && (p.observation_buckets as i64) <= p.fixing_end_ts - p.fixing_start_ts,
        SettlePegError::InvalidConfig
    );
    require!(p.max_deviation_bps > 0 && (p.max_deviation_bps as u64) < BPS, SettlePegError::InvalidConfig);
    require!(p.max_mark_age_secs > 0, SettlePegError::InvalidConfig);
    match p.oracle_mode {
        OracleMode::Authority => {
            require!(p.oracle_authority != Pubkey::default(), SettlePegError::InvalidConfig)
        }
        OracleMode::Pyth => {
            require!(p.pyth_feed_id != [0u8; 32], SettlePegError::InvalidConfig);
            require!(p.max_oracle_age_secs > 0, SettlePegError::InvalidConfig);
            require!(p.max_conf_bps > 0 && (p.max_conf_bps as u64) <= BPS, SettlePegError::InvalidConfig);
        }
    }
    let (lo, hi) = math::settlement_envelope(p.margin_ref_price_e6, p.max_print_move_bps)?;
    let max_basis_px = (p.max_basis_ticks as u128).checked_mul(p.tick_size_e6 as u128).ok_or_else(ovf)?;
    // Every possible entry (print + basis) must stay strictly positive.
    require!(max_basis_px < lo as u128, SettlePegError::InvalidConfig);

    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    m.authority = ctx.accounts.authority.key();
    m.market_id = p.market_id;
    m.base_symbol = p.base_symbol;
    m.quote_symbol = p.quote_symbol;
    m.collateral_mint = ctx.accounts.collateral_mint.key();
    m.vault = ctx.accounts.vault.key();
    m.book = ctx.accounts.book.key();
    m.bump = ctx.bumps.market;
    m.vault_bump = ctx.bumps.vault;
    m.oracle_mode = p.oracle_mode;
    m.oracle_authority = p.oracle_authority;
    m.pyth_feed_id = p.pyth_feed_id;
    m.max_oracle_age_secs = p.max_oracle_age_secs;
    m.max_conf_bps = p.max_conf_bps;
    m.tick_size_e6 = p.tick_size_e6;
    m.max_basis_ticks = p.max_basis_ticks;
    m.margin_ref_price_e6 = p.margin_ref_price_e6;
    m.max_print_move_bps = p.max_print_move_bps;
    m.min_settlement_price_e6 = lo;
    m.max_settlement_price_e6 = hi;
    m.initial_margin_bps = p.initial_margin_bps;
    m.maintenance_margin_bps = p.maintenance_margin_bps;
    m.liquidation_fee_bps = p.liquidation_fee_bps;
    m.insurance_fee_share_bps = p.insurance_fee_share_bps;
    m.phase = Phase::Quoting;
    m.abort_reason = abort_reason::NONE;
    m.fixing_start_ts = p.fixing_start_ts;
    m.fixing_end_ts = p.fixing_end_ts;
    m.min_observations = p.min_observations;
    m.min_observation_interval_secs = p.min_observation_interval_secs;
    m.max_deviation_bps = p.max_deviation_bps;
    m.observations = Vec::new();
    m.max_mark_age_secs = p.max_mark_age_secs;
    m.max_house_exposure_lots = p.max_house_exposure_lots;
    m.observation_buckets = p.observation_buckets;
    m.observation_bucket_mask = 0;
    m.next_order_id = 1;
    m.next_fill_id = 1;
    m.next_fill_to_convert = 1;
    require!(m.margin_per_lot()? > 0, SettlePegError::InvalidConfig);

    let b = &mut ctx.accounts.book;
    b.market = market_key;
    b.next_seq = 1;
    b.bids = Vec::new();
    b.asks = Vec::new();
    b.fills = Vec::new();

    emit!(MarketInitialized {
        market: market_key,
        market_id: p.market_id,
        oracle_mode: p.oracle_mode,
        fixing_start_ts: p.fixing_start_ts,
        fixing_end_ts: p.fixing_end_ts,
        min_settlement_price_e6: lo,
        max_settlement_price_e6: hi,
    });
    Ok(())
}

pub fn handle_open_margin_account(ctx: Context<OpenMarginAccount>) -> Result<()> {
    let a = &mut ctx.accounts.margin_account;
    a.market = ctx.accounts.market.key();
    a.owner = ctx.accounts.owner.key();
    a.bump = ctx.bumps.margin_account;
    Ok(())
}

pub fn handle_deposit(ctx: Context<MoveCollateral>, amount: u64) -> Result<()> {
    require!(amount > 0, SettlePegError::ZeroQuantity);
    let amt = i64_of(amount)?;
    token::transfer_checked(
        CpiContext::new(
            ctx.accounts.token_program.key(),
            TransferChecked {
                from: ctx.accounts.user_token.to_account_info(),
                mint: ctx.accounts.collateral_mint.to_account_info(),
                to: ctx.accounts.vault.to_account_info(),
                authority: ctx.accounts.owner.to_account_info(),
            },
        ),
        amount,
        ctx.accounts.collateral_mint.decimals,
    )?;
    let m = &mut ctx.accounts.market;
    let a = &mut ctx.accounts.margin_account;
    credit_cash(m, a, amt)?;
    m.total_deposited = add_u64(m.total_deposited, amount)?;
    ctx.accounts.vault.reload()?;
    assert_invariants(&ctx.accounts.market, ctx.accounts.vault.amount)?;
    emit!(CollateralMoved { market: ctx.accounts.market.key(), owner: a.owner, amount, deposit: true });
    Ok(())
}

pub fn handle_withdraw(ctx: Context<MoveCollateral>, amount: u64) -> Result<()> {
    require!(amount > 0, SettlePegError::ZeroQuantity);
    let (ts, _) = now()?;
    let amt = i64_of(amount)?;
    {
        let m = &ctx.accounts.market;
        // Printed: conversions in flight, positions incomplete -> no withdrawals.
        require!(m.phase != Phase::Printed, SettlePegError::WrongPhase);
        require!(m.bad_debt == 0, SettlePegError::BadDebtOutstanding);
        let a = &ctx.accounts.margin_account;
        if a.open_position_size != 0 {
            require_fresh_mark(m, ts)?;
        }
        require!(a.collateral_balance >= amt, SettlePegError::InsufficientMargin);
        require!(free_margin(m, a)? >= amt, SettlePegError::InsufficientMargin);
    }
    let market_id = ctx.accounts.market.market_id.to_le_bytes();
    let bump = [ctx.accounts.market.bump];
    let seeds: &[&[u8]] = &[MARKET_SEED, market_id.as_ref(), bump.as_ref()];
    token::transfer_checked(
        CpiContext::new_with_signer(
            ctx.accounts.token_program.key(),
            TransferChecked {
                from: ctx.accounts.vault.to_account_info(),
                mint: ctx.accounts.collateral_mint.to_account_info(),
                to: ctx.accounts.user_token.to_account_info(),
                authority: ctx.accounts.market.to_account_info(),
            },
            &[seeds],
        ),
        amount,
        ctx.accounts.collateral_mint.decimals,
    )?;
    let m = &mut ctx.accounts.market;
    let a = &mut ctx.accounts.margin_account;
    credit_cash(m, a, amt.checked_neg().ok_or_else(ovf)?)?;
    m.total_withdrawn = add_u64(m.total_withdrawn, amount)?;
    ctx.accounts.vault.reload()?;
    assert_invariants(&ctx.accounts.market, ctx.accounts.vault.amount)?;
    emit!(CollateralMoved { market: ctx.accounts.market.key(), owner: a.owner, amount, deposit: false });
    Ok(())
}

pub fn handle_fund_insurance(ctx: Context<FundInsurance>, amount: u64) -> Result<()> {
    require!(amount > 0, SettlePegError::ZeroQuantity);
    token::transfer_checked(
        CpiContext::new(
            ctx.accounts.token_program.key(),
            TransferChecked {
                from: ctx.accounts.funder_token.to_account_info(),
                mint: ctx.accounts.collateral_mint.to_account_info(),
                to: ctx.accounts.vault.to_account_info(),
                authority: ctx.accounts.funder.to_account_info(),
            },
        ),
        amount,
        ctx.accounts.collateral_mint.decimals,
    )?;
    let m = &mut ctx.accounts.market;
    let repaid = amount.min(m.bad_debt);
    m.bad_debt = sub_u64(m.bad_debt, repaid)?;
    m.insurance_fund = add_u64(m.insurance_fund, sub_u64(amount, repaid)?)?;
    ctx.accounts.vault.reload()?;
    assert_invariants(&ctx.accounts.market, ctx.accounts.vault.amount)?;
    let m = &ctx.accounts.market;
    emit!(InsuranceFunded {
        market: m.key(),
        funder: ctx.accounts.funder.key(),
        amount,
        bad_debt_repaid: repaid,
        insurance_fund: m.insurance_fund,
    });
    Ok(())
}

/// Index of the best resting order on `book_side` that crosses `limit`.
/// Asks: lowest basis first; bids: highest basis first; ties broken by FIFO sequence.
fn best_crossing(book_side: &[TasOrder], taker_side: Side, limit: i64) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, o) in book_side.iter().enumerate() {
        let crosses = match taker_side {
            Side::Bid => o.basis_ticks <= limit,
            Side::Ask => o.basis_ticks >= limit,
        };
        if !crosses {
            continue;
        }
        best = match best {
            None => Some(i),
            Some(j) => {
                let cur = &book_side[j];
                let better_price = match taker_side {
                    Side::Bid => o.basis_ticks < cur.basis_ticks,
                    Side::Ask => o.basis_ticks > cur.basis_ticks,
                };
                if better_price || (o.basis_ticks == cur.basis_ticks && o.seq < cur.seq) {
                    Some(i)
                } else {
                    Some(j)
                }
            }
        };
    }
    best
}

pub fn handle_place_tas_order(ctx: Context<PlaceTasOrder>, side: Side, basis_ticks: i64, qty: u64) -> Result<()> {
    let (ts, _slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let market = &mut ctx.accounts.market;
    require!(market.phase == Phase::Quoting, SettlePegError::WrongPhase);
    require!(ts < market.fixing_start_ts, SettlePegError::QuotingClosed);
    require!(qty > 0, SettlePegError::ZeroQuantity);
    require!(qty >= MIN_ORDER_LOTS, SettlePegError::OrderTooSmall);
    require!(qty <= MAX_ORDER_LOTS, SettlePegError::OrderTooLarge);
    require!(basis_ticks.unsigned_abs() <= market.max_basis_ticks as u64, SettlePegError::BasisOutOfRange);

    // Reserve worst-case margin for the whole order (resting + filled-but-unconverted).
    let mpl = market.margin_per_lot()?;
    let need = qty.checked_mul(mpl).ok_or_else(ovf)?;
    let need_i = i64_of(need)?;
    let acct = &mut ctx.accounts.margin_account;
    require!(free_margin(market, acct)? >= need_i, SettlePegError::InsufficientMargin);
    acct.reserved_margin = add_u64(acct.reserved_margin, need)?;
    acct.reserved_lots = add_u64(acct.reserved_lots, qty)?;

    let owner = ctx.accounts.owner.key();
    let order_id = market.next_order_id;
    market.next_order_id = add_u64(market.next_order_id, 1)?;
    let book = &mut ctx.accounts.book;
    let mut remaining = qty;

    while remaining > 0 {
        let fills_len = book.fills.len();
        let opposite = match side {
            Side::Bid => &mut book.asks,
            Side::Ask => &mut book.bids,
        };
        let Some(idx) = best_crossing(opposite, side, basis_ticks) else { break };
        require_keys_neq!(opposite[idx].owner, owner, SettlePegError::SelfTrade);
        require!(fills_len < MAX_FILLS, SettlePegError::FillLogFull);

        let maker = &mut opposite[idx];
        let fill_qty = remaining.min(maker.remaining);
        let fill_basis = maker.basis_ticks; // trades at the resting order's basis
        let maker_id = maker.order_id;
        let maker_owner = maker.owner;
        maker.remaining = sub_u64(maker.remaining, fill_qty)?;
        if maker.remaining == 0 {
            opposite.remove(idx);
        }
        remaining = sub_u64(remaining, fill_qty)?;

        let (long_owner, short_owner) = match side {
            Side::Bid => (owner, maker_owner),
            Side::Ask => (maker_owner, owner),
        };
        let fill_id = market.next_fill_id;
        market.next_fill_id = add_u64(market.next_fill_id, 1)?;
        market.total_fills = add_u64(market.total_fills, 1)?;
        book.fills.push(MatchedFill {
            fill_id,
            long_owner,
            short_owner,
            qty: fill_qty,
            basis_ticks: fill_basis,
            maker_order_id: maker_id,
            taker_order_id: order_id,
            status: FillStatus::Pending,
            entry_price_e6: 0,
        });
        emit!(TasMatched {
            market: market_key,
            fill_id,
            maker_order_id: maker_id,
            taker_order_id: order_id,
            long_owner,
            short_owner,
            qty: fill_qty,
            basis_ticks: fill_basis,
        });
    }

    if remaining > 0 {
        let seq = book.next_seq;
        book.next_seq = add_u64(book.next_seq, 1)?;
        let same = match side {
            Side::Bid => &mut book.bids,
            Side::Ask => &mut book.asks,
        };
        require!(same.len() < MAX_ORDERS_PER_SIDE, SettlePegError::BookFull);
        same.push(TasOrder { order_id, owner, basis_ticks, qty, remaining, seq, ts });
    }

    emit!(TasOrderPlaced { market: market_key, order_id, owner, side, basis_ticks, qty, rested_qty: remaining });
    Ok(())
}

/// Owner cancel. Allowed only while quoting is open (before the fixing cutoff) or after an
/// abort. During Fixing the book is frozen; after the print use `release_order`.
pub fn handle_cancel_tas_order(ctx: Context<CancelTasOrder>, order_id: u64) -> Result<()> {
    let (ts, _) = now()?;
    let market = &ctx.accounts.market;
    match market.phase {
        Phase::Quoting => require!(ts < market.fixing_start_ts, SettlePegError::QuotingClosed),
        Phase::Aborted => {}
        _ => return err!(SettlePegError::WrongPhase),
    }
    let book = &mut ctx.accounts.book;
    let owner = ctx.accounts.owner.key();
    let order = remove_order(book, order_id)?;
    // Any failure below reverts the removal atomically.
    require_keys_eq!(order.owner, owner, SettlePegError::NotOrderOwner);
    release_reserve(&mut ctx.accounts.margin_account, order.remaining, market.margin_per_lot()?)?;
    emit!(TasOrderCancelled { market: market.key(), order_id, owner, released_qty: order.remaining });
    Ok(())
}

/// Permissionless release of a resting order that can never trade (after print or abort):
/// its reserve goes back to the owner's margin account.
pub fn handle_release_order(ctx: Context<ReleaseOrder>, order_id: u64) -> Result<()> {
    let market = &ctx.accounts.market;
    require!(
        matches!(market.phase, Phase::Printed | Phase::Converted | Phase::Aborted),
        SettlePegError::WrongPhase
    );
    let book = &mut ctx.accounts.book;
    let order = remove_order(book, order_id)?;
    let acct = &mut ctx.accounts.margin_account;
    require_keys_eq!(acct.owner, order.owner, SettlePegError::NotOrderOwner);
    release_reserve(acct, order.remaining, market.margin_per_lot()?)?;
    emit!(TasOrderReleased {
        market: market.key(),
        order_id,
        owner: order.owner,
        released_qty: order.remaining,
        cranker: ctx.accounts.cranker.key(),
    });
    Ok(())
}

pub fn handle_start_fixing(ctx: Context<StartFixing>) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Quoting, SettlePegError::WrongPhase);
    require!(ts >= m.fixing_start_ts, SettlePegError::FixingNotStarted);
    require!(ts < m.fixing_end_ts, SettlePegError::FixingWindowEnded);
    m.phase = Phase::Fixing;
    m.fixing_started_slot = slot;
    emit!(FixingStarted { market: market_key, slot, ts });
    Ok(())
}

/// `oracle_publish_time` is the time the sampled price refers to (Pyth publish time, or the
/// cluster time for authority observations); it decides the observation's bucket.
fn push_observation(
    m: &mut Market,
    market_key: Pubkey,
    ts: i64,
    slot: u64,
    price_e6: u64,
    from_pyth: bool,
    oracle_publish_time: i64,
) -> Result<()> {
    require!(m.phase == Phase::Fixing, SettlePegError::WrongPhase);
    require!(price_e6 > 0, SettlePegError::InvalidPrice);
    require!(ts >= m.fixing_start_ts && ts < m.fixing_end_ts, SettlePegError::OutsideFixingWindow);
    if let Some(last) = m.observations.last() {
        require!(slot > last.slot, SettlePegError::DuplicateObservationSlot);
        let gap = ts.checked_sub(last.ts).ok_or_else(ovf)?;
        require!(gap >= m.min_observation_interval_secs as i64, SettlePegError::ObservationTooSoon);
    }
    let bucket = m.observation_bucket(oracle_publish_time).ok_or(SettlePegError::OutsideFixingWindow)?;
    let bit = 1u32.checked_shl(bucket as u32).ok_or_else(ovf)?;
    require!(m.observation_bucket_mask & bit == 0, SettlePegError::ObservationBucketTaken);
    require!(m.observations.len() < MAX_OBSERVATIONS, SettlePegError::ObservationBufferFull);
    m.observation_bucket_mask |= bit;
    m.observations.push(Observation { slot, ts, price_e6 });
    let index = u8::try_from(m.observations.len() - 1).map_err(|_| ovf())?;
    emit!(ObservationRecorded { market: market_key, slot, ts, price_e6, index, from_pyth, oracle_publish_time });
    Ok(())
}

pub fn handle_record_observation(ctx: Context<RecordObservation>, price_e6: u64) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.oracle_mode == OracleMode::Authority, SettlePegError::WrongOracleMode);
    push_observation(m, market_key, ts, slot, price_e6, false, ts)
}

pub fn handle_record_pyth_observation(ctx: Context<RecordPythObservation>) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.oracle_mode == OracleMode::Pyth, SettlePegError::WrongOracleMode);
    let px = pyth::read_price(
        &ctx.accounts.price_update.to_account_info(),
        &m.pyth_feed_id,
        ts,
        m.max_oracle_age_secs,
        m.max_conf_bps,
    )?;
    // The sampled price itself must have been published inside the declared window,
    // and each observation must be a strictly newer Pyth update.
    require!(
        px.publish_time >= m.fixing_start_ts && px.publish_time < m.fixing_end_ts,
        SettlePegError::OutsideFixingWindow
    );
    require!(px.publish_time > m.last_oracle_publish_time, SettlePegError::OracleNotNewer);
    m.last_oracle_publish_time = px.publish_time;
    push_observation(m, market_key, ts, slot, px.price_e6, true, px.publish_time)
}

pub fn handle_publish_official_print(ctx: Context<PublishOfficialPrint>) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(
        m.phase != Phase::Printed && m.phase != Phase::Converted && m.official_print_e6 == 0,
        SettlePegError::PrintAlreadyPublished
    );
    require!(m.phase == Phase::Fixing, SettlePegError::WrongPhase);
    require!(ts >= m.fixing_end_ts, SettlePegError::FixingWindowOpen);
    require!(m.observations.len() >= m.min_observations as usize, SettlePegError::NotEnoughObservations);

    let prices: Vec<u64> = m.observations.iter().map(|o| o.price_e6).collect();
    let r = math::compute_official_print(&prices, m.max_deviation_bps, m.min_observations)?;
    require!(
        r.official_print_e6 >= m.min_settlement_price_e6 && r.official_print_e6 <= m.max_settlement_price_e6,
        SettlePegError::PrintOutsideEnvelope
    );

    let mut parts: Vec<[u8; 24]> = Vec::with_capacity(m.observations.len());
    for o in &m.observations {
        let mut b = [0u8; 24];
        b[..8].copy_from_slice(&o.slot.to_le_bytes());
        b[8..16].copy_from_slice(&o.ts.to_le_bytes());
        b[16..].copy_from_slice(&o.price_e6.to_le_bytes());
        parts.push(b);
    }
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_ref()).collect();
    let window_hash = hashv(&refs).to_bytes();

    m.official_print_e6 = r.official_print_e6;
    m.print_median_e6 = r.median_e6;
    m.print_inliers = r.inliers;
    m.print_rejected = r.rejected;
    m.print_slot = slot;
    m.print_ts = ts;
    m.window_hash = window_hash;
    // Deliberately NOT stamping a mark here: the print is a historical settlement price.
    // Liquidation / house closes / mark-dependent withdrawals wait for an independent
    // post-window oracle mark (update_post_print_mark / update_mark_from_pyth).
    m.phase = if m.total_fills == 0 { Phase::Converted } else { Phase::Printed };

    emit!(OfficialPrintPublished {
        market: market_key,
        official_print_e6: r.official_print_e6,
        median_e6: r.median_e6,
        observations: u8::try_from(prices.len()).map_err(|_| ovf())?,
        inliers: r.inliers,
        rejected: r.rejected,
        print_slot: slot,
        window_hash,
    });
    Ok(())
}

/// Permissionless abort when the window has ended and no valid print can ever be produced.
pub fn handle_abort_fixing(ctx: Context<AbortFixing>) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(matches!(m.phase, Phase::Quoting | Phase::Fixing), SettlePegError::WrongPhase);
    require!(ts >= m.fixing_end_ts, SettlePegError::FixingWindowOpen);
    let reason = if m.phase == Phase::Quoting {
        abort_reason::FIXING_NEVER_STARTED
    } else if m.observations.len() < m.min_observations as usize {
        abort_reason::INSUFFICIENT_OBSERVATIONS
    } else {
        let prices: Vec<u64> = m.observations.iter().map(|o| o.price_e6).collect();
        match math::compute_official_print(&prices, m.max_deviation_bps, m.min_observations) {
            Err(_) => abort_reason::INSUFFICIENT_INLIERS,
            Ok(r) if r.official_print_e6 < m.min_settlement_price_e6 || r.official_print_e6 > m.max_settlement_price_e6 => {
                abort_reason::PRINT_OUTSIDE_ENVELOPE
            }
            Ok(_) => return err!(SettlePegError::FixingPublishable),
        }
    };
    m.phase = Phase::Aborted;
    m.abort_reason = reason;
    emit!(FixingAborted {
        market: market_key,
        reason,
        observations: u8::try_from(m.observations.len()).map_err(|_| ovf())?,
        ts,
    });
    Ok(())
}

pub fn handle_convert_fill(ctx: Context<ConvertFill>, fill_id: u64) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Printed, SettlePegError::WrongPhase);
    require!(fill_id == m.next_fill_to_convert, SettlePegError::OutOfOrderConversion);
    let book = &mut ctx.accounts.book;
    let fill = book.fills.iter_mut().find(|f| f.fill_id == fill_id).ok_or(SettlePegError::FillNotFound)?;
    require!(fill.status == FillStatus::Pending, SettlePegError::FillAlreadySettled);

    let long = &mut ctx.accounts.long_account;
    let short = &mut ctx.accounts.short_account;
    require_keys_eq!(long.owner, fill.long_owner, SettlePegError::CounterpartyMismatch);
    require_keys_eq!(short.owner, fill.short_owner, SettlePegError::CounterpartyMismatch);

    let entry = math::tas_entry_price(m.official_print_e6, fill.basis_ticks, m.tick_size_e6)?;
    let qty = i64_of(fill.qty)?;
    let mpl = m.margin_per_lot()?;
    let mark = m.current_mark();

    for (acct, delta) in [(&mut **long, qty), (&mut **short, -qty)] {
        release_reserve(acct, fill.qty, mpl)?;
        trade_account(m, acct, delta, entry)?;
        let eq = math::equity(acct.collateral_balance, acct.open_position_size, acct.entry_price_e6, mark)?;
        let mm = math::position_requirement(acct.open_position_size, mark, m.maintenance_margin_bps)?;
        if (eq as i128) < (mm as i128) {
            emit!(UndercollateralizedConversion {
                market: market_key,
                fill_id,
                owner: acct.owner,
                equity: eq,
                maintenance_requirement: mm,
            });
        }
    }

    fill.status = FillStatus::Converted;
    fill.entry_price_e6 = entry;
    m.next_fill_to_convert = add_u64(m.next_fill_to_convert, 1)?;
    m.converted_fills = add_u64(m.converted_fills, 1)?;
    if m.converted_fills == m.total_fills {
        m.phase = Phase::Converted;
    }
    assert_invariants(m, ctx.accounts.vault.amount)?;
    emit!(FillConverted {
        market: market_key,
        fill_id,
        long_owner: fill.long_owner,
        short_owner: fill.short_owner,
        qty: fill.qty,
        basis_ticks: fill.basis_ticks,
        official_print_e6: m.official_print_e6,
        entry_price_e6: entry,
    });
    Ok(())
}

/// After an abort, void a pending fill and release both counterparties' reserves.
pub fn handle_void_fill(ctx: Context<VoidFill>, fill_id: u64) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Aborted, SettlePegError::WrongPhase);
    let book = &mut ctx.accounts.book;
    let fill = book.fills.iter_mut().find(|f| f.fill_id == fill_id).ok_or(SettlePegError::FillNotFound)?;
    require!(fill.status == FillStatus::Pending, SettlePegError::FillAlreadySettled);
    let long = &mut ctx.accounts.long_account;
    let short = &mut ctx.accounts.short_account;
    require_keys_eq!(long.owner, fill.long_owner, SettlePegError::CounterpartyMismatch);
    require_keys_eq!(short.owner, fill.short_owner, SettlePegError::CounterpartyMismatch);
    let mpl = m.margin_per_lot()?;
    release_reserve(long, fill.qty, mpl)?;
    release_reserve(short, fill.qty, mpl)?;
    fill.status = FillStatus::Voided;
    m.voided_fills = add_u64(m.voided_fills, 1)?;
    emit!(FillVoided {
        market: market_key,
        fill_id,
        long_owner: fill.long_owner,
        short_owner: fill.short_owner,
        qty: fill.qty,
    });
    Ok(())
}

pub fn handle_update_post_print_mark(ctx: Context<UpdateMark>, mark_e6: u64) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.oracle_mode == OracleMode::Authority, SettlePegError::WrongOracleMode);
    require!(m.phase == Phase::Printed || m.phase == Phase::Converted, SettlePegError::WrongPhase);
    require!(mark_e6 > 0, SettlePegError::InvalidPrice);
    require!(ts > m.fixing_end_ts, SettlePegError::PostPrintMarkRequired);
    m.post_print_mark_e6 = mark_e6;
    m.mark_ts = ts;
    emit!(MarkUpdated { market: market_key, mark_e6, ts, from_pyth: false });
    Ok(())
}

pub fn handle_update_mark_from_pyth(ctx: Context<UpdateMarkFromPyth>) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.oracle_mode == OracleMode::Pyth, SettlePegError::WrongOracleMode);
    require!(m.phase == Phase::Printed || m.phase == Phase::Converted, SettlePegError::WrongPhase);
    let px = pyth::read_price(
        &ctx.accounts.price_update.to_account_info(),
        &m.pyth_feed_id,
        ts,
        m.max_oracle_age_secs,
        m.max_conf_bps,
    )?;
    require!(px.publish_time > m.last_oracle_publish_time, SettlePegError::OracleNotNewer);
    // An independent mark must be a price published after the fixing window closed.
    require!(px.publish_time > m.fixing_end_ts, SettlePegError::PostPrintMarkRequired);
    m.last_oracle_publish_time = px.publish_time;
    m.post_print_mark_e6 = px.price_e6;
    // Staleness is measured from the oracle's own publish time.
    m.mark_ts = px.publish_time.min(ts);
    emit!(MarkUpdated { market: market_key, mark_e6: px.price_e6, ts: m.mark_ts, from_pyth: true });
    Ok(())
}

/// Reduce-only close against the insurance-backed house at the fresh mark.
pub fn handle_close_position(ctx: Context<ClosePosition>, lots: u64) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Converted, SettlePegError::WrongPhase);
    require_fresh_mark(m, ts)?;
    let acct = &mut ctx.accounts.margin_account;
    let size = acct.open_position_size;
    require!(size != 0, SettlePegError::NoPosition);
    require!(lots > 0, SettlePegError::ZeroQuantity);
    require!(lots <= size.unsigned_abs(), SettlePegError::CloseExceedsPosition);
    let l = i64_of(lots)?;
    let trader_delta = if size > 0 { l.checked_neg().ok_or_else(ovf)? } else { l };
    let house_delta = trader_delta.checked_neg().ok_or_else(ovf)?;
    let house_before = m.house_position_lots;
    let house_after = house_before.checked_add(house_delta).ok_or_else(ovf)?;
    // Risk-reducing for the house: flattens it, or shrinks it without flipping sides.
    let house_reduces = house_after == 0
        || (house_after.signum() == house_before.signum() && house_after.unsigned_abs() < house_before.unsigned_abs());
    require!(
        house_reduces || house_after.unsigned_abs() <= m.max_house_exposure_lots,
        SettlePegError::HouseExposureLimit
    );
    let mark = m.current_mark();
    let realized = trade_account(m, acct, trader_delta, mark)?;
    require!(acct.collateral_balance >= 0, SettlePegError::InsolventUseLiquidation);
    trade_house(m, house_delta, mark)?;
    if !house_reduces {
        // The insurance fund is the house's only capital: after taking the exposure, house
        // equity (insurance + house uPnL at mark) must cover IM + a stress move equal to the
        // market's declared envelope width.
        require!(
            math::house_margin_healthy(
                m.insurance_fund,
                m.house_position_lots,
                m.house_entry_price_e6,
                mark,
                m.initial_margin_bps,
                m.max_print_move_bps,
            )?,
            SettlePegError::HouseUndercapitalized
        );
    }
    assert_invariants(m, ctx.accounts.vault.amount)?;
    emit!(PositionClosed {
        market: market_key,
        owner: acct.owner,
        closed_lots: trader_delta,
        mark_e6: mark,
        realized_pnl: realized,
        house_position_lots: m.house_position_lots,
    });
    Ok(())
}

pub fn handle_liquidate_position(ctx: Context<LiquidatePosition>) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    // Never during Printed: with conversions still pending, an account's real exposure and
    // equity are incomplete (pending fills hold reserves, not positions).
    require!(m.phase == Phase::Converted, SettlePegError::WrongPhase);
    require_fresh_mark(m, ts)?;
    require_keys_neq!(
        ctx.accounts.target_account.key(),
        ctx.accounts.liquidator_account.key(),
        SettlePegError::SelfLiquidation
    );
    let mark = m.current_mark();
    let target = &mut ctx.accounts.target_account;
    let size = target.open_position_size;
    require!(size != 0, SettlePegError::NoPosition);

    let eq = math::equity(target.collateral_balance, size, target.entry_price_e6, mark)?;
    let mm = math::position_requirement(size, mark, m.maintenance_margin_bps)?;
    require!((eq as i128) < (mm as i128), SettlePegError::AccountHealthy);

    // Target closes its whole position at mark; liquidator takes it over at mark.
    trade_account(m, target, size.checked_neg().ok_or_else(ovf)?, mark)?;

    let fee = math::position_requirement(size, mark, m.liquidation_fee_bps)?;
    let fee_paid = i64_of(fee)?.min(target.collateral_balance.max(0));
    credit_cash(m, target, fee_paid.checked_neg().ok_or_else(ovf)?)?;
    let fee_paid_u = fee_paid as u64;
    let insurance_fee = u64::try_from(
        (fee_paid_u as u128) * (m.insurance_fee_share_bps as u128) / (BPS as u128),
    )
    .map_err(|_| ovf())?;
    m.insurance_fund = add_u64(m.insurance_fund, insurance_fee)?;
    let liquidator_fee = sub_u64(fee_paid_u, insurance_fee)?;

    // Shortfall: insurance first, then socialized bad debt.
    let mut insurance_used = 0u64;
    let mut bad_debt = 0u64;
    if target.collateral_balance < 0 {
        let shortfall = target.collateral_balance;
        credit_cash(m, target, shortfall.checked_neg().ok_or_else(ovf)?)?;
        let (used, debt) = apply_insurance(m, shortfall)?;
        insurance_used = used;
        bad_debt = debt;
    }
    let owner = target.owner;

    let liq = &mut ctx.accounts.liquidator_account;
    trade_account(m, liq, size, mark)?;
    credit_cash(m, liq, i64_of(liquidator_fee)?)?;
    require!(free_margin(m, liq)? >= 0, SettlePegError::InsufficientMargin);
    assert_invariants(m, ctx.accounts.vault.amount)?;

    emit!(PositionLiquidated {
        market: market_key,
        owner,
        liquidator: liq.owner,
        size_lots: size,
        mark_e6: mark,
        fee: fee_paid_u,
        insurance_fee,
        insurance_used,
        bad_debt,
    });
    Ok(())
}
