// Devnet-only faucet for SettlePeg's live market collateral (test USDC, 6 decimals).
// Mints 1,000 test USDC to the caller's associated token account and, if the wallet is nearly
// empty, tops up a little devnet SOL for fees. The mint authority is a throwaway devnet key held
// only in the Vercel env (FAUCET_SECRET).
//
// Abuse protection is PERSISTENT and derived from the chain, not from instance memory:
// every grant carries an SPL Memo "settlepeg-faucet:v1:<recipient>:<lamports>". Before granting,
// the faucet reads its own recent signatures (getSignaturesForAddress returns each tx's memo)
// and enforces, over a rolling 24h window:
//   * a global devnet-SOL budget (GLOBAL_SOL_CAP_24H) and a global grant count,
//   * a per-wallet cooldown (WALLET_COOLDOWN_SECS),
// plus a SOL reserve floor on the faucet itself and a per-recipient token balance cap.
// Residual risk (documented): two requests racing within the same ~1s confirmation window can
// both pass the history check; the in-memory lock below narrows this per instance.
import {
  Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction,
  type ConfirmedSignatureInfo,
} from "@solana/web3.js";

export const DEVNET_GENESIS_HASH = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
export const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const MEMO_PROGRAM = new PublicKey("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

export const POLICY = {
  amount: 1_000_000_000n, // 1,000 test USDC per grant
  recipientTokenCap: 10_000_000_000n, // never push a wallet above 10,000 test USDC
  solTopUpLamports: Math.round(0.02 * LAMPORTS_PER_SOL),
  solTopUpBelowLamports: Math.round(0.01 * LAMPORTS_PER_SOL),
  solReserveFloorLamports: Math.round(0.5 * LAMPORTS_PER_SOL), // faucet keeps at least this
  globalSolCap24h: Math.round(1 * LAMPORTS_PER_SOL), // at most 1 devnet SOL given away per 24h
  globalGrantCap24h: 300,
  walletCooldownSecs: 6 * 3600,
  historyLimit: 1000,
};
const WINDOW_SECS = 24 * 3600;
const MEMO_RE = /settlepeg-faucet:v1:([1-9A-HJ-NP-Za-km-z]{32,44}):(\d+)/;

export interface Grant { recipient: string; lamports: number; blockTime: number }

/** Parse successful faucet grants out of getSignaturesForAddress results. */
export function parseGrants(sigs: Pick<ConfirmedSignatureInfo, "memo" | "err" | "blockTime">[]): Grant[] {
  const out: Grant[] = [];
  for (const s of sigs) {
    if (s.err || !s.memo || !s.blockTime) continue;
    const m = s.memo.match(MEMO_RE);
    if (m) out.push({ recipient: m[1], lamports: Number(m[2]), blockTime: s.blockTime });
  }
  return out;
}

export type Decision = { ok: true; allowSol: boolean } | { ok: false; status: number; error: string };

/**
 * Pure rate-limit decision from on-chain history. `historyTruncated` means the signature page was
 * full and every entry was inside the window, so older grants are unknown: fail closed.
 */
export function decide(args: {
  grants: Grant[]; historyTruncated: boolean; now: number; recipient: string;
  recipientTokens: bigint | null; recipientLamports: number; faucetLamports: number;
}): Decision {
  const { grants, historyTruncated, now, recipient, recipientTokens, recipientLamports, faucetLamports } = args;
  if (historyTruncated) return { ok: false, status: 429, error: "faucet is busy (24h grant history full); try later" };
  const recent = grants.filter((g) => now - g.blockTime < WINDOW_SECS);
  const mine = recent.filter((g) => g.recipient === recipient).sort((a, b) => b.blockTime - a.blockTime)[0];
  if (mine && now - mine.blockTime < POLICY.walletCooldownSecs) {
    const wait = POLICY.walletCooldownSecs - (now - mine.blockTime);
    return { ok: false, status: 429, error: `this wallet was funded recently; try again in ${Math.ceil(wait / 60)} min` };
  }
  if (recent.length >= POLICY.globalGrantCap24h) return { ok: false, status: 429, error: "daily faucet grant limit reached; try tomorrow" };
  if (recipientTokens !== null && recipientTokens + POLICY.amount > POLICY.recipientTokenCap)
    return { ok: false, status: 429, error: "wallet already holds plenty of test USDC" };
  if (faucetLamports < POLICY.solReserveFloorLamports) return { ok: false, status: 503, error: "faucet is below its SOL reserve floor" };
  const solUsed = recent.reduce((a, g) => a + g.lamports, 0);
  const allowSol = recipientLamports < POLICY.solTopUpBelowLamports
    && solUsed + POLICY.solTopUpLamports <= POLICY.globalSolCap24h
    && faucetLamports - POLICY.solTopUpLamports >= POLICY.solReserveFloorLamports;
  return { ok: true, allowSol };
}

interface Req { method?: string; body?: unknown; headers: Record<string, string | string[] | undefined> }
interface Res { status(c: number): Res; json(b: unknown): void; setHeader(k: string, v: string): void }

const ata = (owner: PublicKey, mint: PublicKey) =>
  PublicKey.findProgramAddressSync([owner.toBytes(), TOKEN_PROGRAM.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];
function u64le(v: bigint) { const b = Buffer.alloc(8); b.writeBigUInt64LE(v); return b; }

// Best-effort extras (per warm instance only; the on-chain checks above are authoritative).
const recentIp = new Map<string, number>();
const inFlight = new Set<string>();

export default async function handler(req: Req, res: Res) {
  res.setHeader("cache-control", "no-store");
  if (req.method !== "POST") return res.status(405).json({ error: "POST only" });
  let lockKey: string | null = null;
  try {
    const secret = process.env.FAUCET_SECRET;
    const mintStr = process.env.FAUCET_MINT;
    if (!secret || !mintStr) return res.status(503).json({ error: "faucet not configured" });
    const body = (typeof req.body === "string" ? JSON.parse(req.body) : req.body) as { owner?: string };
    let owner: PublicKey;
    try { owner = new PublicKey(String(body?.owner ?? "")); } catch { return res.status(400).json({ error: "invalid owner" }); }
    if (!PublicKey.isOnCurve(owner.toBytes())) return res.status(400).json({ error: "owner must be a wallet address" });
    const ip = String(req.headers["x-forwarded-for"] ?? "").split(",")[0] || "?";
    if (Date.now() - (recentIp.get(ip) ?? 0) < 60_000) return res.status(429).json({ error: "one request per minute" });
    if (inFlight.has(owner.toBase58()) || inFlight.size >= 4) return res.status(429).json({ error: "faucet busy; retry shortly" });
    lockKey = owner.toBase58();
    inFlight.add(lockKey);
    recentIp.set(ip, Date.now());

    const conn = new Connection(process.env.SOLANA_RPC ?? "https://api.devnet.solana.com", "confirmed");
    const genesis = await conn.getGenesisHash();
    if (genesis !== DEVNET_GENESIS_HASH) return res.status(503).json({ error: "faucet RPC is not Solana devnet" });

    const authority = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(secret)));
    const mint = new PublicKey(mintStr);
    const dest = ata(owner, mint);
    const [sigs, existing, recipientLamports, faucetLamports] = await Promise.all([
      conn.getSignaturesForAddress(authority.publicKey, { limit: POLICY.historyLimit }, "confirmed"),
      conn.getTokenAccountBalance(dest).then((r) => BigInt(r.value.amount)).catch(() => null),
      conn.getBalance(owner),
      conn.getBalance(authority.publicKey),
    ]);
    const now = Math.floor(Date.now() / 1000);
    const oldest = sigs.length ? sigs[sigs.length - 1].blockTime ?? now : now;
    const historyTruncated = sigs.length >= POLICY.historyLimit && now - oldest < WINDOW_SECS;
    const d = decide({ grants: parseGrants(sigs), historyTruncated, now, recipient: owner.toBase58(), recipientTokens: existing, recipientLamports, faucetLamports });
    if (!d.ok) return res.status(d.status).json({ error: d.error });

    const lamports = d.allowSol ? POLICY.solTopUpLamports : 0;
    const tx = new Transaction();
    if (existing === null) {
      tx.add(new TransactionInstruction({
        programId: ATA_PROGRAM,
        keys: [
          { pubkey: authority.publicKey, isSigner: true, isWritable: true },
          { pubkey: dest, isSigner: false, isWritable: true },
          { pubkey: owner, isSigner: false, isWritable: false },
          { pubkey: mint, isSigner: false, isWritable: false },
          { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
          { pubkey: TOKEN_PROGRAM, isSigner: false, isWritable: false },
        ],
        data: Buffer.from([1]), // CreateIdempotent
      }));
    }
    tx.add(new TransactionInstruction({
      programId: TOKEN_PROGRAM,
      keys: [
        { pubkey: mint, isSigner: false, isWritable: true },
        { pubkey: dest, isSigner: false, isWritable: true },
        { pubkey: authority.publicKey, isSigner: true, isWritable: false },
      ],
      data: Buffer.concat([Buffer.from([7]), u64le(POLICY.amount)]), // MintTo
    }));
    if (lamports > 0) tx.add(SystemProgram.transfer({ fromPubkey: authority.publicKey, toPubkey: owner, lamports }));
    // The on-chain grant record the next request's rate limit is computed from.
    tx.add(new TransactionInstruction({
      programId: MEMO_PROGRAM,
      keys: [{ pubkey: authority.publicKey, isSigner: true, isWritable: false }],
      data: Buffer.from(`settlepeg-faucet:v1:${owner.toBase58()}:${lamports}`, "utf8"),
    }));
    const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash("confirmed");
    tx.recentBlockhash = blockhash;
    tx.feePayer = authority.publicKey;
    tx.sign(authority);
    const sig = await conn.sendRawTransaction(tx.serialize());
    const conf = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
    if (conf.value.err) {
      return res.status(502).json({ error: `faucet transaction failed on-chain: ${JSON.stringify(conf.value.err)}`, signature: sig });
    }
    return res.status(200).json({ signature: sig, message: `minted 1,000 test USDC${lamports ? " + 0.02 devnet SOL for fees" : ""}` });
  } catch (e) {
    return res.status(500).json({ error: e instanceof Error ? e.message : String(e) });
  } finally {
    if (lockKey) inFlight.delete(lockKey);
  }
}
