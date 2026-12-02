# SettlePeg

**Fully onchain Trade-at-Settlement (TAS) for Solana perps.**

SettlePeg is a permissionless on-chain port of the CME / SGX Trade-at-Settlement order type into perpetual futures. Traders quote a two-sided book in **signed basis ticks around an official print that does not exist yet** (for example, “+10 ticks to tonight’s SOL fixing”). Matching is price-time priority and happens entirely on-chain — no off-chain matcher.

After a declared fixing window, a **manipulation-resistant official print** is published **once** and locked forever. Every matched fill then converts into an isolated-margin perp position at

```
entry = official_print + basis_ticks × tick_size
```

You trade the *basis*, not the coin. This is **not** “trade at the live oracle”: quotes and fills happen *before* the print exists. A one-slot 2× price spike is rejected by a median-anchored filter (a naive TWAP would have printed $175; SettlePeg printed **$150.00**). A second publish is rejected on-chain (`PrintAlreadyPublished`). Undermargined accounts can be liquidated permissionlessly after the print; healthy accounts cannot.

Built for the [Solana Perps and Prediction Markets](https://hackathons.solana.com/hackathons/perps-and-prediction-markets) hackathon (December 2026).

**Live dashboard:** _production URL will be added in a follow-up commit after the Vercel deploy._

## Live on Solana devnet

| | |
|---|---|
| **Program ID** | [`DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP`](https://explorer.solana.com/address/DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP?cluster=devnet) |
| **Market PDA** | [`Cz3tjephyULK4TX9UXRUYfmifZr6yezE3AD1BT5Qyb87`](https://explorer.solana.com/address/Cz3tjephyULK4TX9UXRUYfmifZr6yezE3AD1BT5Qyb87?cluster=devnet) |
| **Phase** | `Converted` |
| **Official print** | **$150.00** (median $150.03 · 5 inliers · 1 rejected spike · naive TWAP would be $175.00) |

### Key proof transactions

A complete 29-transaction run is recorded in [`docs/devnet-proof.json`](docs/devnet-proof.json). Highlights:

| Step | What | Transaction |
|---|---|---|
| Deploy | Program deployed to devnet | [`622imPFk…NQ85`](https://explorer.solana.com/tx/622imPFkFoyLQBrz1CajZXZVhJDQKhd9V3ks1sgXbQicmmuSUBFuD7zEKac3Q3XKnCG2DVfuPt3WbTWmgfpzNQ85?cluster=devnet) |
| 02 | `initialize_market` SOL-USD TAS | [`46AT5e2B…Cavr`](https://explorer.solana.com/tx/46AT5e2Bp4YDdzmgoNgYww8hqwmPQfsKNShmVgF8VXp3mr13Gz43FgxxhpnELsQ6EA7oFZbDcKFNyT2P25YBCavr?cluster=devnet) |
| 10 | FIFO match (Alice lifts Bob first, then the later +10 ask) | [`29PNb52e…S1mk`](https://explorer.solana.com/tx/29PNb52ecwVsbLXy3kN6J1oBaVBf8YqYcuk7bbyw2sUrYJuL5sSLJ8SyT8wMSzZZGkENbT4ghKyRHRT9mLVDS1mk?cluster=devnet) |
| 19 | 2× manipulation spike recorded ($300.00) | [`264WrtB5…eh3V`](https://explorer.solana.com/tx/264WrtB59Cjgg2oLbxGSBeJN33CF6sP2E6oHCoH4L92q54fT9kd18bhDQ3kcwQpdj2dWESqgNWMaUkMMnqUUeh3V?cluster=devnet) |
| 22 | Official **$150.00** print — spike rejected | [`4F61gDmv…JqBJ`](https://explorer.solana.com/tx/4F61gDmvzcWvFdEnVwHwZ2STmaewuKu352eopuzfKebzFu2VKjHefPVg9s1ehstFAqzQbWQSwak58agVn9yEJqBJ?cluster=devnet) |
| 23 | Restatement attempt rejected (`PrintAlreadyPublished`) | [`4tUePZtU…ojfE`](https://explorer.solana.com/tx/4tUePZtUzi1j7ejFqcYrhzt8KwUPbYTLhBewpyDiH54HZTNHHRcZzQWD2HrLvJr7mbhev1Uw7Mu88CeNQYouojfE?cluster=devnet) |
| 24 | Convert fill #1 at `$150.00 + 10 ticks = $150.10` | [`3hNniX9s…tiXcg`](https://explorer.solana.com/tx/3hNniX9spc1ev6fUFGwxBthYioiavnBcAEXFwCztzMyhXzc8uSqni4oMxyKeFveTQ39dVMiq8vPN1RYSfTatiXcg?cluster=devnet) |
| 28 | Liquidating healthy Alice rejected (`AccountHealthy`) | [`5m1BJ3DZ…K6DSZ`](https://explorer.solana.com/tx/5m1BJ3DZZDbpVYxJppPaL8j3SLV1FtfqFpyeA6XiUkWcuvYj4cgpTV6T2Y7E2o6X3PfDCPL8Kx4o78tMTEYK6DSZ?cluster=devnet) |
| 29 | Permissionless liquidation of Charlie at the $138 mark | [`3DymzdxC…FQKo`](https://explorer.solana.com/tx/3DymzdxC8qNPFtLdXLJL5WQDpjbh4THwphifxc1HNxqs66quBthe3nRR928xKzGkgfBPqdz3DxWrDzQBtdHoFQKo?cluster=devnet) |

## How it works

`Quoting → Fixing → Printed → Converted`

| Instruction | Who | What |
|---|---|---|
| `initialize_market` | authority | Terms, declared fixing window, margin params, collateral vault (PDA) |
| `open_margin_account` / `deposit_collateral` / `withdraw_collateral` | trader | Isolated margin in SPL collateral; withdrawals keep initial margin + reserves |
| `place_tas_order` | trader | Basis-tick order; reserves conservative margin; crosses on-chain (best basis, then FIFO); rests the remainder |
| `cancel_tas_order` | owner | Removes a resting order and releases its reserve |
| `start_fixing` | anyone, after `fixing_start_ts` | Freezes quoting |
| `record_observation` | declared oracle | One observation per slot, only inside the window |
| `publish_official_print` | anyone, after `fixing_end_ts` | Median-anchored, outlier-rejected mean; write-once; window hash; **restatement rejected** |
| `convert_fill` | anyone | Books long and short at `print + basis`; releases reserves |
| `update_post_print_mark` | declared oracle | Mark for PnL / liquidation |
| `liquidate_position` | anyone with margin | Takes over an under-maintenance position at mark and earns a fee |

### Official-print integrity

- Window and rules are declared at market creation and are immutable.
- One observation per slot, only inside `[fixing_start_ts, fixing_end_ts)`, and only from the declared oracle.
- The print is the mean of observations within `max_deviation_bps` of the window **median**. A one-slot spike cannot move the median and is excluded from the average.
- `window_hash` is the SHA-256 of every `(slot, timestamp, price)` so anyone can recompute the print.
- Write-once: a second publish fails with `PrintAlreadyPublished`.

The dashboard also includes a **basis-book simulator** that mirrors these rules in the browser so judges can inject a spike, publish a print, and watch fills convert at `print + basis`.

## Build & test

```bash
# Solana program (7 tests: 6 unit + 1 full LiteSVM lifecycle)
anchor build && anchor test
```

All 7 tests pass: conservative margin, `entry = print + basis`, one-slot spike rejected, too-few inliers fails, netting / realized PnL, equity math, and an end-to-end lifecycle (two-sided pre-print book, FIFO, fixing, failed restatement, conversion, healthy-account reject, under-margined liquidation).

```bash
# Live proof against the deployed devnet program
pnpm install && (cd app && pnpm install)
pnpm proof:devnet              # 29-tx TAS loop → docs/devnet-proof.json
node scripts/sync-proof.mjs    # copies the proof into the dashboard
cd app && npm run build
```

`pnpm proof:local` runs the same script against a local validator loaded with this program binary.

Deployer and program keypairs live in `.keys/` and are gitignored. Do not commit them.

## License

This repository is published as a hackathon submission. The on-chain program is **devnet only** — not audited, not for mainnet funds.
