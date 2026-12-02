/**
 * SettlePeg live full-loop proof (devnet).
 *
 * Section A  lifecycle  – authority-signed fixing with a 2x spike, sequential conversion, insurance-covered
 *                         liquidation, reduce-only closes against the house, withdrawals.
 * Section B  abort      – too few observations → permissionless abort → fills voided → 100% refunds.
 * Section C  pyth       – permissionless fixing from the live, fully-verified Pyth SOL/USD account.
 * Section D  live       – a Pyth-mode market left in Quoting for judges (seeded two-sided book, faucet mint).
 * Section E  demo       – a short-duration Pyth market (quoting closes ~60 min after creation, 10-min
 *                         fixing window) on the same faucet mint. Re-create any time:
 *                           MERGE=1 SECTIONS=E npm run proof:devnet
 *
 * Every confirmed signature (+ Explorer link) is written to docs/<cluster>-proof.json.
 *   RPC_URL=https://api.devnet.solana.com CLUSTER=devnet tsx scripts/devnet-proof.ts
 */
import {
  Connection, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction, LAMPORTS_PER_SOL,
  ComputeBudgetProgram,
} from "@solana/web3.js";
import { createMint, getMint, getOrCreateAssociatedTokenAccount, mintTo } from "@solana/spl-token";
import fs from "node:fs";
import path from "node:path";
import {
  PROGRAM_ID, PYTH_SOL_USD_ACCOUNT, SOL_USD_FEED_ID, marketPda, bookPda, vaultPda, marginPda, initializeMarketIx,
  openMarginIx, collateralIx, fundInsuranceIx, placeTasOrderIx, cancelTasOrderIx, releaseOrderIx, startFixingIx,
  recordObservationIx, recordPythObservationIx, publishOfficialPrintIx, abortFixingIx, convertFillIx, voidFillIx,
  updateMarkIx, updateMarkFromPythIx, closePositionIx, liquidateIx, decodeMarket, decodeBook, decodeMargin,
  decodePythPrice, fmtUsd, computeOfficialPrint, bigReplacer, bigReviver, ABORT_REASONS, observationBucket, bucketTaken,
  type MarketParams, type MarketState, type OracleModeName,
} from "../app/src/lib/settlepeg.ts";

const CLUSTER = process.env.CLUSTER ?? "devnet";
const RPC_URL = process.env.RPC_URL ?? "https://api.devnet.solana.com";
const ROOT = path.resolve(import.meta.dirname, "..");
const DEPLOYER_PATH = process.env.DEPLOYER ?? path.join(ROOT, ".keys/devnet-deployer.json");
const OUT = path.join(ROOT, "docs", `${CLUSTER}-proof.json`);
const ONLY = (process.env.SECTIONS ?? "A,B,C,D,E").split(",");
const USDC = 1_000_000n;
const TICK = 10_000n; // $0.01 per basis tick

// Retry transient network failures (devnet RPC connect timeouts) at the HTTP layer.
const retryingFetch: typeof fetch = async (input, init) => {
  let lastErr: unknown;
  for (let i = 0; i < 6; i++) {
    try {
      return await fetch(input, init);
    } catch (e) {
      lastErr = e;
      await new Promise((r) => setTimeout(r, 1500 * (i + 1)));
    }
  }
  throw lastErr;
};
const conn = new Connection(RPC_URL, { commitment: "confirmed", fetch: retryingFetch as any });
const loadKp = (p: string) => Keypair.fromSecretKey(Uint8Array.from(JSON.parse(fs.readFileSync(p, "utf8"))));
const deployer = loadKp(DEPLOYER_PATH);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const q = CLUSTER === "devnet" ? "?cluster=devnet" : `?cluster=custom&customUrl=${encodeURIComponent(RPC_URL)}`;
const explorer = (sig: string) => `https://explorer.solana.com/tx/${sig}${q}`;
const addrLink = (a: string) => `https://explorer.solana.com/address/${a}${q}`;

interface Step {
  step: number; section: string; phase: string; label: string; signature: string; explorer: string; ok: boolean;
  expectFailure?: boolean; error?: string; slot?: number; detail?: Record<string, unknown>;
}
let steps: Step[] = [];
let stepNo = 0;
let proof: Record<string, unknown> = { sections: {} as Record<string, unknown> };
// MERGE=1 keeps previously recorded sections and re-runs only those listed in SECTIONS.
if (process.env.MERGE === "1" && fs.existsSync(OUT)) {
  const prev = JSON.parse(fs.readFileSync(OUT, "utf8"), bigReviver) as Record<string, unknown> & { steps: Step[] };
  steps = prev.steps.filter((st) => !ONLY.includes(st.section));
  stepNo = steps.reduce((a, st) => Math.max(a, st.step), 0);
  const { steps: _drop, ...rest } = prev;
  void _drop;
  proof = rest;
}
const sections = () => proof.sections as Record<string, Record<string, unknown>>;

function save() {
  fs.mkdirSync(path.dirname(OUT), { recursive: true });
  fs.writeFileSync(OUT, JSON.stringify({ ...proof, steps }, bigReplacer, 2));
}

async function send(
  section: string, phase: string, label: string, ixs: TransactionInstruction[], signers: Keypair[],
  opts: { expectFailure?: string; detail?: Record<string, unknown> } = {},
) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await sendOnce(section, phase, label, ixs, signers, opts);
    } catch (e) {
      const msg = String(e);
      const transient = /block height exceeded|timed out|429|fetch failed|ECONNRESET|Blockhash not found/i.test(msg);
      if (!transient || attempt >= 3) throw e;
      console.log(`     transient error (${msg.slice(0, 80)}), retrying…`);
      await sleep(2000);
    }
  }
}

async function sendOnce(
  section: string, phase: string, label: string, ixs: TransactionInstruction[], signers: Keypair[],
  opts: { expectFailure?: string; detail?: Record<string, unknown> },
) {
  const payer = signers[0];
  const tx = new Transaction().add(
    ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }),
    ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 5_000 }),
    ...ixs,
  );
  const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash("confirmed");
  tx.recentBlockhash = blockhash;
  tx.feePayer = payer.publicKey;
  tx.sign(...signers);
  // Expected-failure txs skip preflight so the rejection itself lands onchain as verifiable proof.
  const sig = await conn.sendRawTransaction(tx.serialize(), { skipPreflight: !!opts.expectFailure, maxRetries: 5 });
  let res: { value: { err: unknown } };
  try {
    res = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
  } catch (e) {
    // Some RPC paths throw the raw TransactionError instead of returning it.
    if (e && typeof e === "object" && "InstructionError" in (e as object)) res = { value: { err: e } };
    else throw e;
  }
  let error: string | undefined;
  let slot: number | undefined;
  for (let i = 0; i < 12; i++) {
    const t = await conn.getTransaction(sig, { commitment: "confirmed", maxSupportedTransactionVersion: 0 });
    if (t) {
      slot = t.slot;
      if (t.meta?.err) {
        const line = t.meta.logMessages?.find((l) => l.includes("Error Code:"));
        error = line ? line.replace(/^.*Error Code: /, "").replace(/\. Error Number.*$/, "") : JSON.stringify(t.meta.err);
      }
      break;
    }
    await sleep(500);
  }
  if (!error && res.value.err) error = JSON.stringify(res.value.err);
  const ok = !error;
  stepNo += 1;
  steps.push({ step: stepNo, section, phase, label, signature: sig, explorer: explorer(sig), ok, expectFailure: !!opts.expectFailure, error, slot, detail: opts.detail });
  save();
  const want = opts.expectFailure ? new RegExp(opts.expectFailure) : null;
  const tag = want ? (error && want.test(error) ? "REJECTED (expected)" : "UNEXPECTED") : ok ? "OK" : "FAILED";
  console.log(`[${String(stepNo).padStart(3)}] ${section} ${tag.padEnd(20)} ${label}${error ? `  <${error}>` : ""}\n      ${explorer(sig)}`);
  if (want && !(error && want.test(error))) throw new Error(`expected ${opts.expectFailure}, got ${error ?? "success"}`);
  if (!opts.expectFailure && !ok) throw new Error(`${label} failed: ${error}`);
  return sig;
}

const fetchMarket = async (market: PublicKey) => decodeMarket((await conn.getAccountInfo(market, "confirmed"))!.data);
const fetchBook = async (market: PublicKey) => decodeBook((await conn.getAccountInfo(bookPda(market), "confirmed"))!.data);
const fetchMargin = async (market: PublicKey, owner: PublicKey) => decodeMargin((await conn.getAccountInfo(marginPda(market, owner), "confirmed"))!.data);
const fetchPyth = async () => decodePythPrice((await conn.getAccountInfo(PYTH_SOL_USD_ACCOUNT, "confirmed"))!.data);
async function chainTime() {
  const slot = await conn.getSlot("confirmed");
  return (await conn.getBlockTime(slot)) ?? Math.floor(Date.now() / 1000);
}
async function waitUntilChainTime(ts: number, why: string) {
  for (;;) {
    const now = await chainTime();
    if (now >= ts) { process.stdout.write("\n"); return; }
    process.stdout.write(`\r      waiting ${ts - now}s for ${why}…   `);
    await sleep(Math.min(4000, (ts - now) * 1000));
  }
}

/** Wait until the chain clock is inside the fixing-window bucket after the last used one. */
async function waitForNextBucket(m: MarketState) {
  const start = Number(m.fixingStartTs), len = Number(m.fixingEndTs - m.fixingStartTs), n = m.observationBuckets;
  const last = m.observations.length ? observationBucket(m, m.observations.at(-1)!.ts)! : -1;
  const next = last + 1;
  const minGap = m.observations.length ? Number(m.observations.at(-1)!.ts) + m.minObservationIntervalSecs : 0;
  await waitUntilChainTime(Math.max(start + Math.ceil((next * len) / n), minGap), `fixing bucket ${next}/${n}`);
}

function baseParams(marketId: bigint, oracleMode: OracleModeName, refE6: bigint, fixingStartTs: number, fixSecs: number, over: Partial<MarketParams> = {}): MarketParams {
  return {
    marketId, baseSymbol: "SOL", quoteSymbol: "USD", tickSizeE6: TICK, maxBasisTicks: 500n, marginRefPriceE6: refE6,
    maxPrintMoveBps: 2_000, initialMarginBps: 1_000, maintenanceMarginBps: 500, liquidationFeeBps: 100,
    insuranceFeeShareBps: 5_000, fixingStartTs: BigInt(fixingStartTs), fixingEndTs: BigInt(fixingStartTs + fixSecs),
    minObservations: 5, minObservationIntervalSecs: 6, maxDeviationBps: 200, oracleMode,
    oracleAuthority: deployer.publicKey, pythFeedId: SOL_USD_FEED_ID, maxOracleAgeSecs: 60, maxConfBps: 100,
    maxMarkAgeSecs: 900, maxHouseExposureLots: 2_000n, observationBuckets: 5, ...over,
  };
}

type Traders = Record<string, Keypair>;
async function prepareTraders(section: string, names: string[], mint: PublicKey, lamports = 0.02) {
  const t: Traders = Object.fromEntries(names.map((n) => [n, Keypair.generate()]));
  fs.writeFileSync(path.join(ROOT, `.keys/proof-traders-${CLUSTER}-${section}.json`),
    JSON.stringify(Object.fromEntries(names.map((n) => [n, Array.from(t[n].secretKey)]))));
  await send(section, "Setup", `Fund throwaway accounts (${lamports} SOL each): ${names.join(", ")}`,
    names.map((n) => SystemProgram.transfer({ fromPubkey: deployer.publicKey, toPubkey: t[n].publicKey, lamports: Math.round(lamports * LAMPORTS_PER_SOL) })),
    [deployer]);
  const atas: Record<string, PublicKey> = {};
  for (const n of names) {
    const ata = await getOrCreateAssociatedTokenAccount(conn, deployer, mint, t[n].publicKey, false, "confirmed");
    atas[n] = ata.address;
    await mintTo(conn, deployer, mint, ata.address, deployer, 1_000n * USDC, [], { commitment: "confirmed" });
  }
  return { t, atas };
}

function describeMarket(market: PublicKey, marketId: bigint, t: Traders, extra: Record<string, unknown> = {}) {
  return {
    marketId: marketId.toString(), market: market.toBase58(), marketExplorer: addrLink(market.toBase58()),
    book: bookPda(market).toBase58(), vault: vaultPda(market).toBase58(),
    traders: Object.fromEntries(Object.entries(t).map(([n, k]) => [n, { owner: k.publicKey.toBase58(), margin: marginPda(market, k.publicKey).toBase58() }])),
    ...extra,
  };
}

async function snapshot(market: PublicKey, t: Traders) {
  const margins: Record<string, unknown> = {};
  for (const [n, k] of Object.entries(t)) margins[n] = await fetchMargin(market, k.publicKey);
  return { finalMarket: await fetchMarket(market), finalBook: await fetchBook(market), finalMargins: margins };
}

// ======================================================================================
// Section A — full lifecycle (authority fixing with spike)
// ======================================================================================
async function sectionA(mint: PublicKey, idBase: bigint) {
  const S = "A";
  const names = ["alice", "bob", "carol", "charlie", "liquidator"];
  const { t, atas } = await prepareTraders(S, names, mint);
  const marketId = idBase + 1n;
  const market = marketPda(marketId);
  const now = await chainTime();
  const fixingStartTs = now + 80;
  // 8 predetermined buckets of ~9.4s: one observation per bucket, so observations must span the window.
  const p = baseParams(marketId, "Authority", 150n * USDC, fixingStartTs, 75, { observationBuckets: 8, minObservationIntervalSecs: 1 });
  sections().lifecycle = describeMarket(market, marketId, t, { terms: p, title: "Full TAS lifecycle (authority oracle, spike-resistant fixing)" });
  await send(S, "Setup", "initialize_market SOL-USD TAS · envelope $120–$180 · fixing window declared up front",
    [initializeMarketIx(deployer.publicKey, mint, p)], [deployer], { detail: { fixingStartTs, fixingEndTs: fixingStartTs + 75 } });
  // charlie posts exactly the 0.3 SOL pre-print reserve (23.50 USDC/SOL incl. worst-case basis loss).
  const deposits: Record<string, bigint> = { alice: 100n * USDC, bob: 100n * USDC, carol: 100n * USDC, charlie: 7_050_000n, liquidator: 1000n * USDC };
  for (const n of names) {
    await send(S, "Setup", `${n}: open margin account + deposit ${fmtUsd(deposits[n])} USDC`,
      [openMarginIx(t[n].publicKey, market), collateralIx(t[n].publicKey, market, mint, atas[n], deposits[n], true)], [t[n]]);
  }
  const Q = "Quoting";
  const m0 = await fetchMarket(market);
  if (m0.officialPrintE6 !== 0n) throw new Error("print must not exist yet");
  await send(S, Q, "alice ASK +10 ticks × 1.0 SOL (order #1)", [placeTasOrderIx(t.alice.publicKey, market, "Ask", 10, 1000)], [t.alice]);
  await send(S, Q, "alice BID +15 × 0.1 crosses her own ask", [placeTasOrderIx(t.alice.publicKey, market, "Bid", 15, 100)], [t.alice], { expectFailure: "SelfTrade" });
  await send(S, Q, "bob ASK +10 × 1.0 SOL (order #2, same price, later)", [placeTasOrderIx(t.bob.publicKey, market, "Ask", 10, 1000)], [t.bob]);
  await send(S, Q, "bob ASK +20 × 0.5 SOL (order #3)", [placeTasOrderIx(t.bob.publicKey, market, "Ask", 20, 500)], [t.bob]);
  await send(S, Q, "bob ASK +501 ticks (beyond max basis)", [placeTasOrderIx(t.bob.publicKey, market, "Ask", 501, 100)], [t.bob], { expectFailure: "BasisOutOfRange" });
  await send(S, Q, "carol BID 5 lots (dust, below 10-lot minimum)", [placeTasOrderIx(t.carol.publicKey, market, "Bid", 0, 5)], [t.carol], { expectFailure: "OrderTooSmall" });
  const preprintBookBefore = await fetchBook(market);
  await send(S, Q, "carol BID +15 × 1.5 SOL → fills alice 1.0 (FIFO #1) + bob 0.5 (FIFO #2) at +10", [placeTasOrderIx(t.carol.publicKey, market, "Bid", 15, 1500)], [t.carol]);
  await send(S, Q, "charlie BID +10 × 0.3 SOL → fills bob 0.3 at +10 (7.05 USDC collateral)", [placeTasOrderIx(t.charlie.publicKey, market, "Bid", 10, 300)], [t.charlie]);
  await send(S, Q, "bob cancels order #3 while quoting is open", [cancelTasOrderIx(t.bob.publicKey, market, 3)], [t.bob]);
  const preprintBook = await fetchBook(market);
  (sections().lifecycle as Record<string, unknown>).preprintBook = preprintBook;
  (sections().lifecycle as Record<string, unknown>).bookBeforeTakers = preprintBookBefore;

  await waitUntilChainTime(fixingStartTs, "fixing cutoff");
  await send(S, "Cutoff", "liquidator ASK after the cutoff", [placeTasOrderIx(t.liquidator.publicKey, market, "Ask", 0, 100)], [t.liquidator], { expectFailure: "QuotingClosed" });
  await send(S, "Fixing", "start_fixing (permissionless crank)", [startFixingIx(deployer.publicKey, market)], [deployer]);
  await send(S, "Fixing", "bob tries to cancel resting order #2 during Fixing", [cancelTasOrderIx(t.bob.publicKey, market, 2)], [t.bob], { expectFailure: "WrongPhase" });
  const prices = [150_000_000n, 150_100_000n, 300_000_000n, 149_900_000n, 150_050_000n, 149_950_000n];
  for (const [i, px] of prices.entries()) {
    await waitForNextBucket(await fetchMarket(market));
    await send(S, "Fixing", `observation ${i + 1}: $${fmtUsd(px)}${px === 300_000_000n ? "  ← 2× single-slot spike" : ""}`,
      [recordObservationIx(deployer.publicKey, market, px)], [deployer], { detail: { priceE6: px } });
    if (i === 0) {
      const mb = await fetchMarket(market);
      const b0 = observationBucket(mb, mb.observations[0].ts);
      if (observationBucket(mb, BigInt(await chainTime()) + 2n) === b0) {
        await send(S, "Fixing", "second observation in the same predetermined bucket", [recordObservationIx(deployer.publicKey, market, 150_000_000n)], [deployer], { expectFailure: "ObservationBucketTaken" });
      }
    }
  }
  await send(S, "Fixing", "publish before window end", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer], { expectFailure: "FixingWindowOpen" });
  await waitUntilChainTime(fixingStartTs + 75, "fixing window end");
  await send(S, "Printed", "publish_official_print (permissionless, deterministic)", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer]);
  const mp = await fetchMarket(market);
  const naive = prices.reduce((a, b) => a + b, 0n) / BigInt(prices.length);
  const off = computeOfficialPrint(mp.observations.map((o) => o.priceE6), mp.maxDeviationBps)!;
  if (off.print !== mp.officialPrintE6) throw new Error("offchain mirror disagrees with onchain print");
  (sections().lifecycle as Record<string, unknown>).officialPrint = {
    officialPrintE6: mp.officialPrintE6, medianE6: mp.printMedianE6, inliers: mp.printInliers, rejected: mp.printRejected,
    naiveMeanE6: naive, windowHash: mp.windowHash, printSlot: mp.printSlot, observations: mp.observations,
  };
  console.log(`      OFFICIAL PRINT $${fmtUsd(mp.officialPrintE6)} (naive mean would be $${fmtUsd(naive)})`);
  await send(S, "Printed", "restatement attempt: publish again", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer], { expectFailure: "PrintAlreadyPublished" });

  const book = await fetchBook(market);
  const pkOf = (s: string) => new PublicKey(s);
  const f2 = book.fills[1];
  await send(S, "Printed", "convert fill #2 before #1", [convertFillIx(deployer.publicKey, market, 2, pkOf(f2.longOwner), pkOf(f2.shortOwner))], [deployer], { expectFailure: "OutOfOrderConversion" });
  await send(S, "Printed", "bob withdraw while conversions are in flight", [collateralIx(t.bob.publicKey, market, mint, atas.bob, 1n, false)], [t.bob], { expectFailure: "WrongPhase" });
  const mPrinted = await fetchMarket(market);
  if (mPrinted.postPrintMarkE6 !== 0n || mPrinted.markTs !== 0n) throw new Error("publish must not stamp a live mark");
  const [first, ...rest] = book.fills;
  await send(S, "Converted", `convert_fill #${first.fillId}: ${fmtUsd(first.qty * 1000n, 3)} SOL @ print ${first.basisTicks >= 0n ? "+" : ""}${first.basisTicks} ticks`,
    [convertFillIx(deployer.publicKey, market, first.fillId, pkOf(first.longOwner), pkOf(first.shortOwner))], [deployer], { detail: { fillId: first.fillId } });
  await send(S, "Printed", "liquidate charlie while conversions are still pending (phase Printed)", [liquidateIx(t.liquidator.publicKey, market, t.charlie.publicKey)], [t.liquidator], { expectFailure: "WrongPhase" });
  for (const f of rest) {
    await send(S, "Converted", `convert_fill #${f.fillId}: ${fmtUsd(f.qty * 1000n, 3)} SOL @ print ${f.basisTicks >= 0n ? "+" : ""}${f.basisTicks} ticks`,
      [convertFillIx(deployer.publicKey, market, f.fillId, pkOf(f.longOwner), pkOf(f.shortOwner))], [deployer], { detail: { fillId: f.fillId } });
  }
  await send(S, "Converted", "release_order: return reserve of bob's unfilled order #2 (permissionless)", [releaseOrderIx(deployer.publicKey, market, t.bob.publicKey, 2)], [deployer]);
  const depAta = (await getOrCreateAssociatedTokenAccount(conn, deployer, mint, deployer.publicKey, false, "confirmed")).address;
  await mintTo(conn, deployer, mint, depAta, deployer, 1_000n * USDC, [], { commitment: "confirmed" });
  // The historical print is NOT a live mark: everything mark-dependent waits for a fresh post-window mark.
  await send(S, "Risk", "liquidate before any post-print mark (print is historical)", [liquidateIx(t.liquidator.publicKey, market, t.charlie.publicKey)], [t.liquidator], { expectFailure: "PostPrintMarkRequired" });
  await send(S, "Risk", "carol close before any post-print mark", [closePositionIx(t.carol.publicKey, market, 500)], [t.carol], { expectFailure: "PostPrintMarkRequired" });
  await send(S, "Risk", "bob withdraw (open position) before any post-print mark", [collateralIx(t.bob.publicKey, market, mint, atas.bob, 1n, false)], [t.bob], { expectFailure: "PostPrintMarkRequired" });
  await send(S, "Risk", "fund_insurance 50 USDC (the house's only capital)", [fundInsuranceIx(deployer.publicKey, market, mint, depAta, 50n * USDC)], [deployer]);
  await send(S, "Risk", "independent post-window mark → $125.00", [updateMarkIx(deployer.publicKey, market, 125n * USDC)], [deployer], { detail: { markE6: 125n * USDC } });
  await send(S, "Risk", "liquidate healthy alice", [liquidateIx(t.liquidator.publicKey, market, t.alice.publicKey)], [t.liquidator], { expectFailure: "AccountHealthy" });
  await send(S, "Risk", "charlie tries to close while insolvent", [closePositionIx(t.charlie.publicKey, market, 300)], [t.charlie], { expectFailure: "InsolventUseLiquidation" });
  await send(S, "Risk", "permissionless liquidation of charlie (shortfall covered by insurance)", [liquidateIx(t.liquidator.publicKey, market, t.charlie.publicKey)], [t.liquidator]);
  await send(S, "Close", "carol reduce-only close 0.5 SOL vs the house at mark", [closePositionIx(t.carol.publicKey, market, 500)], [t.carol]);
  await send(S, "Close", "bob closes his full 0.8 SOL short (profit)", [closePositionIx(t.bob.publicKey, market, 800)], [t.bob]);
  const bm = await fetchMargin(market, t.bob.publicKey);
  await send(S, "Close", `bob withdraws everything: ${fmtUsd(bm.collateralBalance)} USDC`, [collateralIx(t.bob.publicKey, market, mint, atas.bob, bm.collateralBalance, false)], [t.bob]);
  Object.assign(sections().lifecycle, await snapshot(market, t));
}

// ======================================================================================
// Section B — abort path
// ======================================================================================
async function sectionB(mint: PublicKey, idBase: bigint) {
  const S = "B";
  const names = ["dana", "erin"];
  const { t, atas } = await prepareTraders(S, names, mint);
  const marketId = idBase + 2n;
  const market = marketPda(marketId);
  const fixingStartTs = (await chainTime()) + 45;
  const p = baseParams(marketId, "Authority", 150n * USDC, fixingStartTs, 30, { observationBuckets: 5 });
  sections().abort = describeMarket(market, marketId, t, { terms: p, title: "Abort path: no valid print → fills voided, full refunds" });
  await send(S, "Setup", "initialize_market (abort demo)", [initializeMarketIx(deployer.publicKey, mint, p)], [deployer]);
  for (const n of names) {
    await send(S, "Setup", `${n}: open margin + deposit 50 USDC`,
      [openMarginIx(t[n].publicKey, market), collateralIx(t[n].publicKey, market, mint, atas[n], 50n * USDC, true)], [t[n]]);
  }
  await send(S, "Quoting", "dana ASK 0 × 1.0 SOL", [placeTasOrderIx(t.dana.publicKey, market, "Ask", 0, 1000)], [t.dana]);
  await send(S, "Quoting", "erin BID +5 × 1.5 SOL → 1.0 matched, 0.5 resting (order #2)", [placeTasOrderIx(t.erin.publicKey, market, "Bid", 5, 1500)], [t.erin]);
  await waitUntilChainTime(fixingStartTs, "fixing start");
  await send(S, "Fixing", "start_fixing", [startFixingIx(deployer.publicKey, market)], [deployer]);
  await send(S, "Fixing", "observation 1 of 5 required", [recordObservationIx(deployer.publicKey, market, 150n * USDC)], [deployer]);
  await sleep(7000);
  await send(S, "Fixing", "observation 2 of 5 required (oracle then goes silent)", [recordObservationIx(deployer.publicKey, market, 150n * USDC)], [deployer]);
  await waitUntilChainTime(fixingStartTs + 30, "fixing window end");
  await send(S, "Aborted", "publish with only 2 observations", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer], { expectFailure: "NotEnoughObservations" });
  await send(S, "Aborted", "abort_fixing (permissionless: no valid print can exist)", [abortFixingIx(deployer.publicKey, market)], [deployer]);
  await send(S, "Aborted", "void_fill #1: release both reserves", [voidFillIx(deployer.publicKey, market, 1, t.erin.publicKey, t.dana.publicKey)], [deployer]);
  await send(S, "Aborted", "erin cancels resting order #2 (allowed after abort)", [cancelTasOrderIx(t.erin.publicKey, market, 2)], [t.erin]);
  for (const n of names) {
    await send(S, "Refund", `${n} withdraws the full 50 USDC`, [collateralIx(t[n].publicKey, market, mint, atas[n], 50n * USDC, false)], [t[n]]);
  }
  const mk = await fetchMarket(market);
  const vault = await conn.getTokenAccountBalance(vaultPda(market));
  Object.assign(sections().abort, await snapshot(market, t), { abortReason: ABORT_REASONS[mk.abortReason], vaultAfter: vault.value.amount });
}

// ======================================================================================
// Section C — Pyth-driven fixing
// ======================================================================================
async function sectionC(mint: PublicKey, idBase: bigint) {
  const S = "C";
  const names = ["frank", "grace"];
  const { t, atas } = await prepareTraders(S, names, mint);
  const live = await fetchPyth();
  const ref = (live.priceE6 / 1_000_000n) * 1_000_000n;
  const marketId = idBase + 3n;
  const market = marketPda(marketId);
  const fixingStartTs = (await chainTime()) + 50;
  const FIX = Number(process.env.PYTH_FIX_SECONDS ?? 360);
  // 12 predetermined 30s buckets (Pyth devnet publishes roughly every 30s); bucketed by publish time.
  const p = baseParams(marketId, "Pyth", ref, fixingStartTs, FIX, { minObservations: 4, minObservationIntervalSecs: 10, maxDeviationBps: 100, observationBuckets: 12 });
  sections().pyth = describeMarket(market, marketId, t, { terms: p, pythAccount: PYTH_SOL_USD_ACCOUNT.toBase58(), title: "Permissionless fixing from live Pyth SOL/USD" });
  await send(S, "Setup", `initialize_market Pyth mode · ref $${fmtUsd(ref)} · feed SOL/USD`, [initializeMarketIx(deployer.publicKey, mint, p)], [deployer]);
  for (const n of names) {
    await send(S, "Setup", `${n}: open margin + deposit 100 USDC`,
      [openMarginIx(t[n].publicKey, market), collateralIx(t[n].publicKey, market, mint, atas[n], 100n * USDC, true)], [t[n]]);
  }
  await send(S, "Quoting", "frank ASK −3 ticks × 2.0 SOL", [placeTasOrderIx(t.frank.publicKey, market, "Ask", -3, 2000)], [t.frank]);
  await send(S, "Quoting", "grace BID −3 × 2.0 SOL → matched before the print exists", [placeTasOrderIx(t.grace.publicKey, market, "Bid", -3, 2000)], [t.grace]);
  await waitUntilChainTime(fixingStartTs, "fixing start");
  await send(S, "Fixing", "start_fixing", [startFixingIx(deployer.publicKey, market)], [deployer]);
  await send(S, "Fixing", "authority-signed price on a Pyth market", [recordObservationIx(deployer.publicKey, market, ref)], [deployer], { expectFailure: "WrongOracleMode" });
  const pythObs: Record<string, unknown>[] = [];
  let lastPub = 0, lastObsTs = 0, shownBucketTaken = false;
  for (let i = 0; i < 5; ) {
    const now = await chainTime();
    if (now >= fixingStartTs + FIX - 3) break;
    const pp = await fetchPyth();
    const mk = await fetchMarket(market);
    const b = observationBucket(mk, BigInt(pp.publishTime));
    const fresh = pp.publishTime > lastPub && pp.publishTime >= fixingStartTs && now - lastObsTs >= 11 && now - pp.publishTime < 50;
    if (!fresh || b === null) { await sleep(2500); continue; }
    if (bucketTaken(mk, b)) {
      // A newer Pyth update whose publish time falls in an already-used bucket: refused onchain.
      if (!shownBucketTaken) {
        shownBucketTaken = true;
        await send(S, "Fixing", `newer Pyth update (publish ${pp.publishTime}) in already-used bucket ${b}`,
          [recordPythObservationIx(deployer.publicKey, market, PYTH_SOL_USD_ACCOUNT)], [deployer], { expectFailure: "ObservationBucketTaken|OracleNotNewer" });
      }
      await sleep(2500); continue;
    }
    await send(S, "Fixing", `record_pyth_observation ${i + 1}: Pyth SOL/USD $${fmtUsd(pp.priceE6, 4)} (publish ${pp.publishTime}, bucket ${b})`,
      [recordPythObservationIx(deployer.publicKey, market, PYTH_SOL_USD_ACCOUNT)], [deployer], { detail: { priceE6: pp.priceE6, publishTime: pp.publishTime, bucket: b } });
    const after = await fetchMarket(market);
    lastPub = Number(after.lastOraclePublishTime);
    lastObsTs = Number(after.observations.at(-1)!.ts);
    pythObs.push({ priceE6: after.observations.at(-1)!.priceE6, publishTime: lastPub, slot: after.observations.at(-1)!.slot });
    if (i === 0) {
      await send(S, "Fixing", "immediately replay the same Pyth update", [recordPythObservationIx(deployer.publicKey, market, PYTH_SOL_USD_ACCOUNT)], [deployer], { expectFailure: "OracleNotNewer|ObservationTooSoon|ObservationBucketTaken" });
    }
    i += 1;
  }
  await waitUntilChainTime(fixingStartTs + FIX, "fixing window end");
  await send(S, "Printed", "publish_official_print from Pyth observations", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer]);
  const mk = await fetchMarket(market);
  const book = await fetchBook(market);
  const f = book.fills[0];
  await send(S, "Converted", `convert_fill #1 at print ${fmtUsd(mk.officialPrintE6, 4)} − 3 ticks`, [convertFillIx(deployer.publicKey, market, 1, new PublicKey(f.longOwner), new PublicKey(f.shortOwner))], [deployer], { detail: { fillId: 1 } });
  await send(S, "Risk", "grace close before a post-window mark exists", [closePositionIx(t.grace.publicKey, market, 500)], [t.grace], { expectFailure: "PostPrintMarkRequired" });
  // The live mark must come from a Pyth update published strictly AFTER the fixing window.
  const fixEnd = Number(mk.fixingEndTs);
  for (;;) { const pp = await fetchPyth(); if (pp.publishTime > fixEnd && pp.publishTime > Number(mk.lastOraclePublishTime)) break; await sleep(2500); }
  await send(S, "Risk", "update_mark_from_pyth (permissionless, publish time after the window)", [updateMarkFromPythIx(deployer.publicKey, market, PYTH_SOL_USD_ACCOUNT)], [deployer]);
  await send(S, "Close", "grace close 0.5 SOL while the insurance fund (house capital) is empty", [closePositionIx(t.grace.publicKey, market, 500)], [t.grace], { expectFailure: "HouseUndercapitalized" });
  const depAtaC = (await getOrCreateAssociatedTokenAccount(conn, deployer, mint, deployer.publicKey, false, "confirmed")).address;
  await mintTo(conn, deployer, mint, depAtaC, deployer, 100n * USDC, [], { commitment: "confirmed" });
  await send(S, "Close", "fund_insurance 50 USDC", [fundInsuranceIx(deployer.publicKey, market, mint, depAtaC, 50n * USDC)], [deployer]);
  await send(S, "Close", "grace close 0.5 SOL vs the house (house equity covers IM + 20% stress)", [closePositionIx(t.grace.publicKey, market, 500)], [t.grace]);
  await send(S, "Close", "frank close 0.5 SOL (offsets the house: risk-reducing)", [closePositionIx(t.frank.publicKey, market, 500)], [t.frank]);
  Object.assign(sections().pyth, await snapshot(market, t), { pythObservations: pythObs });
}

/** Faucet test-USDC mint: reuse FAUCET_MINT (Vercel env) when its authority is the faucet key. */
async function faucetMint(faucet: Keypair): Promise<PublicKey> {
  const want = process.env.FAUCET_MINT ?? (proof.live as { collateralMint?: string } | undefined)?.collateralMint;
  if (want) {
    try {
      const mi = await getMint(conn, new PublicKey(want), "confirmed");
      if (mi.mintAuthority?.equals(faucet.publicKey) && mi.decimals === 6) return mi.address;
    } catch { /* create a new one */ }
  }
  return createMint(conn, deployer, faucet.publicKey, null, 6, undefined, { commitment: "confirmed" });
}

// ======================================================================================
// Section D — live judge market
// ======================================================================================
async function sectionD(idBase: bigint) {
  const S = "D";
  const faucetPath = path.join(ROOT, ".keys/faucet-mint-authority.json");
  if (!fs.existsSync(faucetPath)) fs.writeFileSync(faucetPath, JSON.stringify(Array.from(Keypair.generate().secretKey)));
  const faucet = loadKp(faucetPath);
  if ((await conn.getBalance(faucet.publicKey)) < 1 * LAMPORTS_PER_SOL) {
    await send(S, "Setup", "fund faucet authority (pays new users' token accounts + fee SOL)",
      [SystemProgram.transfer({ fromPubkey: deployer.publicKey, toPubkey: faucet.publicKey, lamports: 1.5 * LAMPORTS_PER_SOL })], [deployer]);
  }
  const mint = await faucetMint(faucet);
  console.log(`      faucet test-USDC mint ${mint.toBase58()} (authority ${faucet.publicKey.toBase58()})`);
  const names = ["maker_a", "maker_b"];
  const t: Traders = Object.fromEntries(names.map((n) => [n, Keypair.generate()]));
  fs.writeFileSync(path.join(ROOT, `.keys/live-makers-${CLUSTER}.json`), JSON.stringify(Object.fromEntries(names.map((n) => [n, Array.from(t[n].secretKey)]))));
  await send(S, "Setup", "fund makers", names.map((n) => SystemProgram.transfer({ fromPubkey: deployer.publicKey, toPubkey: t[n].publicKey, lamports: 0.03 * LAMPORTS_PER_SOL })), [deployer]);
  const atas: Record<string, PublicKey> = {};
  for (const n of [...names, "deployer"]) {
    const owner = n === "deployer" ? deployer.publicKey : t[n].publicKey;
    atas[n] = (await getOrCreateAssociatedTokenAccount(conn, deployer, mint, owner, false, "confirmed")).address;
    await mintTo(conn, deployer, mint, atas[n], faucet, 5_000n * USDC, [], { commitment: "confirmed" });
  }
  const live = await fetchPyth();
  const ref = (live.priceE6 / 1_000_000n) * 1_000_000n;
  const marketId = idBase + 4n;
  const market = marketPda(marketId);
  const fixingStartTs = Date.UTC(2026, 11, 16, 0, 0, 0) / 1000; // 16 Dec 2026 00:00 UTC, after judging
  const p = baseParams(marketId, "Pyth", ref, fixingStartTs, 900, {
    maxPrintMoveBps: 5_000, minObservations: 5, minObservationIntervalSecs: 30, maxDeviationBps: 200,
    maxMarkAgeSecs: 300, maxHouseExposureLots: 50_000n, observationBuckets: 15, // 60s buckets
  });
  await send(S, "Setup", `initialize live Pyth market · ref $${fmtUsd(ref)} · fixing 2026-12-16 00:00–00:15 UTC`, [initializeMarketIx(deployer.publicKey, mint, p)], [deployer]);
  await send(S, "Setup", "fund_insurance 1,000 test USDC", [fundInsuranceIx(deployer.publicKey, market, mint, atas.deployer, 1_000n * USDC)], [deployer]);
  for (const n of names) {
    await send(S, "Setup", `${n}: open margin + deposit 1,000 test USDC`,
      [openMarginIx(t[n].publicKey, market), collateralIx(t[n].publicKey, market, mint, atas[n], 1_000n * USDC, true)], [t[n]]);
  }
  for (const [n, side, ticks] of [["maker_a", "Ask", 5], ["maker_a", "Ask", 15], ["maker_a", "Ask", 40], ["maker_b", "Bid", -5], ["maker_b", "Bid", -15], ["maker_b", "Bid", -40]] as const) {
    await send(S, "Quoting", `${n} ${side.toUpperCase()} ${ticks > 0 ? "+" : ""}${ticks} ticks × 2.0 SOL`, [placeTasOrderIx(t[n].publicKey, market, side, ticks, 2000)], [t[n]]);
  }
  proof.live = {
    ...describeMarket(market, marketId, t), collateralMint: mint.toBase58(), faucetAuthority: faucet.publicKey.toBase58(),
    pythAccount: PYTH_SOL_USD_ACCOUNT.toBase58(), fixingStartTs, fixingEndTs: fixingStartTs + 900, terms: p,
  };
}

// ======================================================================================
// Section E — short-duration demo market (same faucet mint as D)
// ======================================================================================
async function sectionE(idBase: bigint) {
  const S = "E";
  const faucet = loadKp(path.join(ROOT, ".keys/faucet-mint-authority.json"));
  const mint = await faucetMint(faucet);
  const names = ["demo_maker_a", "demo_maker_b"];
  const t: Traders = Object.fromEntries(names.map((n) => [n, Keypair.generate()]));
  fs.writeFileSync(path.join(ROOT, `.keys/demo-makers-${CLUSTER}.json`), JSON.stringify(Object.fromEntries(names.map((n) => [n, Array.from(t[n].secretKey)]))));
  await send(S, "Setup", "fund demo makers", names.map((n) => SystemProgram.transfer({ fromPubkey: deployer.publicKey, toPubkey: t[n].publicKey, lamports: 0.03 * LAMPORTS_PER_SOL })), [deployer]);
  const atas: Record<string, PublicKey> = {};
  for (const n of [...names, "deployer"]) {
    const owner = n === "deployer" ? deployer.publicKey : t[n].publicKey;
    atas[n] = (await getOrCreateAssociatedTokenAccount(conn, deployer, mint, owner, false, "confirmed")).address;
    await mintTo(conn, deployer, mint, atas[n], faucet, 3_000n * USDC, [], { commitment: "confirmed" });
  }
  const live = await fetchPyth();
  const ref = (live.priceE6 / 1_000_000n) * 1_000_000n;
  const marketId = idBase + 5n;
  const market = marketPda(marketId);
  const QUOTE_MIN = Number(process.env.DEMO_QUOTE_MINUTES ?? 60);
  const FIX_SECS = 600;
  const fixingStartTs = (await chainTime()) + QUOTE_MIN * 60;
  const p = baseParams(marketId, "Pyth", ref, fixingStartTs, FIX_SECS, {
    maxPrintMoveBps: 2_000, minObservations: 5, minObservationIntervalSecs: 20, maxDeviationBps: 200,
    maxMarkAgeSecs: 300, maxHouseExposureLots: 20_000n, observationBuckets: 10, // 60s buckets
  });
  const when = new Date(fixingStartTs * 1000).toISOString().slice(0, 16).replace("T", " ");
  await send(S, "Setup", `initialize demo Pyth market · ref $${fmtUsd(ref)} · fixing ${when} UTC (+${QUOTE_MIN} min, 10-min window)`, [initializeMarketIx(deployer.publicKey, mint, p)], [deployer]);
  await send(S, "Setup", "fund_insurance 1,000 test USDC", [fundInsuranceIx(deployer.publicKey, market, mint, atas.deployer, 1_000n * USDC)], [deployer]);
  for (const n of names) {
    await send(S, "Setup", `${n}: open margin + deposit 1,000 test USDC`,
      [openMarginIx(t[n].publicKey, market), collateralIx(t[n].publicKey, market, mint, atas[n], 1_000n * USDC, true)], [t[n]]);
  }
  for (const [n, side, ticks] of [["demo_maker_a", "Ask", 3], ["demo_maker_a", "Ask", 10], ["demo_maker_b", "Bid", -3], ["demo_maker_b", "Bid", -10]] as const) {
    await send(S, "Quoting", `${n} ${side.toUpperCase()} ${ticks > 0 ? "+" : ""}${ticks} ticks × 2.0 SOL`, [placeTasOrderIx(t[n].publicKey, market, side, ticks, 2000)], [t[n]]);
  }
  proof.demo = {
    ...describeMarket(market, marketId, t), collateralMint: mint.toBase58(), faucetAuthority: faucet.publicKey.toBase58(),
    pythAccount: PYTH_SOL_USD_ACCOUNT.toBase58(), fixingStartTs, fixingEndTs: fixingStartTs + FIX_SECS, terms: p,
    createdAt: new Date().toISOString(),
  };
  save();
}

async function main() {
  console.log(`SettlePeg proof on ${CLUSTER} (${RPC_URL})\nprogram ${PROGRAM_ID.toBase58()}\ndeployer ${deployer.publicKey.toBase58()}`);
  const prog = await conn.getAccountInfo(PROGRAM_ID);
  if (!prog?.executable) throw new Error("program not deployed on this cluster");
  const bal = await conn.getBalance(deployer.publicKey);
  console.log(`deployer balance ${(bal / LAMPORTS_PER_SOL).toFixed(4)} SOL`);
  if (bal < 1 * LAMPORTS_PER_SOL) throw new Error("deployer needs >= 1 SOL");
  const merging = process.env.MERGE === "1" && !!proof.collateralMint;
  Object.assign(proof, merging ? { rerunAt: new Date().toISOString() } : {
    version: 2, cluster: CLUSTER, rpc: CLUSTER === "devnet" ? "https://api.devnet.solana.com" : RPC_URL,
    programId: PROGRAM_ID.toBase58(), programExplorer: addrLink(PROGRAM_ID.toBase58()),
    oracleAuthority: deployer.publicKey.toBase58(), startedAt: new Date().toISOString(),
  });
  const mint = merging ? new PublicKey(String(proof.collateralMint))
    : await createMint(conn, deployer, deployer.publicKey, null, 6, undefined, { commitment: "confirmed" });
  proof.collateralMint = mint.toBase58();
  console.log(`mock USDC mint ${mint.toBase58()}`);
  const idBase = BigInt(Math.floor(Date.now() / 1000)) * 10n;
  if (ONLY.includes("A")) await sectionA(mint, idBase);
  if (ONLY.includes("B")) await sectionB(mint, idBase);
  if (ONLY.includes("C")) await sectionC(mint, idBase);
  if (ONLY.includes("D")) await sectionD(idBase);
  if (ONLY.includes("E")) await sectionE(idBase);
  proof.finishedAt = new Date().toISOString();
  save();
  const okCount = steps.filter((s) => s.ok).length;
  const rej = steps.filter((s) => s.expectFailure).length;
  console.log(`\nDONE: ${steps.length} transactions (${okCount} succeeded, ${rej} expected rejections) → ${OUT}`);
}

main().catch((e) => { console.error(e); save(); process.exit(1); });
