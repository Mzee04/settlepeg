//! End-to-end SettlePeg lifecycle on LiteSVM against the compiled SBF program.
use {
    anchor_lang::{
        prelude::{Clock, Pubkey},
        solana_program::{instruction::Instruction, system_program},
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    litesvm::LiteSVM,
    settlepeg::{state::*, ID as PROGRAM_ID},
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

struct Env {
    svm: LiteSVM,
    payer: Keypair,
    mint: Pubkey,
    market: Pubkey,
    book: Pubkey,
    vault: Pubkey,
    oracle: Keypair,
}

fn token_program() -> Pubkey {
    anchor_spl::token::ID
}

fn put_mint(svm: &mut LiteSVM, mint: Pubkey, authority: Pubkey) {
    let mut d = vec![0u8; 82];
    d[0..4].copy_from_slice(&1u32.to_le_bytes());
    d[4..36].copy_from_slice(authority.as_ref());
    d[36..44].copy_from_slice(&(1_000_000_000 * USDC).to_le_bytes());
    d[44] = 6;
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

fn token_amount(svm: &LiteSVM, addr: &Pubkey) -> u64 {
    let a = svm.get_account(addr).unwrap();
    u64::from_le_bytes(a.data[64..72].try_into().unwrap())
}

fn set_time(svm: &mut LiteSVM, ts: i64) {
    let mut c = svm.get_sysvar::<Clock>();
    c.unix_timestamp = ts;
    svm.set_sysvar::<Clock>(&c);
}

fn next_slot(svm: &mut LiteSVM) {
    let c = svm.get_sysvar::<Clock>();
    let ts = c.unix_timestamp;
    svm.warp_to_slot(c.slot + 1);
    set_time(svm, ts);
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

fn setup() -> Env {
    let mut svm = LiteSVM::new();
    let bytes = include_bytes!(concat!(env!("CARGO_TARGET_TMPDIR"), "/../deploy/settlepeg.so"));
    svm.add_program(PROGRAM_ID, bytes).unwrap();
    set_time(&mut svm, T0);
    let payer = Keypair::new();
    svm.airdrop(&payer.pubkey(), 100_000_000_000).unwrap();
    let oracle = Keypair::new();
    svm.airdrop(&oracle.pubkey(), 1_000_000_000).unwrap();
    let mint = Pubkey::new_unique();
    put_mint(&mut svm, mint, payer.pubkey());

    let market_id = 1u64;
    let market = Pubkey::find_program_address(&[MARKET_SEED, &market_id.to_le_bytes()], &PROGRAM_ID).0;
    let book = Pubkey::find_program_address(&[BOOK_SEED, market.as_ref()], &PROGRAM_ID).0;
    let vault = Pubkey::find_program_address(&[VAULT_SEED, market.as_ref()], &PROGRAM_ID).0;

    let params = MarketParams {
        market_id,
        base_symbol: *b"SOL\0\0\0\0\0",
        quote_symbol: *b"USD\0\0\0\0\0",
        tick_size_e6: TICK,
        max_basis_ticks: 500,
        margin_ref_price_e6: 150 * USDC,
        initial_margin_bps: 1_000,
        maintenance_margin_bps: 500,
        liquidation_fee_bps: 100,
        fixing_start_ts: FIX_START,
        fixing_end_ts: FIX_END,
        min_observations: 5,
        max_deviation_bps: 200,
        oracle_authority: oracle.pubkey(),
    };
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::InitializeMarket { params }.data(),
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
    let mut env = Env { svm, payer, mint, market, book, vault, oracle };
    let payer = env.payer.insecure_clone();
    send(&mut env.svm, ix, &payer, &[]).expect("initialize_market");
    env
}

struct Trader {
    kp: Keypair,
    ata: Pubkey,
}

fn new_trader(env: &mut Env, deposit: u64) -> Trader {
    let kp = Keypair::new();
    env.svm.airdrop(&kp.pubkey(), 1_000_000_000).unwrap();
    let ata = Pubkey::new_unique();
    put_token_account(&mut env.svm, ata, env.mint, kp.pubkey(), 10_000 * USDC);
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::OpenMarginAccount {}.data(),
        settlepeg::accounts::OpenMarginAccount {
            owner: kp.pubkey(),
            market: env.market,
            margin_account: margin_pda(&env.market, &kp.pubkey()),
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, ix, &kp, &[]).expect("open margin");
    let t = Trader { kp, ata };
    if deposit > 0 {
        { let ix = collateral_ix(env, &t, deposit, true); send(&mut env.svm, ix, &t.kp, &[]) }.expect("deposit");
    }
    t
}

fn collateral_ix(env: &Env, t: &Trader, amount: u64, deposit: bool) -> Instruction {
    let accounts = settlepeg::accounts::MoveCollateral {
        owner: t.kp.pubkey(),
        market: env.market,
        margin_account: margin_pda(&env.market, &t.kp.pubkey()),
        collateral_mint: env.mint,
        vault: env.vault,
        user_token: t.ata,
        token_program: token_program(),
    }
    .to_account_metas(None);
    let data = if deposit {
        settlepeg::instruction::DepositCollateral { amount }.data()
    } else {
        settlepeg::instruction::WithdrawCollateral { amount }.data()
    };
    Instruction::new_with_bytes(PROGRAM_ID, &data, accounts)
}

fn place(env: &mut Env, t: &Trader, side: Side, basis_ticks: i64, qty: u64) -> Result<Vec<String>, String> {
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::PlaceTasOrder { side, basis_ticks, qty }.data(),
        settlepeg::accounts::PlaceTasOrder {
            owner: t.kp.pubkey(),
            market: env.market,
            book: env.book,
            margin_account: margin_pda(&env.market, &t.kp.pubkey()),
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, ix, &t.kp, &[])
}

fn cancel(env: &mut Env, t: &Trader, order_id: u64) -> Result<Vec<String>, String> {
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::CancelTasOrder { order_id }.data(),
        settlepeg::accounts::CancelTasOrder {
            owner: t.kp.pubkey(),
            market: env.market,
            book: env.book,
            margin_account: margin_pda(&env.market, &t.kp.pubkey()),
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, ix, &t.kp, &[])
}

fn observe(env: &mut Env, signer: &Keypair, price_e6: u64) -> Result<Vec<String>, String> {
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::RecordObservation { price_e6 }.data(),
        settlepeg::accounts::RecordObservation { oracle_authority: signer.pubkey(), market: env.market }
            .to_account_metas(None),
    );
    let payer = env.payer.insecure_clone();
    send(&mut env.svm, ix, &payer, &[signer])
}

fn crank_ix<T: InstructionData>(env: &Env, data: T, publish: bool) -> Instruction {
    let metas = if publish {
        settlepeg::accounts::PublishOfficialPrint { cranker: env.payer.pubkey(), market: env.market }
            .to_account_metas(None)
    } else {
        settlepeg::accounts::StartFixing { cranker: env.payer.pubkey(), market: env.market }.to_account_metas(None)
    };
    Instruction::new_with_bytes(PROGRAM_ID, &data.data(), metas)
}

fn convert(env: &mut Env, fill_id: u64, long: &Pubkey, short: &Pubkey) -> Result<Vec<String>, String> {
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::ConvertFill { fill_id }.data(),
        settlepeg::accounts::ConvertFill {
            cranker: env.payer.pubkey(),
            market: env.market,
            book: env.book,
            long_account: margin_pda(&env.market, long),
            short_account: margin_pda(&env.market, short),
        }
        .to_account_metas(None),
    );
    let payer = env.payer.insecure_clone();
    send(&mut env.svm, ix, &payer, &[])
}

fn liquidate(env: &mut Env, liq: &Trader, target: &Pubkey) -> Result<Vec<String>, String> {
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::LiquidatePosition {}.data(),
        settlepeg::accounts::LiquidatePosition {
            liquidator: liq.kp.pubkey(),
            market: env.market,
            liquidator_account: margin_pda(&env.market, &liq.kp.pubkey()),
            target_account: margin_pda(&env.market, target),
        }
        .to_account_metas(None),
    );
    send(&mut env.svm, ix, &liq.kp, &[])
}

#[test]
fn full_tas_lifecycle() {
    let mut env = setup();
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Quoting);
    assert_eq!(m.official_print_e6, 0, "print must not exist while quoting");
    let mpl = m.margin_per_lot().unwrap();
    assert_eq!(mpl, 15_500); // (150 + 5) * 10% / 1000 lots

    let alice = new_trader(&mut env, 100 * USDC);
    let bob = new_trader(&mut env, 100 * USDC);
    let carol = new_trader(&mut env, 100 * USDC);
    let dave = new_trader(&mut env, 1_000 * USDC);
    let eve = new_trader(&mut env, 8 * USDC);
    assert_eq!(token_amount(&env.svm, &env.vault), 1_308 * USDC);

    // ---- Two-sided basis book BEFORE any print exists ----
    place(&mut env, &alice, Side::Ask, 10, 1_000).expect("alice ask +10"); // order 1, seq 1
    expect_err(place(&mut env, &alice, Side::Bid, 15, 100), "SelfTrade");
    place(&mut env, &bob, Side::Ask, 10, 1_000).expect("bob ask +10"); // same price as alice, later in time
    place(&mut env, &bob, Side::Ask, 20, 500).expect("bob ask +20");
    expect_err(place(&mut env, &bob, Side::Ask, 501, 1), "BasisOutOfRange");
    expect_err(place(&mut env, &eve, Side::Bid, -5, 1_000), "InsufficientMargin");

    let b = book_state(&env);
    assert_eq!(b.asks.len(), 3);
    let alice_order = b.asks.iter().find(|o| o.owner == alice.kp.pubkey()).unwrap().clone();
    let bob_orders: Vec<_> = b.asks.iter().filter(|o| o.owner == bob.kp.pubkey()).cloned().collect();
    let bob_p10 = bob_orders.iter().find(|o| o.basis_ticks == 10).unwrap().clone();
    let bob_p20 = bob_orders.iter().find(|o| o.basis_ticks == 20).unwrap().clone();
    assert!(alice_order.seq < bob_p10.seq);

    // Carol lifts 1,500 lots up to +20: must take +10 first (price), alice before bob (FIFO).
    place(&mut env, &carol, Side::Bid, 20, 1_500).expect("carol bid +20");
    let b = book_state(&env);
    assert_eq!(b.fills.len(), 2);
    assert_eq!(
        (b.fills[0].short_owner, b.fills[0].qty, b.fills[0].basis_ticks),
        (alice.kp.pubkey(), 1_000, 10),
        "FIFO: alice was first at +10"
    );
    assert_eq!((b.fills[1].short_owner, b.fills[1].qty, b.fills[1].basis_ticks), (bob.kp.pubkey(), 500, 10));
    assert!(b.bids.is_empty(), "carol fully filled, nothing rests");
    let bob_left = b.asks.iter().find(|o| o.order_id == bob_p10.order_id).unwrap();
    assert_eq!(bob_left.remaining, 500);
    assert!(b.asks.iter().any(|o| o.order_id == bob_p20.order_id), "+20 untouched (price priority)");

    // Cancel a resting order releases its reserve; strangers can't cancel it.
    let bob_reserved_before = margin_state(&env, &bob.kp.pubkey()).reserved_margin;
    expect_err(cancel(&mut env, &alice, bob_p20.order_id), "NotOrderOwner");
    cancel(&mut env, &bob, bob_p20.order_id).expect("bob cancels +20");
    let bob_m = margin_state(&env, &bob.kp.pubkey());
    assert_eq!(bob_reserved_before - bob_m.reserved_margin, 500 * mpl);
    expect_err(cancel(&mut env, &bob, bob_p20.order_id), "OrderNotFound");

    // Dave rests a bid at -5 (does not cross +10 asks).
    place(&mut env, &dave, Side::Bid, -5, 200).expect("dave bid -5");
    // Eve (thin account) lifts bob's remaining 500 @ +10.
    place(&mut env, &eve, Side::Bid, 10, 500).expect("eve bid +10");
    let b = book_state(&env);
    assert_eq!(b.fills.len(), 3);
    assert_eq!((b.fills[2].long_owner, b.fills[2].short_owner, b.fills[2].qty), (eve.kp.pubkey(), bob.kp.pubkey(), 500));
    assert_eq!(b.bids.len(), 1);
    assert!(b.asks.is_empty());
    let m = market_state(&env);
    assert_eq!(m.official_print_e6, 0, "still no print: trades happened against the FUTURE print");

    // ---- Fixing ----
    let payer = env.payer.insecure_clone();
    expect_err(
        { let ix = crank_ix(&env, settlepeg::instruction::StartFixing {}, false); send(&mut env.svm, ix, &payer, &[]) },
        "FixingNotStarted",
    );
    set_time(&mut env.svm, FIX_START + 1);
    expect_err(place(&mut env, &alice, Side::Ask, 0, 10), "QuotingClosed");
    { let ix = crank_ix(&env, settlepeg::instruction::StartFixing {}, false); send(&mut env.svm, ix, &payer, &[]) }.expect("start fixing");
    assert_eq!(market_state(&env).phase, Phase::Fixing);
    expect_err(place(&mut env, &alice, Side::Ask, 0, 10), "WrongPhase");

    // Only the declared oracle may observe.
    let mallory = Keypair::new();
    env.svm.airdrop(&mallory.pubkey(), 1_000_000_000).unwrap();
    expect_err(observe(&mut env, &mallory, 150 * USDC), "Unauthorized");

    let oracle = env.oracle.insecure_clone();
    let window = [
        150_000_000u64,
        150_100_000,
        149_900_000,
        300_000_000, // one-slot manipulation spike (2x)
        150_050_000,
        149_950_000,
    ];
    for (i, p) in window.iter().enumerate() {
        next_slot(&mut env.svm);
        set_time(&mut env.svm, FIX_START + 10 + 30 * i as i64);
        observe(&mut env, &oracle, *p).expect("observation");
        if i == 0 {
            expect_err(observe(&mut env, &oracle, 150_000_001), "DuplicateObservationSlot");
        }
    }
    let payer = env.payer.insecure_clone();
    expect_err(
        { let ix = crank_ix(&env, settlepeg::instruction::PublishOfficialPrint {}, true); send(&mut env.svm, ix, &payer, &[]) },
        "FixingWindowOpen",
    );
    next_slot(&mut env.svm);
    set_time(&mut env.svm, FIX_END);
    expect_err(observe(&mut env, &oracle, 150 * USDC), "OutsideFixingWindow");

    { let ix = crank_ix(&env, settlepeg::instruction::PublishOfficialPrint {}, true); send(&mut env.svm, ix, &payer, &[]) }
        .expect("publish official print");
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Printed);
    assert_eq!(m.official_print_e6, 150_000_000, "spike rejected: print = mean of inliers");
    assert_eq!((m.print_inliers, m.print_rejected), (5, 1));
    let naive_mean = window.iter().sum::<u64>() / window.len() as u64;
    assert!(naive_mean > 170_000_000, "a naive TWAP would have been hijacked to {naive_mean}");
    assert_ne!(m.window_hash, [0u8; 32]);
    let locked_print = m.official_print_e6;
    let locked_hash = m.window_hash;

    // ---- Restatement must be rejected ----
    next_slot(&mut env.svm);
    expect_err(
        { let ix = crank_ix(&env, settlepeg::instruction::PublishOfficialPrint {}, true); send(&mut env.svm, ix, &payer, &[]) },
        "PrintAlreadyPublished",
    );
    expect_err(observe(&mut env, &oracle, 10 * USDC), "WrongPhase");
    let m = market_state(&env);
    assert_eq!((m.official_print_e6, m.window_hash), (locked_print, locked_hash));

    // ---- Convert fills at official_print + basis ----
    let b = book_state(&env);
    let (f1, f2, f3) = (b.fills[0].clone(), b.fills[1].clone(), b.fills[2].clone());
    expect_err(convert(&mut env, f1.fill_id, &dave.kp.pubkey(), &alice.kp.pubkey()), "CounterpartyMismatch");
    convert(&mut env, f1.fill_id, &f1.long_owner, &f1.short_owner).expect("convert f1");
    expect_err(convert(&mut env, f1.fill_id, &f1.long_owner, &f1.short_owner), "FillAlreadyConverted");
    convert(&mut env, f2.fill_id, &f2.long_owner, &f2.short_owner).expect("convert f2");
    assert_eq!(market_state(&env).phase, Phase::Printed);
    convert(&mut env, f3.fill_id, &f3.long_owner, &f3.short_owner).expect("convert f3");

    let expected_entry = 150_000_000 + 10 * TICK; // 150.10
    let b = book_state(&env);
    assert!(b.fills.iter().all(|f| f.converted && f.entry_price_e6 == expected_entry));
    let m = market_state(&env);
    assert_eq!(m.phase, Phase::Converted);
    assert_eq!(m.open_interest_lots, 2_000);

    let ca = margin_state(&env, &carol.kp.pubkey());
    let al = margin_state(&env, &alice.kp.pubkey());
    let bo = margin_state(&env, &bob.kp.pubkey());
    let ev = margin_state(&env, &eve.kp.pubkey());
    assert_eq!((ca.open_position_size, ca.entry_price_e6, ca.reserved_margin), (1_500, expected_entry, 0));
    assert_eq!((al.open_position_size, al.entry_price_e6, al.reserved_margin), (-1_000, expected_entry, 0));
    assert_eq!((bo.open_position_size, bo.entry_price_e6, bo.reserved_margin), (-1_000, expected_entry, 0));
    assert_eq!((ev.open_position_size, ev.entry_price_e6, ev.reserved_margin), (500, expected_entry, 0));
    let dv = margin_state(&env, &dave.kp.pubkey());
    assert_eq!(dv.reserved_margin, 200 * mpl, "dave's unmatched bid still reserved");
    assert_eq!(
        ca.open_position_size + al.open_position_size + bo.open_position_size + ev.open_position_size,
        0,
        "zero-sum"
    );

    // ---- Post-print mark move + liquidation ----
    expect_err(
        {
            let ix = Instruction::new_with_bytes(
                PROGRAM_ID,
                &settlepeg::instruction::UpdatePostPrintMark { mark_e6: 138 * USDC }.data(),
                settlepeg::accounts::UpdateMark { oracle_authority: mallory.pubkey(), market: env.market }
                    .to_account_metas(None),
            );
            send(&mut env.svm, ix, &mallory, &[])
        },
        "Unauthorized",
    );
    expect_err(liquidate(&mut env, &dave, &eve.kp.pubkey()), "AccountHealthy");
    let ix = Instruction::new_with_bytes(
        PROGRAM_ID,
        &settlepeg::instruction::UpdatePostPrintMark { mark_e6: 138 * USDC }.data(),
        settlepeg::accounts::UpdateMark { oracle_authority: oracle.pubkey(), market: env.market }
            .to_account_metas(None),
    );
    send(&mut env.svm, ix, &payer, &[&oracle]).expect("mark -> 138");

    expect_err(liquidate(&mut env, &dave, &carol.kp.pubkey()), "AccountHealthy");
    // Self-liquidation is blocked by Anchor's duplicate-mutable-account guard (handler check is defense in depth).
    expect_err(liquidate(&mut env, &dave, &dave.kp.pubkey()), "ConstraintDuplicateMutableAccount");
    liquidate(&mut env, &dave, &eve.kp.pubkey()).expect("liquidate eve");

    let ev = margin_state(&env, &eve.kp.pubkey());
    let dv = margin_state(&env, &dave.kp.pubkey());
    let ca = margin_state(&env, &carol.kp.pubkey());
    // eve: realized 0.5 * (138 - 150.10) = -6.05; fee 1% of 69 = 0.69 -> 8 - 6.05 - 0.69 = 1.26
    assert_eq!(ev.open_position_size, 0);
    assert_eq!(ev.realized_pnl, -6_050_000);
    assert_eq!(ev.collateral_balance, 1_260_000);
    assert_eq!((dv.open_position_size, dv.entry_price_e6), (500, 138 * USDC));
    assert_eq!(dv.collateral_balance, 1_000 * USDC as i64 + 690_000);
    assert_eq!(ca.open_position_size, 1_500, "healthy account survives");
    assert_eq!(market_state(&env).bad_debt, 0);

    // ---- Withdrawals respect margin ----
    let before = token_amount(&env.svm, &alice.ata);
    expect_err({ let ix = collateral_ix(&env, &alice, 100 * USDC, false); send(&mut env.svm, ix, &alice.kp, &[]) }, "InsufficientMargin");
    { let ix = collateral_ix(&env, &alice, 50 * USDC, false); send(&mut env.svm, ix, &alice.kp, &[]) }.expect("alice withdraw 50");
    assert_eq!(token_amount(&env.svm, &alice.ata), before + 50 * USDC);

    // Dave cancels his unmatched bid after the print: reserve released.
    let dave_order = book_state(&env).bids[0].order_id;
    cancel(&mut env, &dave, dave_order).expect("dave cancels");
    assert_eq!(margin_state(&env, &dave.kp.pubkey()).reserved_margin, 0);
}
