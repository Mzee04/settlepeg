import type { BookState, MarginState, MarketParams, MarketState, Observation } from "./lib/settlepeg";

export interface ProofStep {
  step: number; section: string; phase: string; label: string; signature: string; explorer: string; ok: boolean;
  expectFailure?: boolean; error?: string; slot?: number; detail?: Record<string, unknown>;
}
export interface TraderRef { owner: string; margin: string }
export interface SectionBase {
  title: string; marketId: string; market: string; marketExplorer: string; book: string; vault: string;
  traders: Record<string, TraderRef>; terms: MarketParams;
  finalMarket: MarketState; finalBook: BookState; finalMargins: Record<string, MarginState>;
}
export interface LifecycleSection extends SectionBase {
  preprintBook: BookState; bookBeforeTakers: BookState;
  officialPrint: { officialPrintE6: bigint; medianE6: bigint; inliers: number; rejected: number; naiveMeanE6: bigint; windowHash: string; printSlot: bigint; observations: Observation[] };
}
export interface AbortSection extends SectionBase { abortReason: string; vaultAfter: string }
export interface PythSection extends SectionBase { pythAccount: string; pythObservations: { priceE6: bigint; publishTime: number; slot: bigint }[] }
export interface LiveMarketRef {
  marketId: string; market: string; marketExplorer: string; book: string; vault: string; collateralMint: string;
  faucetAuthority: string; pythAccount: string; fixingStartTs: number; fixingEndTs: number;
  traders: Record<string, TraderRef>; terms: MarketParams;
}
export interface Proof {
  version: number; cluster: string; rpc: string; programId: string; programExplorer: string; collateralMint: string;
  oracleAuthority: string; startedAt: string; finishedAt?: string;
  sections: { lifecycle?: LifecycleSection; abort?: AbortSection; pyth?: PythSection };
  live?: LiveMarketRef;
  /** Short-duration demo market (minutes, not days) so judges can watch a full cycle. */
  demo?: LiveMarketRef;
  steps: ProofStep[];
}
