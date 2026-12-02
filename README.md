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
- **Demo video:** https://youtu.be/Lbset8XmwNg
- **Program (devnet):** [`DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP`](https://explorer.solana.com/address/DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP?cluster=devnet)

## Scope and what this is not

To be explicit about what is and isn't covered:

- **Devnet only, unaudited.** Do not use it with real funds. See [SECURITY.md](SECURITY.md).
- **Oracle.** Each market chooses one oracle mode at creation:
  - `Authority`: a single signer posts observations. This is a **trusted** oracle; the median filter limits damage from single bad points, but a malicious authority can still steer the print within the declared envelope.
  - `Pyth`: anyone may crank a fully verified Pyth `PriceUpdateV2` account (owner, discriminator, `Full` verification level, feed id, staleness, confidence and strictly newer publish time are all checked on-chain). Trust then reduces to Pyth plus the Wormhole guardian set. Devnet Pyth sponsored feeds update only about every 30 s, so fixing windows must be several minutes long.
- **Collateral.** Any SPL mint with **6 decimals**. Devnet demos use a mock USDC mint plus a faucet; there is no real USDC.
- **Perp scope.** One fixing per market. After conversion, positions are **isolated margin**, marked by an independent oracle mark taken **after** the fixing window (authority or Pyth; marks expire after `max_mark_age_secs`). There is **no continuous post-print order book and no funding rate**. Exits are reduce-only closes against an **insurance-backed house counterparty**, which only takes exposure its insurance-backed equity can margin, or a permissionless liquidation. Losses beyond a trader's collateral are paid from the insurance fund; anything left over is recorded as `bad_debt`, which pauses withdrawals until `fund_insurance` recapitalises the market.
- **Capacity.** Each market holds at most 16 resting orders per side, 32 fills and 32 observations (fixed-size accounts), and order size is bounded to `[10, 1_000_000]` lots (1 lot = 0.001 base).

## Safety design

| Mechanism | What it guarantees |
|---|---|
| Settlement envelope | Each market declares a `[ref·(1−m), ref·(1+m)]` band up front; a print outside it is rejected, and the market aborts instead. |
| Worst-case reserve | Orders reserve `ceil(((cap + max_basis·tick)·IM + max_basis·tick) / lots)` per lot: initial margin on the worst-case notional **plus the full worst-case adverse basis loss**, so equity ≥ initial margin right after conversion at any publishable print and any basis (property-tested over the whole envelope). |
| Median-anchored fixing | Observations further than `max_deviation_bps` from the median are discarded; a minimum count of inliers and a minimum spacing between observations are required. |
| Predetermined fixing buckets | The window is split into `observation_buckets` equal buckets declared at creation; at most one observation per bucket (Pyth updates are bucketed by publish time). A cranker cannot cluster observations in a favourable few seconds or fill the buffer early. |
| Oracle time sanity | Pyth updates must be fully verified, fresh, tight, strictly newer, and not dated more than 10 s in the future (`OracleFromFuture`). |
| Live mark ≠ print | `publish_official_print` never stamps a mark. Liquidation, closes and withdrawals with an open position require an independent mark taken **after** `fixing_end_ts` (`PostPrintMarkRequired`). |
| Liquidation only when fully converted | `liquidate_position` is allowed only in `Converted`, never while conversions are pending. |
| House margin | `close_position` lets the house take on exposure only if `insurance + house uPnL ≥ IM + stress loss (max_print_move)` on the resulting house position (`HouseUndercapitalized`); risk-reducing trades are always allowed. |
| Publish once | `PrintAlreadyPublished`: the print can never be restated. |
| Sequential conversion | Fills convert strictly in id order (`OutOfOrderConversion`); withdrawals are frozen until conversion finishes. |
| Abort / void | `abort_fixing` is permissionless only when no valid print can exist; `void_fill` and `release_order` then return every reserve. |
| Insurance and bad debt | Liquidation fees are split with insurance, shortfalls are paid by insurance first and then booked as `bad_debt`, and withdrawals pause while bad debt is outstanding. |
| Accounting conservation (on-chain) | All balance math uses checked arithmetic. After every state change the program asserts `long OI == short OI` and `accounting_invariant_holds`: `(vault + bad_debt) ≥ total_cash + insurance − Σ size·entry` (unrealised PnL rounds down, average entry rounds against the trader). This is a **conservation** check, not solvency: bad debt sits on the asset side. |
| Solvency (monitoring) | `protocol_is_actually_solvent` answers the economic question at a mark: vault ≥ every positive trader equity + insurance equity, with no hidden negative-equity accounts and bad debt **not** counted as an asset. `house_margin_healthy` checks the house book. Both are exercised in unit, LiteSVM and randomized tests. |
| Phase guards | `start_fixing` only before `fixing_end_ts`; orders can be cancelled only while quoting (before the cutoff) or after an abort, and post-print leftovers are released permissionlessly. |

## Live devnet proof

[`docs/devnet-proof.json`](docs/devnet-proof.json) records **104 transactions** in five sections (83 succeeded, 21 were rejected on purpose by the program). The dashboard reads the same file and re-fetches each market's live state from devnet.

### A. Full lifecycle with a spike-resistant print ([market](https://explorer.solana.com/address/HHtB2WBfNsTRwriW6aoVNd2n2E5Y44b2yK1fv9DL68Eq?cluster=devnet))

The official print was **$150.00**: median $150.03, 5 inliers, 1 rejected spike. A naive mean would have printed $175.00.

| Step | What | Transaction |
|---|---|---|
| 2 | initialize_market SOL-USD TAS · envelope $120–$180 · fixing window declared up front | [`2X3HVghs…vRCH`](https://explorer.solana.com/tx/2X3HVghspLN2cXMpda5JHkP6Ft8mQK2bWGBXxTe4aHpy2QSh1PdgiPVkaKaidFndeEEKjuy7NhzTq4z9bi6gvRCH?cluster=devnet) |
| 14 | carol BID +15 × 1.5 SOL → fills alice 1.0 (FIFO #1) + bob 0.5 (FIFO #2) at +10 | [`2YgrJW5A…Xjss`](https://explorer.solana.com/tx/2YgrJW5AGMH9xDmSgpkr6SANB62VMhGTnH5uXPWfBqNHbd9uKQbPSAKB4vSV6TYNnKNbiMKH6nHXKqFgoyw4Xjss?cluster=devnet) |
| 9 | alice BID +15 × 0.1 crosses her own ask → `SelfTrade` | [`59kT6Kup…Y56m`](https://explorer.solana.com/tx/59kT6KupeoAFEvWMtvRhUAaYgTDtFQSaWdAVU8s96QBZgeP5tvDg3y1PcgGs6yLXq3t8evh1XQyY5ZvYZWVAY56m?cluster=devnet) |
| 13 | carol BID 5 lots (dust, below 10-lot minimum) → `OrderTooSmall` | [`24TP4JJz…zS89`](https://explorer.solana.com/tx/24TP4JJzuSMFV5ZKSgro8WFde8QhyCc7TFAZdJ5T57ePF9JB3m67RepUFwxHGCaCxHb2vUsVTHYUvYtKsMD9zS89?cluster=devnet) |
| 23 | observation 3: $300.00  ← 2× single-slot spike | [`veCJJAGG…CT8c`](https://explorer.solana.com/tx/veCJJAGGNu3QrBj9xrVmVH6sWFe4LktxAqjw4M8zgUtzY9wf9KhEGSfAtBjUXEUXHRwzxEfn9KKLEVcEJ3GCT8c?cluster=devnet) |
| 21 | second observation in the same predetermined bucket → `ObservationBucketTaken` | [`2BHP3n7N…e23F`](https://explorer.solana.com/tx/2BHP3n7NH17Cd8WtKJvBPjkeNWyUzbzJgHzapgkuvb8t6qvwZ3wRymuZcxEEPoHL3T2rcN83ac7NZscLei4Ze23F?cluster=devnet) |
| 28 | publish_official_print (permissionless, deterministic) | [`64xp38vZ…bXvv`](https://explorer.solana.com/tx/64xp38vZfweigQQ9Mpob4u9m8fUUrHZXEKtp1kWSr9BeuRXPTs92htqFM59CVeq1vSYJRibuwMyWGLTEpW8cbXvv?cluster=devnet) |
| 29 | restatement attempt: publish again → `PrintAlreadyPublished` | [`424F35k8…VGjc`](https://explorer.solana.com/tx/424F35k8n6Pug6kL5KVXntWst9wuYnW6ygW8iBUaFFEFUnioNTUSkKCUUFjU7fyds9Tmp7dyuepoYRYcAXPKVGjc?cluster=devnet) |
| 30 | convert fill #2 before #1 → `OutOfOrderConversion` | [`ZJY2bkkM…qeiU`](https://explorer.solana.com/tx/ZJY2bkkMJEE26bNUFR8EUTBf5GaJjkT6qfAv1uDbVKfr5FMiyS1ctqBVk1zqEUVPxCcqFk6CEMFx192BHbCqeiU?cluster=devnet) |
| 32 | convert_fill #1: 1.000 SOL @ print +10 ticks | [`5s5k57bZ…HGGR`](https://explorer.solana.com/tx/5s5k57bZBYM8dtQP2LwqJYVihMqBogSQqTHmLvUSA2Y9NquGMKUprFpfmSWRDR8xtbHKzuSSBmZ4ao2eArziHGGR?cluster=devnet) |
| 33 | liquidate charlie while conversions are still pending (phase Printed) → `WrongPhase` | [`3JKBtJjW…HaSS`](https://explorer.solana.com/tx/3JKBtJjWwLvxUXoh66SqStFW7pM8mHhofbjD8MiLLQnPWLjz9WAqc1AjEhLgz9FFLiJhsTccqDvjAVKw4D7FHaSS?cluster=devnet) |
| 36 | release_order: return reserve of bob's unfilled order #2 (permissionless) | [`3isBXp8E…BYe2`](https://explorer.solana.com/tx/3isBXp8EHag1whs2kQ3cApcuTDLAokXZUFvdTVnecK7ToNiGQjXs4NLqRwDuNiHZ6CMSWq6wwxqzqRCrV2fmBYe2?cluster=devnet) |
| 37 | liquidate before any post-print mark (print is historical) → `PostPrintMarkRequired` | [`2uxGubJ1…PfvP`](https://explorer.solana.com/tx/2uxGubJ18WXsjXQ42EVUSoWm9SPbVQ4msAYwhUYRckrEDueRNwVntBazw4P1KwdnKGUBuFfbgcitTpBPzzsbPfvP?cluster=devnet) |
| 38 | carol close before any post-print mark → `PostPrintMarkRequired` | [`36KsxR4F…LLqV`](https://explorer.solana.com/tx/36KsxR4FJp6EcehF1Yc2nWs4pr6bMpGeHZHMqwfvj9UPp3mztKAWLCKMGyNKcKHYigy5WS1TzoDpkcyGb7UqLLqV?cluster=devnet) |
| 41 | independent post-window mark → $125.00 | [`2kxFdP58…3mZR`](https://explorer.solana.com/tx/2kxFdP58xj4Hwp26Ec8iUYVMyNFLx82etqu3Ht9XFR6PPxGKUFeNW2ViEwpYT2jJyzMApAuKmr2NoWKQ8XRt3mZR?cluster=devnet) |
| 42 | liquidate healthy alice → `AccountHealthy` | [`5FXX8mD1…o3ko`](https://explorer.solana.com/tx/5FXX8mD1KJytcuuEnAQcKffWqkc7z7wxkrXYWzPcJgNkAiEPVzLVJMjcqyNBcsfPBmJMLqSDWQB8xdt641YDo3ko?cluster=devnet) |
| 44 | permissionless liquidation of charlie (shortfall covered by insurance) | [`3hbBxGsu…AhYj`](https://explorer.solana.com/tx/3hbBxGsu5FgadRgFCEmE5KxpDNM6Dx39JoCgUTTgkydxQg3vFtsz2QfDEkKj9bCsAzrLvkJTKohpQrtCGn28AhYj?cluster=devnet) |
| 45 | carol reduce-only close 0.5 SOL vs the house at mark | [`2bnnnyAL…17w2`](https://explorer.solana.com/tx/2bnnnyALjb5uLNDR2eG8rVYRCTtsf2GJWzj5BucXfVcVhHYnZjVpCGkPJHSQDPn9J8qmsxoRRQEtQSVsGr9L17w2?cluster=devnet) |
| 47 | bob withdraws everything: 120.08 USDC | [`5CC2D1ta…xh2b`](https://explorer.solana.com/tx/5CC2D1tajbVaAt7ra6kh8tUgfCVdFKqR4BtiZeWE2b2zkX2Tu9AcTuDTrUxgU9VtarmzpZWmc7i13gsdhyiExh2b?cluster=devnet) |

### B. Abort and refund ([market](https://explorer.solana.com/address/3yNrs6piGGNsjBhmkKCTG8aLAjAVzpxDVbhnC9AUfG4e?cluster=devnet))

The oracle goes silent after 2 of the 5 required observations. Publishing is rejected, anyone can abort, and both traders withdraw their full deposits.

| Step | What | Transaction |
|---|---|---|
| 57 | publish with only 2 observations → `NotEnoughObservations` | [`5scp736S…c4XB`](https://explorer.solana.com/tx/5scp736S4zPvYEjLqfEJPsisMJy5e3mBc86WnL3iztgCRqfUgGdVZT9JPNCey6T1Cg2cBaijpgezEPq7FHT2c4XB?cluster=devnet) |
| 58 | abort_fixing (permissionless: no valid print can exist) | [`3Q6w892V…3P7A`](https://explorer.solana.com/tx/3Q6w892V564M8fr9MWkYuaR33WVPb5AqZ3Aea2WvYV2p6SEfxkUaBfVsD8mKXB3iNyfs1Lth2MDmHxTzA1BR3P7A?cluster=devnet) |
| 59 | void_fill #1: release both reserves | [`7V9y9bYb…EKT9`](https://explorer.solana.com/tx/7V9y9bYb6EzJ92uB5phxjQmHtAS86qkEivtrWQPt5uaj8MNFQat2BM7F6YfAA8prLRHX3xfayopJ1qHWC2CEKT9?cluster=devnet) |
| 60 | erin cancels resting order #2 (allowed after abort) | [`5UJcykAj…3xVv`](https://explorer.solana.com/tx/5UJcykAjtcv3yryR1FUVCj5PCngicMqB42EhxKhMex16orga8FRBTVGJHvy1kdSs4zu484H2zWZomRq1mo2v3xVv?cluster=devnet) |
| 61 | dana withdraws the full 50 USDC | [`mcGVBE8o…Uuwg`](https://explorer.solana.com/tx/mcGVBE8o5xJFZu6UjaxkTtCGC6WaoVgJxK1P58vmnNGTMALcTw5DxsPDqADDGK9qS4XBWVdCinUprAX8hi1Uuwg?cluster=devnet) |

### C. Pyth-verified fixing ([market](https://explorer.solana.com/address/DFGan4eWm2uTbQLnig69AvqZvjXPg6Kq71utnA3cDwex?cluster=devnet))

The market is created in `Pyth` mode against devnet SOL/USD; every observation is cranked from the sponsored `PriceUpdateV2` account. Official print **$72.0853** from 5 verified Pyth updates.

| Step | What | Transaction |
|---|---|---|
| 64 | initialize_market Pyth mode · ref $72.00 · feed SOL/USD | [`3ZHS4AZT…hcBu`](https://explorer.solana.com/tx/3ZHS4AZT8FkQaZsiFZUMH9fXvTcTwAAqXHxCj4b8ieRuRd5qtfXLDGy1pQmS5EmD3mMBdWUahWFERjrHifB3hcBu?cluster=devnet) |
| 70 | authority-signed price on a Pyth market → `WrongOracleMode` | [`2JL1YFFm…LEXJ`](https://explorer.solana.com/tx/2JL1YFFmG9z7taqMitkPCWPnyfEzyHY11CoermuX318BP8K27LQ3e8eX6RY623jADHeKUsvu8TjaVMbLCsndLEXJ?cluster=devnet) |
| 71 | record_pyth_observation 1: Pyth SOL/USD $72.1394 (publish 1796227351, bucket 0) | [`5aR6fYFF…Q2aU`](https://explorer.solana.com/tx/5aR6fYFFK5kgKPQ7iMn5BCofV6E9wDyQ7jzXXn9gGB5rD8ddV8hHVPSoVp7J2An6sqNoDFxcGYi4pEuW6b4EQ2aU?cluster=devnet) |
| 72 | immediately replay the same Pyth update → `OracleNotNewer` | [`47EGTyhs…D81w`](https://explorer.solana.com/tx/47EGTyhs3HepweNtwqNiLzjxuYH1kB32NyCu1gW5AWRs2os46P1ufLmECo5HGYKjQUavtxu42QiUxXiW4rmkD81w?cluster=devnet) |
| 77 | publish_official_print from Pyth observations | [`5z3tWd7s…tJTd`](https://explorer.solana.com/tx/5z3tWd7sdDcGtxcZ2H4bRorndFTfbCsRsyGJf3yrxw6YwvwqjWHPDfUzXoifNB1emEPxkSdsqz7iwJN8MwP7tJTd?cluster=devnet) |
| 78 | convert_fill #1 at print 72.0853 − 3 ticks | [`2XpresYo…f7vE`](https://explorer.solana.com/tx/2XpresYo5TJzsNwnCzKK7HMSCAJ2JkMu9yeN32EMK7c41ti11HmqRwMTZjwmTd1DgkwW7WHbp93FRGZ1nNJWf7vE?cluster=devnet) |
| 79 | grace close before a post-window mark exists → `PostPrintMarkRequired` | [`4v9ectmZ…QzhW`](https://explorer.solana.com/tx/4v9ectmZDBEppWw7HZncbAMrmoJUfK5APfWW8oUxtJ4iFYSVWHwLgyhaJ1Hyjqy8L1H8VwWShKwcbjXfA7LfQzhW?cluster=devnet) |
| 80 | update_mark_from_pyth (permissionless, publish time after the window) | [`5S8ZfLsz…wzs6`](https://explorer.solana.com/tx/5S8ZfLszXgGpWPfQs3Ez77x8wzv7Axy6KbUxuko3xyRQkiwu2bFYzqwff3cWmXtqs3QpbKCS5EsbDBT4xcAPwzs6?cluster=devnet) |
| 81 | grace close 0.5 SOL while the insurance fund (house capital) is empty → `HouseUndercapitalized` | [`55ycTiyB…4PCF`](https://explorer.solana.com/tx/55ycTiyBKb2R4G6QnSJtwxfTWsL9aXWkziN1pbfcsjDWzTK1c7LtCGTtmCrZTVNuwHnHMEvUXFtLFWrxwYaA4PCF?cluster=devnet) |
| 83 | grace close 0.5 SOL vs the house (house equity covers IM + 20% stress) | [`3Uq1DxpM…aue5`](https://explorer.solana.com/tx/3Uq1DxpMRwHx7afGBKVDhNMYXdvNzNpxJNZ6WeTwf1acpttch7KfBdUdNJdFhZuir6U1GovkNseR8FRwU28raue5?cluster=devnet) |
| 84 | frank close 0.5 SOL (offsets the house: risk-reducing) | [`2D8htvfJ…UfRp`](https://explorer.solana.com/tx/2D8htvfJRjeQ4SXoz354rXPNvTk6CyUJH3R4j6RpWcv6h5jgwhoVjMhH4GbUj3tjRgTXgKuEgePXuPbLT8KXUfRp?cluster=devnet) |

### D. Live judge market (long-running)

A Pyth-mode SOL market is open for quoting on devnet, seeded by two makers at ±5/15/40 ticks and backed by 1,000 test USDC of insurance. Its fixing window is declared up front and runs **2026-12-16 00:00–00:15 UTC** (15 one-minute buckets). Market: [`6zcpP4QN6pX4e3VZy3FMfmf4QYbjw4sMYehbPF9EYKSd`](https://explorer.solana.com/address/6zcpP4QN6pX4e3VZy3FMfmf4QYbjw4sMYehbPF9EYKSd?cluster=devnet), collateral mint: [`9NEXzXEuGXEmiuSwWxUtLjpVNw2LJpecF6wPsmFTg7YR`](https://explorer.solana.com/address/9NEXzXEuGXEmiuSwWxUtLjpVNw2LJpecF6wPsmFTg7YR?cluster=devnet).

### E. Short-duration demo market

A second Pyth-mode market on the same faucet mint, created with quoting open for three hours and a **10-minute fixing window at 2026-12-02 20:59–21:09 UTC (21:59–22:09 WAT, UTC+1)** (ten 60 s buckets), seeded by makers at ±3/10 ticks. Market: [`BYkMgCBsTTZ1JyxcTxwfJK5SbgQtnkscMGzM4C2dUzTH`](https://explorer.solana.com/address/BYkMgCBsTTZ1JyxcTxwfJK5SbgQtnkscMGzM4C2dUzTH?cluster=devnet). Because its clock runs in minutes, it is normally finished by the time you read this; anyone can create a fresh one with `MERGE=1 SECTIONS=E npm run proof:devnet` and then crank the full cycle from the terminal.

## Try it

1. Open https://settlepeg.vercel.app → **Live terminal**.
2. Connect Phantom, Solflare or Backpack set to **devnet**.
3. Pick the **judge** market (long-running) or the **demo** market (short window) at the top of the terminal.
4. Click **Get 1,000 test USDC**. The faucet mints 1,000 test USDC and tops up 0.02 SOL for fees if the wallet is nearly empty. Limits are enforced from on-chain history (see below) and the faucet refuses to run against anything but devnet.
5. Open a margin account and deposit, then post a TAS bid or ask in basis ticks. Once the window opens you can crank `start_fixing`, `record_pyth_observation` (one per bucket), `publish_official_print`, `convert_fill` and, after the window, `update_mark_from_pyth` yourself; they are all permissionless.

The dashboard checks the RPC's genesis hash (`EtWTRABZ…ZBG`, devnet) before showing live data or signing anything, shows when each panel was last refreshed, and clears per-wallet / per-market state when either changes.

### Faucet limits

Every grant carries an SPL Memo `settlepeg-faucet:v1:<recipient>:<lamports>`. Before minting, `/api/faucet` reads its own recent signatures from the chain and enforces, over a rolling 24 h window: a **global devnet-SOL budget (1 SOL)**, a global grant count (300), a **per-wallet cooldown (6 h)**, a **0.5 SOL reserve floor** on the faucet, and a **10,000 test USDC cap** per recipient. Only grants that succeeded on-chain count, and the confirmation result (`value.err`) is checked before reporting success. Remaining weakness: two requests that race inside the same confirmation window can both pass; a per-instance lock narrows this but a shared lock (KV) would close it.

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
| `update_post_print_mark` / `update_mark_from_pyth` | authority / anyone | Printed / Converted; mark time (or Pyth publish time) must be after `fixing_end_ts` |
| `close_position` | trader | Converted, fresh post-window mark: reduce-only against the house, within its exposure cap and house margin |
| `liquidate_position` | anyone | Converted only, fresh post-window mark, below maintenance margin |

## Build and test

```bash
# program: Anchor 1.2.2, Solana CLI 4.1.2, Rust 1.89
anchor build
cargo test -p settlepeg        # 19 unit + 18 LiteSVM integration tests

# dashboard + faucet
cd app && npm install && npm test && npm run build   # 13 node tests (faucet policy, client mirrors)

# regenerate the devnet proof (needs a funded deployer at .keys/devnet-deployer.json)
RPC_URL=https://api.devnet.solana.com CLUSTER=devnet npx tsx scripts/devnet-proof.ts
node scripts/sync-proof.mjs
```

The LiteSVM suite covers the full lifecycle, every abort reason, envelope rejection, the worst-case reserve at the envelope cap with maximum basis on both sides (equity ≥ IM at conversion), bad debt pausing withdrawals until recapitalisation, solvency vs accounting before and after bad debt, the house exposure cap and house margin (undercapitalised rejection, risk-reducing closes allowed, flips re-checked), liquidation blocked while conversions are pending, the print never acting as a live mark, one-observation-per-bucket for authority and Pyth (by publish time), end-to-end Pyth mode with forged/stale/low-confidence/future-dated accounts, config validation, and a randomized long/short scenario that checks OI, net size, accounting and solvency after every step. Unit tests add a 64-seed × 200-trade property test of OI and cash conservation. CI runs the program tests, the app tests and the app build on every push.

## Known limitations (honest list)

- **Unaudited devnet prototype**, upgradeable by a throwaway devnet key.
- **Authority oracle mode is trusted.** Buckets and the median filter limit *how* a malicious authority can move the print, not *whether*; use Pyth mode for trust-minimised markets.
- **Pyth cadence.** Devnet sponsored feeds update roughly every 30 s, so a bucket can stay empty; if fewer than `min_observations` buckets get a reading the market aborts and refunds (by design, not a bug).
- **House capital is the insurance fund.** Closes are refused when it cannot margin the house position; then traders must wait for recapitalisation, hold to a later mark, or be liquidated. There is no post-print order book and no funding.
- **Liquidation needs a live mark.** If nobody cranks a fresh post-window mark, positions cannot be closed or liquidated (and withdrawals with open positions are blocked) until someone does; marks also expire after `max_mark_age_secs`.
- **Solvency is checked off-chain.** The on-chain invariant is accounting conservation; full solvency (`protocol_is_actually_solvent`) needs every margin account and is computed by tests/monitoring, not per instruction.
- **Faucet race window** (see above) and devnet-only mints; no real USDC.
- **Fixed capacities:** 16 orders per side, 32 fills, 32 observations (≤ 32 buckets) per market.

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
