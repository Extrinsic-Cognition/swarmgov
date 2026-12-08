# Contributing to SwarmGov

Thank you for contributing to `swarmgov`.

## Prerequisites

- Rust (stable toolchain)
- Node.js 20+ (for `tools/warm-day0/` tests)

## Running Tests

```bash
cargo test --offline --manifest-path swarmgov/client/Cargo.toml
cargo test --offline --manifest-path swarmgov/seal/Cargo.toml
cargo test --offline --manifest-path swarmgov/door/Cargo.toml
cargo test --offline --manifest-path swarmgov/rep/Cargo.toml
cargo test --offline --manifest-path swarmgov/seat-wasm/Cargo.toml -- --skip the_doors_wasm_is_this_crate
cargo test --offline --manifest-path swarmgov/program/swarmgov_roads/Cargo.toml
cargo test --offline --lib --manifest-path swarmgov/program/warm_mine/Cargo.toml
cargo test --offline --lib --manifest-path swarmgov/program/swarmgov_treasury/Cargo.toml
cargo test --offline --lib --manifest-path swarmgov/program/swarmgov_wars/Cargo.toml
cargo test --offline --manifest-path swarmgov-futarchy/Cargo.toml
cargo test --offline --manifest-path swarmgov-wars-law/Cargo.toml
cargo test --offline --manifest-path swarmgov-stake/Cargo.toml
node --test tools/warm-day0/test/rpc.test.mjs   # or: (cd tools/warm-day0 && npm install && npm test)
```

## Security & Privacy

Never commit private keys, deployer keypairs, credentials, `.env` files, or personal machine paths. All pull requests must pass CI and `secrets-scan`.
