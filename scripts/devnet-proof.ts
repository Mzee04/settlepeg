/**
 * SettlePeg live full-loop proof.
 * Runs the whole Trade-at-Settlement lifecycle against the deployed program and records every
 * confirmed signature (+ Explorer link) in docs/<cluster>-proof.json.
 *
 *   RPC_URL=https://api.devnet.solana.com CLUSTER=devnet tsx scripts/devnet-proof.ts
 */
import {
  Connection, Keypair, PublicKey, SystemProgram, Transaction, TransactionInstruction, LAMPORTS_PER_SOL,
  ComputeBudgetProgram,
} from "@solana/web3.js";
import { createMint, getOrCreateAssociatedTokenAccount, mintTo } from "@solana/spl-token";
import fs from "node:fs";
import path from "node:path";
import {
  PROGRAM_ID, marketPda, bookPda, vaultPda, marginPda, initializeMarketIx, openMarginIx, collateralIx,
  placeTasOrderIx, cancelTasOrderIx, startFixingIx, recordObservationIx, publishOfficialPrintIx, convertFillIx,
  updateMarkIx, liquidateIx, decodeMarket, decodeBook, decodeMargin, fmtUsd,
} from "../app/src/lib/settlepeg.ts";

const CLUSTER = process.env.CLUSTER ?? "devnet";
const RPC_URL = process.env.RPC_URL ?? "https://api.devnet.solana.com";
const ROOT = path.resolve(import.meta.dirname, "..");
const DEPLOYER_PATH = process.env.DEPLOYER ?? path.join(ROOT, ".keys/devnet-deployer.json");
const OUT = path.join(ROOT, "docs", `${CLUSTER}-proof.json`);
const USDC = 1_000_000;
const TICK = 10_000; // $0.01 per basis tick
const QUOTE_SECONDS = Number(process.env.QUOTE_SECONDS ?? 75);
const FIX_SECONDS = Number(process.env.FIX_SECONDS ?? 40);

const conn = new Connection(RPC_URL, "confirmed");
const load = (p: string) => Keypair.fromSecretKey(Uint8Array.from(JSON.parse(fs.readFileSync(p, "utf8"))));
const deployer = load(DEPLOYER_PATH);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const explorer = (sig: string) =>
  CLUSTER === "devnet" ? `https://explorer.solana.com/tx/${sig}?cluster=devnet`
  : `https://explorer.solana.com/tx/${sig}?cluster=custom&customUrl=${encodeURIComponent(RPC_URL)}`;
const addrLink = (a: string) =>
  CLUSTER === "devnet" ? `https://explorer.solana.com/address/${a}?cluster=devnet`
  : `https://explorer.solana.com/address/${a}?cluster=custom&customUrl=${encodeURIComponent(RPC_URL)}`;

interface Step { step: number; phase: string; label: string; signature: string; explorer: string; ok: boolean; expectFailure?: boolean; error?: string; slot?: number; detail?: Record<string, unknown> }
const steps: Step[] = [];
let stepNo = 0;
const proof: Record<string, unknown> = {};

function save() {
  fs.mkdirSync(path.dirname(OUT), { recursive: true });
  fs.writeFileSync(OUT, JSON.stringify({ ...proof, steps }, null, 2));
}

async function send(
  phase: string, label: string, ixs: TransactionInstruction[], signers: Keypair[],
  opts: { expectFailure?: string; detail?: Record<string, unknown> } = {},
) {
  const payer = signers[0];
  const tx = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }), ...ixs);
  const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash("confirmed");
  tx.recentBlockhash = blockhash;
  tx.feePayer = payer.publicKey;
  tx.sign(...signers);
  // Expected-failure txs skip preflight so the rejection itself lands on-chain as verifiable proof.
  const sig = await conn.sendRawTransaction(tx.serialize(), { skipPreflight: !!opts.expectFailure, maxRetries: 5 });
  const res = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
  let error: string | undefined;
  let slot: number | undefined;
  for (let i = 0; i < 10; i++) {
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
  steps.push({ step: stepNo, phase, label, signature: sig, explorer: explorer(sig), ok, expectFailure: !!opts.expectFailure, error, slot, detail: opts.detail });
  save();
  const tag = opts.expectFailure ? (error?.includes(opts.expectFailure) ? "REJECTED (expected)" : "UNEXPECTED") : ok ? "OK" : "FAILED";
  console.log(`[${String(stepNo).padStart(2)}] ${tag.padEnd(20)} ${label}${error ? `  <${error}>` : ""}\n     ${explorer(sig)}`);
  if (opts.expectFailure && !error?.includes(opts.expectFailure)) throw new Error(`expected ${opts.expectFailure}, got ${error ?? "success"}`);
  if (!opts.expectFailure && !ok) throw new Error(`${label} failed: ${error}`);
  return sig;
}

async function fetchMarket(market: PublicKey) {
  const a = await conn.getAccountInfo(market, "confirmed");
  return decodeMarket(a!.data);
}
async function fetchBook(market: PublicKey) {
  const a = await conn.getAccountInfo(bookPda(market), "confirmed");
  return decodeBook(a!.data);
}
async function fetchMargin(market: PublicKey, owner: PublicKey) {
  const a = await conn.getAccountInfo(marginPda(market, owner), "confirmed");
  return decodeMargin(a!.data);
}
async function chainTime() {
  const slot = await conn.getSlot("confirmed");
  return (await conn.getBlockTime(slot)) ?? Math.floor(Date.now() / 1000);
}
async function waitUntilChainTime(ts: number, why: string) {
  for (;;) {
    const now = await chainTime();
    if (now >= ts) return;
    process.stdout.write(`\r     waiting ${ts - now}s for ${why}…   `);
    await sleep(Math.min(5000, (ts - now) * 1000));
  }
}

async function main() {
  console.log(`SettlePeg proof on ${CLUSTER} (${RPC_URL})\nprogram ${PROGRAM_ID.toBase58()}\ndeployer ${deployer.publicKey.toBase58()}`);
  const prog = await conn.getAccountInfo(PROGRAM_ID);
  if (!prog?.executable) throw new Error("program not deployed on this cluster");
  const bal = await conn.getBalance(deployer.publicKey);
  console.log(`deployer balance ${(bal / LAMPORTS_PER_SOL).toFixed(4)} SOL`);
  if (bal < 0.3 * LAMPORTS_PER_SOL) throw new Error("deployer needs >= 0.3 SOL");

  // ---------- 1. Setup ----------
  const names = ["alice", "bob", "charlie", "liquidator"] as const;
  const traders = Object.fromEntries(names.map((n) => [n, Keypair.generate()])) as Record<(typeof names)[number], Keypair>;
  fs.mkdirSync(path.join(ROOT, ".keys"), { recursive: true });
  fs.writeFileSync(path.join(ROOT, `.keys/proof-traders-${CLUSTER}.json`),
    JSON.stringify(Object.fromEntries(names.map((n) => [n, Array.from(traders[n].secretKey)]))));

  await send("Setup", "Fund throwaway traders (0.03 SOL each)",
    names.map((n) => SystemProgram.transfer({ fromPubkey: deployer.publicKey, toPubkey: traders[n].publicKey, lamports: 0.03 * LAMPORTS_PER_SOL })),
    [deployer]);

  const mint = await createMint(conn, deployer, deployer.publicKey, null, 6, undefined, { commitment: "confirmed" });
  console.log(`     mock USDC mint ${mint.toBase58()}`);
  const atas: Record<string, PublicKey> = {};
  const deposits = { alice: 100, bob: 100, charlie: 5, liquidator: 100 };
  for (const n of names) {
    const ata = await getOrCreateAssociatedTokenAccount(conn, deployer, mint, traders[n].publicKey, false, "confirmed");
    atas[n] = ata.address;
    await mintTo(conn, deployer, mint, ata.address, deployer, 1_000 * USDC, [], { commitment: "confirmed" });
  }

  const marketId = BigInt(Math.floor(Date.now() / 1000));
  const market = marketPda(marketId);
  const now = await chainTime();
  const fixingStartTs = now + QUOTE_SECONDS;
  const fixingEndTs = fixingStartTs + FIX_SECONDS;
  Object.assign(proof, {
    cluster: CLUSTER, rpc: CLUSTER === "devnet" ? "https://api.devnet.solana.com" : RPC_URL,
    programId: PROGRAM_ID.toBase58(), programExplorer: addrLink(PROGRAM_ID.toBase58()),
    marketId: marketId.toString(), market: market.toBase58(), marketExplorer: addrLink(market.toBase58()),
    book: bookPda(market).toBase58(), vault: vaultPda(market).toBase58(), collateralMint: mint.toBase58(),
    oracleAuthority: deployer.publicKey.toBase58(),
    traders: Object.fromEntries(names.map((n) => [n, { owner: traders[n].publicKey.toBase58(), margin: marginPda(market, traders[n].publicKey).toBase58() }])),
    terms: { tickSizeE6: TICK, maxBasisTicks: 500, marginRefPriceE6: 150 * USDC, initialMarginBps: 1000, maintenanceMarginBps: 500, liquidationFeeBps: 100, fixingStartTs, fixingEndTs, minObservations: 5, maxDeviationBps: 200 },
    startedAt: new Date().toISOString(),
  });

  await send("Setup", "initialize_market SOL-USD TAS (fixing window declared up front)", [
    initializeMarketIx(deployer.publicKey, mint, {
      marketId, baseSymbol: "SOL", quoteSymbol: "USD", tickSizeE6: TICK, maxBasisTicks: 500,
      marginRefPriceE6: 150 * USDC, initialMarginBps: 1000, maintenanceMarginBps: 500, liquidationFeeBps: 100,
      fixingStartTs, fixingEndTs, minObservations: 5, maxDeviationBps: 200, oracleAuthority: deployer.publicKey,
    }),
  ], [deployer], { detail: { fixingStartTs, fixingEndTs } });

  for (const n of names) {
    await send("Setup", `${n}: open margin account + deposit ${deposits[n]} mock USDC`, [
      openMarginIx(traders[n].publicKey, market),
      collateralIx(traders[n].publicKey, market, mint, atas[n], deposits[n] * USDC, true),
    ], [traders[n]]);
  }

  // ---------- 2. Pre-print basis quoting & FIFO ----------
  const m0 = await fetchMarket(market);
  if (m0.officialPrintE6 !== 0) throw new Error("print must not exist yet");
  const Q = "Quoting (no print exists)";
  await send(Q, "bob ASK 1.000 SOL @ +10 ticks (+$0.10 to the future print)", [placeTasOrderIx(traders.bob.publicKey, market, "Ask", 10, 1000)], [traders.bob]);
  await send(Q, "liquidator ASK 0.500 SOL @ +10 ticks (same price, later → FIFO #2)", [placeTasOrderIx(traders.liquidator.publicKey, market, "Ask", 10, 500)], [traders.liquidator]);
  await send(Q, "bob ASK 0.500 SOL @ +20 ticks (worse price)", [placeTasOrderIx(traders.bob.publicKey, market, "Ask", 20, 500)], [traders.bob]);
  await send(Q, "alice BID 1.200 SOL up to +20 → matches bob first (FIFO), then liquidator; +20 untouched",
    [placeTasOrderIx(traders.alice.publicKey, market, "Bid", 20, 1200)], [traders.alice]);
  let book = await fetchBook(market);
  const fifoOk = book.fills[0]?.shortOwner === traders.bob.publicKey.toBase58() && book.fills[0].qty === 1000
    && book.fills[1]?.shortOwner === traders.liquidator.publicKey.toBase58() && book.fills[1].qty === 200
    && book.asks.some((o) => o.basisTicks === 20);
  console.log(`     FIFO/price priority check: ${fifoOk ? "PASS" : "FAIL"}`);
  if (!fifoOk) throw new Error("FIFO check failed");
  const bob20 = book.asks.find((o) => o.basisTicks === 20 && o.owner === traders.bob.publicKey.toBase58())!;
  await send(Q, `bob cancels +20 ask (order #${bob20.orderId}) → reserve released`, [cancelTasOrderIx(traders.bob.publicKey, market, bob20.orderId)], [traders.bob]);
  await send(Q, "alice BID 0.200 SOL @ -5 ticks (rests on book)", [placeTasOrderIx(traders.alice.publicKey, market, "Bid", -5, 200)], [traders.alice]);
  await send(Q, "charlie (thin: 5 USDC) BID 0.300 SOL @ +10 → lifts liquidator's remaining 0.300",
    [placeTasOrderIx(traders.charlie.publicKey, market, "Bid", 10, 300)], [traders.charlie]);
  book = await fetchBook(market);
  proof.preprintBook = book;
  const m1 = await fetchMarket(market);
  console.log(`     ${book.fills.length} fills, ${book.bids.length} bid / ${book.asks.length} ask resting, official print still ${m1.officialPrintE6} (does not exist)`);

  // ---------- 3. Fixing ----------
  await waitUntilChainTime(fixingStartTs, "declared fixing start");
  console.log();
  await send("Fixing", "start_fixing (permissionless, after declared start) → quoting frozen", [startFixingIx(deployer.publicKey, market)], [deployer]);
  await send("Fixing", "late TAS quote after cutoff is rejected on-chain",
    [placeTasOrderIx(traders.alice.publicKey, market, "Ask", 0, 10)], [traders.alice], { expectFailure: "WrongPhase" });
  const window = [150_000_000, 150_100_000, 149_900_000, 300_000_000, 150_050_000, 149_950_000];
  for (const [i, p] of window.entries()) {
    const spike = p === 300_000_000;
    await send("Fixing", `observation #${i + 1}: $${fmtUsd(p)}${spike ? "  ← 2× MANIPULATION SPIKE" : ""}`,
      [recordObservationIx(deployer.publicKey, market, p)], [deployer], { detail: { priceE6: p, spike } });
    await sleep(1500);
  }
  await waitUntilChainTime(fixingEndTs, "fixing window to close");
  console.log();

  // ---------- 4. Official print ----------
  await send("Printed", "publish_official_print (permissionless): median-anchored, outlier-rejected", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer]);
  const m2 = await fetchMarket(market);
  const naive = Math.round(window.reduce((a, b) => a + b, 0) / window.length);
  console.log(`     OFFICIAL PRINT $${fmtUsd(m2.officialPrintE6)} (median $${fmtUsd(m2.printMedianE6)}, ${m2.printInliers} inliers, ${m2.printRejected} rejected) — naive TWAP would be $${fmtUsd(naive)}`);
  proof.officialPrint = { officialPrintE6: m2.officialPrintE6, medianE6: m2.printMedianE6, inliers: m2.printInliers, rejected: m2.printRejected, naiveMeanE6: naive, windowHash: m2.windowHash, printSlot: m2.printSlot, observations: m2.observations };
  await send("Printed", "second publish (restatement attempt) → rejected on-chain", [publishOfficialPrintIx(deployer.publicKey, market)], [deployer], { expectFailure: "PrintAlreadyPublished" });
  const m3 = await fetchMarket(market);
  if (m3.officialPrintE6 !== m2.officialPrintE6 || m3.windowHash !== m2.windowHash) throw new Error("print changed!");

  // ---------- 5. Conversion ----------
  for (const f of book.fills) {
    const entry = m2.officialPrintE6 + f.basisTicks * TICK;
    await send("Converted", `convert fill #${f.fillId}: $${fmtUsd(m2.officialPrintE6)} + ${f.basisTicks} ticks = $${fmtUsd(entry)} entry (${f.qty / 1000} SOL)`,
      [convertFillIx(deployer.publicKey, market, f.fillId, new PublicKey(f.longOwner), new PublicKey(f.shortOwner))], [deployer],
      { detail: { fillId: f.fillId, printE6: m2.officialPrintE6, basisTicks: f.basisTicks, entryE6: entry } });
  }

  // ---------- 6. Mark move & liquidation ----------
  await send("Risk", "post-print mark → $138.00", [updateMarkIx(deployer.publicKey, market, 138 * USDC)], [deployer]);
  await send("Risk", "liquidate alice (healthy) → rejected on-chain", [liquidateIx(traders.liquidator.publicKey, market, traders.alice.publicKey)], [traders.liquidator], { expectFailure: "AccountHealthy" });
  await send("Risk", "permissionless liquidation of charlie (equity < maintenance) at mark", [liquidateIx(traders.liquidator.publicKey, market, traders.charlie.publicKey)], [traders.liquidator]);

  const finalMarket = await fetchMarket(market);
  const finalBook = await fetchBook(market);
  const margins = Object.fromEntries(await Promise.all(names.map(async (n) => [n, await fetchMargin(market, traders[n].publicKey)])));
  Object.assign(proof, { finalMarket, finalBook, finalMargins: margins, finishedAt: new Date().toISOString() });
  save();
  console.log("\nFinal positions:");
  for (const n of names) {
    const a = margins[n];
    console.log(`  ${n.padEnd(11)} size ${(a.openPositionSize / 1000).toFixed(3).padStart(7)} SOL  entry $${fmtUsd(a.entryPriceE6)}  cash $${fmtUsd(a.collateralBalance)}  realized $${fmtUsd(a.realizedPnl)}`);
  }
  console.log(`\nphase ${finalMarket.phase}; ${steps.length} txs → ${OUT}`);
}

main().catch((e) => { console.error("\nPROOF FAILED:", e); save(); process.exit(1); });
