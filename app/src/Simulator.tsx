import { useMemo, useState } from "react";
import { MAX_ORDER_LOTS, MIN_ORDER_LOTS, absBig, computeOfficialPrint, fmtLots, fmtUsd, parseFixed } from "./lib/settlepeg";

// Client-side mirror of the onchain rules (integer lots, BigInt prices) so judges can poke at the mechanism.
type Side = "Bid" | "Ask";
interface Order { id: number; owner: string; side: Side; ticks: bigint; qty: bigint; seq: number }
interface Fill { id: number; long: string; short: string; qty: bigint; ticks: bigint }
type Phase = "Quoting" | "Printed" | "Aborted";

const TICK = 10_000n;
const MAX_BASIS = 500n;
const MAX_DEV = 200;
const MIN_OBS = 5;
const MAX_OBS = 32;
const REF = 150_000_000n;
const ENV_LO = 120_000_000n, ENV_HI = 180_000_000n; // ±20% envelope
const SEED_OBS = [150_000_000n, 150_100_000n, 149_900_000n, 150_050_000n, 149_950_000n];
const SEED_BOOK: Order[] = [
  { id: 1, owner: "bob", side: "Ask", ticks: 10n, qty: 1000n, seq: 1 },
  { id: 2, owner: "liquidator", side: "Ask", ticks: 10n, qty: 500n, seq: 2 },
  { id: 3, owner: "bob", side: "Ask", ticks: 20n, qty: 500n, seq: 3 },
  { id: 4, owner: "alice", side: "Bid", ticks: -5n, qty: 200n, seq: 4 },
];

/** Same algorithm as the program: best basis, then FIFO; self-cross rejects the whole order. */
function match(book: Order[], incoming: Order): { error: string } | { book: Order[]; fills: Omit<Fill, "id">[] } {
  const next = book.map((o) => ({ ...o }));
  const fills: Omit<Fill, "id">[] = [];
  let rem = incoming.qty;
  while (rem > 0n) {
    const opp = next.filter((o) => o.side !== incoming.side && o.qty > 0n &&
      (incoming.side === "Bid" ? o.ticks <= incoming.ticks : o.ticks >= incoming.ticks));
    if (!opp.length) break;
    opp.sort((a, b) => Number(incoming.side === "Bid" ? a.ticks - b.ticks : b.ticks - a.ticks) || a.seq - b.seq);
    const mk = opp[0];
    if (mk.owner === incoming.owner) return { error: "SelfTrade: would cross your own resting order" };
    const q = rem < mk.qty ? rem : mk.qty;
    mk.qty -= q; rem -= q;
    fills.push(incoming.side === "Bid"
      ? { long: incoming.owner, short: mk.owner, qty: q, ticks: mk.ticks }
      : { long: mk.owner, short: incoming.owner, qty: q, ticks: mk.ticks });
  }
  const book2 = next.filter((o) => o.qty > 0n);
  if (rem > 0n) book2.push({ ...incoming, qty: rem });
  return { book: book2, fills };
}

export function Simulator() {
  const [book, setBook] = useState<Order[]>(SEED_BOOK);
  const [fills, setFills] = useState<Fill[]>([]);
  const [seq, setSeq] = useState(5);
  const [form, setForm] = useState({ owner: "charlie", side: "Bid" as Side, ticks: "15", qty: "1.2" });
  const [obs, setObs] = useState<bigint[]>(SEED_OBS);
  const [msg, setMsg] = useState<string>("");
  const [phase, setPhase] = useState<Phase>("Quoting");

  const print = useMemo(() => computeOfficialPrint(obs, MAX_DEV), [obs]);
  const naive = obs.length ? obs.reduce((a, b) => a + b, 0n) / BigInt(obs.length) : 0n;
  const publishable = !!print && obs.length >= MIN_OBS && print.inliers >= MIN_OBS && print.print >= ENV_LO && print.print <= ENV_HI;
  const why = !print || obs.length < MIN_OBS ? `needs ≥ ${MIN_OBS} observations`
    : print.inliers < MIN_OBS ? `only ${print.inliers} inliers (needs ${MIN_OBS}) → abort`
    : print.print < ENV_LO || print.print > ENV_HI ? "print outside the $120–$180 envelope → abort" : "";

  const submit = () => {
    if (phase !== "Quoting") return setMsg("WrongPhase: quoting is closed");
    const qty = parseFixed(form.qty, 3);
    const ticks = parseFixed(form.ticks, 0);
    if (qty === null || ticks === null) return setMsg("Invalid number (size ≤ 3 decimals, basis integer ticks)");
    if (qty <= 0n) return setMsg("ZeroQuantity");
    if (qty < MIN_ORDER_LOTS) return setMsg(`OrderTooSmall: minimum ${fmtLots(MIN_ORDER_LOTS)} SOL`);
    if (qty > MAX_ORDER_LOTS) return setMsg(`OrderTooLarge: maximum ${fmtLots(MAX_ORDER_LOTS)} SOL`);
    if (absBig(ticks) > MAX_BASIS) return setMsg(`BasisOutOfRange: |basis| ≤ ${MAX_BASIS} ticks`);
    const r = match(book, { id: seq, seq, owner: form.owner, side: form.side, ticks, qty });
    if ("error" in r) return setMsg(r.error);
    setSeq(seq + 1);
    setBook(r.book);
    setFills((f) => [...f, ...r.fills.map((x, i) => ({ ...x, id: f.length + i + 1 }))]);
    setMsg(r.fills.length ? `${r.fills.length} fill(s) at basis ${r.fills.map((x) => (x.ticks > 0n ? "+" : "") + x.ticks).join(", ")}: print still unknown` : "rested on book");
  };
  const addObs = (p: bigint) => obs.length < MAX_OBS ? setObs([...obs, p]) : setMsg("ObservationBufferFull");
  const reset = () => { setBook(SEED_BOOK); setFills([]); setSeq(5); setObs(SEED_OBS); setPhase("Quoting"); setMsg(""); };

  const asks = book.filter((o) => o.side === "Ask").sort((a, b) => Number(b.ticks - a.ticks) || a.seq - b.seq);
  const bids = book.filter((o) => o.side === "Bid").sort((a, b) => Number(b.ticks - a.ticks) || a.seq - b.seq);
  const sgn = (t: bigint) => `${t > 0n ? "+" : ""}${t}`;

  return (
    <div className="grid sim" data-testid="simulator">
      <section className="panel">
        <h2>1 · Quote the basis <span className="tag">{phase}</span></h2>
        <div className="form">
          <label>Trader<select value={form.owner} onChange={(e) => setForm({ ...form, owner: e.target.value })}>
            {["alice", "bob", "charlie", "liquidator"].map((n) => <option key={n}>{n}</option>)}</select></label>
          <label>Side<select value={form.side} onChange={(e) => setForm({ ...form, side: e.target.value as Side })}><option>Bid</option><option>Ask</option></select></label>
          <label>Basis (ticks)<input inputMode="numeric" value={form.ticks} onChange={(e) => setForm({ ...form, ticks: e.target.value })} /></label>
          <label>Size (SOL)<input inputMode="decimal" value={form.qty} onChange={(e) => setForm({ ...form, qty: e.target.value })} /></label>
          <button onClick={submit} disabled={phase !== "Quoting"}>Place TAS order</button>
        </div>
        {msg && <p className="hint" data-testid="sim-msg">{msg}</p>}
        <table className="tbl compact">
          <thead><tr><th>Side</th><th className="r">Basis</th><th className="r">Size</th><th>Owner</th><th className="r">Seq</th></tr></thead>
          <tbody>
            {asks.map((o) => <tr key={o.id} className="ask"><td>ASK</td><td className="r mono">{sgn(o.ticks)}</td><td className="r mono">{fmtLots(o.qty)}</td><td>{o.owner}</td><td className="r mono">{o.seq}</td></tr>)}
            <tr className="mid"><td colSpan={5}>OFFICIAL PRINT · {phase === "Printed" && print ? <span className="mono">${fmtUsd(print.print)}</span> : phase === "Aborted" ? "ABORTED: no print" : "does not exist yet"}</td></tr>
            {bids.map((o) => <tr key={o.id} className="bid"><td>BID</td><td className="r mono">{sgn(o.ticks)}</td><td className="r mono">{fmtLots(o.qty)}</td><td>{o.owner}</td><td className="r mono">{o.seq}</td></tr>)}
          </tbody>
        </table>
      </section>

      <section className="panel">
        <h2>2 · Fixing window</h2>
        <p className="hint">Mean of observations within ±{MAX_DEV / 100}% of the window median; needs ≥ {MIN_OBS} inliers and a print inside the ${fmtUsd(ENV_LO, 0)}–${fmtUsd(ENV_HI, 0)} envelope (ref ${fmtUsd(REF, 0)} ± 20%), otherwise the market aborts and every fill is voided.</p>
        <div className="obs">
          {obs.map((p, i) => (
            <span key={i} className={print && !print.isInlier(p) ? "chip out" : "chip"}>
              ${fmtUsd(p)}<button aria-label="remove" onClick={() => setObs(obs.filter((_, j) => j !== i))} disabled={phase !== "Quoting"}>×</button>
            </span>
          ))}
        </div>
        <div className="form">
          <button onClick={() => addObs((print?.median ?? REF) * 2n)} disabled={phase !== "Quoting"} data-testid="spike">Inject 2× spike</button>
          <button onClick={() => addObs(149_900_000n + BigInt(Math.floor(Math.random() * 200_001)))} disabled={phase !== "Quoting"}>Add normal tick</button>
          <button onClick={reset}>Reset all</button>
        </div>
        {print && (
          <div className="printbox">
            <div><small>Robust print</small><b className="mono">${fmtUsd(print.print)}</b></div>
            <div><small>Median</small><span className="mono">${fmtUsd(print.median)}</span></div>
            <div><small>Inliers / rejected</small><span className="mono">{print.inliers} / <em className="neg">{print.rejected}</em></span></div>
            <div><small>Naive TWAP</small><span className={`mono ${absBig(naive - print.print) * 100n > print.print ? "neg" : ""}`}>${fmtUsd(naive)}</span></div>
          </div>
        )}
        <div className="form">
          <button className="primary" disabled={phase !== "Quoting" || !publishable} onClick={() => setPhase("Printed")} data-testid="publish">Publish official print (write-once)</button>
          <button disabled={phase !== "Quoting" || publishable} onClick={() => setPhase("Aborted")}>Abort fixing</button>
          {phase === "Printed" && <span className="lock">LOCKED: restatement fails with PrintAlreadyPublished</span>}
          {phase === "Quoting" && why && <span className="hint warnline">{why}</span>}
        </div>
      </section>

      <section className="panel wide">
        <h2>3 · Conversion tape</h2>
        <table className="tbl">
          <thead><tr><th>Fill</th><th>Long</th><th>Short</th><th className="r">Size</th><th className="r">Basis</th><th className="r">Entry = print + basis</th></tr></thead>
          <tbody>
            {fills.length === 0 && <tr><td colSpan={6} className="dim">No fills yet. Place a crossing order (e.g. charlie BID +15).</td></tr>}
            {fills.map((f) => (
              <tr key={f.id}><td className="mono">#{f.id}</td><td>{f.long}</td><td>{f.short}</td><td className="r mono">{fmtLots(f.qty)}</td><td className="r mono">{sgn(f.ticks)}</td>
                <td className="r mono strong">{phase === "Printed" && print ? `$${fmtUsd(print.print)} ${f.ticks < 0n ? "−" : "+"} $${fmtUsd(absBig(f.ticks) * TICK)} = $${fmtUsd(print.print + f.ticks * TICK)}` : phase === "Aborted" ? "VOIDED: reserves released" : "awaiting print"}</td></tr>
            ))}
          </tbody>
        </table>
      </section>
    </div>
  );
}
