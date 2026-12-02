# Security Policy

SettlePeg is an **unaudited hackathon prototype deployed only to Solana devnet**. Do not use it with real funds.

## Reporting a vulnerability

Please report vulnerabilities **privately** through GitHub Private Security Advisories:

**https://github.com/Mzee04/settlepeg/security/advisories/new**

Do **not** open a public GitHub issue, pull request or discussion for a suspected vulnerability. Include the affected
instruction / file, a description of the impact, and reproduction steps (a LiteSVM test case is ideal). We aim to
acknowledge reports within 72 hours.

## Scope

| In scope | Notes |
|---|---|
| `programs/settlepeg` (devnet program `DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP`) | Accounting, margin, fixing, conversion, liquidation, Pyth parsing |
| `app/` dashboard and `app/api/faucet.ts` | Wallet flows, account decoding/validation, faucet abuse |
| `scripts/` | Proof tooling |

## Known limitations (by design for the prototype)

- **Devnet only, not audited.** The upgrade authority is a throwaway devnet key held by the maintainer.
- **Oracle trust.** `Authority` markets trust a declared oracle signer (used for deterministic demos and tests).
  `Pyth` markets accept only fully-verified `PriceUpdateV2` accounts owned by the Pyth receiver for the configured
  feed, with staleness, confidence, in-window and strictly-newer checks; Pyth itself remains a trust assumption.
- **Collateral** is any 6-decimal SPL token chosen at market creation; the demo uses mock / faucet USDC mints.
- **Liquidity for exits** after conversion comes from an insurance-backed house counterparty capped at
  `max_house_exposure_lots` and by house margin (insurance + house uPnL must cover IM plus a `max_print_move_bps`
  stress loss on any exposure-increasing trade); there is no continuous post-print order book yet.
- **Marks.** The official print is never used as a live mark. Liquidation, closes and withdrawals with open positions
  require an independent mark taken after the fixing window; if nobody cranks one, those actions wait.
- **Solvency vs accounting.** On-chain, every instruction asserts accounting conservation
  (`accounting_invariant_holds`), which can hold while the market is insolvent (bad debt is booked on the asset side).
  Economic solvency (`protocol_is_actually_solvent`) needs all margin accounts and is checked off-chain in tests.
- **Fixing.** Observations are limited to one per predetermined bucket; an `Authority` oracle can still choose the
  value it posts within each bucket and inside the settlement envelope.
- **Faucet.** Limits are derived from on-chain memo history (global 24h SOL budget, grant count, per-wallet cooldown,
  reserve floor, recipient cap). Two concurrent requests inside one confirmation window can both pass.
- **Uncovered losses** become `bad_debt`, which pauses withdrawals until `fund_insurance` recapitalizes the market.
- Book and fill log have fixed capacities (16 orders per side, 32 fills, 32 observations); minimum order 0.01 SOL.
- Deployer, program and faucet keypairs live in `.keys/` locally and are never committed.
