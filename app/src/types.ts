import type { BookState, MarginState, MarketState, Observation } from "./lib/settlepeg";

export interface ProofStep {
  step: number; phase: string; label: string; signature: string; explorer: string; ok: boolean;
  expectFailure?: boolean; error?: string; slot?: number; detail?: Record<string, unknown>;
}
export interface Proof {
  cluster: string; rpc: string; programId: string; programExplorer: string; marketId: string; market: string;
  marketExplorer: string; book: string; vault: string; collateralMint: string; oracleAuthority: string;
  traders: Record<string, { owner: string; margin: string }>;
  terms: { tickSizeE6: number; maxBasisTicks: number; maintenanceMarginBps: number; initialMarginBps: number; maxDeviationBps: number };
  preprintBook: BookState;
  officialPrint: { officialPrintE6: number; medianE6: number; inliers: number; rejected: number; naiveMeanE6: number; windowHash: string; printSlot: number; observations: Observation[] };
  finalMarket: MarketState; finalBook: BookState; finalMargins: Record<string, MarginState>;
  steps: ProofStep[]; startedAt: string; finishedAt: string;
}
