use anchor_lang::prelude::*;
use solana_sha256_hasher::hashv;
use anchor_spl::token::{self, Mint, Token, TokenAccount, TransferChecked};

use crate::error::SettlePegError;
use crate::events::*;
use crate::math;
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
    #[account(has_one = vault, has_one = collateral_mint)]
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
pub struct PublishOfficialPrint<'info> {
    /// Permissionless: the print is a deterministic function of the onchain window.
    pub cranker: Signer<'info>,
    #[account(mut)]
    pub market: Box<Account<'info, Market>>,
}

#[derive(Accounts)]
pub struct ConvertFill<'info> {
    /// Permissionless crank.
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
pub struct LiquidatePosition<'info> {
    pub liquidator: Signer<'info>,
    #[account(mut)]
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
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn now() -> Result<(i64, u64)> {
    let c = Clock::get()?;
    Ok((c.unix_timestamp, c.slot))
}

fn current_mark(market: &Market) -> u64 {
    if market.post_print_mark_e6 > 0 {
        market.post_print_mark_e6
    } else {
        market.official_print_e6
    }
}

/// Equity minus everything that must stay locked (position IM at mark + order/fill reserves).
fn free_margin(market: &Market, acct: &MarginAccount) -> Result<i64> {
    let mark = current_mark(market);
    let eq = math::equity(acct.collateral_balance, acct.open_position_size, acct.entry_price_e6, mark)?;
    let im = math::position_requirement(acct.open_position_size, mark, market.initial_margin_bps)?;
    let locked = (im as i128) + (acct.reserved_margin as i128);
    i64::try_from(eq as i128 - locked).map_err(|_| error!(SettlePegError::MathOverflow))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub fn handle_initialize_market(ctx: Context<InitializeMarket>, p: MarketParams) -> Result<()> {
    require!(p.tick_size_e6 > 0 && p.max_basis_ticks > 0, SettlePegError::InvalidConfig);
    require!(p.margin_ref_price_e6 > 0, SettlePegError::InvalidConfig);
    require!(
        p.maintenance_margin_bps > 0
            && p.initial_margin_bps > p.maintenance_margin_bps
            && (p.initial_margin_bps as u64) <= BPS,
        SettlePegError::InvalidConfig
    );
    require!((p.liquidation_fee_bps as u64) < p.maintenance_margin_bps as u64, SettlePegError::InvalidConfig);
    require!(p.fixing_end_ts > p.fixing_start_ts, SettlePegError::InvalidConfig);
    require!(
        p.min_observations >= 3 && (p.min_observations as usize) <= MAX_OBSERVATIONS,
        SettlePegError::InvalidConfig
    );
    require!(p.max_deviation_bps > 0 && (p.max_deviation_bps as u64) < BPS, SettlePegError::InvalidConfig);

    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    m.authority = ctx.accounts.authority.key();
    m.oracle_authority = p.oracle_authority;
    m.market_id = p.market_id;
    m.base_symbol = p.base_symbol;
    m.quote_symbol = p.quote_symbol;
    m.collateral_mint = ctx.accounts.collateral_mint.key();
    m.collateral_decimals = ctx.accounts.collateral_mint.decimals;
    m.vault = ctx.accounts.vault.key();
    m.book = ctx.accounts.book.key();
    m.bump = ctx.bumps.market;
    m.vault_bump = ctx.bumps.vault;
    m.tick_size_e6 = p.tick_size_e6;
    m.max_basis_ticks = p.max_basis_ticks;
    m.margin_ref_price_e6 = p.margin_ref_price_e6;
    m.initial_margin_bps = p.initial_margin_bps;
    m.maintenance_margin_bps = p.maintenance_margin_bps;
    m.liquidation_fee_bps = p.liquidation_fee_bps;
    m.phase = Phase::Quoting;
    m.fixing_start_ts = p.fixing_start_ts;
    m.fixing_end_ts = p.fixing_end_ts;
    m.min_observations = p.min_observations;
    m.max_deviation_bps = p.max_deviation_bps;
    m.observations = Vec::new();
    m.next_order_id = 1;
    m.next_fill_id = 1;
    m.margin_per_lot()?; // validate terms don't overflow

    let b = &mut ctx.accounts.book;
    b.market = market_key;
    b.next_seq = 1;
    b.bids = Vec::new();
    b.asks = Vec::new();
    b.fills = Vec::new();

    emit!(MarketInitialized {
        market: market_key,
        market_id: p.market_id,
        fixing_start_ts: p.fixing_start_ts,
        fixing_end_ts: p.fixing_end_ts,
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
    let a = &mut ctx.accounts.margin_account;
    a.collateral_balance = a
        .collateral_balance
        .checked_add(i64::try_from(amount).map_err(|_| error!(SettlePegError::MathOverflow))?)
        .ok_or(SettlePegError::MathOverflow)?;
    emit!(CollateralMoved {
        market: ctx.accounts.market.key(),
        owner: a.owner,
        amount,
        deposit: true
    });
    Ok(())
}

pub fn handle_withdraw(ctx: Context<MoveCollateral>, amount: u64) -> Result<()> {
    require!(amount > 0, SettlePegError::ZeroQuantity);
    let amt = i64::try_from(amount).map_err(|_| error!(SettlePegError::MathOverflow))?;
    {
        let a = &ctx.accounts.margin_account;
        require!(a.collateral_balance >= amt, SettlePegError::InsufficientMargin);
        require!(free_margin(&ctx.accounts.market, a)? >= amt, SettlePegError::InsufficientMargin);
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
    let a = &mut ctx.accounts.margin_account;
    a.collateral_balance -= amt;
    emit!(CollateralMoved {
        market: ctx.accounts.market.key(),
        owner: a.owner,
        amount,
        deposit: false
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
    require!(basis_ticks.unsigned_abs() <= market.max_basis_ticks as u64, SettlePegError::BasisOutOfRange);

    // Reserve conservative margin for the whole order (resting + filled-but-unconverted).
    let mpl = market.margin_per_lot()?;
    let need = qty.checked_mul(mpl).ok_or(SettlePegError::MathOverflow)?;
    let acct = &mut ctx.accounts.margin_account;
    require!(free_margin(market, acct)? >= need as i64, SettlePegError::InsufficientMargin);
    acct.reserved_margin = acct.reserved_margin.checked_add(need).ok_or(SettlePegError::MathOverflow)?;
    acct.reserved_lots = acct.reserved_lots.checked_add(qty).ok_or(SettlePegError::MathOverflow)?;

    let owner = ctx.accounts.owner.key();
    let order_id = market.next_order_id;
    market.next_order_id += 1;
    let book = &mut ctx.accounts.book;
    let mut remaining = qty;

    loop {
        if remaining == 0 {
            break;
        }
        require!(book.fills.len() < MAX_FILLS, SettlePegError::FillLogFull);
        let opposite = match side {
            Side::Bid => &mut book.asks,
            Side::Ask => &mut book.bids,
        };
        let Some(idx) = best_crossing(opposite, side, basis_ticks) else { break };
        require_keys_neq!(opposite[idx].owner, owner, SettlePegError::SelfTrade);

        let maker = &mut opposite[idx];
        let fill_qty = remaining.min(maker.remaining);
        let fill_basis = maker.basis_ticks; // trades at the resting order's basis
        let maker_id = maker.order_id;
        let maker_owner = maker.owner;
        maker.remaining -= fill_qty;
        if maker.remaining == 0 {
            opposite.remove(idx);
        }
        remaining -= fill_qty;

        let (long_owner, short_owner) = match side {
            Side::Bid => (owner, maker_owner),
            Side::Ask => (maker_owner, owner),
        };
        let fill_id = market.next_fill_id;
        market.next_fill_id += 1;
        market.total_fills += 1;
        book.fills.push(MatchedFill {
            fill_id,
            long_owner,
            short_owner,
            qty: fill_qty,
            basis_ticks: fill_basis,
            maker_order_id: maker_id,
            taker_order_id: order_id,
            converted: false,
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
        book.next_seq += 1;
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

pub fn handle_cancel_tas_order(ctx: Context<CancelTasOrder>, order_id: u64) -> Result<()> {
    let market = &ctx.accounts.market;
    let book = &mut ctx.accounts.book;
    let owner = ctx.accounts.owner.key();
    let order = if let Some(i) = book.bids.iter().position(|o| o.order_id == order_id) {
        book.bids.remove(i)
    } else if let Some(i) = book.asks.iter().position(|o| o.order_id == order_id) {
        book.asks.remove(i)
    } else {
        return err!(SettlePegError::OrderNotFound);
    };
    // Any failure below reverts the removal atomically.
    require_keys_eq!(order.owner, owner, SettlePegError::NotOrderOwner);
    let release = order.remaining.checked_mul(market.margin_per_lot()?).ok_or(SettlePegError::MathOverflow)?;
    let acct = &mut ctx.accounts.margin_account;
    acct.reserved_margin = acct.reserved_margin.saturating_sub(release);
    acct.reserved_lots = acct.reserved_lots.saturating_sub(order.remaining);
    emit!(TasOrderCancelled { market: market.key(), order_id, owner, released_qty: order.remaining });
    Ok(())
}

pub fn handle_start_fixing(ctx: Context<StartFixing>) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Quoting, SettlePegError::WrongPhase);
    require!(ts >= m.fixing_start_ts, SettlePegError::FixingNotStarted);
    m.phase = Phase::Fixing;
    m.fixing_started_slot = slot;
    emit!(FixingStarted { market: market_key, slot, ts });
    Ok(())
}

pub fn handle_record_observation(ctx: Context<RecordObservation>, price_e6: u64) -> Result<()> {
    let (ts, slot) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Fixing, SettlePegError::WrongPhase);
    require!(price_e6 > 0, SettlePegError::InvalidPrice);
    require!(ts >= m.fixing_start_ts && ts < m.fixing_end_ts, SettlePegError::OutsideFixingWindow);
    if let Some(last) = m.observations.last() {
        require!(slot > last.slot, SettlePegError::DuplicateObservationSlot);
    }
    require!(m.observations.len() < MAX_OBSERVATIONS, SettlePegError::ObservationBufferFull);
    m.observations.push(Observation { slot, ts, price_e6 });
    let index = (m.observations.len() - 1) as u8;
    emit!(ObservationRecorded { market: market_key, slot, ts, price_e6, index });
    Ok(())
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
    m.post_print_mark_e6 = r.official_print_e6;
    m.mark_ts = ts;
    m.phase = if m.total_fills == 0 { Phase::Converted } else { Phase::Printed };

    emit!(OfficialPrintPublished {
        market: market_key,
        official_print_e6: r.official_print_e6,
        median_e6: r.median_e6,
        observations: prices.len() as u8,
        inliers: r.inliers,
        rejected: r.rejected,
        print_slot: slot,
        window_hash,
    });
    Ok(())
}

pub fn handle_convert_fill(ctx: Context<ConvertFill>, fill_id: u64) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Printed, SettlePegError::WrongPhase);
    let book = &mut ctx.accounts.book;
    let fill = book.fills.iter_mut().find(|f| f.fill_id == fill_id).ok_or(SettlePegError::FillNotFound)?;
    require!(!fill.converted, SettlePegError::FillAlreadyConverted);

    let long = &mut ctx.accounts.long_account;
    let short = &mut ctx.accounts.short_account;
    require_keys_eq!(long.owner, fill.long_owner, SettlePegError::CounterpartyMismatch);
    require_keys_eq!(short.owner, fill.short_owner, SettlePegError::CounterpartyMismatch);

    let entry = math::tas_entry_price(m.official_print_e6, fill.basis_ticks, m.tick_size_e6)?;
    let qty = i64::try_from(fill.qty).map_err(|_| error!(SettlePegError::MathOverflow))?;
    let release = fill.qty.checked_mul(m.margin_per_lot()?).ok_or(SettlePegError::MathOverflow)?;

    for (acct, delta) in [(&mut **long, qty), (&mut **short, -qty)] {
        let (size, e, realized) = math::apply_fill(acct.open_position_size, acct.entry_price_e6, delta, entry)?;
        acct.open_position_size = size;
        acct.entry_price_e6 = e;
        acct.realized_pnl += realized;
        acct.collateral_balance += realized;
        acct.reserved_margin = acct.reserved_margin.saturating_sub(release);
        acct.reserved_lots = acct.reserved_lots.saturating_sub(fill.qty);
    }

    fill.converted = true;
    fill.entry_price_e6 = entry;
    m.converted_fills += 1;
    m.open_interest_lots += fill.qty;
    if m.converted_fills == m.total_fills {
        m.phase = Phase::Converted;
    }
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

pub fn handle_update_post_print_mark(ctx: Context<UpdateMark>, mark_e6: u64) -> Result<()> {
    let (ts, _) = now()?;
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Printed || m.phase == Phase::Converted, SettlePegError::WrongPhase);
    require!(mark_e6 > 0, SettlePegError::InvalidPrice);
    m.post_print_mark_e6 = mark_e6;
    m.mark_ts = ts;
    emit!(MarkUpdated { market: market_key, mark_e6, ts });
    Ok(())
}

pub fn handle_liquidate_position(ctx: Context<LiquidatePosition>) -> Result<()> {
    let market_key = ctx.accounts.market.key();
    let m = &mut ctx.accounts.market;
    require!(m.phase == Phase::Printed || m.phase == Phase::Converted, SettlePegError::WrongPhase);
    require_keys_neq!(
        ctx.accounts.target_account.key(),
        ctx.accounts.liquidator_account.key(),
        SettlePegError::SelfLiquidation
    );
    let mark = current_mark(m);
    let target = &mut ctx.accounts.target_account;
    let size = target.open_position_size;
    require!(size != 0, SettlePegError::NoPosition);

    let eq = math::equity(target.collateral_balance, size, target.entry_price_e6, mark)?;
    let mm = math::position_requirement(size, mark, m.maintenance_margin_bps)?;
    require!((eq as i128) < (mm as i128), SettlePegError::AccountHealthy);

    // Target closes its whole position at mark; liquidator takes it over at mark.
    let (ns, ne, realized) = math::apply_fill(size, target.entry_price_e6, -size, mark)?;
    target.open_position_size = ns;
    target.entry_price_e6 = ne;
    target.realized_pnl += realized;
    target.collateral_balance += realized;

    let fee = math::position_requirement(size, mark, m.liquidation_fee_bps)?;
    let fee_paid = (fee as i64).min(target.collateral_balance.max(0));
    target.collateral_balance -= fee_paid;
    let mut bad_debt = 0u64;
    if target.collateral_balance < 0 {
        bad_debt = target.collateral_balance.unsigned_abs();
        target.collateral_balance = 0;
        m.bad_debt += bad_debt;
    }
    let owner = target.owner;

    let liq = &mut ctx.accounts.liquidator_account;
    let (ls, le, lr) = math::apply_fill(liq.open_position_size, liq.entry_price_e6, size, mark)?;
    liq.open_position_size = ls;
    liq.entry_price_e6 = le;
    liq.realized_pnl += lr;
    liq.collateral_balance += lr + fee_paid;
    require!(free_margin(m, liq)? >= 0, SettlePegError::InsufficientMargin);

    emit!(PositionLiquidated {
        market: market_key,
        owner,
        liquidator: liq.owner,
        size_lots: size,
        mark_e6: mark,
        fee: fee_paid as u64,
        bad_debt,
    });
    Ok(())
}
