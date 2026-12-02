//! End-to-end SettlePeg lifecycle + adversarial suite on LiteSVM against the compiled SBF program.
use {
    anchor_lang::{
        prelude::{Clock, Pubkey},
        solana_program::{instruction::{AccountMeta, Instruction}, system_program},
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    litesvm::LiteSVM,
    settlepeg::{math, pyth::PYTH_RECEIVER_ID, state::*, ID as PROGRAM_ID},
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
};

const USDC: u64 = 1_000_000;
const TICK: u64 = 10_000; // $0.01 per basis tick
const T0: i64 = 1_800_000_000;
const FIX_START: i64 = T0 + 3_600;
const FIX_END: i64 = T0 + 3_900;
const SOL_FEED: [u8; 32] = [
    0xef, 0x0d, 0x8b, 0x6f, 0xda, 0x2c, 0xeb, 0xa4, 0x1d, 0xa1, 0x5d, 0x40, 0x95, 0xd1, 0xda, 0x39, 0x2a, 0x0d, 0x2f,
    0x8e, 0xd0, 0xc6, 0xc7, 0xbc, 0x0f, 0x4c, 0xfa, 0xc8, 0xc2, 0x80, 0xb5, 0x6d,
];

struct Env {
    svm: LiteSVM,
    payer: Keypair,
    payer_ata: Pubkey,
    mint: Pubkey,
    market: Pubkey,
    book: Pubkey,
    vault: Pubkey,
    oracle: Keypair,
}

struct Trader {
    kp: Keypair,
    ata: Pubkey,
}

impl Trader {
    fn pk(&self) -> Pubkey {
        self.kp.pubkey()
    }
}

fn token_program() -> Pubkey {
    anchor_spl::token::ID
}

fn put_mint(svm: &mut LiteSVM, mint: Pubkey, authority: Pubkey, decimals: u8) {
    let mut d = vec![0u8; 82];
    d[0..4].copy_from_slice(&1u32.to_le_bytes());
    d[4..36].copy_from_slice(authority.as_ref());
    d[36..44].copy_from_slice(&(1_000_000_000 * USDC).to_le_bytes());
    d[44] = decimals;
    d[45] = 1;
    let lamports = svm.minimum_balance_for_rent_exemption(82);
    svm.set_account(mint, Account { lamports, data: d, owner: token_program(), executable: false, rent_epoch: 0 })
        .unwrap();
}

fn put_token_account(svm: &mut LiteSVM, addr: Pubkey, mint: Pubkey, owner: Pubkey, amount: u64) {
    let mut d = vec![0u8; 165];
    d[0..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    let lamports = svm.minimum_balance_for_rent_exemption(165);
    svm.set_account(addr, Account { lamports, data: d, owner: token_program(), executable: false, rent_epoch: 0 })
        .unwrap();
}

/// Write a Pyth PriceUpdateV2 account (Full verification unless `partial`).
fn put_pyth(svm: &mut LiteSVM, addr: Pubkey, owner: Pubkey, feed: [u8; 32], price: i64, conf: u64, publish_time: i64, partial: bool) {
    let mut d = settlepeg::pyth::PRICE_UPDATE_V2_DISC.to_vec();
    d.extend_from_slice(&[9u8; 32]);
    if partial {
        d.extend_from_slice(&[0, 3]);
    } else {
        d.push(1);
    }
    d.extend_from_slice(&feed);
    d.extend_from_slice(&price.to_le_bytes());
    d.extend_from_slice(&conf.to_le_bytes());
    d.extend_from_slice(&(-8i32).to_le_bytes());
    d.extend_from_slice(&publish_time.to_le_bytes());
    d.extend_from_slice(&(publish_time - 1).to_le_bytes());
    d.extend_from_slice(&price.to_le_bytes());
    d.extend_from_slice(&conf.to_le_bytes());
    d.extend_from_slice(&1u64.to_le_bytes());
    d.resize(134, 0);
    let lamports = svm.minimum_balance_for_rent_exemption(134);
    svm.set_account(addr, Account { lamports, data: d, owner, executable: false, rent_epoch: 0 }).unwrap();
}

fn token_amount(svm: &LiteSVM, addr: &Pubkey) -> u64 {
    let a = svm.get_account(addr).unwrap();
    u64::from_le_bytes(a.data[64..72].try_into().unwrap())
}

fn now_ts(svm: &LiteSVM) -> i64 {
    svm.get_sysvar::<Clock>().unix_timestamp
}

/// Advance to a new slot at `ts` (every observation needs a fresh slot).
fn set_time(svm: &mut LiteSVM, ts: i64) {
    let c = svm.get_sysvar::<Clock>();
    svm.warp_to_slot(c.slot + 1);
    let mut c = svm.get_sysvar::<Clock>();
    c.unix_timestamp = ts;
    svm.set_sysvar::<Clock>(&c);
}

fn same_slot_time(svm: &mut LiteSVM, ts: i64) {
    let mut c = svm.get_sysvar::<Clock>();
    c.unix_timestamp = ts;
    svm.set_sysvar::<Clock>(&c);
}

fn send(svm: &mut LiteSVM, ix: Instruction, payer: &Keypair, extra: &[&Keypair]) -> Result<Vec<String>, String> {
    svm.expire_blockhash();
    let bh = svm.latest_blockhash();
    let msg = Message::new_with_blockhash(&[ix], Some(&payer.pubkey()), &bh);
    let mut signers: Vec<&Keypair> = vec![payer];
    for k in extra {
        if k.pubkey() != payer.pubkey() {
            signers.push(k);
        }
    }
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &signers).unwrap();
    match svm.send_transaction(tx) {
        Ok(m) => Ok(m.logs),
        Err(e) => Err(format!("{:?}\n{}", e.err, e.meta.logs.join("\n"))),
    }
}

fn expect_err(r: Result<Vec<String>, String>, code: &str) {
    match r {
        Ok(_) => panic!("expected failure {code}, but tx succeeded"),
        Err(e) => assert!(e.contains(code), "expected {code}, got:\n{e}"),
    }
}

fn margin_pda(market: &Pubkey, owner: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[MARGIN_SEED, market.as_ref(), owner.as_ref()], &PROGRAM_ID).0
}

fn ix<D: InstructionData>(data: D, metas: Vec<AccountMeta>) -> Instruction {
    Instruction::new_with_bytes(PROGRAM_ID, &data.data(), metas)
}

#[derive(Clone)]
struct Cfg {
    market_id: u64,
    oracle_mode: OracleMode,
    ref_price: u64,
    move_bps: u16,
    max_basis: i64,
    min_obs: u8,
    interval: u32,
    max_house: u64,
    max_mark_age: u32,
    fix_start: i64,
    decimals: u8,
    buckets: u8,
}

fn cfg(market_id: u64) -> Cfg {
    Cfg {
        market_id,
        oracle_mode: OracleMode::Authority,
        ref_price: 150 * USDC,
        move_bps: 2_000,
        max_basis: 500,
        min_obs: 5,
        interval: 10,
        max_house: 2_000,
        max_mark_age: 600,
        fix_start: FIX_START,
        decimals: 6,
        buckets: 30, // 300s window -> 10s buckets
    }
}

fn params(c: &Cfg, oracle: Pubkey) -> MarketParams {
    MarketParams {
        market_id: c.market_id,
        base_symbol: *b"SOL\0\0\0\0\0",
        quote_symbol: *b"USD\0\0\0\0\0",
        tick_size_e6: TICK,
        max_basis_ticks: c.max_basis,
        margin_ref_price_e6: c.ref_price,
        max_print_move_bps: c.move_bps,
        initial_margin_bps: 1_000,
        maintenance_margin_bps: 500,
        liquidation_fee_bps: 100,
        insurance_fee_share_bps: 5_000,
        fixing_start_ts: c.fix_start,
        fixing_end_ts: c.fix_start + 300,
        min_observations: c.min_obs,
        min_observation_interval_secs: c.interval,
        max_deviation_bps: 200,
        oracle_mode: c.oracle_mode,
        oracle_authority: oracle,
        pyth_feed_id: SOL_FEED,
        max_oracle_age_secs: 60,
        max_conf_bps: 100,
        max_mark_age_secs: c.max_mark_age,
        max_house_exposure_lots: c.max_house,
        observation_buckets: c.buckets,
    }
}

fn try_setup(c: Cfg) -> (Env, Result<Vec<String>, String>) {
    let mut svm = LiteSVM::new();
    let bytes = include_bytes!(concat!(env!("CARGO_TARGET_TMPDIR"), "/../deploy/settlepeg.so"));
    svm.add_program(PROGRAM_ID, bytes).unwrap();
    set_time(&mut svm, T0);
    let payer = Keypair::new();
    svm.airdrop(&payer.pubkey(), 100_000_000_000).unwrap();
    let oracle = Keypair::new();
    svm.airdrop(&oracle.pubkey(), 1_000_000_000).unwrap();
    let mint = Pubkey::new_unique();
    put_mint(&mut svm, mint, payer.pubkey(), c.decimals);
    let payer_ata = Pubkey::new_unique();
    put_token_account(&mut svm, payer_ata, mint, payer.pubkey(), 100_000 * USDC);

    let market = Pubkey::find_program_address(&[MARKET_SEED, &c.market_id.to_le_bytes()], &PROGRAM_ID).0;
    let book = Pubkey::find_program_address(&[BOOK_SEED, market.as_ref()], &PROGRAM_ID).0;
    let vault = Pubkey::find_program_address(&[VAULT_SEED, market.as_ref()], &PROGRAM_ID).0;
    let init = ix(
        settlepeg::instruction::InitializeMarket { params: params(&c, oracle.pubkey()) },
        settlepeg::accounts::InitializeMarket {
            authority: payer.pubkey(),
            market,
            book,
            collateral_mint: mint,
            vault,
            token_program: token_program(),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    let mut env = Env { svm, payer, payer_ata, mint, market, book, vault, oracle };
    let payer = env.payer.insecure_clone();
    let r = send(&mut env.svm, init, &payer, &[]);
    (env, r)
}

fn setup(c: Cfg) -> Env {
    let (env, r) = try_setup(c);
    r.expect("initialize_market");
    env
}

fn market_state(env: &Env) -> Market {
    let a = env.svm.get_account(&env.market).unwrap();
    Market::try_deserialize(&mut a.data.as_slice()).unwrap()
}

fn book_state(env: &Env) -> OrderBook {
    let a = env.svm.get_account(&env.book).unwrap();
    OrderBook::try_deserialize(&mut a.data.as_slice()).unwrap()
}

fn margin_state(env: &Env, owner: &Pubkey) -> MarginAccount {
    let a = env.svm.get_account(&margin_pda(&env.market, owner)).unwrap();
    MarginAccount::try_deserialize(&mut a.data.as_slice()).unwrap()
}

/// Off-chain re-check of the onchain accounting identities.
fn check_invariants(env: &Env, owners: &[&Pubkey]) {
    let m = market_state(env);
    let vault = token_amount(&env.svm, &env.vault);
    assert_eq!(m.long_open_interest_lots, m.short_open_interest_lots, "OI long == short");
    let mut cash: i64 = 0;
    let mut se: i128 = m.house_position_lots as i128 * m.house_entry_price_e6 as i128;
    let mut net: i64 = m.house_position_lots;
    for o in owners {
        let a = margin_state(env, o);
        cash += a.collateral_balance;
        se += a.open_position_size as i128 * a.entry_price_e6 as i128;
        net += a.open_position_size;
    }
    assert_eq!(net, 0, "net position (incl. house) is zero");
    assert_eq!(cash, m.total_cash, "total_cash tracks sum of balances");
    assert_eq!(se, m.sum_size_entry, "sum(size*entry) tracked");
    assert!(
        math::accounting_invariant_holds(vault, m.bad_debt, m.total_cash, m.insurance_fund, m.sum_size_entry),
        "accounting conservation"
    );
    assert_eq!(
        vault as i128,
        m.total_deposited as i128 - m.total_withdrawn as i128 + insurance_inflows(env) as i128,
        "vault = deposits - withdrawals + insurance funding"
    );
}

/// Economic solvency at the market's current mark (independent of the accounting identity).
fn solvency(env: &Env, owners: &[&Pubkey]) -> math::SolvencyReport {
    let m = market_state(env);
    let mark = m.current_mark();
    let eqs: Vec<i64> = owners
        .iter()
        .map(|o| {
            let a = margin_state(env, o);
            math::equity(a.collateral_balance, a.open_position_size, a.entry_price_e6, mark).unwrap()
        })
        .collect();
    math::protocol_is_actually_solvent(
        token_amount(&env.svm, &env.vault),
        m.insurance_fund,
        m.house_position_lots,
        m.house_entry_price_e6,
        mark,
        &eqs,
    )
    .unwrap()
}

fn insurance_inflows(env: &Env) -> u64 {
    100_000 * USDC - token_amount(&env.svm, &env.payer_ata)
}

fn new_trader(env: &mut Env, deposit: u64) -> Trader {
    let kp = Keypair::new();
    env.svm.airdrop(&kp.pubkey(), 1_000_000_000).unwrap();
    let ata = Pubkey::new_unique();
    put_token_account(&mut env.svm, ata, env.mint, kp.pubkey(), 10_000 * USDC);
    let i = ix(
        settlepeg::instruction::OpenMarginAccount {},
        settlepeg::accounts::OpenMarginAccount {
            owner: kp.pubkey(),
            market: env.market,
            margin_account: margin_pda(&env.market, &kp.pubkey()),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, i, &kp, &[]).expect("open margin");
    let t = Trader { kp, ata };
    if deposit > 0 {
        collateral(env, &t, deposit, true).expect("deposit");
    }
    t
}

fn collateral(env: &mut Env, t: &Trader, amount: u64, deposit: bool) -> Result<Vec<String>, String> {
    let metas = settlepeg::accounts::MoveCollateral {
        owner: t.pk(),
        market: env.market,
        margin_account: margin_pda(&env.market, &t.pk()),
        collateral_mint: env.mint,
        vault: env.vault,
        user_token: t.ata,
        token_program: token_program(),
    }
    .to_account_metas(None);
    let i = if deposit {
        ix(settlepeg::instruction::DepositCollateral { amount }, metas)
    } else {
        ix(settlepeg::instruction::WithdrawCollateral { amount }, metas)
    };
    send(&mut env.svm, i, &t.kp, &[])
}

fn fund_insurance(env: &mut Env, amount: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::FundInsurance { amount },
        settlepeg::accounts::FundInsurance {
            funder: env.payer.pubkey(),
            market: env.market,
            collateral_mint: env.mint,
            vault: env.vault,
            funder_token: env.payer_ata,
            token_program: token_program(),
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn place(env: &mut Env, t: &Trader, side: Side, basis_ticks: i64, qty: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::PlaceTasOrder { side, basis_ticks, qty },
        settlepeg::accounts::PlaceTasOrder {
            owner: t.pk(),
            market: env.market,
            book: env.book,
            margin_account: margin_pda(&env.market, &t.pk()),
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, i, &t.kp, &[])
}

fn cancel(env: &mut Env, t: &Trader, order_id: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::CancelTasOrder { order_id },
        settlepeg::accounts::CancelTasOrder {
            owner: t.pk(),
            market: env.market,
            book: env.book,
            margin_account: margin_pda(&env.market, &t.pk()),
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, i, &t.kp, &[])
}

fn release(env: &mut Env, owner: &Pubkey, order_id: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::ReleaseOrder { order_id },
        settlepeg::accounts::ReleaseOrder {
            cranker: env.payer.pubkey(),
            market: env.market,
            book: env.book,
            margin_account: margin_pda(&env.market, owner),
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn observe(env: &mut Env, signer: &Keypair, price_e6: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::RecordObservation { price_e6 },
        settlepeg::accounts::RecordObservation { oracle_authority: signer.pubkey(), market: env.market }
            .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[signer])
}

fn observe_ok(env: &mut Env, price_e6: u64) {
    let o = env.oracle.insecure_clone();
    observe(env, &o, price_e6).expect("observation");
}

fn observe_pyth(env: &mut Env, price_account: Pubkey) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::RecordPythObservation {},
        settlepeg::accounts::RecordPythObservation {
            cranker: env.payer.pubkey(),
            market: env.market,
            price_update: price_account,
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn start_fixing(env: &mut Env) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::StartFixing {},
        settlepeg::accounts::StartFixing { cranker: env.payer.pubkey(), market: env.market }.to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn publish(env: &mut Env) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::PublishOfficialPrint {},
        settlepeg::accounts::PublishOfficialPrint { cranker: env.payer.pubkey(), market: env.market }
            .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn abort(env: &mut Env) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::AbortFixing {},
        settlepeg::accounts::AbortFixing { cranker: env.payer.pubkey(), market: env.market }.to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn convert(env: &mut Env, fill_id: u64, long: &Pubkey, short: &Pubkey) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::ConvertFill { fill_id },
        settlepeg::accounts::ConvertFill {
            cranker: env.payer.pubkey(),
            market: env.market,
            book: env.book,
            long_account: margin_pda(&env.market, long),
            short_account: margin_pda(&env.market, short),
            vault: env.vault,
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn void(env: &mut Env, fill_id: u64, long: &Pubkey, short: &Pubkey) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::VoidFill { fill_id },
        settlepeg::accounts::VoidFill {
            cranker: env.payer.pubkey(),
            market: env.market,
            book: env.book,
            long_account: margin_pda(&env.market, long),
            short_account: margin_pda(&env.market, short),
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn set_mark(env: &mut Env, mark_e6: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::UpdatePostPrintMark { mark_e6 },
        settlepeg::accounts::UpdateMark { oracle_authority: env.oracle.pubkey(), market: env.market }
            .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    let o = env.oracle.insecure_clone();
    send(&mut env.svm, i, &p, &[&o])
}

fn mark_from_pyth(env: &mut Env, price_account: Pubkey) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::UpdateMarkFromPyth {},
        settlepeg::accounts::UpdateMarkFromPyth {
            cranker: env.payer.pubkey(),
            market: env.market,
            price_update: price_account,
        }
        .to_account_metas(None),
    );
    let p = env.payer.insecure_clone();
    send(&mut env.svm, i, &p, &[])
}

fn close(env: &mut Env, t: &Trader, lots: u64) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::ClosePosition { lots },
        settlepeg::accounts::ClosePosition {
            owner: t.pk(),
            market: env.market,
            margin_account: margin_pda(&env.market, &t.pk()),
            vault: env.vault,
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, i, &t.kp, &[])
}

fn liquidate(env: &mut Env, liq: &Trader, target: &Pubkey) -> Result<Vec<String>, String> {
    let i = ix(
        settlepeg::instruction::LiquidatePosition {},
        settlepeg::accounts::LiquidatePosition {
            liquidator: liq.pk(),
            market: env.market,
            liquidator_account: margin_pda(&env.market, &liq.pk()),
            target_account: margin_pda(&env.market, target),
            vault: env.vault,
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, i, &liq.kp, &[])
}

/// Run a clean fixing window with `prices` spaced 10s apart, then publish.
fn fix_and_publish(env: &mut Env, prices: &[u64]) {
    set_time(&mut env.svm, FIX_START);
    start_fixing(env).expect("start fixing");
    for (k, p) in prices.iter().enumerate() {
        set_time(&mut env.svm, FIX_START + 10 * k as i64);
        observe_ok(env, *p);
    }
    set_time(&mut env.svm, FIX_END);
    publish(env).expect("publish");
}

// ---------------------------------------------------------------------------

#[test]
fn full_tas_lifecycle() {
    let mut env = setup(cfg(1));
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Quoting);
    assert_eq!(m.official_print_e6, 0, "print must not exist while quoting");
    assert_eq!((m.min_settlement_price_e6, m.max_settlement_price_e6), (120 * USDC, 180 * USDC));
    let mpl = m.margin_per_lot().unwrap();
    // IM 10% on (180 envelope cap + 5 max basis) = 18.5, plus 5 adverse basis = 23.5 USD/SOL
    assert_eq!(mpl, 23_500);

    let alice = new_trader(&mut env, 100 * USDC);
    let bob = new_trader(&mut env, 100 * USDC);
    let carol = new_trader(&mut env, 100 * USDC);
    let dave = new_trader(&mut env, 1_000 * USDC);
    let eve = new_trader(&mut env, 8 * USDC);
    let chuck = new_trader(&mut env, 7_050_000); // exactly 300 lots of worst-case reserve
    let all = [alice.pk(), bob.pk(), carol.pk(), dave.pk(), eve.pk(), chuck.pk()];
    let all_refs: Vec<&Pubkey> = all.iter().collect();
    check_invariants(&env, &all_refs);

    // ---- Two-sided basis book BEFORE any print exists ----
    place(&mut env, &alice, Side::Ask, 10, 1_000).expect("alice ask +10"); // order 1
    expect_err(place(&mut env, &alice, Side::Bid, 15, 100), "SelfTrade");
    place(&mut env, &bob, Side::Ask, 10, 1_000).expect("bob ask +10"); // order 2 (later in time)
    place(&mut env, &bob, Side::Ask, 20, 500).expect("bob ask +20"); // order 3
    expect_err(place(&mut env, &bob, Side::Ask, 501, 10), "BasisOutOfRange");
    expect_err(place(&mut env, &eve, Side::Bid, -5, 1_000), "InsufficientMargin");
    expect_err(place(&mut env, &carol, Side::Bid, 0, MIN_ORDER_LOTS - 1), "OrderTooSmall");
    expect_err(place(&mut env, &carol, Side::Bid, 0, MAX_ORDER_LOTS + 1), "OrderTooLarge");
    expect_err(place(&mut env, &carol, Side::Bid, 0, 0), "ZeroQuantity");

    // Carol lifts 1500 at up to +15: price-time priority -> alice(1000) then bob(500), both at +10.
    place(&mut env, &carol, Side::Bid, 15, 1_500).expect("carol bid");
    let b = book_state(&env);
    assert_eq!(b.fills.len(), 2);
    assert_eq!((b.fills[0].qty, b.fills[0].short_owner), (1_000, alice.pk()));
    assert_eq!((b.fills[1].qty, b.fills[1].short_owner), (500, bob.pk()));
    assert!(b.fills.iter().all(|f| f.basis_ticks == 10 && f.status == FillStatus::Pending));
    // Chuck takes 300 more from bob's order 2 (200 left resting).
    place(&mut env, &chuck, Side::Bid, 10, 300).expect("chuck bid");
    assert_eq!(margin_state(&env, &chuck.pk()).reserved_margin, 300 * mpl);
    // Bob cancels order 3 while quoting is open.
    cancel(&mut env, &bob, 3).expect("cancel order 3");
    expect_err(cancel(&mut env, &alice, 2), "NotOrderOwner");
    let b = book_state(&env);
    assert_eq!(b.asks.len(), 1);
    assert_eq!(b.asks[0].remaining, 200);
    assert_eq!(margin_state(&env, &bob.pk()).reserved_lots, 1_000); // 500 filled + 300 filled + 200 resting

    // ---- Cutoff: book frozen once the fixing start time arrives ----
    set_time(&mut env.svm, FIX_START - 1);
    expect_err(start_fixing(&mut env), "FixingNotStarted");
    set_time(&mut env.svm, FIX_START);
    expect_err(place(&mut env, &dave, Side::Ask, 0, 100), "QuotingClosed");
    expect_err(cancel(&mut env, &bob, 2), "QuotingClosed");
    start_fixing(&mut env).expect("start fixing");
    expect_err(cancel(&mut env, &bob, 2), "WrongPhase");
    expect_err(publish(&mut env), "FixingWindowOpen");

    // ---- Fixing window: one-slot spike, spacing and auth checks ----
    let prices = [150_000_000u64, 150_100_000, 300_000_000, 149_900_000, 150_050_000, 149_950_000];
    for (k, p) in prices.iter().enumerate() {
        set_time(&mut env.svm, FIX_START + 10 * k as i64);
        observe_ok(&mut env, *p);
        if k == 0 {
            // same slot again
            let o = env.oracle.insecure_clone();
            expect_err(observe(&mut env, &o, 150_000_000), "DuplicateObservationSlot");
            // new slot but too soon
            set_time(&mut env.svm, FIX_START + 5);
            expect_err(observe(&mut env, &o, 150_000_000), "ObservationTooSoon");
            let fake = Keypair::new();
            expect_err(observe(&mut env, &fake, 150_000_000), "Unauthorized");
        }
    }
    set_time(&mut env.svm, FIX_END);
    let o = env.oracle.insecure_clone();
    expect_err(observe(&mut env, &o, 150_000_000), "OutsideFixingWindow");
    publish(&mut env).expect("publish");
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Printed);
    assert_eq!(m.official_print_e6, 150_000_000, "spike rejected by median-anchored fixing");
    assert_eq!((m.print_inliers, m.print_rejected), (5, 1));
    expect_err(publish(&mut env), "PrintAlreadyPublished");
    expect_err(abort(&mut env), "WrongPhase");

    // ---- Conversion: strictly sequential, permissionless ----
    expect_err(convert(&mut env, 2, &carol.pk(), &bob.pk()), "OutOfOrderConversion");
    expect_err(convert(&mut env, 1, &carol.pk(), &bob.pk()), "CounterpartyMismatch");
    expect_err(collateral(&mut env, &bob, 1, false), "WrongPhase");
    convert(&mut env, 1, &carol.pk(), &alice.pk()).expect("convert 1");
    expect_err(convert(&mut env, 1, &carol.pk(), &alice.pk()), "OutOfOrderConversion");
    convert(&mut env, 2, &carol.pk(), &bob.pk()).expect("convert 2");
    convert(&mut env, 3, &chuck.pk(), &bob.pk()).expect("convert 3");
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Converted);
    assert_eq!((m.long_open_interest_lots, m.short_open_interest_lots), (1_800, 1_800));
    let c = margin_state(&env, &carol.pk());
    assert_eq!((c.open_position_size, c.entry_price_e6), (1_500, 150_100_000));
    assert_eq!(margin_state(&env, &alice.pk()).open_position_size, -1_000);
    assert_eq!(margin_state(&env, &bob.pk()).open_position_size, -800);
    assert_eq!(c.reserved_margin, 0);

    // Bob's dead resting order: permissionless release returns its reserve.
    assert_eq!(margin_state(&env, &bob.pk()).reserved_lots, 200);
    expect_err(cancel(&mut env, &bob, 2), "WrongPhase");
    release(&mut env, &bob.pk(), 2).expect("release");
    let bm = margin_state(&env, &bob.pk());
    assert_eq!((bm.reserved_lots, bm.reserved_margin), (0, 0));
    assert!(book_state(&env).asks.is_empty());
    check_invariants(&env, &all_refs);

    // ---- The historical print is NOT a live mark ----
    assert!(!market_state(&env).has_post_print_mark());
    expect_err(liquidate(&mut env, &dave, &chuck.pk()), "PostPrintMarkRequired");
    expect_err(close(&mut env, &carol, 10), "PostPrintMarkRequired");
    expect_err(collateral(&mut env, &carol, 1, false), "PostPrintMarkRequired");

    // ---- Insurance + liquidation with insurance-covered shortfall ----
    fund_insurance(&mut env, 50 * USDC).expect("fund insurance");
    set_time(&mut env.svm, FIX_END + 30);
    set_mark(&mut env, 125 * USDC).expect("mark 125");
    expect_err(liquidate(&mut env, &dave, &alice.pk()), "AccountHealthy");
    expect_err(liquidate(&mut env, &dave, &dave.pk()), "ConstraintDuplicateMutableAccount");
    expect_err(close(&mut env, &chuck, 300), "InsolventUseLiquidation");
    liquidate(&mut env, &dave, &chuck.pk()).expect("liquidate chuck");
    let ch = margin_state(&env, &chuck.pk());
    assert_eq!((ch.open_position_size, ch.collateral_balance), (0, 0));
    let m = market_state(&env);
    // chuck: 7.05 - 300*(150.10-125)/1000 = -0.48 -> covered by insurance
    assert_eq!(m.insurance_fund, 50 * USDC - 480_000);
    assert_eq!(m.bad_debt, 0);
    let d = margin_state(&env, &dave.pk());
    assert_eq!((d.open_position_size, d.entry_price_e6), (300, 125 * USDC));
    check_invariants(&env, &all_refs);
    assert!(solvency(&env, &all_refs).solvent);

    // ---- Reduce-only close against the insurance-backed house ----
    expect_err(close(&mut env, &carol, 1_501), "CloseExceedsPosition");
    close(&mut env, &carol, 500).expect("carol partial close");
    let c = margin_state(&env, &carol.pk());
    assert_eq!(c.open_position_size, 1_000);
    assert_eq!(c.collateral_balance, (100 * USDC - 12_550_000) as i64);
    close(&mut env, &bob, 800).expect("bob full close");
    let bm = margin_state(&env, &bob.pk());
    assert_eq!((bm.open_position_size, bm.collateral_balance), (0, (100 * USDC + 20_080_000) as i64));
    let m = market_state(&env);
    assert_eq!(m.house_position_lots, -300);
    assert!(math::house_margin_healthy(
        m.insurance_fund, m.house_position_lots, m.house_entry_price_e6, m.current_mark(),
        m.initial_margin_bps, m.max_print_move_bps
    ).unwrap());
    check_invariants(&env, &all_refs);
    assert!(solvency(&env, &all_refs).solvent);

    // Bob withdraws everything, profit included.
    collateral(&mut env, &bob, 120_080_000, false).expect("bob withdraw all");
    assert_eq!(token_amount(&env.svm, &bob.ata), 10_020_080_000);

    // ---- Stale mark blocks risk actions ----
    set_time(&mut env.svm, FIX_END + 30 + 601);
    expect_err(collateral(&mut env, &carol, 1, false), "StaleMark");
    expect_err(close(&mut env, &carol, 10), "StaleMark");
    expect_err(liquidate(&mut env, &dave, &carol.pk()), "StaleMark");
    set_mark(&mut env, 129 * USDC).expect("fresh mark");
    collateral(&mut env, &carol, 1 * USDC, false).expect("carol withdraw w/ fresh mark");
    check_invariants(&env, &all_refs);
}

#[test]
fn abort_insufficient_observations_voids_and_refunds() {
    let mut env = setup(cfg(2));
    let alice = new_trader(&mut env, 50 * USDC);
    let bob = new_trader(&mut env, 50 * USDC);
    place(&mut env, &alice, Side::Ask, 0, 1_000).expect("ask");
    place(&mut env, &bob, Side::Bid, 5, 1_500).expect("bid"); // 1000 fill + 500 resting (order 2)
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    observe_ok(&mut env, 150 * USDC);
    set_time(&mut env.svm, FIX_START + 10);
    observe_ok(&mut env, 150 * USDC);
    set_time(&mut env.svm, FIX_END - 1);
    expect_err(abort(&mut env), "FixingWindowOpen");
    set_time(&mut env.svm, FIX_END);
    expect_err(publish(&mut env), "NotEnoughObservations");
    abort(&mut env).expect("abort");
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Aborted);
    assert_eq!(m.abort_reason, abort_reason::INSUFFICIENT_OBSERVATIONS);
    expect_err(publish(&mut env), "WrongPhase");
    expect_err(convert(&mut env, 1, &bob.pk(), &alice.pk()), "WrongPhase");
    expect_err(place(&mut env, &alice, Side::Ask, 0, 100), "WrongPhase");
    void(&mut env, 1, &bob.pk(), &alice.pk()).expect("void");
    expect_err(void(&mut env, 1, &bob.pk(), &alice.pk()), "FillAlreadySettled");
    cancel(&mut env, &bob, 2).expect("owner cancel allowed after abort");
    for t in [&alice, &bob] {
        let a = margin_state(&env, &t.pk());
        assert_eq!((a.reserved_margin, a.reserved_lots, a.open_position_size), (0, 0, 0));
        collateral(&mut env, t, 50 * USDC, false).expect("full refund");
        assert_eq!(token_amount(&env.svm, &t.ata), 10_000 * USDC);
    }
    assert_eq!(token_amount(&env.svm, &env.vault), 0);
    assert_eq!(market_state(&env).voided_fills, 1);
    check_invariants(&env, &[&alice.pk(), &bob.pk()]);
}

#[test]
fn fixing_cannot_start_after_window_and_never_started_aborts() {
    let mut env = setup(cfg(3));
    let alice = new_trader(&mut env, 50 * USDC);
    place(&mut env, &alice, Side::Ask, 0, 100).expect("ask");
    set_time(&mut env.svm, FIX_END);
    expect_err(start_fixing(&mut env), "FixingWindowEnded");
    abort(&mut env).expect("abort");
    assert_eq!(market_state(&env).abort_reason, abort_reason::FIXING_NEVER_STARTED);
    release(&mut env, &alice.pk(), 1).expect("permissionless release after abort");
    assert_eq!(margin_state(&env, &alice.pk()).reserved_margin, 0);
}

#[test]
fn abort_rejected_when_print_is_publishable() {
    let mut env = setup(cfg(4));
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    for k in 0..5 {
        set_time(&mut env.svm, FIX_START + 10 * k);
        observe_ok(&mut env, 150 * USDC);
    }
    set_time(&mut env.svm, FIX_END);
    expect_err(abort(&mut env), "FixingPublishable");
    publish(&mut env).expect("publish");
    // no fills -> straight to Converted
    assert_eq!(market_state(&env).phase, Phase::Converted);
}

#[test]
fn print_outside_envelope_is_rejected_then_aborts() {
    let mut env = setup(cfg(5));
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    for k in 0..5 {
        set_time(&mut env.svm, FIX_START + 10 * k);
        observe_ok(&mut env, 200 * USDC); // above the 180 cap
    }
    set_time(&mut env.svm, FIX_END);
    expect_err(publish(&mut env), "PrintOutsideEnvelope");
    abort(&mut env).expect("abort");
    assert_eq!(market_state(&env).abort_reason, abort_reason::PRINT_OUTSIDE_ENVELOPE);
}

#[test]
fn all_spikes_no_inliers_aborts() {
    let mut env = setup(cfg(6));
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    for (k, p) in [130u64, 140, 150, 160, 170].iter().enumerate() {
        set_time(&mut env.svm, FIX_START + 10 * k as i64);
        observe_ok(&mut env, p * USDC); // spread ±13% around median, dev limit 2%
    }
    set_time(&mut env.svm, FIX_END);
    expect_err(publish(&mut env), "NotEnoughObservations");
    abort(&mut env).expect("abort");
    assert_eq!(market_state(&env).abort_reason, abort_reason::INSUFFICIENT_INLIERS);
}

#[test]
fn reserve_covers_print_at_envelope_cap_with_max_basis() {
    let mut env = setup(cfg(7));
    let mpl = market_state(&env).margin_per_lot().unwrap();
    let need = 1_000 * mpl; // exactly 23.5 USDC
    let long = new_trader(&mut env, need);
    let short = new_trader(&mut env, need);
    expect_err(place(&mut env, &long, Side::Bid, 500, 1_001), "InsufficientMargin");
    place(&mut env, &short, Side::Ask, 500, 1_000).unwrap();
    place(&mut env, &long, Side::Bid, 500, 1_000).unwrap();
    fix_and_publish(&mut env, &[180 * USDC; 5]);
    let logs = convert(&mut env, 1, &long.pk(), &short.pk()).expect("convert");
    assert!(!logs.iter().any(|l| l.contains("Undercollateralized")));
    let m = market_state(&env);
    for t in [&long, &short] {
        let a = margin_state(&env, &t.pk());
        assert_eq!(a.entry_price_e6, 185 * USDC);
        let eq = math::equity(a.collateral_balance, a.open_position_size, a.entry_price_e6, m.current_mark()).unwrap();
        let im = math::position_requirement(a.open_position_size, m.current_mark(), m.initial_margin_bps).unwrap();
        assert!(eq as i128 >= im as i128, "worst-case reserve keeps account above INITIAL margin");
    }
    // The long paid the maximum adverse basis: 23.5 reserve - 5 basis loss = 18.5 >= 18 IM.
    let l = margin_state(&env, &long.pk());
    assert_eq!(math::equity(l.collateral_balance, 1_000, l.entry_price_e6, 180 * USDC).unwrap(), 18_500_000);
    check_invariants(&env, &[&long.pk(), &short.pk()]);
}

#[test]
fn max_adverse_basis_short_still_meets_initial_margin_at_conversion() {
    // Short sells at -max basis; print lands on the envelope cap. Entry 175, marked at 180.
    let mut env = setup(cfg(16));
    let mpl = market_state(&env).margin_per_lot().unwrap();
    let short = new_trader(&mut env, 1_000 * mpl);
    let long = new_trader(&mut env, 1_000 * mpl);
    place(&mut env, &short, Side::Ask, -500, 1_000).unwrap();
    place(&mut env, &long, Side::Bid, -500, 1_000).unwrap();
    fix_and_publish(&mut env, &[180 * USDC; 5]);
    convert(&mut env, 1, &long.pk(), &short.pk()).expect("convert");
    let m = market_state(&env);
    let s = margin_state(&env, &short.pk());
    assert_eq!((s.open_position_size, s.entry_price_e6), (-1_000, 175 * USDC));
    let eq = math::equity(s.collateral_balance, s.open_position_size, s.entry_price_e6, m.current_mark()).unwrap();
    let im = math::position_requirement(s.open_position_size, m.current_mark(), m.initial_margin_bps).unwrap();
    assert_eq!((eq, im), (18_500_000, 18_000_000));
    assert!(eq >= im as i64);
    // With the old IM-only reserve (18.5 per SOL) the same short would sit at 13.5 < 18 IM.
    assert!(18_500_000i64 - 5_000_000 < im as i64);
    check_invariants(&env, &[&long.pk(), &short.pk()]);
}

#[test]
fn uncovered_bad_debt_pauses_withdrawals_until_recapitalized() {
    let mut env = setup(cfg(8));
    let long = new_trader(&mut env, 23_500_000); // exactly 1000 lots of reserve
    let short = new_trader(&mut env, 200 * USDC);
    let liq = new_trader(&mut env, 500 * USDC);
    place(&mut env, &short, Side::Ask, 0, 1_000).unwrap();
    place(&mut env, &long, Side::Bid, 0, 1_000).unwrap();
    fix_and_publish(&mut env, &[150 * USDC; 5]);
    convert(&mut env, 1, &long.pk(), &short.pk()).unwrap();
    set_time(&mut env.svm, FIX_END + 10);
    set_mark(&mut env, 120 * USDC).unwrap(); // long loses 30 on 23.5 collateral
    let owners = [long.pk(), short.pk(), liq.pk()];
    let refs: Vec<&Pubkey> = owners.iter().collect();
    // Before liquidation: accounting conserves, but the protocol is NOT actually solvent
    // (hidden insolvent account with -6.5 equity).
    check_invariants(&env, &refs);
    let r = solvency(&env, &refs);
    assert_eq!((r.solvent, r.insolvent_accounts, r.hidden_shortfall), (false, 1, 6_500_000));
    liquidate(&mut env, &liq, &long.pk()).expect("liquidate");
    let m = market_state(&env);
    assert_eq!(m.bad_debt, 6_500_000);
    assert_eq!(m.insurance_fund, 0);
    // Bad debt: conservation still holds (bad debt is on the asset side) ... but not solvent.
    check_invariants(&env, &refs);
    assert!(!solvency(&env, &refs).solvent);
    expect_err(collateral(&mut env, &short, 1, false), "BadDebtOutstanding");
    fund_insurance(&mut env, 12 * USDC).expect("recapitalize");
    let m = market_state(&env);
    assert_eq!((m.bad_debt, m.insurance_fund), (0, 5_500_000));
    assert!(solvency(&env, &refs).solvent);
    collateral(&mut env, &short, 1 * USDC, false).expect("withdraw after recap");
    check_invariants(&env, &[&long.pk(), &short.pk(), &liq.pk()]);
}

#[test]
fn house_exposure_cap_enforced() {
    let mut c = cfg(9);
    c.max_house = 100;
    let mut env = setup(c);
    let a = new_trader(&mut env, 100 * USDC);
    let b = new_trader(&mut env, 100 * USDC);
    place(&mut env, &a, Side::Ask, 0, 1_000).unwrap();
    place(&mut env, &b, Side::Bid, 0, 1_000).unwrap();
    fix_and_publish(&mut env, &[150 * USDC; 5]);
    convert(&mut env, 1, &b.pk(), &a.pk()).unwrap();
    fund_insurance(&mut env, 50 * USDC).unwrap();
    set_time(&mut env.svm, FIX_END + 10);
    set_mark(&mut env, 150 * USDC).unwrap();
    expect_err(close(&mut env, &b, 101), "HouseExposureLimit");
    close(&mut env, &b, 100).expect("within cap");
    // the other side can net the house back down
    close(&mut env, &a, 100).expect("nets house to zero");
    assert_eq!(market_state(&env).house_position_lots, 0);
    check_invariants(&env, &[&a.pk(), &b.pk()]);
}

#[test]
fn pyth_oracle_mode_end_to_end() {
    let mut c = cfg(10);
    c.oracle_mode = OracleMode::Pyth;
    c.ref_price = 72 * USDC;
    let mut env = setup(c);
    let a = new_trader(&mut env, 100 * USDC);
    let b = new_trader(&mut env, 100 * USDC);
    place(&mut env, &a, Side::Ask, -3, 1_000).unwrap();
    place(&mut env, &b, Side::Bid, -3, 1_000).unwrap();
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    let o = env.oracle.insecure_clone();
    expect_err(observe(&mut env, &o, 72 * USDC), "WrongOracleMode");

    let px = Pubkey::new_unique();
    // Wrong owner
    put_pyth(&mut env.svm, px, Pubkey::new_unique(), SOL_FEED, 7_234_591_001, 3_366_312, FIX_START, false);
    expect_err(observe_pyth(&mut env, px), "InvalidOracleOwner");
    // Partial verification
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_234_591_001, 3_366_312, FIX_START, true);
    expect_err(observe_pyth(&mut env, px), "OracleNotFullyVerified");
    // Wrong feed
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, [3u8; 32], 7_234_591_001, 3_366_312, FIX_START, false);
    expect_err(observe_pyth(&mut env, px), "OracleFeedMismatch");
    // Published before the window opened
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_234_591_001, 3_366_312, FIX_START - 5, false);
    expect_err(observe_pyth(&mut env, px), "OutsideFixingWindow");
    // Wide confidence (2% > 1%)
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_200_000_000, 144_000_000, FIX_START, false);
    expect_err(observe_pyth(&mut env, px), "OracleConfidenceTooWide");

    // Future-dated beyond the 10s clock-drift tolerance
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_234_591_001, 3_366_312, FIX_START + 11, false);
    expect_err(observe_pyth(&mut env, px), "OracleFromFuture");

    let prices: [i64; 5] = [7_234_591_001, 7_240_000_000, 7_230_000_000, 7_236_000_000, 7_238_000_000];
    for (k, p) in prices.iter().enumerate() {
        let t = FIX_START + 10 * k as i64;
        set_time(&mut env.svm, t);
        put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, *p, 3_366_312, t, false);
        observe_pyth(&mut env, px).expect("pyth observation");
        if k == 0 {
            set_time(&mut env.svm, t + 10);
            expect_err(observe_pyth(&mut env, px), "OracleNotNewer");
        }
    }
    // Stale: publish time 61s old
    set_time(&mut env.svm, FIX_START + 120);
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_230_000_000, 1, FIX_START + 59, false);
    expect_err(observe_pyth(&mut env, px), "StaleOracle");

    set_time(&mut env.svm, FIX_END);
    publish(&mut env).expect("publish pyth print");
    let m = market_state(&env);
    // mean of 72.345910, 72.40, 72.30, 72.36, 72.38 = 72.357182
    assert_eq!(m.official_print_e6, 72_357_182);
    convert(&mut env, 1, &b.pk(), &a.pk()).unwrap();
    assert_eq!(margin_state(&env, &b.pk()).entry_price_e6, 72_327_182);
    expect_err(set_mark(&mut env, 70 * USDC), "WrongOracleMode");
    set_time(&mut env.svm, FIX_END + 20);
    // A newer Pyth price that was still published INSIDE the fixing window is not an
    // independent post-print mark.
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_100_000_000, 1_000_000, FIX_END - 1, false);
    expect_err(mark_from_pyth(&mut env, px), "PostPrintMarkRequired");
    expect_err(close(&mut env, &b, 1_000), "PostPrintMarkRequired");
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_100_000_000, 1_000_000, FIX_END + 15, false);
    mark_from_pyth(&mut env, px).expect("pyth mark");
    let m = market_state(&env);
    assert_eq!((m.post_print_mark_e6, m.mark_ts), (71 * USDC, FIX_END + 15));
    expect_err(mark_from_pyth(&mut env, px), "OracleNotNewer");
    // The house has no capital yet: taking 1 SOL of exposure is refused...
    expect_err(close(&mut env, &b, 1_000), "HouseUndercapitalized");
    // ...until insurance covers IM 10% + 20% stress on 71 USD = 21.3 USDC.
    fund_insurance(&mut env, 25 * USDC).unwrap();
    close(&mut env, &b, 1_000).expect("close at pyth mark");
    check_invariants(&env, &[&a.pk(), &b.pk()]);
}

#[test]
fn market_config_validation() {
    let mut c = cfg(11);
    c.decimals = 9;
    expect_err(try_setup(c).1, "UnsupportedCollateralDecimals");
    let mut c = cfg(12);
    c.fix_start = T0 - 1;
    expect_err(try_setup(c).1, "FixingWindowInPast");
    let mut c = cfg(13);
    c.max_basis = 12_000; // 120 USD basis >= 120 USD envelope floor
    expect_err(try_setup(c).1, "InvalidConfig");
    let mut c = cfg(14);
    c.min_obs = 40;
    expect_err(try_setup(c).1, "InvalidConfig");
    let mut c = cfg(15);
    c.interval = 100; // 4 * 100s > 300s window
    expect_err(try_setup(c).1, "InvalidConfig");
    let mut c = cfg(17);
    c.buckets = 4; // fewer buckets than min_observations (5)
    expect_err(try_setup(c).1, "InvalidConfig");
    let mut c = cfg(18);
    c.buckets = 33; // more than the observation buffer
    expect_err(try_setup(c).1, "InvalidConfig");
    let _ = now_ts;
    let _ = same_slot_time;
}

// ---------------------------------------------------------------------------
// Regression tests for the second review
// ---------------------------------------------------------------------------

#[test]
fn liquidation_blocked_while_conversion_pending() {
    let mut env = setup(cfg(20));
    let a = new_trader(&mut env, 30 * USDC);
    let b = new_trader(&mut env, 30 * USDC);
    let c = new_trader(&mut env, 30 * USDC);
    let liq = new_trader(&mut env, 500 * USDC);
    place(&mut env, &a, Side::Ask, 0, 1_000).unwrap();
    place(&mut env, &b, Side::Bid, 0, 500).unwrap(); // fill 1
    place(&mut env, &c, Side::Bid, 0, 500).unwrap(); // fill 2
    fix_and_publish(&mut env, &[150 * USDC; 5]);
    convert(&mut env, 1, &b.pk(), &a.pk()).unwrap();
    assert_eq!(market_state(&env).phase, Phase::Printed, "fill 2 still pending");
    // Fresh independent mark that makes b deeply underwater...
    set_time(&mut env.svm, FIX_END + 10);
    set_mark(&mut env, 90 * USDC).unwrap();
    // ...still cannot be liquidated while any conversion is pending.
    expect_err(liquidate(&mut env, &liq, &b.pk()), "WrongPhase");
    convert(&mut env, 2, &c.pk(), &a.pk()).unwrap();
    assert_eq!(market_state(&env).phase, Phase::Converted);
    liquidate(&mut env, &liq, &b.pk()).expect("liquidate once fully converted");
    check_invariants(&env, &[&a.pk(), &b.pk(), &c.pk(), &liq.pk()]);
}

#[test]
fn historical_print_is_not_a_live_mark() {
    let mut env = setup(cfg(21));
    let a = new_trader(&mut env, 100 * USDC);
    let b = new_trader(&mut env, 100 * USDC);
    let liq = new_trader(&mut env, 500 * USDC);
    place(&mut env, &a, Side::Ask, 0, 1_000).unwrap();
    place(&mut env, &b, Side::Bid, 0, 1_000).unwrap();
    fix_and_publish(&mut env, &[150 * USDC; 5]);
    let m = market_state(&env);
    assert_eq!((m.post_print_mark_e6, m.mark_ts), (0, 0), "publish must not stamp a mark");
    convert(&mut env, 1, &b.pk(), &a.pk()).unwrap();
    fund_insurance(&mut env, 100 * USDC).unwrap();
    // Only the historical print exists: every mark-dependent action is refused.
    expect_err(liquidate(&mut env, &liq, &b.pk()), "PostPrintMarkRequired");
    expect_err(close(&mut env, &b, 100), "PostPrintMarkRequired");
    expect_err(collateral(&mut env, &b, 1, false), "PostPrintMarkRequired");
    // Withdrawals without an open position don't depend on a mark.
    collateral(&mut env, &liq, 1 * USDC, false).expect("flat account withdraws");
    // An authority mark stamped at exactly the window end is not "after" the window.
    set_time(&mut env.svm, FIX_END);
    expect_err(set_mark(&mut env, 150 * USDC), "PostPrintMarkRequired");
    set_time(&mut env.svm, FIX_END + 1);
    set_mark(&mut env, 150 * USDC).expect("independent post-window mark");
    assert!(market_state(&env).has_post_print_mark());
    close(&mut env, &b, 100).expect("close with fresh mark");
    collateral(&mut env, &b, 1 * USDC, false).expect("withdraw with fresh mark");
    expect_err(liquidate(&mut env, &liq, &a.pk()), "AccountHealthy");
    check_invariants(&env, &[&a.pk(), &b.pk(), &liq.pk()]);
}

#[test]
fn house_requires_insurance_backed_margin_but_allows_risk_reduction() {
    let mut env = setup(cfg(22));
    let a = new_trader(&mut env, 200 * USDC);
    let b = new_trader(&mut env, 200 * USDC);
    place(&mut env, &a, Side::Ask, 0, 2_000).unwrap();
    place(&mut env, &b, Side::Bid, 0, 2_000).unwrap();
    fix_and_publish(&mut env, &[150 * USDC; 5]);
    convert(&mut env, 1, &b.pk(), &a.pk()).unwrap();
    set_time(&mut env.svm, FIX_END + 10);
    set_mark(&mut env, 150 * USDC).unwrap();
    // No insurance: the house has zero capital and refuses any new exposure.
    expect_err(close(&mut env, &b, 100), "HouseUndercapitalized");
    // 10 USDC covers 0.2 SOL: IM 3 + stress 6 = 9 ... but not 0.3 SOL (13.5).
    fund_insurance(&mut env, 10 * USDC).unwrap();
    expect_err(close(&mut env, &b, 300), "HouseUndercapitalized");
    close(&mut env, &b, 200).expect("house takes exposure it can margin");
    let m = market_state(&env);
    assert_eq!(m.house_position_lots, 200);
    // Mark falls: the house long is now losing and below its margin requirement.
    set_time(&mut env.svm, FIX_END + 20);
    set_mark(&mut env, 120 * USDC).unwrap();
    let m = market_state(&env);
    assert!(!math::house_margin_healthy(
        m.insurance_fund, m.house_position_lots, m.house_entry_price_e6, m.current_mark(),
        m.initial_margin_bps, m.max_print_move_bps
    ).unwrap());
    // Increasing the house further is refused...
    expect_err(close(&mut env, &b, 10), "HouseUndercapitalized");
    // ...but a trade that REDUCES |house| is always allowed, even while house margin is tight.
    close(&mut env, &a, 150).expect("risk-reducing close accepted");
    assert_eq!(market_state(&env).house_position_lots, 50);
    // Flipping through zero creates fresh exposure on the other side -> checked again.
    expect_err(close(&mut env, &a, 1_000), "HouseUndercapitalized");
    close(&mut env, &a, 50).expect("flatten the house");
    assert_eq!(market_state(&env).house_position_lots, 0);
    check_invariants(&env, &[&a.pk(), &b.pk()]);
}

#[test]
fn fixing_buckets_enforce_one_observation_each() {
    let mut c = cfg(23);
    c.buckets = 10; // 300s window -> 30s buckets
    let mut env = setup(c);
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    observe_ok(&mut env, 150 * USDC); // bucket 0
    set_time(&mut env.svm, FIX_START + 15);
    let o = env.oracle.insecure_clone();
    expect_err(observe(&mut env, &o, 150 * USDC), "ObservationBucketTaken");
    set_time(&mut env.svm, FIX_START + 29);
    expect_err(observe(&mut env, &o, 150 * USDC), "ObservationBucketTaken");
    set_time(&mut env.svm, FIX_START + 30);
    observe_ok(&mut env, 150 * USDC); // bucket 1
    // Clustering is impossible: 5 observations need 5 distinct 30s buckets (>= 120s spread).
    for k in 2..10 {
        set_time(&mut env.svm, FIX_START + 30 * k);
        observe_ok(&mut env, 150 * USDC);
    }
    let m = market_state(&env);
    assert_eq!(m.observations.len(), 10);
    assert_eq!(m.observation_bucket_mask, (1 << 10) - 1);
    // Every bucket used: the buffer can never fill beyond the bucket count.
    set_time(&mut env.svm, FIX_START + 299);
    expect_err(observe(&mut env, &o, 150 * USDC), "ObservationBucketTaken");
    set_time(&mut env.svm, FIX_END);
    publish(&mut env).expect("publish");
    let ts: Vec<i64> = market_state(&env).observations.iter().map(|x| x.ts - FIX_START).collect();
    assert_eq!(ts, (0..10).map(|k| 30 * k).collect::<Vec<_>>());
}

#[test]
fn pyth_bucket_uses_publish_time_and_short_window_scales() {
    // Short 60s demo-style window with 6 buckets of 10s, Pyth mode.
    let mut c = cfg(24);
    c.oracle_mode = OracleMode::Pyth;
    c.ref_price = 72 * USDC;
    c.buckets = 30;
    let mut env = setup(c);
    set_time(&mut env.svm, FIX_START);
    start_fixing(&mut env).unwrap();
    let px = Pubkey::new_unique();
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_200_000_000, 1_000_000, FIX_START + 1, false);
    set_time(&mut env.svm, FIX_START + 3);
    observe_pyth(&mut env, px).expect("bucket 0 by publish time");
    // Newer publish time, but still inside bucket 0 (FIX_START..+9): rejected.
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_200_000_000, 1_000_000, FIX_START + 9, false);
    set_time(&mut env.svm, FIX_START + 15);
    expect_err(observe_pyth(&mut env, px), "ObservationBucketTaken");
    put_pyth(&mut env.svm, px, PYTH_RECEIVER_ID, SOL_FEED, 7_200_000_000, 1_000_000, FIX_START + 14, false);
    set_time(&mut env.svm, FIX_START + 16);
    observe_pyth(&mut env, px).expect("bucket 1");
}

/// Deterministic PRNG for the randomized LiteSVM scenario.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo + 1) as u64)) as i64
    }
}

#[test]
fn randomized_long_short_and_cash_conservation() {
    for seed in 1..=4u64 {
        let mut rng = Rng(seed * 7919);
        let mut env = setup(cfg(100 + seed));
        let traders: Vec<Trader> = (0..4).map(|_| new_trader(&mut env, 1_000 * USDC)).collect();
        let liq = new_trader(&mut env, 5_000 * USDC);
        let mut owners: Vec<Pubkey> = traders.iter().map(|t| t.pk()).collect();
        owners.push(liq.pk());
        let refs: Vec<&Pubkey> = owners.iter().collect();

        // Random two-sided basis book; rejected orders (self-trade etc.) revert atomically.
        for _ in 0..10 {
            let t = &traders[rng.range(0, 3) as usize];
            let side = if rng.range(0, 1) == 0 { Side::Bid } else { Side::Ask };
            let _ = place(&mut env, t, side, rng.range(-50, 50), rng.range(10, 2_000) as u64);
            check_invariants(&env, &refs);
        }
        let print = rng.range(140, 160) as u64 * USDC;
        fix_and_publish(&mut env, &[print; 5]);
        let fills = book_state(&env).fills;
        assert!(!fills.is_empty(), "seed {seed}: scenario must produce fills");
        eprintln!("seed {seed}: {} fills", fills.len());
        for f in &fills {
            convert(&mut env, f.fill_id, &f.long_owner, &f.short_owner).expect("convert");
            check_invariants(&env, &refs);
        }
        assert_eq!(market_state(&env).phase, Phase::Converted);
        fund_insurance(&mut env, 500 * USDC).unwrap();

        // Random marks, closes against the house and liquidation attempts.
        for step in 0..12 {
            set_time(&mut env.svm, FIX_END + 10 + step);
            let mark = rng.range(120, 180) as u64 * USDC;
            set_mark(&mut env, mark).unwrap();
            let t = &traders[rng.range(0, 3) as usize];
            let pos = margin_state(&env, &t.pk()).open_position_size.unsigned_abs();
            if pos > 0 {
                let _ = close(&mut env, t, rng.range(1, pos as i64) as u64);
            }
            for t in &traders {
                let _ = liquidate(&mut env, &liq, &t.pk());
            }
            check_invariants(&env, &refs);
            let r = solvency(&env, &refs);
            assert!(r.solvent, "seed {seed} step {step}: {r:?}");
            if step == 11 { eprintln!("seed {seed}: house {} insurance {}", market_state(&env).house_position_lots, market_state(&env).insurance_fund); }
            let m = market_state(&env);
            let net: i64 = m.house_position_lots + owners.iter().map(|o| margin_state(&env, o).open_position_size).sum::<i64>();
            assert_eq!(net, 0);
            assert_eq!(m.long_open_interest_lots, m.short_open_interest_lots);
        }
    }
}
