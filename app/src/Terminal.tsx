import { useMemo, useState } from "react";
import { PublicKey, Transaction, TransactionInstruction, ComputeBudgetProgram } from "@solana/web3.js";
import {
  MAX_ORDER_LOTS, MIN_ORDER_LOTS, ABORT_REASONS, absBig, accountHealth, cancelTasOrderIx, closePositionIx, collateralIx,
  convertFillIx, currentMark, explainError, fmtLots, fmtUsd, marginPerLot, openMarginIx, parseFixed, placeTasOrderIx,
  publishOfficialPrintIx, abortFixingIx, recordPythObservationIx, releaseOrderIx, short, startFixingIx, updateMarkFromPythIx,
  voidFillIx, marginPda, hasPostPrintMark, houseHealth, observationBucket, bucketTaken,
} from "./lib/settlepeg";
import { assertDevnet, connection, loadMargins, loadMarket, loadPyth, usePoll, type Net } from "./lib/net";
import { useWallet } from "./lib/wallet";
import type { LiveMarketRef } from "./types";

const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const ata = (owner: PublicKey, mint: PublicKey) =>
  PublicKey.findProgramAddressSync([owner.toBytes(), TOKEN_PROGRAM.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];
const explorerTx = (s: string) => `https://explorer.solana.com/tx/${s}?cluster=devnet`;

interface Log { kind: "ok" | "err" | "info"; text: string; sig?: string }

export interface TerminalMarket { key: string; label: string; ref: LiveMarketRef }

const ago = (t: number | null) => (t === null ? "never" : `${Math.max(0, Math.round((Date.now() - t) / 1000))}s ago`);

/** Market selector; the wallet stays connected across markets, everything else is re-mounted. */
export function Terminal({ markets, net }: { markets: TerminalMarket[]; net: Net }) {
  const w = useWallet();
  const [sel, setSel] = useState(() => new URLSearchParams(location.search).get("market") ?? markets[0]?.key);
  const cur = markets.find((x) => x.key === sel) ?? markets[0];
  if (!cur) return <div className="panel">No live market configured.</div>;
  return (
    <>
      {markets.length > 1 && (
        <nav className="tabs sub" data-testid="market-select">
          {markets.map((x) => <button key={x.key} aria-selected={x.key === cur.key} onClick={() => setSel(x.key)} data-testid={`market-${x.key}`}>{x.label}</button>)}
        </nav>
      )}
      {/* key= remounts all per-market state (polls, inputs, log) so nothing leaks across markets */}
      <TerminalBody key={cur.ref.market} live={cur.ref} net={net} w={w} />
    </>
  );
}

function TerminalBody({ live, net, w }: { live: LiveMarketRef; net: Net; w: ReturnType<typeof useWallet> }) {
  const [log, setLog] = useState<Log[]>([]);
  const [busy, setBusy] = useState(false);
  const [side, setSide] = useState<"Bid" | "Ask">("Bid");
  const [ticks, setTicks] = useState("0");
  const [size, setSize] = useState("0.5");
  const [amount, setAmount] = useState("100");
  const [closeSize, setCloseSize] = useState("");
  const push = (l: Log) => setLog((x) => [l, ...x].slice(0, 30));

  const mv = usePoll(() => loadMarket(live.market), 6_000, [live.market]);
  const pyth = usePoll(() => loadPyth(live.pythAccount), 8_000, [live.pythAccount]);
  const me = w.publicKey?.toBase58();
  const mine = usePoll(me ? () => loadMargins(live.market, [me]).then((r) => r[me]) : null, 6_000, [live.market, me]);
  const bal = usePoll(me ? async () => {
    const conn = connection();
    const [sol, tok] = await Promise.all([
      conn.getBalance(new PublicKey(me)),
      conn.getTokenAccountBalance(ata(new PublicKey(me), new PublicKey(live.collateralMint))).then((r) => BigInt(r.value.amount)).catch(() => 0n),
    ]);
    return { sol, tok };
  } : null, 8_000, [me, live.collateralMint]);

  const m = mv.data?.market;
  const book = mv.data?.book;
  const mpl = m ? marginPerLot(m) : 0n;
  const lots = parseFixed(size, 3);
  const basis = parseFixed(ticks, 0);
  const now = net.chainTime ?? Math.floor(Date.now() / 1000);
  const quotingOpen = m?.phase === "Quoting" && now < Number(m.fixingStartTs);
  const acct = mine.data ?? null;
  const health = m && acct ? accountHealth(m, acct) : null;

  const orderErr = useMemo(() => {
    if (!m) return "loading market…";
    if (lots === null) return "size must be a number with ≤ 3 decimals";
    if (basis === null) return "basis must be an integer number of ticks";
    if (lots < MIN_ORDER_LOTS) return `minimum size is ${fmtLots(MIN_ORDER_LOTS)} SOL`;
    if (lots > MAX_ORDER_LOTS) return `maximum size is ${fmtLots(MAX_ORDER_LOTS)} SOL`;
    if (absBig(basis) > m.maxBasisTicks) return `|basis| ≤ ${m.maxBasisTicks} ticks`;
    if (!quotingOpen) return "quoting is closed for this market";
    if (health && lots * mpl > health.free) return `needs ${fmtUsd(lots * mpl)} free margin (you have ${fmtUsd(health.free)})`;
    return null;
  }, [m, lots, basis, quotingOpen, health, mpl]);

  async function run(label: string, ixs: TransactionInstruction[]) {
    if (!w.publicKey) return;
    setBusy(true);
    try {
      await assertDevnet();
      const conn = connection();
      const tx = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }), ...ixs);
      const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash("confirmed");
      tx.recentBlockhash = blockhash; tx.feePayer = w.publicKey;
      const signed = await w.signTransaction(tx);
      const sig = await conn.sendRawTransaction(signed.serialize(), { maxRetries: 3 });
      const res = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
      if (res.value.err) {
        const t = await conn.getTransaction(sig, { commitment: "confirmed", maxSupportedTransactionVersion: 0 });
        throw Object.assign(new Error(JSON.stringify(res.value.err)), { logs: t?.meta?.logMessages ?? [] });
      }
      push({ kind: "ok", text: label, sig });
      mv.refresh(); mine.refresh(); bal.refresh();
    } catch (e) {
      push({ kind: "err", text: `${label} → ${explainError(e)}` });
    } finally { setBusy(false); }
  }

  async function faucet() {
    if (!me) return;
    setBusy(true);
    try {
      await assertDevnet();
      const r = await fetch("/api/faucet", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ owner: me }) });
      const j = await r.json();
      if (!r.ok) throw new Error(j.error ?? `faucet ${r.status}`);
      push({ kind: "ok", text: j.message ?? "test USDC sent", sig: j.signature });
      bal.refresh();
    } catch (e) { push({ kind: "err", text: `faucet → ${explainError(e)}` }); } finally { setBusy(false); }
  }

  const mk = new PublicKey(live.market);
  const mint = new PublicKey(live.collateralMint);
  const pythPk = new PublicKey(live.pythAccount);
  const myOrders = book && me ? [...book.bids.map((o) => ({ ...o, side: "Bid" })), ...book.asks.map((o) => ({ ...o, side: "Ask" }))].filter((o) => o.owner === me) : [];
  const asks = book ? [...book.asks].sort((a, b) => Number(b.basisTicks - a.basisTicks) || Number(a.seq - b.seq)) : [];
  const bids = book ? [...book.bids].sort((a, b) => Number(b.basisTicks - a.basisTicks) || Number(a.seq - b.seq)) : [];
  const nextFill = book && m ? book.fills.find((f) => f.fillId === m.nextFillToConvert) : undefined;
  const pendingFill = book?.fills.find((f) => f.status === "Pending");
  const countdown = m ? Number(m.fixingStartTs) - now : 0;
  const freshMark = m ? hasPostPrintMark(m) : false;
  const house = m ? houseHealth(m) : null;
  // Pyth observations are bucketed by the price's publish time, not wall-clock time.
  const pythBucket = m && pyth.data ? observationBucket(m, BigInt(pyth.data.publishTime)) : null;
  const pythBucketFree = m && pythBucket !== null ? !bucketTaken(m, pythBucket) : false;
  const pythAfterWindow = m && pyth.data ? BigInt(pyth.data.publishTime) > m.fixingEndTs : false;
  const fmtDur = (s: number) => s <= 0 ? "now" : s > 86400 ? `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h` : `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m ${s % 60}s`;

  return (
    <div className="grid" data-testid="terminal">
      <section className="panel">
        <h2>Live devnet market <span className="tag">Pyth SOL/USD · market {short(live.market, 5)}</span></h2>
        {mv.error && <p className="hint neg">RPC / validation error: {mv.error}</p>}
        {net.status === "wrong-cluster" && <p className="hint neg">The RPC is not Solana devnet; signing is disabled.</p>}
        <p className="hint dim" data-testid="last-refresh">Market data refreshed {ago(mv.updatedAt)}{mv.loading && !mv.data ? " · loading…" : ""}</p>
        {m && (
          <div className="kv">
            <span>Phase</span><b className="mono">{m.phase}{m.phase === "Aborted" ? ` (${ABORT_REASONS[m.abortReason]})` : ""}</b>
            <span>Fixing window</span><b className="mono">{new Date(Number(m.fixingStartTs) * 1000).toISOString().slice(0, 16).replace("T", " ")}–{new Date(Number(m.fixingEndTs) * 1000).toISOString().slice(11, 16)} UTC</b>
            <span>Cutoff in</span><b className="mono">{m.phase === "Quoting" ? fmtDur(countdown) : "—"}</b>
            <span>Pyth SOL/USD</span><b className="mono">{pyth.data ? `$${fmtUsd(pyth.data.priceE6, 4)} ±${fmtUsd(pyth.data.confE6, 4)} · ${Math.max(0, now - pyth.data.publishTime)}s old` : pyth.error ?? "…"}</b>
            <span>Settlement envelope</span><b className="mono">${fmtUsd(m.minSettlementPriceE6)} – ${fmtUsd(m.maxSettlementPriceE6)}</b>
            <span>Reserve / lot</span><b className="mono">{fmtUsd(mpl, 6)} USDC (IM {m.initialMarginBps / 100}% on cap + max basis, plus the full max adverse basis loss)</b>
            <span>Fixing buckets</span><b className="mono">{m.observations.length} obs · {m.observationBuckets} buckets of {Math.round(Number(m.fixingEndTs - m.fixingStartTs) / Math.max(1, m.observationBuckets))}s · min {m.minObservations}</b>
            <span>Official print</span><b className="mono">{m.officialPrintE6 ? `$${fmtUsd(m.officialPrintE6, 4)} (locked)` : "does not exist yet"}</b>
            <span>Live mark</span><b className="mono">{freshMark ? `$${fmtUsd(m.postPrintMarkE6, 4)} · ${Math.max(0, now - Number(m.markTs))}s old` : m.officialPrintE6 ? "none yet: crank a post-window Pyth mark before close / liquidation / withdraw" : "—"}</b>
            <span>Insurance / bad debt</span><b className="mono">{fmtUsd(m.insuranceFund)} / {fmtUsd(m.badDebt)}</b>
            {house && m.housePositionLots !== 0n && <><span>House book</span><b className={`mono ${house.healthy ? "" : "neg"}`}>{fmtLots(m.housePositionLots)} SOL · equity {fmtUsd(house.equity)} vs IM+stress {fmtUsd(house.need)}</b></>}
          </div>
        )}
        <h3>Basis book (ticks of ${m ? fmtUsd(m.tickSizeE6) : "0.01"} around the future print)</h3>
        <table className="tbl compact">
          <thead><tr><th>Side</th><th className="r">Basis</th><th className="r">Size (SOL)</th><th>Owner</th></tr></thead>
          <tbody>
            {asks.map((o) => <tr key={String(o.orderId)} className="ask"><td>ASK</td><td className="r mono">{o.basisTicks > 0n ? "+" : ""}{String(o.basisTicks)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td className="mono">{o.owner === me ? "you" : short(o.owner)}</td></tr>)}
            <tr className="mid"><td colSpan={4}>OFFICIAL PRINT · <span className="mono">{m?.officialPrintE6 ? `$${fmtUsd(m.officialPrintE6, 4)}` : "not yet published"}</span></td></tr>
            {bids.map((o) => <tr key={String(o.orderId)} className="bid"><td>BID</td><td className="r mono">{o.basisTicks > 0n ? "+" : ""}{String(o.basisTicks)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td className="mono">{o.owner === me ? "you" : short(o.owner)}</td></tr>)}
          </tbody>
        </table>
        {book && book.fills.length > 0 && (
          <>
            <h3>Matched fills ({book.fills.length})</h3>
            <table className="tbl compact"><tbody>
              {book.fills.slice(-8).map((f) => <tr key={String(f.fillId)}><td className="mono">#{String(f.fillId)}</td><td className="mono">{f.longOwner === me ? "you" : short(f.longOwner)} / {f.shortOwner === me ? "you" : short(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)}</td><td className="r mono">{f.basisTicks > 0n ? "+" : ""}{String(f.basisTicks)}</td><td>{f.status}{f.status === "Converted" ? ` @ $${fmtUsd(f.entryPriceE6, 4)}` : ""}</td></tr>)}
            </tbody></table>
          </>
        )}
      </section>

      <section className="panel">
        <h2>Trade at settlement <span className="tag">wallet-signed · devnet</span></h2>
        {!w.connected ? (
          <div className="form">
            <p className="hint">Connect a Solana wallet set to <b>Devnet</b>. You need a little devnet SOL for fees (faucet.solana.com); test USDC comes from the button below.</p>
            <div className="row">{(w.available.length ? w.available : ["Phantom"]).map((n) => <button key={n} onClick={() => w.connect(n)} data-testid="connect">Connect {n}</button>)}</div>
            {w.error && <p className="hint neg">{w.error}</p>}
          </div>
        ) : (
          <div className="form">
            <div className="kv">
              <span>Wallet</span><b className="mono">{w.name} {short(me!, 5)} <button className="link" onClick={w.disconnect}>disconnect</button></b>
              <span>Balances</span><b className="mono">{bal.data ? `${(bal.data.sol / 1e9).toFixed(3)} SOL · ${fmtUsd(bal.data.tok)} test USDC` : "…"} <span className="dim">({ago(bal.updatedAt)})</span></b>
              <span>Margin account</span><b className="mono">{acct ? short(marginPda(mk, w.publicKey!).toBase58(), 5) : "not opened"}</b>
              {acct && health && <>
                <span>Cash / reserved</span><b className="mono">{fmtUsd(acct.collateralBalance)} / {fmtUsd(acct.reservedMargin)} ({fmtLots(acct.reservedLots)} SOL)</b>
                <span>Position</span><b className="mono">{fmtLots(acct.openPositionSize)} SOL{acct.entryPriceE6 ? ` @ $${fmtUsd(acct.entryPriceE6, 4)}` : ""}</b>
                <span>Equity / free</span><b className={`mono ${health.liquidatable ? "neg" : ""}`}>{fmtUsd(health.equity)} / {fmtUsd(health.free)}{health.liquidatable ? " · LIQUIDATABLE" : ""}</b>
              </>}
            </div>
            <div className="row">
              <button disabled={busy} onClick={faucet}>Get 1,000 test USDC</button>
              <input value={amount} onChange={(e) => setAmount(e.target.value)} aria-label="amount" size={8} />
              <button disabled={busy || parseFixed(amount, 6) === null} onClick={() => {
                const amt = parseFixed(amount, 6)!; const owner = w.publicKey!;
                const ixs = acct ? [] : [openMarginIx(owner, mk)];
                run(`deposit ${amount} USDC`, [...ixs, collateralIx(owner, mk, mint, ata(owner, mint), amt, true)]);
              }}>{acct ? "Deposit" : "Open account + deposit"}</button>
              <button disabled={busy || !acct || parseFixed(amount, 6) === null} onClick={() => run(`withdraw ${amount} USDC`, [collateralIx(w.publicKey!, mk, mint, ata(w.publicKey!, mint), parseFixed(amount, 6)!, false)])}>Withdraw</button>
            </div>
            <h3>TAS order</h3>
            <div className="row">
              <div className="seg">
                <button className={side === "Bid" ? "on bid" : ""} onClick={() => setSide("Bid")}>BUY basis (long)</button>
                <button className={side === "Ask" ? "on ask" : ""} onClick={() => setSide("Ask")}>SELL basis (short)</button>
              </div>
            </div>
            <div className="row">
              <label>Basis ticks <input value={ticks} onChange={(e) => setTicks(e.target.value)} size={6} data-testid="ticks" /></label>
              <label>Size (SOL) <input value={size} onChange={(e) => setSize(e.target.value)} size={8} data-testid="size" /></label>
            </div>
            <p className="hint">You will {side === "Bid" ? "go long" : "go short"} {lots !== null ? fmtLots(lots) : "?"} SOL at <code>official_print {basis !== null && basis < 0n ? "−" : "+"} {basis !== null && m ? fmtUsd(absBig(basis) * m.tickSizeE6) : "?"}</code>, a price that does not exist until the fixing window closes. Reserve: {lots !== null ? fmtUsd(lots * mpl) : "?"} USDC.</p>
            <button className="primary" disabled={busy || !acct || !!orderErr} onClick={() => run(`${side} ${basis} ticks × ${size} SOL`, [placeTasOrderIx(w.publicKey!, mk, side, basis!, lots!)])}>Place TAS order</button>
            {orderErr && acct && <p className="hint warnline">{orderErr}</p>}
            {!acct && <p className="hint">Open a margin account (deposit) first.</p>}
            {myOrders.length > 0 && <>
              <h3>Your resting orders</h3>
              <table className="tbl compact"><tbody>
                {myOrders.map((o) => <tr key={String(o.orderId)}><td className="mono">#{String(o.orderId)}</td><td>{o.side}</td><td className="r mono">{o.basisTicks > 0n ? "+" : ""}{String(o.basisTicks)}</td><td className="r mono">{fmtLots(o.remaining)}</td>
                  <td>{quotingOpen || m?.phase === "Aborted" ? <button className="link" disabled={busy} onClick={() => run(`cancel #${o.orderId}`, [cancelTasOrderIx(w.publicKey!, mk, o.orderId)])}>cancel</button>
                    : m && ["Printed", "Converted"].includes(m.phase) ? <button className="link" disabled={busy} onClick={() => run(`release #${o.orderId}`, [releaseOrderIx(w.publicKey!, mk, w.publicKey!, o.orderId)])}>release</button> : <span className="dim">frozen</span>}</td></tr>)}
              </tbody></table>
            </>}
            {acct && acct.openPositionSize !== 0n && m?.phase === "Converted" && <>
              <h3>Reduce-only close vs. house {freshMark ? `at mark $${fmtUsd(currentMark(m), 4)}` : "(needs a fresh post-window mark)"}</h3>
              {!freshMark && <p className="hint warnline">The official print is historical, not a live mark. Crank “refresh mark from Pyth” (needs a Pyth update published after the window) first.</p>}
              <p className="hint">The house only takes exposure its insurance-backed equity can margin (IM + {m.maxPrintMoveBps / 100}% stress); otherwise the close is rejected with HouseUndercapitalized.</p>
              <div className="row">
                <input value={closeSize} placeholder={fmtLots(absBig(acct.openPositionSize))} onChange={(e) => setCloseSize(e.target.value)} size={8} />
                <button disabled={busy || !freshMark} onClick={() => { const l = parseFixed(closeSize || fmtLots(absBig(acct.openPositionSize)), 3); if (l) run(`close ${fmtLots(l)} SOL`, [closePositionIx(w.publicKey!, mk, l)]); }}>Close</button>
              </div>
            </>}
            <h3>Permissionless cranks</h3>
            <div className="row wrap">
              {m?.phase === "Quoting" && now >= Number(m.fixingStartTs) && now < Number(m.fixingEndTs) && <button disabled={busy} onClick={() => run("start_fixing", [startFixingIx(w.publicKey!, mk)])}>start_fixing</button>}
              {m?.phase === "Fixing" && now < Number(m.fixingEndTs) && <button disabled={busy || !pythBucketFree} title={pythBucketFree ? "" : "the current Pyth update's bucket already has an observation"} onClick={() => run("record_pyth_observation", [recordPythObservationIx(w.publicKey!, mk, pythPk)])}>record Pyth observation{pythBucket !== null ? ` (bucket ${pythBucket}${pythBucketFree ? "" : ", taken"})` : ""}</button>}
              {m?.phase === "Fixing" && now >= Number(m.fixingEndTs) && <button disabled={busy} onClick={() => run("publish_official_print", [publishOfficialPrintIx(w.publicKey!, mk)])}>publish print</button>}
              {m && ["Quoting", "Fixing"].includes(m.phase) && now >= Number(m.fixingEndTs) && <button disabled={busy} onClick={() => run("abort_fixing", [abortFixingIx(w.publicKey!, mk)])}>abort (if no valid print)</button>}
              {m?.phase === "Printed" && nextFill && <button disabled={busy} onClick={() => run(`convert_fill #${nextFill.fillId}`, [convertFillIx(w.publicKey!, mk, nextFill.fillId, new PublicKey(nextFill.longOwner), new PublicKey(nextFill.shortOwner))])}>convert fill #{String(nextFill.fillId)}</button>}
              {m?.phase === "Aborted" && pendingFill && <button disabled={busy} onClick={() => run(`void_fill #${pendingFill.fillId}`, [voidFillIx(w.publicKey!, mk, pendingFill.fillId, new PublicKey(pendingFill.longOwner), new PublicKey(pendingFill.shortOwner))])}>void fill #{String(pendingFill.fillId)}</button>}
              {m && ["Printed", "Converted"].includes(m.phase) && <button disabled={busy || !pythAfterWindow} title={pythAfterWindow ? "" : "waiting for a Pyth update published after the fixing window"} onClick={() => run("update_mark_from_pyth", [updateMarkFromPythIx(w.publicKey!, mk, pythPk)])}>refresh mark from Pyth</button>}
              {m?.phase === "Quoting" && now < Number(m.fixingStartTs) && <span className="dim">No cranks needed while quoting. Fixing opens in {fmtDur(countdown)}.</span>}
            </div>
          </div>
        )}
        <ul className="events" data-testid="terminal-log">
          {log.map((l, i) => <li key={i} className={l.kind}>{l.kind === "err" ? "✕ " : "✓ "}{l.text}{l.sig && <> · <a href={explorerTx(l.sig)} target="_blank" rel="noreferrer">tx ↗</a></>}</li>)}
        </ul>
      </section>
    </div>
  );
}
