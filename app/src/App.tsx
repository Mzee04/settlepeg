import { useEffect, useMemo, useState } from "react";
import { Connection, PublicKey } from "@solana/web3.js";
import {
  PROGRAM_ID, PHASES, decodeBook, decodeMargin, decodeMarket, fmtUsd, fmtLots, short,
  type BookState, type MarginState, type MarketState,
} from "./lib/settlepeg";
import type { Proof } from "./types";
import { Simulator } from "./Simulator";

const DEVNET_RPC = "https://api.devnet.solana.com";
const explorerAddr = (a: string) => `https://explorer.solana.com/address/${a}?cluster=devnet`;

type Net = { status: "connecting" | "online" | "offline"; slot?: number; deployed?: boolean };

function useDevnet(): Net {
  const [net, setNet] = useState<Net>({ status: "connecting" });
  useEffect(() => {
    const conn = new Connection(DEVNET_RPC, "confirmed");
    let alive = true;
    const tick = async () => {
      try {
        const [slot, prog] = await Promise.all([conn.getSlot(), conn.getAccountInfo(PROGRAM_ID)]);
        if (alive) setNet({ status: "online", slot, deployed: !!prog?.executable });
      } catch {
        if (alive) setNet((n) => ({ ...n, status: "offline" }));
      }
    };
    tick();
    const id = setInterval(tick, 12_000);
    return () => { alive = false; clearInterval(id); };
  }, []);
  return net;
}

interface View { market: MarketState; book: BookState; margins: Record<string, MarginState>; source: "live" | "snapshot" }

function useMarketView(proof: Proof | null): View | null {
  const [live, setLive] = useState<View | null>(null);
  useEffect(() => {
    if (!proof || proof.cluster !== "devnet") return;
    const conn = new Connection(DEVNET_RPC, "confirmed");
    let alive = true;
    const load = async () => {
      try {
        const names = Object.keys(proof.traders);
        const keys = [proof.market, proof.book, ...names.map((n) => proof.traders[n].margin)].map((k) => new PublicKey(k));
        const infos = await conn.getMultipleAccountsInfo(keys);
        if (!infos[0] || !infos[1]) return;
        const margins: Record<string, MarginState> = {};
        names.forEach((n, i) => { const a = infos[i + 2]; if (a) margins[n] = decodeMargin(a.data); });
        if (alive) setLive({ market: decodeMarket(infos[0].data), book: decodeBook(infos[1].data), margins, source: "live" });
      } catch { /* keep snapshot */ }
    };
    load();
    const id = setInterval(load, 15_000);
    return () => { alive = false; clearInterval(id); };
  }, [proof]);
  if (live) return live;
  if (!proof) return null;
  return { market: proof.finalMarket, book: proof.finalBook, margins: proof.finalMargins, source: "snapshot" };
}

export default function App() {
  const [proof, setProof] = useState<Proof | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [tab, setTab] = useState<"proof" | "sim">("proof");
  const net = useDevnet();
  const view = useMarketView(proof);

  useEffect(() => {
    fetch(`${import.meta.env.BASE_URL}proof.json`)
      .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`proof.json ${r.status}`))))
      .then(setProof)
      .catch((e) => setLoadErr(String(e)));
  }, []);

  const names = useMemo(() => {
    const m: Record<string, string> = {};
    if (proof) for (const [n, t] of Object.entries(proof.traders)) m[t.owner] = n;
    return m;
  }, [proof]);
  const who = (pk: string) => names[pk] ?? short(pk);
  const isDevnetProof = proof?.cluster === "devnet";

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
          <span className={`badge net-${net.status}`} data-testid="net-badge">
            <i />DEVNET {net.status === "online" ? `· slot ${net.slot?.toLocaleString()}` : net.status.toUpperCase()}
          </span>
          <a className={`badge ${net.deployed ? "ok" : "warn"}`} href={explorerAddr(PROGRAM_ID.toBase58())} target="_blank" rel="noreferrer">
            PROGRAM {short(PROGRAM_ID.toBase58(), 5)} · {net.deployed === undefined ? "…" : net.deployed ? "DEPLOYED" : "NOT YET DEPLOYED"}
          </a>
          {view && <span className={`badge ${view.source === "live" ? "ok" : "muted"}`}>{view.source === "live" ? "LIVE STATE" : isDevnetProof ? "SNAPSHOT" : "LOCALNET REHEARSAL"}</span>}
        </div>
      </header>

      <section className="thesis">
        <strong>You trade the basis, not the live oracle.</strong> Quotes are signed ticks around an official print that
        <em> does not exist yet</em>. After a declared fixing window the print is published once, locked forever, and every fill
        converts at <code>official_print + basis × tick</code>.
      </section>

      <nav className="tabs" role="tablist">
        <button role="tab" aria-selected={tab === "proof"} onClick={() => setTab("proof")}>Proof run</button>
        <button role="tab" aria-selected={tab === "sim"} onClick={() => setTab("sim")}>Basis-book simulator</button>
      </nav>

      {loadErr && <div className="panel error">Could not load proof data: {loadErr}</div>}

      {tab === "sim" && <Simulator />}

      {tab === "proof" && proof && view && (
        <>
          <PhaseRail phase={view.market.phase} />
          <div className="grid">
            <BookPanel proof={proof} who={who} />
            <FixingPanel proof={proof} market={view.market} />
            <TapePanel proof={proof} book={view.book} market={view.market} who={who} />
            <RiskPanel proof={proof} market={view.market} margins={view.margins} />
          </div>
          <ProofTimeline proof={proof} />
        </>
      )}
      <footer className="foot">
        Program <a href={explorerAddr(PROGRAM_ID.toBase58())} target="_blank" rel="noreferrer">{PROGRAM_ID.toBase58()}</a>
        {proof && <> · market <span className="mono">{short(proof.market, 6)}</span> · run {new Date(proof.startedAt).toUTCString()}</>}
      </footer>
    </div>
  );
}

function PhaseRail({ phase }: { phase: string }) {
  const idx = PHASES.indexOf(phase as (typeof PHASES)[number]);
  const sub = ["two-sided basis book, no print", "quotes frozen, window observed", "print locked, write-once", "fills booked as perps"];
  return (
    <ol className="rail" data-testid="phase-rail">
      {PHASES.map((p, i) => (
        <li key={p} className={i < idx ? "done" : i === idx ? "active" : ""}>
          <span className="n">{i + 1}</span>
          <div><b>{p}</b><small>{sub[i]}</small></div>
        </li>
      ))}
    </ol>
  );
}

function BookPanel({ proof, who }: { proof: Proof; who: (s: string) => string }) {
  const book = proof.preprintBook;
  const tick = proof.terms.tickSizeE6;
  const asks = [...book.asks].sort((a, b) => b.basisTicks - a.basisTicks || a.seq - b.seq);
  const bids = [...book.bids].sort((a, b) => b.basisTicks - a.basisTicks || a.seq - b.seq);
  const sgn = (t: number) => (t > 0 ? `+${t}` : `${t}`);
  return (
    <section className="panel" data-testid="book">
      <h2>Basis-tick order book <span className="tag">pre-print snapshot</span></h2>
      <p className="hint">Prices are ticks of ${fmtUsd(tick)} relative to the <b>future</b> official print. Matching was onchain: best basis, then FIFO.</p>
      <table className="tbl">
        <thead><tr><th>Side</th><th>Basis</th><th>Implied entry</th><th className="r">Size (SOL)</th><th>Owner</th><th className="r">Seq</th></tr></thead>
        <tbody>
          {asks.length === 0 && <tr className="ask"><td>ASK</td><td colSpan={5} className="dim">all asks filled</td></tr>}
          {asks.map((o) => (
            <tr key={o.orderId} className="ask"><td>ASK</td><td className="mono">{sgn(o.basisTicks)}</td><td className="mono">PRINT {o.basisTicks >= 0 ? "+" : "−"} ${fmtUsd(Math.abs(o.basisTicks) * tick)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td>{who(o.owner)}</td><td className="r mono">{o.seq}</td></tr>
          ))}
          <tr className="mid"><td colSpan={6}>OFFICIAL PRINT · <span className="mono">not yet published</span></td></tr>
          {bids.map((o) => (
            <tr key={o.orderId} className="bid"><td>BID</td><td className="mono">{sgn(o.basisTicks)}</td><td className="mono">PRINT {o.basisTicks >= 0 ? "+" : "−"} ${fmtUsd(Math.abs(o.basisTicks) * tick)}</td><td className="r mono">{fmtLots(o.remaining)}</td><td>{who(o.owner)}</td><td className="r mono">{o.seq}</td></tr>
          ))}
        </tbody>
      </table>
      <h3>Matched before the print existed</h3>
      <table className="tbl compact">
        <thead><tr><th>Fill</th><th>Long</th><th>Short</th><th className="r">Size</th><th className="r">Basis</th><th>Priority</th></tr></thead>
        <tbody>
          {book.fills.map((f, i) => (
            <tr key={f.fillId}><td className="mono">#{f.fillId}</td><td>{who(f.longOwner)}</td><td>{who(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)}</td><td className="r mono">{sgn(f.basisTicks)}</td>
              <td className="dim">{i === 0 ? "first at +10 (FIFO #1)" : i === 1 ? "same price, later (FIFO #2)" : "resting remainder"}</td></tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

function FixingPanel({ proof, market }: { proof: Proof; market: MarketState }) {
  const op = proof.officialPrint;
  const obs = op.observations;
  const dev = proof.terms.maxDeviationBps;
  const lo = op.medianE6 * (1 - dev / 10000), hi = op.medianE6 * (1 + dev / 10000);
  const restate = proof.steps.find((s) => s.error?.includes("PrintAlreadyPublished"));
  const prices = obs.map((o) => o.priceE6);
  const max = Math.max(...prices) * 1.05, min = Math.min(...prices) * 0.97;
  const W = 520, H = 150, pad = 28;
  const x = (i: number) => pad + (i * (W - 2 * pad)) / Math.max(1, obs.length - 1);
  const y = (p: number) => H - pad - ((p - min) / (max - min)) * (H - 2 * pad);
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
        <line x1={pad} x2={W - pad} y1={y(op.officialPrintE6)} y2={y(op.officialPrintE6)} className="printline" />
        <text x={W - pad} y={y(op.officialPrintE6) - 4} textAnchor="end" className="lbl">print ${fmtUsd(op.officialPrintE6)}</text>
        {obs.map((o, i) => {
          const out = Math.abs(o.priceE6 - op.medianE6) * 10000 > op.medianE6 * dev;
          return (
            <g key={o.slot}>
              <line x1={x(i)} x2={x(i)} y1={H - pad} y2={y(o.priceE6)} className={out ? "stem out" : "stem"} />
              <circle cx={x(i)} cy={y(o.priceE6)} r={out ? 6 : 4} className={out ? "pt out" : "pt"} />
              {out && <text x={x(i) + 9} y={y(o.priceE6) + 4} className="lbl neg">2× spike rejected</text>}
            </g>
          );
        })}
        <text x={pad} y={H - 8} className="lbl">±{dev / 100}% band around median</text>
      </svg>
      <table className="tbl compact">
        <thead><tr><th>#</th><th className="r">Slot</th><th className="r">Price</th><th>Verdict</th></tr></thead>
        <tbody>
          {obs.map((o, i) => {
            const out = Math.abs(o.priceE6 - op.medianE6) * 10000 > op.medianE6 * dev;
            return <tr key={o.slot} className={out ? "rej" : ""}><td>{i + 1}</td><td className="r mono">{o.slot.toLocaleString()}</td><td className="r mono">${fmtUsd(o.priceE6)}</td><td>{out ? "REJECTED outlier" : "inlier"}</td></tr>;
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

function TapePanel({ proof, book, market, who }: { proof: Proof; book: BookState; market: MarketState; who: (s: string) => string }) {
  const tick = proof.terms.tickSizeE6;
  const txFor = (id: number) => proof.steps.find((s) => s.detail && (s.detail as { fillId?: number }).fillId === id);
  return (
    <section className="panel" data-testid="tape">
      <h2>Conversion tape</h2>
      <p className="hint">Each fill books a long and a short perp at exactly <code>print + basis × ${fmtUsd(tick)}</code>.</p>
      <table className="tbl">
        <thead><tr><th>Fill</th><th>Long / Short</th><th className="r">Size</th><th className="r">Print</th><th className="r">Basis</th><th className="r">Entry</th><th>Tx</th></tr></thead>
        <tbody>
          {book.fills.map((f) => {
            const tx = txFor(f.fillId);
            return (
              <tr key={f.fillId}>
                <td className="mono">#{f.fillId}</td><td>{who(f.longOwner)} / {who(f.shortOwner)}</td><td className="r mono">{fmtLots(f.qty)}</td>
                <td className="r mono">${fmtUsd(market.officialPrintE6)}</td><td className="r mono">{f.basisTicks >= 0 ? "+" : ""}{f.basisTicks}</td>
                <td className="r mono strong">{f.converted ? `$${fmtUsd(f.entryPriceE6)}` : "pending"}</td>
                <td>{tx ? <a href={tx.explorer} target="_blank" rel="noreferrer">{short(tx.signature, 4)} ↗</a> : "—"}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <div className="kv"><span>Open interest</span><b className="mono">{fmtLots(market.openInterestLots)} SOL</b><span>Fills converted</span><b className="mono">{market.convertedFills}/{market.totalFills}</b><span>Bad debt</span><b className="mono">${fmtUsd(market.badDebt)}</b></div>
    </section>
  );
}

function RiskPanel({ proof, market, margins }: { proof: Proof; market: MarketState; margins: Record<string, MarginState> }) {
  const mark = market.postPrintMarkE6 || market.officialPrintE6;
  const liqStep = proof.steps.find((s) => s.ok && s.label.startsWith("permissionless liquidation"));
  const healthyReject = proof.steps.find((s) => s.error?.includes("AccountHealthy"));
  return (
    <section className="panel" data-testid="risk">
      <h2>Positions, margin &amp; liquidation <span className="tag">mark ${fmtUsd(mark)}</span></h2>
      <table className="tbl">
        <thead><tr><th>Trader</th><th className="r">Size (SOL)</th><th className="r">Entry</th><th className="r">Cash</th><th className="r">uPnL</th><th className="r">Equity</th><th className="r">Maint.</th><th>Health</th></tr></thead>
        <tbody>
          {Object.entries(margins).map(([n, a]) => {
            const upnl = a.openPositionSize ? (a.openPositionSize * (mark - a.entryPriceE6)) / 1000 : 0;
            const eq = a.collateralBalance + upnl;
            const mm = (Math.abs(a.openPositionSize) * mark / 1000) * market.maintenanceMarginBps / 10000;
            const ratio = mm ? eq / mm : Infinity;
            const liquidated = n === "charlie" && a.openPositionSize === 0 && a.realizedPnl < 0;
            return (
              <tr key={n} className={liquidated ? "rej" : ""}>
                <td>{n}</td>
                <td className={`r mono ${a.openPositionSize > 0 ? "pos" : a.openPositionSize < 0 ? "neg" : ""}`}>{(a.openPositionSize / 1000).toFixed(3)}</td>
                <td className="r mono">{a.entryPriceE6 ? `$${fmtUsd(a.entryPriceE6)}` : "—"}</td>
                <td className="r mono">${fmtUsd(a.collateralBalance)}</td>
                <td className={`r mono ${upnl >= 0 ? "pos" : "neg"}`}>{fmtUsd(upnl)}</td>
                <td className="r mono">${fmtUsd(eq)}</td>
                <td className="r mono">${fmtUsd(mm)}</td>
                <td>{liquidated ? <span className="pill bad">LIQUIDATED</span> : a.openPositionSize === 0 ? <span className="pill">flat</span> :
                  <span className="health"><span style={{ width: `${Math.min(100, (ratio / 10) * 100)}%` }} className={ratio < 1 ? "bad" : ratio < 2 ? "warn" : "good"} /><em>{ratio.toFixed(1)}×</em></span>}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <ul className="events">
        {healthyReject && <li>Liquidating healthy <b>alice</b> → <b>{healthyReject.error}</b> <a href={healthyReject.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>}
        {liqStep && <li><b>charlie</b> (5 USDC, 0.3 SOL long) fell below maintenance at ${fmtUsd(mark)} → liquidator took the position at mark and earned the fee <a href={liqStep.explorer} target="_blank" rel="noreferrer">tx ↗</a></li>}
      </ul>
    </section>
  );
}

function ProofTimeline({ proof }: { proof: Proof }) {
  const devnet = proof.cluster === "devnet";
  return (
    <section className="panel wide" data-testid="timeline">
      <h2>{devnet ? "Live devnet proof" : "Rehearsal proof (localnet, same binary)"} · {proof.steps.length} transactions</h2>
      {!devnet && <p className="hint warnline">This run used a local validator loaded with the exact program binary. The same script runs against devnet once the deployer is funded; links below point to the local cluster.</p>}
      <ol className="timeline">
        {proof.steps.map((s) => (
          <li key={s.signature} className={s.expectFailure ? "rejected" : s.ok ? "ok" : "fail"}>
            <span className="num">{String(s.step).padStart(2, "0")}</span>
            <span className="ph">{s.phase.split(" ")[0]}</span>
            <span className="lab">{s.label}{s.expectFailure && <em> — rejected: {s.error}</em>}</span>
            <a href={s.explorer} target="_blank" rel="noreferrer" className="mono">{short(s.signature, 6)} ↗</a>
          </li>
        ))}
      </ol>
    </section>
  );
}
