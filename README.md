# 🎲 DailyPick — Provably Fair Daily Lottery on Solana

A lightweight, trustless daily lottery protocol built natively in Rust for Solana.

## Features

- **24-hour epochs** — Daily drawing cycle with nighttime winner selection
- **Provably fair** — Winner determined by on-chain hash (block hash + epoch data), fully verifiable
- **Transfer hook** — Automatically tracks token holders and trading volume via SPL Transfer Hook
- **Ultra-lightweight** — 109KB compiled binary (vs 300KB+ for Anchor programs)
- **Zero dependencies** — Pure `solana-program`, no framework overhead
- **Reward distribution** — Configurable reward fraction (basis points) from epoch volume

## Architecture

```
DailyPick Program
├── Initialize       — Set up state, mint, and holder tracking
├── Transfer Hook    — Track holders and volume on every transfer
├── Commit Epoch     — Snapshot epoch data for drawing
├── Process Epoch    — Select winner and distribute rewards
└── Init Extra Metas — SPL Transfer Hook compliance
```

## How It Works

1. **Tokens trade freely** — Every transfer is tracked via SPL Transfer Hook
2. **Volume accumulates** — Each epoch (24h) tracks total transfer volume
3. **Epoch commits** — At epoch end, data is committed for fair drawing
4. **Winner selected** — Deterministic selection from holder set using on-chain randomness
5. **Rewards distributed** — Winner receives a fraction of epoch volume as reward

## Technical Details

- **Program ID:** `DHTKo8hjZ71f5GCHyjoJFX5Nx16LCJ1jRMvpYSudzQmy`
- **Binary size:** 109KB (native Rust, no Anchor)
- **Token standard:** SPL Token-2022 with Transfer Hook
- **Tests:** 24/24 passing
- **Epoch duration:** Configurable (default 86400s = 24h)

## Build

```bash
cargo build-sbf
```

## Deploy

```bash
solana program deploy target/deploy/dailypick.so
```

Estimated deployment cost: ~1.80 SOL

## Status

✅ Built and tested — awaiting mainnet deployment.

## Support

If you find this project useful, consider supporting development:

**Solana:** `EXEDJvuAaYt9yN5mwZRPdCP19tYuF6LWztnu6qpbepTq`

## License

MIT
