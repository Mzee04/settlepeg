// RPC selection, health checks and validated account loading for the dashboard.
import { Connection, PublicKey } from "@solana/web3.js";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  PROGRAM_ID, PYTH_RECEIVER_ID, bookPda, decodeBook, decodeMargin, decodeMarket, decodePythPrice, marginPda, marketPda, vaultPda,
  type BookState, type MarginState, type MarketState, type PythPrice,
} from "./settlepeg";

const DEFAULT_RPC = "https://api.devnet.solana.com";
export function rpcUrl(): string {
  const q = new URLSearchParams(window.location.search).get("rpc");
  const env = (import.meta.env.VITE_RPC_URL as string | undefined) || undefined;
  const pick = q || env || DEFAULT_RPC;
  try { const u = new URL(pick); if (u.protocol === "https:" || u.hostname === "127.0.0.1" || u.hostname === "localhost") return pick; } catch { /* fallthrough */ }
  return DEFAULT_RPC;
}

let shared: Connection | null = null;
export function connection(): Connection {
  if (!shared) shared = new Connection(rpcUrl(), "confirmed");
  return shared;
}

/** Devnet genesis hash. Every write path refuses to sign unless the RPC reports exactly this. */
export const DEVNET_GENESIS_HASH = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

let genesisCheck: Promise<string> | null = null;
/** Resolves the RPC's genesis hash once per page load (retried after failures). */
export function rpcGenesisHash(): Promise<string> {
  if (!genesisCheck) genesisCheck = connection().getGenesisHash().catch((e) => { genesisCheck = null; throw e; });
  return genesisCheck;
}
/** Throws unless the configured RPC is Solana devnet. */
export async function assertDevnet(): Promise<void> {
  const g = await rpcGenesisHash();
  if (g !== DEVNET_GENESIS_HASH) throw new Error(`RPC is not Solana devnet (genesis ${g.slice(0, 8)}…); refusing to sign`);
}

export type NetStatus = "connecting" | "online" | "degraded" | "offline" | "wrong-cluster";
export interface Net { status: NetStatus; slot?: number; latencyMs?: number; deployed?: boolean; error?: string; chainTime?: number; genesisOk?: boolean }

/** Polls slot + program account; reports latency and treats slow / stalled RPC as degraded. */
export function useNetwork(): Net {
  const [net, setNet] = useState<Net>({ status: "connecting" });
  useEffect(() => {
    const conn = connection();
    let alive = true;
    let lastSlot = 0;
    let stalls = 0;
    const tick = async () => {
      const t0 = performance.now();
      try {
        const timeout = new Promise<never>((_, rej) => setTimeout(() => rej(new Error("RPC timeout")), 8000));
        const [slot, prog, genesis] = await Promise.race([Promise.all([conn.getSlot(), conn.getAccountInfo(PROGRAM_ID), rpcGenesisHash()]), timeout]);
        const genesisOk = genesis === DEVNET_GENESIS_HASH;
        const latencyMs = Math.round(performance.now() - t0);
        stalls = slot <= lastSlot ? stalls + 1 : 0;
        lastSlot = slot;
        let chainTime: number | undefined;
        try { chainTime = (await conn.getBlockTime(slot)) ?? undefined; } catch { /* optional */ }
        const status: NetStatus = !genesisOk ? "wrong-cluster" : latencyMs > 4000 || stalls >= 2 ? "degraded" : "online";
        if (alive) setNet({ status, slot, latencyMs, genesisOk, deployed: !!prog?.executable && prog.owner.toBase58().startsWith("BPFLoaderUpgradeab1e"), chainTime,
          error: genesisOk ? undefined : `RPC genesis ${genesis} is not devnet` });
      } catch (e) {
        if (alive) setNet((n) => ({ ...n, status: "offline", error: String(e) }));
      }
    };
    tick();
    const id = setInterval(tick, 10_000);
    return () => { alive = false; clearInterval(id); };
  }, []);
  return net;
}

export interface MarketView { market: MarketState; book: BookState; key: string }

/** Load + validate a market: owner, discriminator, PDA derivation and cross-links. */
export async function loadMarket(marketKey: string): Promise<MarketView> {
  const conn = connection();
  const mk = new PublicKey(marketKey);
  const [mi, bi] = await conn.getMultipleAccountsInfo([mk, bookPda(mk)]);
  if (!mi || !bi) throw new Error("market accounts not found on this cluster");
  if (!mi.owner.equals(PROGRAM_ID) || !bi.owner.equals(PROGRAM_ID)) throw new Error("market/book not owned by SettlePeg");
  const market = decodeMarket(mi.data);
  const book = decodeBook(bi.data);
  if (!marketPda(market.marketId).equals(mk)) throw new Error("market PDA does not match its market_id");
  if (market.book !== bookPda(mk).toBase58() || book.market !== marketKey) throw new Error("book is not linked to this market");
  if (market.vault !== vaultPda(mk).toBase58()) throw new Error("vault is not the market's PDA");
  return { market, book, key: marketKey };
}

export async function loadMargins(marketKey: string, owners: string[]): Promise<Record<string, MarginState | null>> {
  const mk = new PublicKey(marketKey);
  const keys = owners.map((o) => marginPda(mk, new PublicKey(o)));
  const infos = await connection().getMultipleAccountsInfo(keys);
  const out: Record<string, MarginState | null> = {};
  owners.forEach((o, i) => {
    const a = infos[i];
    if (!a) { out[o] = null; return; }
    if (!a.owner.equals(PROGRAM_ID)) throw new Error("margin account not owned by SettlePeg");
    const d = decodeMargin(a.data);
    if (d.market !== marketKey || d.owner !== o) throw new Error("margin account does not belong to this market/owner");
    out[o] = d;
  });
  return out;
}

export async function loadPyth(account: string): Promise<PythPrice> {
  const a = await connection().getAccountInfo(new PublicKey(account));
  if (!a) throw new Error("Pyth account not found");
  if (!a.owner.equals(PYTH_RECEIVER_ID)) throw new Error("price account not owned by the Pyth receiver");
  return decodePythPrice(a.data);
}

export interface Poll<T> { data: T | null; error: string | null; updatedAt: number | null; loading: boolean; refresh: () => void }

/**
 * Poll a loader every `ms` while mounted.
 * - When `deps` change (wallet / market switch) the previous data is cleared immediately so
 *   values from another wallet or market are never shown under the new selection.
 * - Every request gets a monotonically increasing id; a response is applied only if it is the
 *   latest request issued, so a slow stale response can never overwrite a newer one.
 * - `updatedAt` is the wall-clock time of the last successful refresh (shown in the UI).
 */
export function usePoll<T>(fn: (() => Promise<T>) | null, ms: number, deps: unknown[]): Poll<T> {
  const [state, setState] = useState<{ data: T | null; error: string | null; updatedAt: number | null; loading: boolean }>({ data: null, error: null, updatedAt: null, loading: false });
  const [nonce, setNonce] = useState(0);
  const reqId = useRef(0);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const f = useMemo(() => fn, deps);
  // Selection changed: drop stale data synchronously-ish and invalidate in-flight requests.
  useEffect(() => {
    reqId.current += 1;
    setState({ data: null, error: null, updatedAt: null, loading: !!f });
  }, [f]);
  useEffect(() => {
    if (!f) return;
    let alive = true;
    const run = async () => {
      const id = ++reqId.current;
      try {
        const v = await f();
        if (alive && id === reqId.current) setState({ data: v, error: null, updatedAt: Date.now(), loading: false });
      } catch (e) {
        if (alive && id === reqId.current) setState((s) => ({ ...s, error: e instanceof Error ? e.message : String(e), loading: false }));
      }
    };
    run();
    const id = setInterval(run, ms);
    return () => { alive = false; clearInterval(id); };
  }, [f, ms, nonce]);
  return { ...state, refresh: () => setNonce((n) => n + 1) };
}
