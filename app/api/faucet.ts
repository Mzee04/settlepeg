// Devnet-only faucet for SettlePeg's live market collateral (test USDC, 6 decimals).
// Mints 1,000 test USDC to the caller's associated token account and tops up a little devnet SOL
// for fees. The mint authority is a throwaway devnet key held only in the Vercel env.
import {
  Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction,
} from "@solana/web3.js";

const TOKEN_PROGRAM = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH4oYcoAexvPBJ6");
const AMOUNT = 1_000_000_000n; // 1,000 test USDC
const CAP = 10_000_000_000n; // refuse once a wallet holds 10,000
const recent = new Map<string, number>();

interface Req { method?: string; body?: unknown; headers: Record<string, string | string[] | undefined> }
interface Res { status(c: number): Res; json(b: unknown): void; setHeader(k: string, v: string): void }

const ata = (owner: PublicKey, mint: PublicKey) =>
  PublicKey.findProgramAddressSync([owner.toBytes(), TOKEN_PROGRAM.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];

function u64le(v: bigint) { const b = Buffer.alloc(8); b.writeBigUInt64LE(v); return b; }

export default async function handler(req: Req, res: Res) {
  res.setHeader("cache-control", "no-store");
  if (req.method !== "POST") return res.status(405).json({ error: "POST only" });
  try {
    const secret = process.env.FAUCET_SECRET;
    const mintStr = process.env.FAUCET_MINT;
    if (!secret || !mintStr) return res.status(503).json({ error: "faucet not configured" });
    const body = (typeof req.body === "string" ? JSON.parse(req.body) : req.body) as { owner?: string };
    let owner: PublicKey;
    try { owner = new PublicKey(String(body?.owner ?? "")); } catch { return res.status(400).json({ error: "invalid owner" }); }
    if (!PublicKey.isOnCurve(owner.toBytes())) return res.status(400).json({ error: "owner must be a wallet address" });
    const ip = String(req.headers["x-forwarded-for"] ?? "").split(",")[0] || "?";
    const key = `${ip}:${owner.toBase58()}`;
    const last = recent.get(key) ?? 0;
    if (Date.now() - last < 60_000) return res.status(429).json({ error: "one request per minute" });
    recent.set(key, Date.now());

    const conn = new Connection(process.env.SOLANA_RPC ?? "https://api.devnet.solana.com", "confirmed");
    const authority = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(secret)));
    const mint = new PublicKey(mintStr);
    const dest = ata(owner, mint);
    const existing = await conn.getTokenAccountBalance(dest).then((r) => BigInt(r.value.amount)).catch(() => null);
    if (existing !== null && existing >= CAP) return res.status(429).json({ error: "wallet already holds plenty of test USDC" });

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
      data: Buffer.concat([Buffer.from([7]), u64le(AMOUNT)]), // MintTo
    }));
    const sol = await conn.getBalance(owner);
    const topUp = sol < 0.01 * LAMPORTS_PER_SOL;
    if (topUp) tx.add(SystemProgram.transfer({ fromPubkey: authority.publicKey, toPubkey: owner, lamports: 0.02 * LAMPORTS_PER_SOL }));
    const sig = await conn.sendTransaction(tx, [authority]);
    await conn.confirmTransaction(sig, "confirmed");
    return res.status(200).json({ signature: sig, message: `minted 1,000 test USDC${topUp ? " + 0.02 devnet SOL for fees" : ""}` });
  } catch (e) {
    return res.status(500).json({ error: e instanceof Error ? e.message : String(e) });
  }
}
