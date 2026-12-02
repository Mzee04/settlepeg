// Minimal injected-wallet bridge (Phantom / Solflare / Backpack) — no adapter dependency.
import { PublicKey, Transaction } from "@solana/web3.js";
import { useCallback, useEffect, useState } from "react";

interface Injected {
  isPhantom?: boolean; isSolflare?: boolean; isBackpack?: boolean;
  publicKey?: { toBytes(): Uint8Array } | null;
  connect(opts?: { onlyIfTrusted?: boolean }): Promise<{ publicKey: { toBytes(): Uint8Array } } | void>;
  disconnect(): Promise<void>;
  signTransaction(tx: Transaction): Promise<Transaction>;
  on?(ev: string, cb: (...a: unknown[]) => void): void;
  off?(ev: string, cb: (...a: unknown[]) => void): void;
  removeListener?(ev: string, cb: (...a: unknown[]) => void): void;
}
type Win = Window & { phantom?: { solana?: Injected }; solflare?: Injected; backpack?: Injected; solana?: Injected };

export function detectWallets(): { name: string; provider: Injected }[] {
  const w = window as Win;
  const out: { name: string; provider: Injected }[] = [];
  if (w.phantom?.solana?.isPhantom) out.push({ name: "Phantom", provider: w.phantom.solana });
  if (w.solflare?.isSolflare) out.push({ name: "Solflare", provider: w.solflare });
  if (w.backpack) out.push({ name: "Backpack", provider: w.backpack });
  if (!out.length && w.solana) out.push({ name: "Wallet", provider: w.solana });
  return out;
}

export function useWallet() {
  const [provider, setProvider] = useState<Injected | null>(null);
  const [name, setName] = useState<string>("");
  const [publicKey, setPk] = useState<PublicKey | null>(null);
  const [error, setError] = useState<string | null>(null);

  const connect = useCallback(async (which?: string) => {
    setError(null);
    const ws = detectWallets();
    const pick = ws.find((x) => x.name === which) ?? ws[0];
    if (!pick) { setError("No Solana wallet found. Install Phantom or Solflare and switch it to Devnet."); return; }
    try {
      const r = await pick.provider.connect();
      const pkRaw = (r && "publicKey" in r ? r.publicKey : pick.provider.publicKey) ?? null;
      if (!pkRaw) throw new Error("wallet returned no public key");
      setProvider(pick.provider); setName(pick.name); setPk(new PublicKey(pkRaw.toBytes()));
    } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  }, []);

  const disconnect = useCallback(async () => {
    try { await provider?.disconnect(); } catch { /* ignore */ }
    setProvider(null); setPk(null); setName("");
  }, [provider]);

  useEffect(() => {
    if (!provider?.on) return;
    const onAccount = (pk: unknown) => {
      if (pk && typeof (pk as { toBytes?: unknown }).toBytes === "function") setPk(new PublicKey((pk as { toBytes(): Uint8Array }).toBytes()));
      else { setPk(null); setProvider(null); }
    };
    const onDisconnect = () => { setPk(null); setProvider(null); };
    provider.on("accountChanged", onAccount);
    provider.on("disconnect", onDisconnect);
    // Remove exactly these listeners when the provider changes or the component unmounts,
    // so reconnecting never stacks duplicate handlers on the injected wallet.
    return () => {
      const off = (provider.off ?? provider.removeListener)?.bind(provider);
      off?.("accountChanged", onAccount);
      off?.("disconnect", onDisconnect);
    };
  }, [provider]);

  const signTransaction = useCallback(async (tx: Transaction) => {
    if (!provider) throw new Error("wallet not connected");
    return provider.signTransaction(tx);
  }, [provider]);

  return { publicKey, name, connected: !!publicKey, connect, disconnect, signTransaction, error, available: detectWallets().map((w) => w.name) };
}
