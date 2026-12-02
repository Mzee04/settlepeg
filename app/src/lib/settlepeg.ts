// Shared SettlePeg codec: PDAs, instruction encoders and account decoders.
// Layouts mirror programs/settlepeg/src/state.rs (Borsh). No Anchor TS client needed.
import { PublicKey, TransactionInstruction, SystemProgram } from "@solana/web3.js";
import { Buffer } from "buffer";

export const PROGRAM_ID = new PublicKey("DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP");
export const TOKEN_PROGRAM_ID = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const LOTS_PER_BASE = 1000;
export const PHASES = ["Quoting", "Fixing", "Printed", "Converted"] as const;
export type PhaseName = (typeof PHASES)[number];

const DISC = {
  initialize_market: [35, 35, 189, 193, 155, 48, 170, 203],
  open_margin_account: [251, 54, 54, 233, 180, 125, 203, 107],
  deposit_collateral: [156, 131, 142, 116, 146, 247, 162, 120],
  withdraw_collateral: [115, 135, 168, 106, 139, 214, 138, 150],
  place_tas_order: [190, 105, 36, 95, 230, 166, 88, 86],
  cancel_tas_order: [115, 206, 11, 63, 33, 159, 248, 15],
  start_fixing: [152, 26, 55, 105, 254, 23, 158, 172],
  record_observation: [37, 148, 41, 216, 83, 104, 162, 96],
  publish_official_print: [18, 139, 153, 214, 89, 246, 50, 213],
  convert_fill: [175, 139, 109, 16, 176, 19, 215, 121],
  update_post_print_mark: [64, 164, 228, 78, 255, 78, 225, 160],
  liquidate_position: [187, 74, 229, 149, 102, 81, 221, 68],
} as const;

export const ACCOUNT_DISC = {
  Market: [219, 190, 213, 55, 0, 227, 198, 154],
  OrderBook: [55, 230, 125, 218, 149, 39, 65, 248],
  MarginAccount: [133, 220, 173, 213, 179, 211, 43, 238],
};

// ---------- byte writer / reader ----------
class W {
  private b: number[] = [];
  bytes(a: ArrayLike<number>) { for (let i = 0; i < a.length; i++) this.b.push(a[i]); return this; }
  u8(v: number) { this.b.push(v & 0xff); return this; }
  u16(v: number) { this.b.push(v & 0xff, (v >> 8) & 0xff); return this; }
  u64(v: bigint | number) {
    let x = BigInt.asUintN(64, BigInt(v));
    for (let i = 0; i < 8; i++) { this.b.push(Number(x & 0xffn)); x >>= 8n; }
    return this;
  }
  i64(v: bigint | number) { return this.u64(BigInt.asUintN(64, BigInt(v))); }
  pk(p: PublicKey) { return this.bytes(p.toBytes()); }
  done() { return Uint8Array.from(this.b); }
}

class R {
  o = 0;
  constructor(private d: Uint8Array) {}
  private dv() { return new DataView(this.d.buffer, this.d.byteOffset, this.d.byteLength); }
  skip(n: number) { this.o += n; return this; }
  u8() { return this.d[this.o++]; }
  bool() { return this.u8() !== 0; }
  u16() { const v = this.dv().getUint16(this.o, true); this.o += 2; return v; }
  u32() { const v = this.dv().getUint32(this.o, true); this.o += 4; return v; }
  u64() { const v = this.dv().getBigUint64(this.o, true); this.o += 8; return Number(v); }
  i64() { const v = this.dv().getBigInt64(this.o, true); this.o += 8; return Number(v); }
  bytes(n: number) { const v = this.d.slice(this.o, this.o + n); this.o += n; return v; }
  pk() { return new PublicKey(this.bytes(32)); }
  vec<T>(f: () => T): T[] { const n = this.u32(); const out: T[] = []; for (let i = 0; i < n; i++) out.push(f()); return out; }
}

const enc = new TextEncoder();
const dec = new TextDecoder();
const le64 = (v: bigint | number) => new W().u64(v).done();

// ---------- PDAs ----------
export const marketPda = (marketId: bigint | number) =>
  PublicKey.findProgramAddressSync([enc.encode("market"), le64(marketId)], PROGRAM_ID)[0];
export const bookPda = (market: PublicKey) =>
  PublicKey.findProgramAddressSync([enc.encode("book"), market.toBytes()], PROGRAM_ID)[0];
export const vaultPda = (market: PublicKey) =>
  PublicKey.findProgramAddressSync([enc.encode("vault"), market.toBytes()], PROGRAM_ID)[0];
export const marginPda = (market: PublicKey, owner: PublicKey) =>
  PublicKey.findProgramAddressSync([enc.encode("margin"), market.toBytes(), owner.toBytes()], PROGRAM_ID)[0];

// ---------- instructions ----------
const m = (pubkey: PublicKey, isSigner: boolean, isWritable: boolean) => ({ pubkey, isSigner, isWritable });
const ix = (keys: ReturnType<typeof m>[], data: Uint8Array) =>
  new TransactionInstruction({ programId: PROGRAM_ID, keys, data: Buffer.from(data) });

export interface MarketParams {
  marketId: bigint;
  baseSymbol: string;
  quoteSymbol: string;
  tickSizeE6: number;
  maxBasisTicks: number;
  marginRefPriceE6: number;
  initialMarginBps: number;
  maintenanceMarginBps: number;
  liquidationFeeBps: number;
  fixingStartTs: number;
  fixingEndTs: number;
  minObservations: number;
  maxDeviationBps: number;
  oracleAuthority: PublicKey;
}

const sym8 = (s: string) => { const b = new Uint8Array(8); b.set(enc.encode(s).slice(0, 8)); return b; };

export function initializeMarketIx(authority: PublicKey, mint: PublicKey, p: MarketParams) {
  const market = marketPda(p.marketId);
  const data = new W().bytes(DISC.initialize_market)
    .u64(p.marketId).bytes(sym8(p.baseSymbol)).bytes(sym8(p.quoteSymbol))
    .u64(p.tickSizeE6).i64(p.maxBasisTicks).u64(p.marginRefPriceE6)
    .u16(p.initialMarginBps).u16(p.maintenanceMarginBps).u16(p.liquidationFeeBps)
    .i64(p.fixingStartTs).i64(p.fixingEndTs).u8(p.minObservations).u16(p.maxDeviationBps)
    .pk(p.oracleAuthority).done();
  return ix([
    m(authority, true, true), m(market, false, true), m(bookPda(market), false, true),
    m(mint, false, false), m(vaultPda(market), false, true),
    m(TOKEN_PROGRAM_ID, false, false), m(SystemProgram.programId, false, false),
  ], data);
}

export const openMarginIx = (owner: PublicKey, market: PublicKey) =>
  ix([m(owner, true, true), m(market, false, false), m(marginPda(market, owner), false, true),
    m(SystemProgram.programId, false, false)], new W().bytes(DISC.open_margin_account).done());

export function collateralIx(owner: PublicKey, market: PublicKey, mint: PublicKey, userToken: PublicKey, amount: number, deposit: boolean) {
  return ix([
    m(owner, true, false), m(market, false, false), m(marginPda(market, owner), false, true),
    m(mint, false, false), m(vaultPda(market), false, true), m(userToken, false, true),
    m(TOKEN_PROGRAM_ID, false, false),
  ], new W().bytes(deposit ? DISC.deposit_collateral : DISC.withdraw_collateral).u64(amount).done());
}

export const placeTasOrderIx = (owner: PublicKey, market: PublicKey, side: "Bid" | "Ask", basisTicks: number, qty: number) =>
  ix([m(owner, true, false), m(market, false, true), m(bookPda(market), false, true), m(marginPda(market, owner), false, true)],
    new W().bytes(DISC.place_tas_order).u8(side === "Bid" ? 0 : 1).i64(basisTicks).u64(qty).done());

export const cancelTasOrderIx = (owner: PublicKey, market: PublicKey, orderId: number) =>
  ix([m(owner, true, false), m(market, false, false), m(bookPda(market), false, true), m(marginPda(market, owner), false, true)],
    new W().bytes(DISC.cancel_tas_order).u64(orderId).done());

export const startFixingIx = (cranker: PublicKey, market: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true)], new W().bytes(DISC.start_fixing).done());

export const recordObservationIx = (oracle: PublicKey, market: PublicKey, priceE6: number) =>
  ix([m(oracle, true, false), m(market, false, true)], new W().bytes(DISC.record_observation).u64(priceE6).done());

export const publishOfficialPrintIx = (cranker: PublicKey, market: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true)], new W().bytes(DISC.publish_official_print).done());

export const convertFillIx = (cranker: PublicKey, market: PublicKey, fillId: number, longOwner: PublicKey, shortOwner: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true), m(bookPda(market), false, true),
    m(marginPda(market, longOwner), false, true), m(marginPda(market, shortOwner), false, true)],
    new W().bytes(DISC.convert_fill).u64(fillId).done());

export const updateMarkIx = (oracle: PublicKey, market: PublicKey, markE6: number) =>
  ix([m(oracle, true, false), m(market, false, true)], new W().bytes(DISC.update_post_print_mark).u64(markE6).done());

export const liquidateIx = (liquidator: PublicKey, market: PublicKey, target: PublicKey) =>
  ix([m(liquidator, true, false), m(market, false, true), m(marginPda(market, liquidator), false, true),
    m(marginPda(market, target), false, true)], new W().bytes(DISC.liquidate_position).done());

// ---------- decoders ----------
export interface Observation { slot: number; ts: number; priceE6: number }
export interface MarketState {
  authority: string; oracleAuthority: string; marketId: number; baseSymbol: string; quoteSymbol: string;
  collateralMint: string; collateralDecimals: number; vault: string; book: string;
  tickSizeE6: number; maxBasisTicks: number; marginRefPriceE6: number;
  initialMarginBps: number; maintenanceMarginBps: number; liquidationFeeBps: number;
  phase: PhaseName; fixingStartTs: number; fixingEndTs: number; fixingStartedSlot: number;
  minObservations: number; maxDeviationBps: number; observations: Observation[];
  officialPrintE6: number; printMedianE6: number; printSlot: number; printTs: number;
  printInliers: number; printRejected: number; windowHash: string;
  postPrintMarkE6: number; markTs: number; nextOrderId: number; nextFillId: number;
  totalFills: number; convertedFills: number; openInterestLots: number; badDebt: number;
}
export interface TasOrder { orderId: number; owner: string; basisTicks: number; qty: number; remaining: number; seq: number; ts: number }
export interface MatchedFill { fillId: number; longOwner: string; shortOwner: string; qty: number; basisTicks: number; makerOrderId: number; takerOrderId: number; converted: boolean; entryPriceE6: number }
export interface BookState { market: string; nextSeq: number; bids: TasOrder[]; asks: TasOrder[]; fills: MatchedFill[] }
export interface MarginState { address?: string; market: string; owner: string; collateralBalance: number; reservedMargin: number; reservedLots: number; openPositionSize: number; entryPriceE6: number; realizedPnl: number }

const sym = (b: Uint8Array) => dec.decode(b).replace(/\0+$/, "");
const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const checkDisc = (d: Uint8Array, want: number[], name: string) => {
  for (let i = 0; i < 8; i++) if (d[i] !== want[i]) throw new Error(`not a ${name} account`);
};

export function decodeMarket(d: Uint8Array): MarketState {
  checkDisc(d, ACCOUNT_DISC.Market, "Market");
  const r = new R(d).skip(8);
  const s: Partial<MarketState> = {};
  s.authority = r.pk().toBase58(); s.oracleAuthority = r.pk().toBase58(); s.marketId = r.u64();
  s.baseSymbol = sym(r.bytes(8)); s.quoteSymbol = sym(r.bytes(8));
  s.collateralMint = r.pk().toBase58(); s.collateralDecimals = r.u8();
  s.vault = r.pk().toBase58(); s.book = r.pk().toBase58(); r.u8(); r.u8();
  s.tickSizeE6 = r.u64(); s.maxBasisTicks = r.i64(); s.marginRefPriceE6 = r.u64();
  s.initialMarginBps = r.u16(); s.maintenanceMarginBps = r.u16(); s.liquidationFeeBps = r.u16();
  s.phase = PHASES[r.u8()];
  s.fixingStartTs = r.i64(); s.fixingEndTs = r.i64(); s.fixingStartedSlot = r.u64();
  s.minObservations = r.u8(); s.maxDeviationBps = r.u16();
  s.observations = r.vec(() => ({ slot: r.u64(), ts: r.i64(), priceE6: r.u64() }));
  s.officialPrintE6 = r.u64(); s.printMedianE6 = r.u64(); s.printSlot = r.u64(); s.printTs = r.i64();
  s.printInliers = r.u8(); s.printRejected = r.u8(); s.windowHash = hex(r.bytes(32));
  s.postPrintMarkE6 = r.u64(); s.markTs = r.i64();
  s.nextOrderId = r.u64(); s.nextFillId = r.u64(); s.totalFills = r.u64(); s.convertedFills = r.u64();
  s.openInterestLots = r.u64(); s.badDebt = r.u64();
  return s as MarketState;
}

export function decodeBook(d: Uint8Array): BookState {
  checkDisc(d, ACCOUNT_DISC.OrderBook, "OrderBook");
  const r = new R(d).skip(8);
  const order = (): TasOrder => ({ orderId: r.u64(), owner: r.pk().toBase58(), basisTicks: r.i64(), qty: r.u64(), remaining: r.u64(), seq: r.u64(), ts: r.i64() });
  const market = r.pk().toBase58();
  const nextSeq = r.u64();
  const bids = r.vec(order);
  const asks = r.vec(order);
  const fills = r.vec((): MatchedFill => ({
    fillId: r.u64(), longOwner: r.pk().toBase58(), shortOwner: r.pk().toBase58(), qty: r.u64(), basisTicks: r.i64(),
    makerOrderId: r.u64(), takerOrderId: r.u64(), converted: r.bool(), entryPriceE6: r.u64(),
  }));
  return { market, nextSeq, bids, asks, fills };
}

export function decodeMargin(d: Uint8Array): MarginState {
  checkDisc(d, ACCOUNT_DISC.MarginAccount, "MarginAccount");
  const r = new R(d).skip(8);
  const market = r.pk().toBase58(); const owner = r.pk().toBase58(); r.u8();
  return { market, owner, collateralBalance: r.i64(), reservedMargin: r.u64(), reservedLots: r.u64(), openPositionSize: r.i64(), entryPriceE6: r.u64(), realizedPnl: r.i64() };
}

// ---------- off-chain mirrors of program math (for display / simulator) ----------
export function computeOfficialPrint(prices: number[], maxDevBps: number) {
  const sorted = [...prices].sort((a, b) => a - b);
  const n = sorted.length;
  if (!n) return null;
  const median = n % 2 ? sorted[(n - 1) / 2] : Math.floor((sorted[n / 2 - 1] + sorted[n / 2]) / 2);
  const inliers = sorted.filter((p) => Math.abs(p - median) * 10000 <= median * maxDevBps);
  const print = inliers.length ? Math.floor((inliers.reduce((a, b) => a + b, 0) + Math.floor(inliers.length / 2)) / inliers.length) : 0;
  const isInlier = (p: number) => Math.abs(p - median) * 10000 <= median * maxDevBps;
  return { median, print, inliers: inliers.length, rejected: n - inliers.length, isInlier };
}

export const fmtUsd = (e6: number, dp = 2) => (e6 / 1e6).toLocaleString("en-US", { minimumFractionDigits: dp, maximumFractionDigits: dp });
export const fmtLots = (lots: number) => (lots / LOTS_PER_BASE).toLocaleString("en-US", { maximumFractionDigits: 3 });
export const short = (s: string, n = 4) => (s.length > 2 * n ? `${s.slice(0, n)}…${s.slice(-n)}` : s);
