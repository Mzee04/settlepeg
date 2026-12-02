import { useEffect, useMemo, useState } from "react";
import {
  PROGRAM_ID, PHASES, ABORT_REASONS, accountHealth, bigReviver, currentMark, fmtUsd, fmtLots, short, absBig,
  type BookState, type MarginState, type MarketState,
} from "./lib/settlepeg";
import { loadMargins, loadMarket, rpcUrl, useNetwork, usePoll } from "./lib/net";
import type { AbortSection, LifecycleSection, Proof, ProofStep, PythSection, SectionBase } from "./types";
import { Simulator } from "./Simulator";
import { Terminal } from "./Terminal";

const explorerAddr = (a: string) => `https://explorer.solana.com/address/${a}?cluster=devnet`;
type Tab = "lifecycle" | "abort" | "pyth" | "live" | "sim";

/** Live-refresh a proof section's market from devnet (validated); fall back to the snapshot. */
function useSectionView(sec: SectionBase | undefined, enabled: boolean) {
  const owners = useMemo(() => (sec ? Object.values(sec.traders).map((t) => t.owner) : []), [sec]);
  const live = usePoll(enabled && sec ? async () => {
    const [mv, ms] = await Promise.all([loadMarket(sec.market), loadMargins(sec.market, owners)]);
    const margins: Record<string, MarginState> = {};
    for (const [n, t] of Object.entries(sec.traders)) { const a = ms[t.owner]; if (a) margins[n] = a; }
    return { market: mv.market, book: mv.book, margins };
  } : null, 20_000, [sec?.market, enabled]);
  if (!sec) return null;
  if (live.data) return { ...live.data, source: "live" as const };
  return { market: sec.finalMarket, book: sec.finalBook, margins: sec.finalMargins, source: "snapshot" as const, error: live.error };
}

export default function App() {
  const [proof, setProof] = useState<Proof | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>(() => (new URLSearchParams(location.search).get("tab") as Tab) || "lifecycle");
  const net = useNetwork();

  useEffect(() => {
    fetch(`${import.meta.env.BASE_URL}proof.json`)
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(`proof.json ${r.status}`))))
      .then((t) => {
        const p = JSON.parse(t, bigReviver) as Proof;
        if (p.programId !== PROGRAM_ID.toBase58()) throw new Error("proof.json is for a different program id");
        setProof(p);
      })
      .catch((e) => setLoadErr(String(e)));
  }, []);

  const names = useMemo(() => {
    const m: Record<string, string> = {};
    if (proof) for (const s of Object.values(proof.sections)) for (const [n, t] of Object.entries(s?.traders ?? {})) m[t.owner] = n;
    return m;
  }, [proof]);
  const who = (pk: string) => names[pk] ?? short(pk);
  // Live reads only from an RPC whose genesis hash is devnet (not a hostname heuristic).
  const devnet = proof?.cluster === "devnet" && net.genesisOk === true;
  const lc = useSectionView(proof?.sections.lifecycle, devnet && tab === "lifecycle");
  const rpcHost = (() => { try { return new URL(rpcUrl()).host; } catch { return "rpc"; } })();

  return (
    <div className="shell">
      <header className="top">
        <div className="brand">
          <span className="mark" aria-hidden>
            <svg viewBox="0 0 32 32" width="22" height="22"><path d="M5 22h22M5 10h22" stroke="currentColor" strokeWidth="3" /><circle cx="16" cy="16" r="3.2" fill="currentColor" /></svg>
          </span>
          <div>
            <h1>SettlePeg</h1>
            <p>Trade-at-Settlement for Solana perps · fully onchain</p>
          </div>
        </div>
        <div className="badges">
          <span className={`badge net-${net.status}`} data-testid="net-badge" title={net.error ?? rpcHost}>
            <i />DEVNET {net.status === "online" || net.status === "degraded" ? `· slot ${net.slot?.toLocaleString()} · ${net.latencyMs}ms${net.status === "degraded" ? " · DEGRADED" : ""}` : net.status.toUpperCase()}
          </span>
          <a className={`badge ${net.deployed ? "ok" : "warn"}`} href={explorerAddr(PROGRAM_ID.toBase58())} target="_blank" rel="noreferrer">
            PROGRAM {short(PROGRAM_ID.toBase58(), 5)} · {net.deployed === undefined ? "…" : net.deployed ? "DEPLOYED" : "NOT FOUND"}
          </a>
          {tab === "lifecycle" && lc && <span className={`badge ${lc.source === "live" ? "ok" : "muted"}`} title={"error" in lc ? lc.error ?? "" : ""}>{lc.source === "live" ? "LIVE STATE" : "SNAPSHOT"}</span>}
        </div>
      </header>

      <section className="thesis">
        <strong>You trade the basis, not the live oracle.</strong> Quotes are signed ticks around an official print that
        <em> does not exist yet</em>. After a declared fixing window the print is published once, locked forever, and every fill
        converts at <code>official_print + basis × tick</code>. If no valid print can be produced, the market aborts and every fill is voided.
      </section>

      <nav className="tabs" role="tablist">
        {([["lifecycle", "A · Full lifecycle"], ["abort", "B · Abort & refund"], ["pyth", "C · Pyth fixing"], ["live", "Live terminal"], ["sim", "Simulator"]] as [Tab, string][]).map(([k, l]) => (
          <button key={k} role="tab" aria-selected={tab === k} onClick={() => setTab(k)} data-testid={`tab-${k}`}>{l}</button>
        ))}
      </nav>

      {loadErr && <div className="panel error">Could not load proof data: {loadErr}</div>}
      {net.status === "wrong-cluster" && <div className="panel error">The RPC ({rpcHost}) is not Solana devnet (genesis hash mismatch). Live data is ignored and signing is disabled.</div>}
      {net.status === "offline" && <div className="panel error">Devnet RPC ({rpcHost}) is unreachable; showing recorded snapshots. Append <code>?rpc=https://your-devnet-rpc</code> to use another endpoint.</div>}

      {tab === "sim" && <Simulator />}
      {tab === "live" && (proof?.live || proof?.demo ? <Terminal net={net} markets={[
        ...(proof.demo ? [{ key: "demo", label: `Demo market · fixing ${new Date(proof.demo.fixingStartTs * 1000).toISOString().slice(11, 16)} UTC`, ref: proof.demo }] : []),
        ...(proof.live ? [{ key: "live", label: `Judge market · fixing ${new Date(proof.live.fixingStartTs * 1000).toISOString().slice(0, 10)}`, ref: proof.live }] : []),
      ]} /> : <div className="panel">Live market not configured in proof.json.</div>)}

      {tab === "lifecycle" && proof?.sections.lifecycle && lc && (
        <>
          <PhaseRail phase={lc.market.phase} />
          <div className="grid">
            <BookPanel sec={proof.sections.lifecycle} who={who} />
            <FixingPanel sec={proof.sections.lifecycle} market={lc.market} steps={proof.steps} />
            <TapePanel book={lc.book} market={lc.market} who={who} steps={proof.steps.filter((s) => s.section === "A")} />
            <RiskPanel market={lc.market} margins={lc.margins} steps={proof.steps.filter((s) => s.section === "A")} />
          </div>
          <ProofTimeline proof={proof} section="A" />
        </>
      )}
      {tab === "abort" && proof?.sections.abort && <AbortView sec={proof.sections.abort} proof={proof} who={who} />}
      {tab === "pyth" && proof?.sections.pyth && <PythView sec={proof.sections.pyth} proof={proof} who={who} />}

      <footer className="foot">
        Program <a href={explorerAddr(PROGRAM_ID.toBase58())} target="_blank" rel="noreferrer">{PROGRAM_ID.toBase58()}</a>
        {proof && <> · proof run {new Date(proof.startedAt).toUTCString()} · {proof.steps.length} devnet transactions</>}
        {" · "}<a href="https://github.com/Mzee04/settlepeg" target="_blank" rel="noreferrer">source</a>
      </footer>
    </div>
  );
}

function PhaseRail({ phase }: { phase: string }) {
  const main = PHASES.filter((p) => p !== "Aborted");
  const idx = main.indexOf(phase as (typeof main)[number]);
  const sub = ["two-sided basis book, no print", "book frozen, window observed", "print locked, converting in order", "fills booked as perps"];
  return (
    <ol className="rail" data-testid="phase-rail">
      {main.map((p, i) => (
        <li key={p} className={phase === "Aborted" ? "" : i < idx ? "done" : i === idx ? "active" : ""}>
          <span className="n">{i + 1}</span>
          <div><b>{p}</b><small>{sub[i]}</small></div>
        </li>
      ))}
    </ol>
  );
}

const sgn = (t: bigint) => (t > 0n ? `+${t}` : `${t}`);

function BookPanel({ sec, who }: { sec: LifecycleSection; who: (s: string) => string }) {
  const book = sec.bookBeforeTakers;
  const tick = sec.terms.tickSizeE6;
  const asks = [...book.asks].sort((a, b) => Number(b.basisTicks - a.basisTicks) || Number(a.seq - b.seq));
  const bids = [...book.bids].sort((a, b) => Number(b.basisTicks - a.basisTicks) || Number(a.seq - b.seq));
  const fills = sec.preprintBook.fills;
  return (
    <section className="panel" data-testid="book">
      <h2>Basis-tick order book <span className="tag">before takers arrived</span></h2>
      <p className="hint">Prices are ticks of ${fmtUsd(tick)} relative to the <b>future</b> official print. Matching is onchain: best basis, then FIFO; orders must be {">"}= 0.01 SOL.</p>
      <table className="tbl">
        <thead><tr><th>Side</th><th>Basis</th><th>Implied entry</th><th className="r">Size (SOL)</th><th>Owner</th><th className="r">Seq</th></tr></thead>
        <tbody>
          {asks.map((o) => (
            <tr key={String(o.orderId)} className="ask"><td>ASK</td><td className="mono">{sgn(o.basisTicks)}</td><td className="mono">PRINT {o.basisTicks >= 0n ? "+" : "−"} ${fmtUsd(absBig(o.basisTicks) * tick)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td>{who(o.owner)}</td><td className="r mono">{String(o.seq)}</td></tr>
          ))}
          <tr className="mid"><td colSpan={6}>OFFICIAL PRINT · <span className="mono">not yet published</span></td></tr>
          {bids.map((o) => (
            <tr key={String(o.orderId)} className="bid"><td>BID</td><td className="mono">{sgn(o.basisTicks)}</td><td className="mono">PRINT {o.basisTicks >= 0n ? "+" : "−"} ${fmtUsd(absBig(o.basisTicks) * tick)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td>{who(o.owner)}</td><td className="r mono">{String(o.seq)}</td></tr>
          ))}
        </tbody>
      </table>
      <h3>Matched before the print existed</h3>
      <table className="tbl compact">
        <thead><tr><th>Fill</th><th>Long</th><th>Short</th><th className="r">Size</th><th className="r">Basis</th><th>Priority</th></tr></thead>
        <tbody>
          {fills.map((f, i) => (
            <tr key={String(f.fillId)}><td className="mono">#{String(f.fillId)}</td><td>{who(f.longOwner)}</td><td>{who(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)}</td><td className="r mono">{sgn(f.basisTicks)}</td>
              <td className="dim">{i === 0 ? "best basis, earliest (FIFO #1)" : i === 1 ? "same basis, later (FIFO #2)" : "next taker, same level"}</td></tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

function FixingPanel({ sec, market, steps }: { sec: LifecycleSection; market: MarketState; steps: ProofStep[] }) {
  const op = sec.officialPrint;
  const obs = op.observations;
  const dev = BigInt(sec.terms.maxDeviationBps);
  const restate = steps.find((s) => s.error?.includes("PrintAlreadyPublished"));
  const prices = obs.map((o) => Number(o.priceE6));
  const max = Math.max(...prices) * 1.05, min = Math.min(...prices) * 0.97;
  const W = 520, H = 150, pad = 28;
  const x = (i: number) => pad + (i * (W - 2 * pad)) / Math.max(1, obs.length - 1);
  const y = (p: number) => H - pad - ((p - min) / (max - min)) * (H - 2 * pad);
  const isOut = (p: bigint) => absBig(p - op.medianE6) * 10_000n > op.medianE6 * dev;
  const med = Number(op.medianE6), devN = Number(dev);
  const lo = med * (1 - devN / 10000), hi = med * (1 + devN / 10000);
  return (
    <section className="panel" data-testid="fixing">
      <h2>Fixing window &amp; print integrity</h2>
      <div className="printbox">
        <div><small>OFFICIAL PRINT</small><b className="mono">${fmtUsd(market.officialPrintE6 || op.officialPrintE6)}</b><span className="lock">LOCKED · write-once</span></div>
        <div><small>Window median</small><span className="mono">${fmtUsd(op.medianE6)}</span></div>
        <div><small>Inliers / rejected</small><span className="mono">{op.inliers} / <em className="neg">{op.rejected}</em></span></div>
        <div><small>Naive TWAP would print</small><span className="mono neg">${fmtUsd(op.naiveMeanE6)}</span></div>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} className="chart" role="img" aria-label="fixing observations">
        <rect x={pad} y={y(hi)} width={W - 2 * pad} height={Math.max(2, y(lo) - y(hi))} className="band" />
        <line x1={pad} x2={W - pad} y1={y(Number(op.officialPrintE6))} y2={y(Number(op.officialPrintE6))} className="printline" />
        <text x={W - pad} y={y(Number(op.officialPrintE6)) - 4} textAnchor="end" className="lbl">print ${fmtUsd(op.officialPrintE6)}</text>
        {obs.map((o, i) => {
          const out = isOut(o.priceE6);
          return (
            <g key={String(o.slot)}>
              <line x1={x(i)} x2={x(i)} y1={H - pad} y2={y(Number(o.priceE6))} className={out ? "stem out" : "stem"} />
              <circle cx={x(i)} cy={y(Number(o.priceE6))} r={out ? 6 : 4} className={out ? "pt out" : "pt"} />
              {out && <text x={x(i) + 9} y={y(Number(o.priceE6)) + 4} className="lbl neg">2× spike rejected</text>}
            </g>
          );
        })}
        <text x={pad} y={H - 8} className="lbl">±{devN / 100}% band around median · observations ≥ {sec.terms.minObservationIntervalSecs}s apart</text>
      </svg>
      <table className="tbl compact">
        <thead><tr><th>#</th><th className="r">Slot</th><th className="r">Price</th><th>Verdict</th></tr></thead>
        <tbody>
          {obs.map((o, i) => {
            const out = isOut(o.priceE6);
            return <tr key={String(o.slot)} className={out ? "rej" : ""}><td>{i + 1}</td><td className="r mono">{o.slot.toLocaleString()}</td><td className="r mono">${fmtUsd(o.priceE6)}</td><td>{out ? "REJECTED outlier" : "inlier"}</td></tr>;
          })}
        </tbody>
      </table>
      <p className="hash"><small>window_hash (sha256 of every slot/ts/price)</small><code>{op.windowHash}</code></p>
      {restate && (
        <p className="restate">Restatement attempt → <b>{restate.error}</b>{" "}
          <a href={restate.explorer} target="_blank" rel="noreferrer">view rejected tx ↗</a></p>
      )}
    </section>
  );
}

function TapePanel({ book, market, who, steps }: { book: BookState; market: MarketState; who: (s: string) => string; steps: ProofStep[] }) {
  const txFor = (id: bigint) => steps.find((s) => s.ok && s.detail && BigInt((s.detail as { fillId?: bigint }).fillId ?? -1n) === id);
  const ooo = steps.find((s) => s.error?.includes("OutOfOrderConversion"));
  return (
    <section className="panel" data-testid="tape">
      <h2>Conversion tape <span className="tag">strictly sequential</span></h2>
      <p className="hint">Each fill books a long and a short perp at exactly <code>print + basis × ${fmtUsd(market.tickSizeE6)}</code>, in fill order.</p>
      <table className="tbl">
        <thead><tr><th>Fill</th><th>Long / Short</th><th className="r">Size</th><th className="r">Print</th><th className="r">Basis</th><th className="r">Entry</th><th>Tx</th></tr></thead>
        <tbody>
          {book.fills.map((f) => {
            const tx = txFor(f.fillId);
            return (
              <tr key={String(f.fillId)}>
                <td className="mono">#{String(f.fillId)}</td><td>{who(f.longOwner)} / {who(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)}</td>
                <td className="r mono">${fmtUsd(market.officialPrintE6)}</td><td className="r mono">{sgn(f.basisTicks)}</td>
                <td className="r mono strong">{f.status === "Converted" ? `$${fmtUsd(f.entryPriceE6)}` : f.status.toLowerCase()}</td>
                <td>{tx ? <a href={tx.explorer} target="_blank" rel="noreferrer">{short(tx.signature, 4)} ↗</a> : "—"}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {ooo && <p className="restate">Converting fill #2 before #1 → <b>{ooo.error}</b> <a href={ooo.explorer} target="_blank" rel="noreferrer">tx ↗</a></p>}
      <div className="kv">
        <span>Open interest (long = short)</span><b className="mono">{fmtLots(market.longOpenInterestLots)} / {fmtLots(market.shortOpenInterestLots)} SOL</b>
        <span>Fills converted</span><b className="mono">{String(market.convertedFills)}/{String(market.totalFills)}</b>
        <span>House (insurance-backed)</span><b className="mono">{fmtLots(market.housePositionLots)} SOL{market.housePositionLots ? ` @ $${fmtUsd(market.houseEntryPriceE6)}` : ""}</b>
        <span>Insurance fund / bad debt</span><b className="mono">${fmtUsd(market.insuranceFund)} / ${fmtUsd(market.badDebt)}</b>
        <span>Deposited / withdrawn</span><b className="mono">${fmtUsd(market.totalDeposited)} / ${fmtUsd(market.totalWithdrawn)}</b>
      </div>
    </section>
  );
}

function RiskPanel({ market, margins, steps }: { market: MarketState; margins: Record<string, MarginState>; steps: ProofStep[] }) {
  const mark = currentMark(market);
  const liqStep = steps.find((s) => s.ok && s.label.startsWith("permissionless liquidation"));
  const healthyReject = steps.find((s) => s.error?.includes("AccountHealthy"));
  const insolventClose = steps.find((s) => s.error?.includes("InsolventUseLiquidation"));
  const closes = steps.filter((s) => s.ok && s.phase === "Close");
  return (
    <section className="panel" data-testid="risk">
      <h2>Positions, margin &amp; liquidation <span className="tag">mark ${fmtUsd(mark)}</span></h2>
      <table className="tbl">
        <thead><tr><th>Trader</th><th className="r">Size (SOL)</th><th className="r">Entry</th><th className="r">Cash</th><th className="r">uPnL</th><th className="r">Equity</th><th className="r">Maint.</th><th>Health</th></tr></thead>
        <tbody>
          {Object.entries(margins).map(([n, a]) => {
            const h = accountHealth(market, a);
            const ratio = h.mm ? Number(h.equity) / Number(h.mm) : Infinity;
            const liquidated = a.openPositionSize === 0n && a.realizedPnl < 0n && a.collateralBalance === 0n;
            return (
              <tr key={n} className={liquidated ? "rej" : ""}>
                <td>{n}</td>
                <td className={`r mono ${a.openPositionSize > 0n ? "pos" : a.openPositionSize < 0n ? "neg" : ""}`}>{fmtLots(a.openPositionSize)}</td>
                <td className="r mono">{a.entryPriceE6 ? `$${fmtUsd(a.entryPriceE6)}` : "—"}</td>
                <td className="r mono">${fmtUsd(a.collateralBalance)}</td>
                <td className={`r mono ${h.upnl >= 0n ? "pos" : "neg"}`}>{fmtUsd(h.upnl)}</td>
                <td className="r mono">${fmtUsd(h.equity)}</td>
                <td className="r mono">${fmtUsd(h.mm)}</td>
                <td>{liquidated ? <span className="pill bad">LIQUIDATED</span> : a.openPositionSize === 0n ? <span className="pill">flat</span> :
                  <span className="health"><span style={{ width: `${Math.min(100, (ratio / 10) * 100)}%` }} className={ratio < 1 ? "bad" : ratio < 2 ? "warn" : "good"} /><em>{ratio.toFixed(1)}×</em></span>}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <ul className="events">
        {healthyReject && <li>Liquidating healthy <b>alice</b> → <b>{healthyReject.error}</b> <a href={healthyReject.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>}
        {insolventClose && <li><b>charlie</b> tried to close while insolvent → <b>{insolventClose.error}</b> <a href={insolventClose.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>}
        {liqStep && <li><b>charlie</b> (6 USDC, 0.3 SOL long) fell below maintenance at $128 → liquidator took the position at mark; the shortfall was paid by the insurance fund, bad debt stayed 0 <a href={liqStep.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>}
        {closes.map((c) => <li key={c.signature}>{c.label} <a href={c.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>)}
      </ul>
    </section>
  );
}

function ProofTimeline({ proof, section }: { proof: Proof; section: string }) {
  const steps = proof.steps.filter((s) => s.section === section);
  const rejected = steps.filter((s) => s.expectFailure).length;
  return (
    <section className="panel wide" data-testid="timeline">
      <h2>Live devnet proof · {steps.length} transactions · {rejected} intentional rejections</h2>
      <ol className="timeline">
        {steps.map((s) => (
          <li key={s.signature} className={s.expectFailure ? "rejected" : s.ok ? "ok" : "fail"}>
            <span className="num">{String(s.step).padStart(2, "0")}</span>
            <span className="ph">{s.phase.split(" ")[0]}</span>
            <span className="lab">{s.label}{s.expectFailure && <em> · rejected: {s.error}</em>}</span>
            <a href={s.explorer} target="_blank" rel="noreferrer" className="mono">{short(s.signature, 6)} ↗</a>
          </li>
        ))}
      </ol>
    </section>
  );
}

function AbortView({ sec, proof, who }: { sec: AbortSection; proof: Proof; who: (s: string) => string }) {
  const m = sec.finalMarket;
  return (
    <>
      <ol className="rail" data-testid="phase-rail">
        {["Quoting", "Fixing", "Aborted", "Refunded"].map((p, i) => <li key={p} className={i < 3 ? "done" : "active"}><span className="n">{i + 1}</span><div><b>{p}</b><small>{["fill matched pre-print", "only 2 of 5 observations", ABORT_REASONS[m.abortReason], "100% of collateral returned"][i]}</small></div></li>)}
      </ol>
      <div className="grid">
        <section className="panel">
          <h2>Why it aborted</h2>
          <p className="hint">The oracle produced 2 observations; the market requires {m.minObservations}. <code>publish_official_print</code> is rejected, so anyone may call <code>abort_fixing</code> once the window ends. No print means no conversion: every fill is voided and every reserve released.</p>
          <div className="kv">
            <span>Abort reason</span><b className="mono">{sec.abortReason}</b>
            <span>Observations</span><b className="mono">{m.observations.length} / {m.minObservations}</b>
            <span>Fills voided</span><b className="mono">{String(m.voidedFills)} / {String(m.totalFills)}</b>
            <span>Vault after refunds</span><b className="mono">{fmtUsd(BigInt(sec.vaultAfter))} USDC</b>
            <span>Deposited / withdrawn</span><b className="mono">{fmtUsd(m.totalDeposited)} / {fmtUsd(m.totalWithdrawn)}</b>
          </div>
        </section>
        <section className="panel">
          <h2>Voided fills &amp; final balances</h2>
          <table className="tbl compact"><tbody>
            {sec.finalBook.fills.map((f) => <tr key={String(f.fillId)}><td className="mono">#{String(f.fillId)}</td><td>{who(f.longOwner)} / {who(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)} SOL</td><td><span className="pill bad">{f.status}</span></td></tr>)}
          </tbody></table>
          <table className="tbl compact"><thead><tr><th>Trader</th><th className="r">Cash</th><th className="r">Reserved</th><th className="r">Position</th></tr></thead><tbody>
            {Object.entries(sec.finalMargins).map(([n, a]) => <tr key={n}><td>{n}</td><td className="r mono">{fmtUsd(a.collateralBalance)}</td><td className="r mono">{fmtUsd(a.reservedMargin)}</td><td className="r mono">{fmtLots(a.openPositionSize)}</td></tr>)}
          </tbody></table>
        </section>
      </div>
      <ProofTimeline proof={proof} section="B" />
    </>
  );
}

function PythView({ sec, proof, who }: { sec: PythSection; proof: Proof; who: (s: string) => string }) {
  const m = sec.finalMarket;
  const f = sec.finalBook.fills[0];
  return (
    <>
      <PhaseRail phase={m.phase} />
      <div className="grid">
        <section className="panel" data-testid="pyth">
          <h2>Permissionless fixing from Pyth <span className="tag">SOL/USD · fully verified</span></h2>
          <p className="hint">Any wallet can crank <code>record_pyth_observation</code>. The program checks the account owner (Pyth receiver), full Wormhole verification, the feed id, staleness (≤ {m.maxOracleAgeSecs}s), confidence (≤ {m.maxConfBps / 100}%), that the update was published inside the window and is strictly newer than the last one.</p>
          <table className="tbl compact">
            <thead><tr><th>#</th><th className="r">Pyth publish time (UTC)</th><th className="r">Price</th></tr></thead>
            <tbody>{sec.pythObservations.map((o, i) => <tr key={i}><td>{i + 1}</td><td className="r mono">{new Date(o.publishTime * 1000).toISOString().slice(11, 19)}</td><td className="r mono">${fmtUsd(o.priceE6, 4)}</td></tr>)}</tbody>
          </table>
          <div className="printbox">
            <div><small>OFFICIAL PRINT</small><b className="mono">${fmtUsd(m.officialPrintE6, 4)}</b><span className="lock">LOCKED</span></div>
            <div><small>Median</small><span className="mono">${fmtUsd(m.printMedianE6, 4)}</span></div>
            <div><small>Inliers / rejected</small><span className="mono">{m.printInliers} / {m.printRejected}</span></div>
            <div><small>Post-print mark (Pyth)</small><span className="mono">${fmtUsd(m.postPrintMarkE6, 4)}</span></div>
          </div>
          <p className="hash"><small>Pyth price account</small><a className="mono" href={explorerAddr(sec.pythAccount)} target="_blank" rel="noreferrer">{sec.pythAccount}</a></p>
        </section>
        <section className="panel">
          <h2>Converted at print − 3 ticks</h2>
          {f && <div className="kv">
            <span>Fill</span><b className="mono">#{String(f.fillId)} · {who(f.longOwner)} long / {who(f.shortOwner)} short · {fmtLots(f.qty)} SOL</b>
            <span>Entry</span><b className="mono">${fmtUsd(f.entryPriceE6, 4)} = ${fmtUsd(m.officialPrintE6, 4)} − $0.03</b>
          </div>}
          <table className="tbl compact"><thead><tr><th>Trader</th><th className="r">Size</th><th className="r">Entry</th><th className="r">Equity</th></tr></thead><tbody>
            {Object.entries(sec.finalMargins).map(([n, a]) => <tr key={n}><td>{n}</td><td className="r mono">{fmtLots(a.openPositionSize)}</td><td className="r mono">${fmtUsd(a.entryPriceE6, 4)}</td><td className="r mono">${fmtUsd(accountHealth(m, a).equity)}</td></tr>)}
          </tbody></table>
        </section>
      </div>
      <ProofTimeline proof={proof} section="C" />
    </>
  );
}
