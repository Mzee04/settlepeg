// Shared SettlePeg codec: PDAs, instruction encoders and account decoders.
// Layouts mirror programs/settlepeg/src/state.rs (Borsh). All u64/i64/i128 values decode to
// BigInt so balances and prices are never rounded through JS floating point.
import { PublicKey, TransactionInstruction, SystemProgram } from "@solana/web3.js";
import { Buffer } from "buffer";

export const PROGRAM_ID = new PublicKey("DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP");
export const TOKEN_PROGRAM_ID = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const PYTH_RECEIVER_ID = new PublicKey("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
/** Pyth SOL/USD feed id. */
export const SOL_USD_FEED_ID = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
/** Pyth push-oracle sponsored SOL/USD price account (shard 0) on devnet + mainnet. */
export const PYTH_SOL_USD_ACCOUNT = new PublicKey("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE");
export const LOTS_PER_BASE = 1000n;
export const BPS = 10_000n;
export const MIN_ORDER_LOTS = 10n;
export const MAX_ORDER_LOTS = 1_000_000n;
export const PHASES = ["Quoting", "Fixing", "Printed", "Converted", "Aborted"] as const;
export type PhaseName = (typeof PHASES)[number];
export const ORACLE_MODES = ["Authority", "Pyth"] as const;
export type OracleModeName = (typeof ORACLE_MODES)[number];
export const FILL_STATUS = ["Pending", "Converted", "Voided"] as const;
export type FillStatusName = (typeof FILL_STATUS)[number];
export const ABORT_REASONS = ["none", "fixing never started", "insufficient observations", "insufficient inliers", "print outside envelope"];

const DISC = {
  abort_fixing: [82, 168, 201, 83, 114, 159, 10, 13],
  cancel_tas_order: [115, 206, 11, 63, 33, 159, 248, 15],
  close_position: [123, 134, 81, 0, 49, 68, 98, 98],
  convert_fill: [175, 139, 109, 16, 176, 19, 215, 121],
  deposit_collateral: [156, 131, 142, 116, 146, 247, 162, 120],
  fund_insurance: [58, 216, 37, 162, 201, 50, 20, 66],
  initialize_market: [35, 35, 189, 193, 155, 48, 170, 203],
  liquidate_position: [187, 74, 229, 149, 102, 81, 221, 68],
  open_margin_account: [251, 54, 54, 233, 180, 125, 203, 107],
  place_tas_order: [190, 105, 36, 95, 230, 166, 88, 86],
  publish_official_print: [18, 139, 153, 214, 89, 246, 50, 213],
  record_observation: [37, 148, 41, 216, 83, 104, 162, 96],
  record_pyth_observation: [164, 39, 61, 83, 10, 171, 5, 203],
  release_order: [68, 133, 204, 136, 147, 118, 137, 213],
  start_fixing: [152, 26, 55, 105, 254, 23, 158, 172],
  update_mark_from_pyth: [212, 4, 45, 149, 255, 72, 170, 223],
  update_post_print_mark: [64, 164, 228, 78, 255, 78, 225, 160],
  void_fill: [17, 59, 155, 212, 128, 38, 192, 121],
  withdraw_collateral: [115, 135, 168, 106, 139, 214, 138, 150],
} as const;

export const ACCOUNT_DISC = {
  Market: [219, 190, 213, 55, 0, 227, 198, 154],
  OrderBook: [55, 230, 125, 218, 149, 39, 65, 248],
  MarginAccount: [133, 220, 173, 213, 179, 211, 43, 238],
};

/** Program error codes → [name, message] (generated from the IDL). */
export const PROGRAM_ERRORS: Record<number, [string, string]> = {
  6000: ["WrongPhase", "Market is not in the required phase for this action"],
  6001: ["QuotingClosed", "TAS quoting is closed: the fixing cutoff has passed"],
  6002: ["BasisOutOfRange", "Basis ticks exceed the market's max basis"],
  6003: ["ZeroQuantity", "Quantity must be greater than zero"],
  6004: ["OrderTooSmall", "Order size is below the minimum lot size"],
  6005: ["OrderTooLarge", "Order size exceeds the maximum lot size"],
  6006: ["InsufficientMargin", "Insufficient free margin"],
  6007: ["BookFull", "Order book side is full"],
  6008: ["FillLogFull", "Fill log is full"],
  6009: ["SelfTrade", "Order would trade against your own resting order"],
  6010: ["OrderNotFound", "Order not found"],
  6011: ["NotOrderOwner", "Signer does not own this order"],
  6012: ["FixingNotStarted", "Fixing window has not started yet"],
  6013: ["FixingWindowEnded", "Fixing window has already ended"],
  6014: ["OutsideFixingWindow", "Observation is outside the declared fixing window"],
  6015: ["DuplicateObservationSlot", "Only one observation per slot is allowed"],
  6016: ["ObservationTooSoon", "Observations must be spaced by the declared minimum interval"],
  6017: ["ObservationBufferFull", "Observation buffer is full"],
  6018: ["FixingWindowOpen", "Fixing window has not ended yet"],
  6019: ["NotEnoughObservations", "Not enough observations to publish an official print"],
  6020: ["PrintAlreadyPublished", "Official print already published and is immutable: restatement rejected"],
  6021: ["PrintOutsideEnvelope", "Official print falls outside the market's settlement-price envelope"],
  6022: ["FixingPublishable", "A valid official print can be published; fixing cannot be aborted"],
  6023: ["FillNotFound", "Fill not found"],
  6024: ["FillAlreadySettled", "Fill already converted or voided"],
  6025: ["OutOfOrderConversion", "Fills must be converted in strict sequential order"],
  6026: ["CounterpartyMismatch", "Margin account does not match the fill counterparty"],
  6027: ["NonPositiveEntry", "Converted entry price would be non-positive"],
  6028: ["AccountHealthy", "Account is healthy and cannot be liquidated"],
  6029: ["NoPosition", "No open position"],
  6030: ["CloseExceedsPosition", "Close size exceeds the open position"],
  6031: ["InsolventUseLiquidation", "Account would be insolvent after closing; it must be liquidated"],
  6032: ["HouseExposureLimit", "House backstop exposure limit exceeded"],
  6033: ["Unauthorized", "Unauthorized signer"],
  6034: ["InvalidPrice", "Invalid price"],
  6035: ["InvalidConfig", "Invalid market configuration"],
  6036: ["FixingWindowInPast", "Fixing window must start in the future"],
  6037: ["UnsupportedCollateralDecimals", "Collateral mint must have exactly 6 decimals (USD-pegged SPL stablecoin)"],
  6038: ["MathOverflow", "Arithmetic overflow"],
  6039: ["AccountingInvariantViolation", "Accounting invariant violated"],
  6040: ["SelfLiquidation", "Cannot liquidate yourself"],
  6041: ["StaleMark", "Post-print mark is stale"],
  6042: ["BadDebtOutstanding", "Uncovered bad debt outstanding: withdrawals paused until recapitalized"],
  6043: ["WrongOracleMode", "Oracle mode does not allow this instruction"],
  6044: ["InvalidOracleOwner", "Price account is not owned by the Pyth receiver program"],
  6045: ["InvalidOracleAccount", "Price account data is malformed"],
  6046: ["OracleNotFullyVerified", "Pyth update is not fully verified"],
  6047: ["OracleFeedMismatch", "Pyth feed id does not match the market"],
  6048: ["StaleOracle", "Pyth price is stale"],
  6049: ["OracleConfidenceTooWide", "Pyth confidence interval too wide"],
  6050: ["OracleNotNewer", "Pyth update is not newer than the previous observation"],
  6051: ["OracleFromFuture", "Pyth publish time is in the future beyond the allowed clock drift"],
  6052: ["ObservationBucketTaken", "This fixing-window bucket already has an observation"],
  6053: ["PostPrintMarkRequired", "A fresh post-print oracle mark (after the fixing window) is required; crank the mark first"],
  6054: ["HouseUndercapitalized", "Insurance-backed house equity cannot cover margin plus stress loss on this exposure"],
};

/** Pull a readable SettlePeg / Anchor error out of logs or an error string. */
export function explainError(e: unknown): string {
  const s = e instanceof Error ? e.message : String(e);
  const logs: string[] = (e as { logs?: string[] })?.logs ?? [];
  const all = [s, ...logs].join("\n");
  const named = all.match(/Error Code: (\w+)\. Error Number: (\d+)\. Error Message: ([^\n]+)/);
  if (named) return `${named[1]}: ${named[3].replace(/\.$/, "")}`;
  const hexm = all.match(/custom program error: 0x([0-9a-f]+)/i);
  if (hexm) {
    const code = parseInt(hexm[1], 16);
    const pe = PROGRAM_ERRORS[code];
    if (pe) return `${pe[0]}: ${pe[1]}`;
    return `program error ${code}`;
  }
  return s.split("\n")[0].slice(0, 220);
}

// ---------- byte writer / reader ----------
class W {
  private b: number[] = [];
  bytes(a: ArrayLike<number>) { for (let i = 0; i < a.length; i++) this.b.push(a[i]); return this; }
  u8(v: number) { this.b.push(v & 0xff); return this; }
  u16(v: number) { this.b.push(v & 0xff, (v >> 8) & 0xff); return this; }
  u32(v: number) { for (let i = 0; i < 4; i++) this.b.push((v >>> (8 * i)) & 0xff); return this; }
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
  private d: Uint8Array;
  constructor(d: Uint8Array) { this.d = d; }
  private dv() { return new DataView(this.d.buffer, this.d.byteOffset, this.d.byteLength); }
  private need(n: number) { if (this.o + n > this.d.length) throw new Error("account data too short"); }
  skip(n: number) { this.need(n); this.o += n; return this; }
  u8() { this.need(1); return this.d[this.o++]; }
  u16() { this.need(2); const v = this.dv().getUint16(this.o, true); this.o += 2; return v; }
  u32() { this.need(4); const v = this.dv().getUint32(this.o, true); this.o += 4; return v; }
  i32() { this.need(4); const v = this.dv().getInt32(this.o, true); this.o += 4; return v; }
  u64() { this.need(8); const v = this.dv().getBigUint64(this.o, true); this.o += 8; return v; }
  i64() { this.need(8); const v = this.dv().getBigInt64(this.o, true); this.o += 8; return v; }
  i128() { const lo = this.u64(); const hi = this.i64(); return (hi << 64n) + lo; }
  bytes(n: number) { this.need(n); const v = this.d.slice(this.o, this.o + n); this.o += n; return v; }
  pk() { return new PublicKey(this.bytes(32)); }
  vec<T>(f: () => T, max = 64): T[] {
    const n = this.u32();
    if (n > max) throw new Error("vector length out of range");
    const out: T[] = []; for (let i = 0; i < n; i++) out.push(f()); return out;
  }
  enumOf<T extends readonly string[]>(names: T): T[number] {
    const i = this.u8(); if (i >= names.length) throw new Error("bad enum tag"); return names[i];
  }
}

const enc = new TextEncoder();
const dec = new TextDecoder();
const le64 = (v: bigint | number) => new W().u64(v).done();
export const hexToBytes = (h: string) => Uint8Array.from(h.match(/../g)!.map((x) => parseInt(x, 16)));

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
  tickSizeE6: bigint;
  maxBasisTicks: bigint;
  marginRefPriceE6: bigint;
  maxPrintMoveBps: number;
  initialMarginBps: number;
  maintenanceMarginBps: number;
  liquidationFeeBps: number;
  insuranceFeeShareBps: number;
  fixingStartTs: bigint;
  fixingEndTs: bigint;
  minObservations: number;
  minObservationIntervalSecs: number;
  maxDeviationBps: number;
  oracleMode: OracleModeName;
  oracleAuthority: PublicKey;
  pythFeedId: string; // hex
  maxOracleAgeSecs: number;
  maxConfBps: number;
  maxMarkAgeSecs: number;
  maxHouseExposureLots: bigint;
  /** Equal, predetermined fixing-window buckets; at most one observation per bucket. */
  observationBuckets: number;
}

const sym8 = (s: string) => { const b = new Uint8Array(8); b.set(enc.encode(s).slice(0, 8)); return b; };

export function initializeMarketIx(authority: PublicKey, mint: PublicKey, p: MarketParams) {
  const market = marketPda(p.marketId);
  const data = new W().bytes(DISC.initialize_market)
    .u64(p.marketId).bytes(sym8(p.baseSymbol)).bytes(sym8(p.quoteSymbol))
    .u64(p.tickSizeE6).i64(p.maxBasisTicks).u64(p.marginRefPriceE6).u16(p.maxPrintMoveBps)
    .u16(p.initialMarginBps).u16(p.maintenanceMarginBps).u16(p.liquidationFeeBps).u16(p.insuranceFeeShareBps)
    .i64(p.fixingStartTs).i64(p.fixingEndTs).u8(p.minObservations).u32(p.minObservationIntervalSecs)
    .u16(p.maxDeviationBps).u8(ORACLE_MODES.indexOf(p.oracleMode)).pk(p.oracleAuthority)
    .bytes(hexToBytes(p.pythFeedId)).u32(p.maxOracleAgeSecs).u16(p.maxConfBps).u32(p.maxMarkAgeSecs)
    .u64(p.maxHouseExposureLots).u8(p.observationBuckets).done();
  return ix([
    m(authority, true, true), m(market, false, true), m(bookPda(market), false, true),
    m(mint, false, false), m(vaultPda(market), false, true),
    m(TOKEN_PROGRAM_ID, false, false), m(SystemProgram.programId, false, false),
  ], data);
}

export const openMarginIx = (owner: PublicKey, market: PublicKey) =>
  ix([m(owner, true, true), m(market, false, false), m(marginPda(market, owner), false, true),
    m(SystemProgram.programId, false, false)], new W().bytes(DISC.open_margin_account).done());

export function collateralIx(owner: PublicKey, market: PublicKey, mint: PublicKey, userToken: PublicKey, amount: bigint | number, deposit: boolean) {
  return ix([
    m(owner, true, false), m(market, false, true), m(marginPda(market, owner), false, true),
    m(mint, false, false), m(vaultPda(market), false, true), m(userToken, false, true),
    m(TOKEN_PROGRAM_ID, false, false),
  ], new W().bytes(deposit ? DISC.deposit_collateral : DISC.withdraw_collateral).u64(amount).done());
}

export const fundInsuranceIx = (funder: PublicKey, market: PublicKey, mint: PublicKey, funderToken: PublicKey, amount: bigint | number) =>
  ix([m(funder, true, false), m(market, false, true), m(mint, false, false), m(vaultPda(market), false, true),
    m(funderToken, false, true), m(TOKEN_PROGRAM_ID, false, false)],
    new W().bytes(DISC.fund_insurance).u64(amount).done());

export const placeTasOrderIx = (owner: PublicKey, market: PublicKey, side: "Bid" | "Ask", basisTicks: bigint | number, qty: bigint | number) =>
  ix([m(owner, true, false), m(market, false, true), m(bookPda(market), false, true), m(marginPda(market, owner), false, true)],
    new W().bytes(DISC.place_tas_order).u8(side === "Bid" ? 0 : 1).i64(basisTicks).u64(qty).done());

export const cancelTasOrderIx = (owner: PublicKey, market: PublicKey, orderId: bigint | number) =>
  ix([m(owner, true, false), m(market, false, false), m(bookPda(market), false, true), m(marginPda(market, owner), false, true)],
    new W().bytes(DISC.cancel_tas_order).u64(orderId).done());

export const releaseOrderIx = (cranker: PublicKey, market: PublicKey, orderOwner: PublicKey, orderId: bigint | number) =>
  ix([m(cranker, true, false), m(market, false, false), m(bookPda(market), false, true), m(marginPda(market, orderOwner), false, true)],
    new W().bytes(DISC.release_order).u64(orderId).done());

export const startFixingIx = (cranker: PublicKey, market: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true)], new W().bytes(DISC.start_fixing).done());

export const recordObservationIx = (oracle: PublicKey, market: PublicKey, priceE6: bigint | number) =>
  ix([m(oracle, true, false), m(market, false, true)], new W().bytes(DISC.record_observation).u64(priceE6).done());

export const recordPythObservationIx = (cranker: PublicKey, market: PublicKey, priceUpdate: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true), m(priceUpdate, false, false)], new W().bytes(DISC.record_pyth_observation).done());

export const publishOfficialPrintIx = (cranker: PublicKey, market: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true)], new W().bytes(DISC.publish_official_print).done());

export const abortFixingIx = (cranker: PublicKey, market: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true)], new W().bytes(DISC.abort_fixing).done());

export const convertFillIx = (cranker: PublicKey, market: PublicKey, fillId: bigint | number, longOwner: PublicKey, shortOwner: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true), m(bookPda(market), false, true),
    m(marginPda(market, longOwner), false, true), m(marginPda(market, shortOwner), false, true), m(vaultPda(market), false, false)],
    new W().bytes(DISC.convert_fill).u64(fillId).done());

export const voidFillIx = (cranker: PublicKey, market: PublicKey, fillId: bigint | number, longOwner: PublicKey, shortOwner: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true), m(bookPda(market), false, true),
    m(marginPda(market, longOwner), false, true), m(marginPda(market, shortOwner), false, true)],
    new W().bytes(DISC.void_fill).u64(fillId).done());

export const updateMarkIx = (oracle: PublicKey, market: PublicKey, markE6: bigint | number) =>
  ix([m(oracle, true, false), m(market, false, true)], new W().bytes(DISC.update_post_print_mark).u64(markE6).done());

export const updateMarkFromPythIx = (cranker: PublicKey, market: PublicKey, priceUpdate: PublicKey) =>
  ix([m(cranker, true, false), m(market, false, true), m(priceUpdate, false, false)], new W().bytes(DISC.update_mark_from_pyth).done());

export const closePositionIx = (owner: PublicKey, market: PublicKey, lots: bigint | number) =>
  ix([m(owner, true, false), m(market, false, true), m(marginPda(market, owner), false, true), m(vaultPda(market), false, false)],
    new W().bytes(DISC.close_position).u64(lots).done());

export const liquidateIx = (liquidator: PublicKey, market: PublicKey, target: PublicKey) =>
  ix([m(liquidator, true, false), m(market, false, true), m(marginPda(market, liquidator), false, true),
    m(marginPda(market, target), false, true), m(vaultPda(market), false, false)], new W().bytes(DISC.liquidate_position).done());

// ---------- decoders ----------
export interface Observation { slot: bigint; ts: bigint; priceE6: bigint }
export interface MarketState {
  authority: string; marketId: bigint; baseSymbol: string; quoteSymbol: string;
  collateralMint: string; vault: string; book: string;
  oracleMode: OracleModeName; oracleAuthority: string; pythFeedId: string; maxOracleAgeSecs: number; maxConfBps: number; lastOraclePublishTime: bigint;
  tickSizeE6: bigint; maxBasisTicks: bigint; marginRefPriceE6: bigint; maxPrintMoveBps: number;
  minSettlementPriceE6: bigint; maxSettlementPriceE6: bigint;
  initialMarginBps: number; maintenanceMarginBps: number; liquidationFeeBps: number; insuranceFeeShareBps: number;
  phase: PhaseName; abortReason: number;
  fixingStartTs: bigint; fixingEndTs: bigint; fixingStartedSlot: bigint;
  minObservations: number; minObservationIntervalSecs: number; maxDeviationBps: number; observations: Observation[];
  officialPrintE6: bigint; printMedianE6: bigint; printSlot: bigint; printTs: bigint;
  printInliers: number; printRejected: number; windowHash: string;
  postPrintMarkE6: bigint; markTs: bigint; maxMarkAgeSecs: number;
  nextOrderId: bigint; nextFillId: bigint; nextFillToConvert: bigint; totalFills: bigint; convertedFills: bigint; voidedFills: bigint;
  longOpenInterestLots: bigint; shortOpenInterestLots: bigint;
  housePositionLots: bigint; houseEntryPriceE6: bigint; maxHouseExposureLots: bigint;
  insuranceFund: bigint; badDebt: bigint; totalCash: bigint; sumSizeEntry: bigint; totalDeposited: bigint; totalWithdrawn: bigint;
  observationBuckets: number; observationBucketMask: number;
}
export interface TasOrder { orderId: bigint; owner: string; basisTicks: bigint; qty: bigint; remaining: bigint; seq: bigint; ts: bigint }
export interface MatchedFill { fillId: bigint; longOwner: string; shortOwner: string; qty: bigint; basisTicks: bigint; makerOrderId: bigint; takerOrderId: bigint; status: FillStatusName; entryPriceE6: bigint }
export interface BookState { market: string; nextSeq: bigint; bids: TasOrder[]; asks: TasOrder[]; fills: MatchedFill[] }
export interface MarginState { address?: string; market: string; owner: string; collateralBalance: bigint; reservedMargin: bigint; reservedLots: bigint; openPositionSize: bigint; entryPriceE6: bigint; realizedPnl: bigint }

const sym = (b: Uint8Array) => dec.decode(b).replace(/\0+$/, "");
export const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const checkDisc = (d: Uint8Array, want: number[], name: string) => {
  if (d.length < 8) throw new Error(`not a ${name} account`);
  for (let i = 0; i < 8; i++) if (d[i] !== want[i]) throw new Error(`not a ${name} account`);
};

/** Account wrapper check: owner must be the SettlePeg program before decoding. */
export function assertProgramOwned(owner: PublicKey, what: string) {
  if (!owner.equals(PROGRAM_ID)) throw new Error(`${what} is not owned by the SettlePeg program`);
}

export function decodeMarket(d: Uint8Array): MarketState {
  checkDisc(d, ACCOUNT_DISC.Market, "Market");
  const r = new R(d).skip(8);
  const s: Partial<MarketState> = {};
  s.authority = r.pk().toBase58(); s.marketId = r.u64();
  s.baseSymbol = sym(r.bytes(8)); s.quoteSymbol = sym(r.bytes(8));
  s.collateralMint = r.pk().toBase58(); s.vault = r.pk().toBase58(); s.book = r.pk().toBase58(); r.u8(); r.u8();
  s.oracleMode = r.enumOf(ORACLE_MODES); s.oracleAuthority = r.pk().toBase58(); s.pythFeedId = hex(r.bytes(32));
  s.maxOracleAgeSecs = r.u32(); s.maxConfBps = r.u16(); s.lastOraclePublishTime = r.i64();
  s.tickSizeE6 = r.u64(); s.maxBasisTicks = r.i64(); s.marginRefPriceE6 = r.u64(); s.maxPrintMoveBps = r.u16();
  s.minSettlementPriceE6 = r.u64(); s.maxSettlementPriceE6 = r.u64();
  s.initialMarginBps = r.u16(); s.maintenanceMarginBps = r.u16(); s.liquidationFeeBps = r.u16(); s.insuranceFeeShareBps = r.u16();
  s.phase = r.enumOf(PHASES); s.abortReason = r.u8();
  s.fixingStartTs = r.i64(); s.fixingEndTs = r.i64(); s.fixingStartedSlot = r.u64();
  s.minObservations = r.u8(); s.minObservationIntervalSecs = r.u32(); s.maxDeviationBps = r.u16();
  s.observations = r.vec(() => ({ slot: r.u64(), ts: r.i64(), priceE6: r.u64() }), 32);
  s.officialPrintE6 = r.u64(); s.printMedianE6 = r.u64(); s.printSlot = r.u64(); s.printTs = r.i64();
  s.printInliers = r.u8(); s.printRejected = r.u8(); s.windowHash = hex(r.bytes(32));
  s.postPrintMarkE6 = r.u64(); s.markTs = r.i64(); s.maxMarkAgeSecs = r.u32();
  s.nextOrderId = r.u64(); s.nextFillId = r.u64(); s.nextFillToConvert = r.u64(); s.totalFills = r.u64();
  s.convertedFills = r.u64(); s.voidedFills = r.u64(); s.longOpenInterestLots = r.u64(); s.shortOpenInterestLots = r.u64();
  s.housePositionLots = r.i64(); s.houseEntryPriceE6 = r.u64(); s.maxHouseExposureLots = r.u64();
  s.insuranceFund = r.u64(); s.badDebt = r.u64(); s.totalCash = r.i64(); s.sumSizeEntry = r.i128();
  s.totalDeposited = r.u64(); s.totalWithdrawn = r.u64();
  s.observationBuckets = r.u8(); s.observationBucketMask = r.u32();
  return s as MarketState;
}

export function decodeBook(d: Uint8Array): BookState {
  checkDisc(d, ACCOUNT_DISC.OrderBook, "OrderBook");
  const r = new R(d).skip(8);
  const order = (): TasOrder => ({ orderId: r.u64(), owner: r.pk().toBase58(), basisTicks: r.i64(), qty: r.u64(), remaining: r.u64(), seq: r.u64(), ts: r.i64() });
  const market = r.pk().toBase58();
  const nextSeq = r.u64();
  const bids = r.vec(order, 16);
  const asks = r.vec(order, 16);
  const fills = r.vec((): MatchedFill => ({
    fillId: r.u64(), longOwner: r.pk().toBase58(), shortOwner: r.pk().toBase58(), qty: r.u64(), basisTicks: r.i64(),
    makerOrderId: r.u64(), takerOrderId: r.u64(), status: r.enumOf(FILL_STATUS), entryPriceE6: r.u64(),
  }), 32);
  return { market, nextSeq, bids, asks, fills };
}

export function decodeMargin(d: Uint8Array): MarginState {
  checkDisc(d, ACCOUNT_DISC.MarginAccount, "MarginAccount");
  const r = new R(d).skip(8);
  const market = r.pk().toBase58(); const owner = r.pk().toBase58(); r.u8();
  return { market, owner, collateralBalance: r.i64(), reservedMargin: r.u64(), reservedLots: r.u64(), openPositionSize: r.i64(), entryPriceE6: r.u64(), realizedPnl: r.i64() };
}

export interface PythPrice { feedId: string; priceE6: bigint; confE6: bigint; publishTime: number; fullyVerified: boolean }
/** Decode a Pyth PriceUpdateV2 account (for display; the program does its own validation). */
export function decodePythPrice(d: Uint8Array): PythPrice {
  const r = new R(d).skip(8 + 32);
  const level = r.u8();
  if (level === 0) r.u8();
  const feedId = hex(r.bytes(32));
  const price = r.i64(); const conf = r.u64(); const expo = r.i32(); const publishTime = Number(r.i64());
  const scale = (v: bigint) => { const s = 6 + expo; return s >= 0 ? v * 10n ** BigInt(s) : v / 10n ** BigInt(-s); };
  return { feedId, priceE6: scale(price), confE6: scale(conf), publishTime, fullyVerified: level === 1 };
}

// ---------- off-chain mirrors of program math (BigInt, same rounding as onchain) ----------
const floorDiv = (a: bigint, b: bigint) => { const q = a / b; return (a % b !== 0n && (a < 0n) !== (b < 0n)) ? q - 1n : q; };
const ceilDiv = (a: bigint, b: bigint) => -floorDiv(-a, b);
export const absBig = (v: bigint) => (v < 0n ? -v : v);

/** Pre-print reserve per lot: IM on (cap + max basis) PLUS the full worst-case adverse basis
 *  loss, so equity >= IM right after conversion at any publishable print (mirrors math.rs). */
export function marginPerLot(mk: Pick<MarketState, "maxSettlementPriceE6" | "maxBasisTicks" | "tickSizeE6" | "initialMarginBps">) {
  const basisPx = absBig(mk.maxBasisTicks) * mk.tickSizeE6;
  const worst = mk.maxSettlementPriceE6 + basisPx;
  return ceilDiv(worst * BigInt(mk.initialMarginBps) + basisPx * BPS, BPS * LOTS_PER_BASE);
}
/** True once an independent oracle mark taken strictly after the fixing window exists. */
export const hasPostPrintMark = (mk: MarketState) => mk.postPrintMarkE6 > 0n && mk.markTs > mk.fixingEndTs;
/** Deterministic bucket of a timestamp inside the fixing window (mirrors math.rs). */
export function observationBucket(mk: Pick<MarketState, "fixingStartTs" | "fixingEndTs" | "observationBuckets">, t: bigint): number | null {
  const { fixingStartTs: s, fixingEndTs: e, observationBuckets: n } = mk;
  if (n === 0 || e <= s || t < s || t >= e) return null;
  const i = Number(((t - s) * BigInt(n)) / (e - s));
  return i < n ? i : null;
}
export const bucketTaken = (mk: MarketState, i: number) => ((mk.observationBucketMask >>> i) & 1) === 1;
/** House equity (insurance + house uPnL) vs IM + stress (max print move) on house exposure. */
export function houseHealth(mk: MarketState) {
  const mark = currentMark(mk);
  const equity = BigInt(mk.insuranceFund) + unrealizedPnl(mk.housePositionLots, mk.houseEntryPriceE6, mark);
  const need = positionRequirement(mk.housePositionLots, mark, mk.initialMarginBps) + positionRequirement(mk.housePositionLots, mark, mk.maxPrintMoveBps);
  return { equity, need, healthy: mk.housePositionLots === 0n || equity >= need };
}
export const unrealizedPnl = (size: bigint, entry: bigint, mark: bigint) => (size === 0n ? 0n : floorDiv(size * (mark - entry), LOTS_PER_BASE));
export const positionRequirement = (size: bigint, mark: bigint, bps: number) => ceilDiv(absBig(size) * mark * BigInt(bps), LOTS_PER_BASE * BPS);
export const currentMark = (mk: MarketState) => (mk.postPrintMarkE6 > 0n ? mk.postPrintMarkE6 : mk.officialPrintE6);
export function accountHealth(mk: MarketState, a: MarginState) {
  const mark = currentMark(mk);
  const upnl = unrealizedPnl(a.openPositionSize, a.entryPriceE6, mark);
  const equity = a.collateralBalance + upnl;
  const im = positionRequirement(a.openPositionSize, mark, mk.initialMarginBps);
  const mm = positionRequirement(a.openPositionSize, mark, mk.maintenanceMarginBps);
  const free = equity - im - a.reservedMargin;
  return { mark, upnl, equity, im, mm, free, liquidatable: a.openPositionSize !== 0n && equity < mm };
}

export function computeOfficialPrint(prices: bigint[], maxDevBps: number) {
  const sorted = [...prices].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const n = sorted.length;
  if (!n) return null;
  const median = n % 2 ? sorted[(n - 1) / 2] : (sorted[n / 2 - 1] + sorted[n / 2]) / 2n;
  const isInlier = (p: bigint) => absBig(p - median) * BPS <= median * BigInt(maxDevBps);
  const inl = sorted.filter(isInlier);
  const cnt = BigInt(inl.length);
  const print = cnt ? (inl.reduce((a, b) => a + b, 0n) + cnt / 2n) / cnt : 0n;
  return { median, print, inliers: inl.length, rejected: n - inl.length, isInlier };
}

// ---------- formatting ----------
export function fmtUsd(e6: bigint | number, dp = 2): string {
  const v = BigInt(e6);
  const neg = v < 0n; const a = neg ? -v : v;
  const unit = 10n ** BigInt(6 - dp);
  const rounded = (a + unit / 2n) / unit; // half-up on display only
  const whole = rounded / 10n ** BigInt(dp);
  const frac = dp ? (rounded % 10n ** BigInt(dp)).toString().padStart(dp, "0") : "";
  const w = whole.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return `${neg ? "-" : ""}${w}${dp ? "." + frac : ""}`;
}
export const fmtLots = (lots: bigint | number) => {
  const v = BigInt(lots); const neg = v < 0n; const a = neg ? -v : v;
  const frac = (a % 1000n).toString().padStart(3, "0").replace(/0+$/, "");
  return `${neg ? "-" : ""}${a / 1000n}${frac ? "." + frac : ""}`;
};
/** Parse a decimal string ("1.25") into fixed-point atoms with `dp` decimals; null if invalid. */
export function parseFixed(s: string, dp: number): bigint | null {
  const t = s.trim();
  if (!/^-?\d+(\.\d+)?$/.test(t)) return null;
  const neg = t.startsWith("-");
  const [w, f = ""] = t.replace("-", "").split(".");
  if (f.length > dp) return null;
  const v = BigInt(w) * 10n ** BigInt(dp) + BigInt((f + "0".repeat(dp)).slice(0, dp) || "0");
  return neg ? -v : v;
}
export const short = (s: string, n = 4) => (s.length > 2 * n ? `${s.slice(0, n)}…${s.slice(-n)}` : s);

/** JSON (de)serialization that preserves BigInt as {"$big":"123"}. */
export const bigReplacer = (_k: string, v: unknown) => (typeof v === "bigint" ? { $big: v.toString() } : v);
export const bigReviver = (_k: string, v: unknown) =>
  v && typeof v === "object" && "$big" in (v as Record<string, unknown>) ? BigInt((v as { $big: string }).$big) : v;
