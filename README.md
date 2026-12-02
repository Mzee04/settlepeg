# SettlePeg

[![CI](https://github.com/Mzee04/settlepeg/actions/workflows/ci.yml/badge.svg)](https://github.com/Mzee04/settlepeg/actions/workflows/ci.yml)

**On-chain Trade-at-Settlement (TAS) for Solana perps. Devnet prototype.**

SettlePeg ports the CME / SGX Trade-at-Settlement order type to an on-chain perp book. Traders quote a two-sided book in **signed basis ticks around an official print that does not exist yet** (for example “+10 ticks to tonight’s SOL fixing”). Orders match on-chain with price-time priority; there is no off-chain matcher.

When the declared fixing window closes, anyone can publish a **median-anchored, outlier-filtered official print**. It can be published only once. Every matched fill then converts, in order, into an isolated-margin position at

```
entry = official_print + basis_ticks × tick_size
```

You trade the *basis*, not the coin. If a valid print cannot exist (too few observations, every observation an outlier, a print outside the declared envelope, or a fixing that never started), the market **aborts**: fills are voided and every reserve is refunded.

Built for the [Solana Perps and Prediction Markets](https://hackathons.solana.com/hackathons/perps-and-prediction-markets) hackathon (December 2026).

- **Live dashboard and wallet terminal:** https://settlepeg.vercel.app
- **Program (devnet):** [`DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP`](https://explorer.solana.com/address/DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP?cluster=devnet)

## Scope and what this is not

To be explicit about what is and isn't covered:

- **Devnet only, unaudited.** Do not use it with real funds. See [SECURITY.md](SECURITY.md).
- **Oracle.** Each market chooses one oracle mode at creation:
  - `Authority`: a single signer posts observations. This is a **trusted** oracle; the median filter limits damage from single bad points, but a malicious authority can still steer the print within the declared envelope.
  - `Pyth`: anyone may crank a fully verified Pyth `PriceUpdateV2` account (owner, discriminator, `Full` verification level, feed id, staleness, confidence and strictly newer publish time are all checked on-chain). Trust then reduces to Pyth plus the Wormhole guardian set. Devnet Pyth sponsored feeds update only about every 30 s, so fixing windows must be several minutes long.
- **Collateral.** Any SPL mint with **6 decimals**. Devnet demos use a mock USDC mint plus a faucet; there is no real USDC.
- **Perp scope.** One fixing per market. After conversion, positions are **isolated margin**, marked by the authority or by Pyth (marks expire after `max_mark_age_secs`). There is **no continuous post-print order book and no funding rate**. Exits are reduce-only closes against an **insurance-backed house counterparty** capped at `max_house_exposure_lots`, or a permissionless liquidation. Losses beyond a trader's collateral are paid from the insurance fund; anything left over is recorded as `bad_debt`, which pauses withdrawals until `fund_insurance` recapitalises the market.
- **Capacity.** Each market holds at most 16 resting orders per side, 32 fills and 32 observations (fixed-size accounts), and order size is bounded to `[10, 1_000_000]` lots (1 lot = 0.001 base).

## Safety design

| Mechanism | What it guarantees |
|---|---|
| Settlement envelope | Each market declares a `[ref·(1−m), ref·(1+m)]` band up front; a print outside it is rejected, and the market aborts instead. |
| Worst-case reserve | Orders reserve `ceil((max_settlement + max_basis·tick) · IM)` per lot, so every fill is fully collateralised for any print the market can publish. |
| Median-anchored fixing | Observations further than `max_deviation_bps` from the median are discarded; a minimum count of inliers and a minimum spacing between observations are required. |
| Publish once | `PrintAlreadyPublished`: the print can never be restated. |
| Sequential conversion | Fills convert strictly in id order (`OutOfOrderConversion`); withdrawals are frozen until conversion finishes. |
| Abort / void | `abort_fixing` is permissionless only when no valid print can exist; `void_fill` and `release_order` then return every reserve. |
| Insurance and bad debt | Liquidation fees are split with insurance, shortfalls are paid by insurance first and then booked as `bad_debt`, and withdrawals pause while bad debt is outstanding. |
| Accounting invariants | All balance math uses checked arithmetic. After every state change the program asserts `long OI == short OI` and `(vault + bad_debt) ≥ total_cash + insurance − Σ size·entry` (with conservative rounding: unrealised PnL rounds down, average entry rounds against the trader). |
| Phase guards | `start_fixing` only before `fixing_end_ts`; orders can be cancelled only while quoting (before the cutoff) or after an abort, and post-print leftovers are released permissionlessly. |

## Live devnet proof

[`docs/devnet-proof.json`](docs/devnet-proof.json) records **86 transactions** in four sections (72 succeeded, 14 were rejected on purpose by the program). The dashboard reads the same file and re-fetches each market's live state from devnet.

### A. Full lifecycle with a spike-resistant print ([market](https://explorer.solana.com/address/8JWozVKLjBpL3U1xXDLcGnakJ5Cg9YMMdMbbytAuqdB?cluster=devnet))

The official print was **$150.00**: median $150.03, 5 inliers, 1 rejected spike. A naive mean would have printed $175.00.

| Step | What | Transaction |
|---|---|---|
| 2 | initialize_market SOL-USD TAS · envelope $120–$180 · fixing window declared up front | [`3Dq41q26…pYFc`](https://explorer.solana.com/tx/3Dq41q26GFc8NsmZX28RZdQcxUijePJ8gAaUJKSqcMGk5Uxovu42MQiCGaD9ts4gy41Jgh24WSR9qn9pxn4PpYFc?cluster=devnet) |
| 14 | carol BID +15 × 1.5 SOL → fills alice 1.0 (FIFO #1) + bob 0.5 (FIFO #2) at +10 | [`4erHgLXJ…dA4i`](https://explorer.solana.com/tx/4erHgLXJvzeZQhHJJrRdHHNCJ83P8EzSDsbxG8KfHfmK5wZqY51W2nb3xwfLV78tMo7DxjGAAPgEkWbb9KiLdA4i?cluster=devnet) |
| 9 | alice BID +15 × 0.1 crosses her own ask → `SelfTrade` | [`GDWyZLfp…aZwv`](https://explorer.solana.com/tx/GDWyZLfpjLcspr3pzkmDvhmUxDoxKxbVpvWizFcfQBbSt8TQE3RsrD483UvbdCoXmrXeo2DQB9bvr4KoPbLaZwv?cluster=devnet) |
| 13 | carol BID 5 lots (dust, below 10-lot minimum) → `OrderTooSmall` | [`4Fw7JW7a…GJGw`](https://explorer.solana.com/tx/4Fw7JW7awpcVuTu2R8UQCkLJRojVh78X3f6Me5GB6gvJu9YkV2RiPC4jyAhJjNHXcYvLByFcaJ7GwCPnvFSrGJGw?cluster=devnet) |
| 22 | observation 3: $300.00  ← 2× single-slot spike | [`RELyXwNW…dY9m`](https://explorer.solana.com/tx/RELyXwNWcZrmdGLLjC3TswUU2on2jXMKCPCaUicp1EqxuzvaZnZCtYyKKFHh2CE717s8cfoaBsrbzuHfeALdY9m?cluster=devnet) |
| 27 | publish_official_print (permissionless, deterministic) | [`4RkJt9ZH…VZb9`](https://explorer.solana.com/tx/4RkJt9ZHYcQYXTGSfGTCCmAC3f9bp75PLd2FcVEeYzhpjJzd3uHuUAfrqyYNqE1eiy8RRW9m5kCFXQtvy9j4VZb9?cluster=devnet) |
| 28 | restatement attempt: publish again → `PrintAlreadyPublished` | [`352GUdkz…Pzba`](https://explorer.solana.com/tx/352GUdkzmZmsxH5cGTSekNbGm7BCefo288azBJ5qSRKjqKKv1h7czpdSUwcpqfms614vYU9txbscNb9V4QcTPzba?cluster=devnet) |
| 29 | convert fill #2 before #1 → `OutOfOrderConversion` | [`2bAhK6La…88Vu`](https://explorer.solana.com/tx/2bAhK6LaCkyLnrLq6aZSaeLepqnV4C9Bmcw24oKWvE37Eaiu4Xue726S1g3uu1jzmfHsVT6eiHmQ8m7LCUX788Vu?cluster=devnet) |
| 31 | convert_fill #1: 1.000 SOL @ print +10 ticks | [`3ikX1G8B…rE3U`](https://explorer.solana.com/tx/3ikX1G8BJubng2WyCBsDSKLeBRtkiKzEKcCuATDyk87CdwicCj8GqDY47H9Dfay8wqHKR46of1p1iA2jGU23rE3U?cluster=devnet) |
| 34 | release_order: return reserve of bob's unfilled order #2 (permissionless) | [`5CG9woaW…ANLn`](https://explorer.solana.com/tx/5CG9woaWM4Tr84ufb5i83QHHepvfvGEYiaeq7F8HMwaeFiqFuX29azKM5dC7yQQNJbgkmV8g3Wp1oequ7Pd4ANLn?cluster=devnet) |
| 37 | liquidate healthy alice → `AccountHealthy` | [`5pktRZpx…KFiB`](https://explorer.solana.com/tx/5pktRZpxrGMBbWg7rqstaHcGo3sS6ntADodjPSXtEyFnqjgjQJYkwMG6z4kupU8EQXY32i8nEhv2iQK3iA1LKFiB?cluster=devnet) |
| 39 | permissionless liquidation of charlie (shortfall covered by insurance) | [`2f4P2cwZ…Jg3z`](https://explorer.solana.com/tx/2f4P2cwZ6U7uV1iYAwUXWfBFjSMs2NwydYtParN8sQGWNkR75jBpJVS89w6r2R36zXNsNCrGX5ipFVwcjLAnJg3z?cluster=devnet) |
| 40 | carol reduce-only close 0.5 SOL vs the house at mark | [`61HQz2SM…k7oa`](https://explorer.solana.com/tx/61HQz2SMcKtyA11efm2gxt28z8cSD6YQ4kDXCbkbWhMQLMZDLycRBN7fcZ38o2wmWfCSnPAtRywixYey5kZtk7oa?cluster=devnet) |
| 42 | bob withdraws everything: 117.68 USDC | [`4bEDoPC6…GtT1`](https://explorer.solana.com/tx/4bEDoPC6xpiPLBBNNLXbpyCAPbXAj987Q9UzuTX1X9Xcw46BU1bbYkWCZ91DzVCJLRbX8VhSXUZujnFpTpKjGtT1?cluster=devnet) |

### B. Abort and refund ([market](https://explorer.solana.com/address/4uB3ktrcGMGbifG1FNY8jEugKzYjKZDP2yFDxN5QLBHR?cluster=devnet))

The oracle goes silent after 2 of the 5 required observations. Publishing is rejected, anyone can abort, and both traders withdraw their full deposits.

| Step | What | Transaction |
|---|---|---|
| 52 | publish with only 2 observations → `NotEnoughObservations` | [`4oVNWaPV…Gbmx`](https://explorer.solana.com/tx/4oVNWaPVun9cD5wTSaksxJg1CkqyRWNUnvBNQExuA9zCXoVH4kGwQMKGqQXejZBk2A22aQT12RfB2989mfNsGbmx?cluster=devnet) |
| 53 | abort_fixing (permissionless: no valid print can exist) | [`2JMR6dcB…gGa8`](https://explorer.solana.com/tx/2JMR6dcBPEoMCohDULEPVtdhet2tbgwxjVeJHda7FAbWxHsxC4jFBi9N7N1mURBy7PjJXAcAVoigfMFLNQepgGa8?cluster=devnet) |
| 54 | void_fill #1: release both reserves | [`5XNjx51u…jzRR`](https://explorer.solana.com/tx/5XNjx51uadTjVxtmRUJhMqGf32afGXdLYraVN5vHsRnT3cNobaKrbQbb45FhiMrc2DUoYdxEuubR3w9zwUaSjzRR?cluster=devnet) |
| 55 | erin cancels resting order #2 (allowed after abort) | [`4E9BfwLs…VyGp`](https://explorer.solana.com/tx/4E9BfwLs9qLU8NCj663MDcERKKnmFYKdBV1wZUiMnyGEkUKaEGuzgRxQGHXKgMo7mViKjYUAQdF7Pvn5hat2VyGp?cluster=devnet) |
| 56 | dana withdraws the full 50 USDC | [`5DmicPeZ…sXpq`](https://explorer.solana.com/tx/5DmicPeZWgriVXYFy24CAfqzQwpXAJUXjHWqc8rsg61nG6BmEch1f8oJT9ZuH8taCzHp38Xjk3uaX8X97neWsXpq?cluster=devnet) |

### C. Pyth-verified fixing ([market](https://explorer.solana.com/address/F68qKYBhxDP7UVTtw9wmqrBLS6NGwNUmY11mdaDgJpoL?cluster=devnet))

The market is created in `Pyth` mode against devnet SOL/USD; every observation is cranked from the sponsored `PriceUpdateV2` account. Official print **$71.9308** from 5 verified Pyth updates.

| Step | What | Transaction |
|---|---|---|
| 59 | initialize_market Pyth mode · ref $71.00 · feed SOL/USD | [`5A8Aj2GU…2Muy`](https://explorer.solana.com/tx/5A8Aj2GUZjgTNSctb8oieJdaNmxq1892ZFdbnyf47Dnf7HStHYGKgG3ECNw7B6yGApBGgnwkWewWxC5HU4Ve2Muy?cluster=devnet) |
| 65 | authority-signed price on a Pyth market → `WrongOracleMode` | [`K178ub7K…EEKj`](https://explorer.solana.com/tx/K178ub7KeG1oLSHRxpZhBjee8YGKNQqd3qnXDrHVdkeicSWjJPw5nfjkoa4xuxdJoKswxDnRs45caLnShy8EEKj?cluster=devnet) |
| 66 | record_pyth_observation 1: Pyth SOL/USD $71.9336 (publish 1796221311) | [`jycmTfzm…dGHi`](https://explorer.solana.com/tx/jycmTfzm2CLCQuzwzKXxgMgwDqbruwkjtaicEF5PxsWg5mDzGeKjED7j3H2fbihZnh2RkVC29oerL7Jca2sdGHi?cluster=devnet) |
| 67 | immediately replay the Pyth account (stale/too-soon update) → `OracleNotNewer` | [`577gKVNS…2fWA`](https://explorer.solana.com/tx/577gKVNSN6z7DcCXcZgH7NhTXVqWtwqrpW5LMpR3PF9a1mDSSEJ9wobSCNdXnMhGgZmXjkZ4Paow4EiTBdo42fWA?cluster=devnet) |
| 72 | publish_official_print from Pyth observations | [`3BzDX31d…VcsE`](https://explorer.solana.com/tx/3BzDX31dr5BiYuUzYxMPfgcnfU9Xc3b2U6ovZLXa32f8avpVLZJoRFjgwJZ8zgt5ZXQ6ioiZUpLQkcqgfTHoVcsE?cluster=devnet) |
| 73 | convert_fill #1 at print 71.9308 − 3 ticks | [`buDoEwyu…smwZ`](https://explorer.solana.com/tx/buDoEwyukKTF4URGLCyLqyMgnrYRr6zH5Qmijkb6DxtdW9YtYz6uN4ZRGq4Y9smWqBB1gEbSYQfXWqP4U6vsmwZ?cluster=devnet) |
| 74 | update_mark_from_pyth (permissionless) | [`3qFqr5Mn…j5Su`](https://explorer.solana.com/tx/3qFqr5MnnT8KAab35kYfpQd4hKsTJAk8u58Y3GwAkzpJCyMVBu3Rz75Nv8WwWZR9vVdMCnRZQLDbDjtz2XGkj5Su?cluster=devnet) |

### D. Live judge market

A Pyth-mode SOL market is open for quoting on devnet, seeded by two makers at ±5/15/40 ticks and backed by 1,000 test USDC of insurance. Its fixing window is declared up front and runs **2026-12-16 00:00–00:15 UTC**. Market: [`dckiL527UZAgAAoP7BNsogDtieEfFi51Xwdpf88x8ne`](https://explorer.solana.com/address/dckiL527UZAgAAoP7BNsogDtieEfFi51Xwdpf88x8ne?cluster=devnet), collateral mint: [`9NEXzXEuGXEmiuSwWxUtLjpVNw2LJpecF6wPsmFTg7YR`](https://explorer.solana.com/address/9NEXzXEuGXEmiuSwWxUtLjpVNw2LJpecF6wPsmFTg7YR?cluster=devnet).

## Try it

1. Open https://settlepeg.vercel.app → **Live terminal**.
2. Connect Phantom, Solflare or Backpack set to **devnet**.
3. Click **Get 1,000 test USDC**. The faucet mints 1,000 test USDC for the live market and tops up 0.02 SOL for fees if needed. It is rate-limited and refuses wallets that already hold 10,000.
4. Open a margin account and deposit, then post a TAS bid or ask in basis ticks. Once the window closes you can crank `start_fixing`, `record_pyth_observation`, `publish_official_print` and `convert_fill` yourself; they are all permissionless.

Add `?rpc=<url>` to the dashboard URL to use your own RPC.

## Instructions

| Instruction | Who | Phase |
|---|---|---|
| `initialize_market` | authority | creates market, book, vault; validates every parameter |
| `open_margin_account`, `deposit_collateral` | trader | any (deposit) |
| `withdraw_collateral` | trader | not while conversion is in flight or bad debt is outstanding; needs a fresh mark if a position is open |
| `place_tas_order` | trader | Quoting, before cutoff; 10–1,000,000 lots; self-trade and basis-range checks |
| `cancel_tas_order` | trader | Quoting (before cutoff) or Aborted |
| `release_order` | anyone | Printed / Converted / Aborted: returns reserves of unfilled orders |
| `fund_insurance` | anyone | any: also repays bad debt |
| `start_fixing` | anyone | after `fixing_start_ts`, before `fixing_end_ts` |
| `record_observation` | oracle authority | Fixing (`Authority` mode) |
| `record_pyth_observation` | anyone | Fixing (`Pyth` mode) |
| `publish_official_print` | anyone | after the window; once |
| `abort_fixing` | anyone | only when no valid print can exist |
| `convert_fill` / `void_fill` | anyone | Printed (sequential) / Aborted |
| `update_post_print_mark` / `update_mark_from_pyth` | authority / anyone | Converted |
| `close_position` | trader | Converted: reduce-only against the house, within its exposure cap |
| `liquidate_position` | anyone | Converted, below maintenance margin |

## Build and test

```bash
# program: Anchor 1.2.2, Solana CLI 4.1.2, Rust 1.89
anchor build
cargo test -p settlepeg        # 14 unit + 11 LiteSVM integration tests

# dashboard
cd app && npm install && npm run build

# regenerate the devnet proof (needs a funded deployer at .keys/devnet-deployer.json)
RPC_URL=https://api.devnet.solana.com CLUSTER=devnet npx tsx scripts/devnet-proof.ts
node scripts/sync-proof.mjs
```

The LiteSVM suite covers the full lifecycle, every abort reason, envelope rejection, the worst-case reserve at the envelope cap with maximum basis, bad debt pausing withdrawals until recapitalisation, the house exposure cap, end-to-end Pyth mode with forged/stale/low-confidence accounts, and market config validation. CI runs the program tests and the app build on every push.

## Layout

```
programs/settlepeg/src/   lib.rs · instructions.rs · state.rs · math.rs · pyth.rs · events.rs · error.rs
programs/settlepeg/tests/ lifecycle.rs (LiteSVM)
app/                      React dashboard, wallet terminal, simulator; api/faucet.ts (Vercel function)
scripts/                  devnet-proof.ts · sync-proof.mjs · playwright-check.py
docs/                     devnet-proof.json · screenshots
```

## License

Published as a hackathon submission. Deployer and program keypairs live in `.keys/` and are gitignored; never commit them.
