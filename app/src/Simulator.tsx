import { useMemo, useState } from "react";
import { computeOfficialPrint, fmtUsd } from "./lib/settlepeg";

// Client-side mirror of the onchain rules so judges can poke at the mechanism.
type Side = "Bid" | "Ask";
interface Order { id: number; owner: string; side: Side; ticks: number; qty: number; seq: number }
interface Fill { id: number; long: string; short: string; qty: number; ticks: number }

const TICK = 10_000;
const MAX_DEV = 200;
const SEED_OBS = [150_000_000, 150_100_000, 149_900_000, 150_050_000, 149_950_000];

function match(book: Order[], incoming: Order) {
  const next = book.map((o) => ({ ...o }));
  const fills: Omit<Fill, "id">[] = [];
  let rem = incoming.qty;
  for (;;) {
    if (!rem) break;
    const opp = next.filter((o) => o.side !== incoming.side && o.qty > 0 &&
      (incoming.side === "Bid" ? o.ticks <= incoming.ticks : o.ticks >= incoming.ticks));
    if (!opp.length) break;
    opp.sort((a, b) => (incoming.side === "Bid" ? a.ticks - b.ticks : b.ticks - a.ticks) || a.seq - b.seq);
    const mk = opp[0];
    if (mk.owner === incoming.owner) return { error: "SelfTrade: would cross your own resting order" };
    const q = Math.min(rem, mk.qty);
    mk.qty -= q; rem -= q;
    fills.push(incoming.side === "Bid"
      ? { long: incoming.owner, short: mk.owner, qty: q, ticks: mk.ticks }
      : { long: mk.owner, short: incoming.owner, qty: q, ticks: mk.ticks });
  }
  const book2 = next.filter((o) => o.qty > 0);
  if (rem) book2.push({ ...incoming, qty: rem });
  return { book: book2, fills };
}

export function Simulator() {
  const [book, setBook] = useState<Order[]>([
    { id: 1, owner: "bob", side: "Ask", ticks: 10, qty: 1.0, seq: 1 },
    { id: 2, owner: "liquidator", side: "Ask", ticks: 10, qty: 0.5, seq: 2 },
    { id: 3, owner: "bob", side: "Ask", ticks: 20, qty: 0.5, seq: 3 },
    { id: 4, owner: "alice", side: "Bid", ticks: -5, qty: 0.2, seq: 4 },
  ]);
  const [fills, setFills] = useState<Fill[]>([]);
  const [form, setForm] = useState({ owner: "charlie", side: "Bid" as Side, ticks: 15, qty: 1.2 });
  const [obs, setObs] = useState<number[]>(SEED_OBS);
  const [msg, setMsg] = useState<string>("");
  const [printed, setPrinted] = useState(false);
  const seq = useMemo(() => Math.max(0, ...book.map((o) => o.seq), fills.length) + 1, [book, fills]);

  const print = useMemo(() => computeOfficialPrint(obs, MAX_DEV), [obs]);
  const naive = obs.length ? Math.round(obs.reduce((a, b) => a + b, 0) / obs.length) : 0;

  const submit = () => {
    if (printed) return setMsg("WrongPhase: quoting closed after the print");
    if (!(form.qty > 0)) return setMsg("ZeroQuantity");
    if (Math.abs(form.ticks) > 500) return setMsg("BasisOutOfRange: |basis| ≤ 500 ticks");
    const r = match(book, { id: seq, seq, ...form, qty: Math.round(form.qty * 1000) / 1000 });
    if ("error" in r) return setMsg(r.error ?? "");
    setBook(r.book!);
    setFills((f) => [...f, ...r.fills!.map((x, i) => ({ ...x, id: f.length + i + 1 }))]);
    setMsg(r.fills!.length ? `${r.fills!.length} fill(s) at basis ${r.fills!.map((x) => x.ticks).join(", ")} — print still unknown` : "rested on book");
  };

  const asks = book.filter((o) => o.side === "Ask").sort((a, b) => b.ticks - a.ticks || a.seq - b.seq);
  const bids = book.filter((o) => o.side === "Bid").sort((a, b) => b.ticks - a.ticks || a.seq - b.seq);

  return (
    <div className="grid sim" data-testid="simulator">
      <section className="panel">
        <h2>1 · Quote the basis <span className="tag">{printed ? "Printed" : "Quoting"}</span></h2>
        <div className="form">
          <label>Trader<select value={form.owner} onChange={(e) => setForm({ ...form, owner: e.target.value })}>
            {["alice", "bob", "charlie", "liquidator"].map((n) => <option key={n}>{n}</option>)}</select></label>
          <label>Side<select value={form.side} onChange={(e) => setForm({ ...form, side: e.target.value as Side })}><option>Bid</option><option>Ask</option></select></label>
          <label>Basis (ticks)<input type="number" value={form.ticks} onChange={(e) => setForm({ ...form, ticks: Number(e.target.value) })} /></label>
          <label>Size (SOL)<input type="number" step="0.1" value={form.qty} onChange={(e) => setForm({ ...form, qty: Number(e.target.value) })} /></label>
          <button onClick={submit} disabled={printed}>Place TAS order</button>
        </div>
        {msg && <p className="hint" data-testid="sim-msg">{msg}</p>}
        <table className="tbl compact">
          <thead><tr><th>Side</th><th className="r">Basis</th><th className="r">Size</th><th>Owner</th><th className="r">Seq</th></tr></thead>
          <tbody>
            {asks.map((o) => <tr key={o.id} className="ask"><td>ASK</td><td className="r mono">{o.ticks > 0 ? "+" : ""}{o.ticks}</td><td className="r mono">{o.qty.toFixed(3)}</td><td>{o.owner}</td><td className="r mono">{o.seq}</td></tr>)}
            <tr className="mid"><td colSpan={5}>OFFICIAL PRINT · {printed && print ? <span className="mono">${fmtUsd(print.print)}</span> : "does not exist yet"}</td></tr>
            {bids.map((o) => <tr key={o.id} className="bid"><td>BID</td><td className="r mono">{o.ticks > 0 ? "+" : ""}{o.ticks}</td><td className="r mono">{o.qty.toFixed(3)}</td><td>{o.owner}</td><td className="r mono">{o.seq}</td></tr>)}
          </tbody>
        </table>
      </section>

      <section className="panel">
        <h2>2 · Fixing window</h2>
        <p className="hint">Median-anchored mean of observations within ±{MAX_DEV / 100}% of the median. Try a manipulation spike.</p>
        <div className="obs">
          {obs.map((p, i) => (
            <span key={i} className={print && !print.isInlier(p) ? "chip out" : "chip"}>
              ${fmtUsd(p)}<button aria-label="remove" onClick={() => setObs(obs.filter((_, j) => j !== i))} disabled={printed}>×</button>
            </span>
          ))}
        </div>
        <div className="form">
          <button onClick={() => setObs([...obs, (obs[obs.length - 1] ?? 150_000_000) * 2])} disabled={printed} data-testid="spike">Inject 2× spike</button>
          <button onClick={() => setObs([...obs, Math.round((149.9 + Math.random() * 0.2) * 1e6)])} disabled={printed}>Add normal tick</button>
          <button onClick={() => { setObs(SEED_OBS); setPrinted(false); }}>Reset</button>
        </div>
        {print && (
          <div className="printbox">
            <div><small>Robust print</small><b className="mono">${fmtUsd(print.print)}</b></div>
            <div><small>Median</small><span className="mono">${fmtUsd(print.median)}</span></div>
            <div><small>Rejected</small><span className="mono neg">{print.rejected}</span></div>
            <div><small>Naive TWAP</small><span className={`mono ${Math.abs(naive - print.print) > print.print * 0.01 ? "neg" : ""}`}>${fmtUsd(naive)}</span></div>
          </div>
        )}
        <div className="form"><button className="primary" disabled={printed || !print || obs.length < 5} onClick={() => setPrinted(true)} data-testid="publish">Publish official print (write-once)</button>
          {printed && <span className="lock">LOCKED — restatement would fail with PrintAlreadyPublished</span>}</div>
      </section>

      <section className="panel wide">
        <h2>3 · Conversion tape</h2>
        <table className="tbl">
          <thead><tr><th>Fill</th><th>Long</th><th>Short</th><th className="r">Size</th><th className="r">Basis</th><th className="r">Entry = print + basis</th></tr></thead>
          <tbody>
            {fills.length === 0 && <tr><td colSpan={6} className="dim">No fills yet — place a crossing order (e.g. charlie BID +15).</td></tr>}
            {fills.map((f) => (
              <tr key={f.id}><td className="mono">#{f.id}</td><td>{f.long}</td><td>{f.short}</td><td className="r mono">{f.qty.toFixed(3)}</td><td className="r mono">{f.ticks > 0 ? "+" : ""}{f.ticks}</td>
                <td className="r mono strong">{printed && print ? `$${fmtUsd(print.print)} + $${fmtUsd(f.ticks * TICK)} = $${fmtUsd(print.print + f.ticks * TICK)}` : "awaiting print"}</td></tr>
            ))}
          </tbody>
        </table>
      </section>
    </div>
  );
}
