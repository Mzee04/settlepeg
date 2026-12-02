// node --experimental-strip-types --test test/
import { test } from "node:test";
import assert from "node:assert/strict";
import { POLICY, decide, parseGrants, DEVNET_GENESIS_HASH, ATA_PROGRAM, TOKEN_PROGRAM } from "../api/faucet.ts";

const R = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
const O = "4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T";
const now = 2_000_000_000;
const base = { historyTruncated: false, now, recipient: R, recipientTokens: 0n, recipientLamports: 0, faucetLamports: 5e9 };
const memo = (r: string, l: number) => `[60] settlepeg-faucet:v1:${r}:${l}`;

test("genesis constant is devnet", () => assert.equal(DEVNET_GENESIS_HASH, "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"));

test("parses only successful memo grants", () => {
  const g = parseGrants([
    { memo: memo(R, 20_000_000), err: null, blockTime: now - 10 },
    { memo: memo(O, 0), err: { InstructionError: [0, "x"] } as never, blockTime: now - 5 },
    { memo: "[3] hey", err: null, blockTime: now },
    { memo: null, err: null, blockTime: now },
  ]);
  assert.deepEqual(g, [{ recipient: R, lamports: 20_000_000, blockTime: now - 10 }]);
});

test("first request allowed with SOL top-up", () => assert.deepEqual(decide({ ...base, grants: [] }), { ok: true, allowSol: true }));

test("per-wallet cooldown persists via chain history", () => {
  const d = decide({ ...base, grants: [{ recipient: R, lamports: 0, blockTime: now - 3600 }] });
  assert.equal(d.ok, false);
  const later = decide({ ...base, grants: [{ recipient: R, lamports: 0, blockTime: now - POLICY.walletCooldownSecs }] });
  assert.equal(later.ok, true);
});

test("global rolling 24h SOL cap disables top-ups but still mints", () => {
  const n = POLICY.globalSolCap24h / POLICY.solTopUpLamports;
  const grants = Array.from({ length: n }, (_, i) => ({ recipient: O, lamports: POLICY.solTopUpLamports, blockTime: now - 100 - i }));
  assert.deepEqual(decide({ ...base, grants }), { ok: true, allowSol: false });
  const old = grants.map((g) => ({ ...g, blockTime: now - 24 * 3600 - 1 }));
  assert.deepEqual(decide({ ...base, grants: old }), { ok: true, allowSol: true });
});

test("global grant cap and truncated history fail closed", () => {
  const grants = Array.from({ length: POLICY.globalGrantCap24h }, (_, i) => ({ recipient: O, lamports: 0, blockTime: now - i }));
  assert.equal(decide({ ...base, grants }).ok, false);
  assert.equal(decide({ ...base, grants: [], historyTruncated: true }).ok, false);
});

test("SOL reserve floor", () => {
  assert.equal(decide({ ...base, grants: [], faucetLamports: POLICY.solReserveFloorLamports - 1 }).ok, false);
  assert.deepEqual(decide({ ...base, grants: [], faucetLamports: POLICY.solReserveFloorLamports + 1 }), { ok: true, allowSol: false });
});

test("recipient token cap", () => {
  assert.equal(decide({ ...base, grants: [], recipientTokens: POLICY.recipientTokenCap - POLICY.amount }).ok, true);
  assert.equal(decide({ ...base, grants: [], recipientTokens: POLICY.recipientTokenCap - POLICY.amount + 1n }).ok, false);
});

test("funded wallets get no SOL", () => assert.deepEqual(decide({ ...base, grants: [], recipientLamports: 1e9 }), { ok: true, allowSol: false }));

test("SPL program ids are the canonical ones (wrong ATA id = ProgramAccountNotFound)", () => {
  assert.equal(ATA_PROGRAM.toBase58(), "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
  assert.equal(TOKEN_PROGRAM.toBase58(), "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
});
