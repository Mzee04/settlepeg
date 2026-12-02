#!/usr/bin/env bash
# Deploys SettlePeg to devnet with the throwaway deployer key (never commit .keys/).
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.local/share/solana/install/active_release/bin:$HOME/.cargo/bin:$HOME/.avm/bin:$PATH"
KEY=.keys/devnet-deployer.json
solana config set --url devnet --keypair "$KEY" >/dev/null
echo "Deployer: $(solana address -k $KEY)  balance: $(solana balance -k $KEY)"
anchor build
anchor test   # never deploy red
solana program deploy target/deploy/settlepeg.so \
  --program-id .keys/settlepeg-program-keypair.json \
  --keypair "$KEY" --url devnet --with-compute-unit-price 10000
solana program show DtaDP888LfYUUoGKkR3SCXrDsBecsrU5dfgfEEaJkwnP --url devnet
