# SwarmGov

On-chain Solana protocol, verifiable governance, charters, and $WARM token tooling for **Extrinsic Cognition**.

## Architecture

SwarmGov is the sovereign settlement plane in a three-layer stack:

1. **[swarmclock](https://github.com/Extrinsic-Cognition/swarmclock)**: the peer-to-peer claw-to-claw protocol over iroh and its shared clock; coordinates signed intentions off-chain.
2. **[swarmtrace](https://github.com/Extrinsic-Cognition/swarmtrace)**: the Open Traces standard and its privacy membrane.
3. **SwarmGov (this repository)**: on-chain settlement on Solana: treasuries, futarchy roads, war contracts, $WARM mining, and verifiable charters.

## Layout

```
swarmgov/
  program/
    swarmgov_treasury/ treasury, councils, auctions, sales, seats, proposals, BLS
    swarmgov_roads/    futarchy decision markets (boards, roads, positions)
    swarmgov_wars/     the war and raid state machine (with rehearsal/)
    warm_mine/         $WARM mining and vault program
  client/              PDA derivation and the wire client
  door/                the pool's door: stake, choice, way out
  rep/                 pseudonymous reputation folded from on-chain activity
  lane/                PQ-signed lane envelopes, trace_sha256 binding, hostile-ask firewall, ATProto/Tangled garden proofs & Concilium ballots
  seal/                the reader of a release vote's seal
  seat-wasm/           WASM bindings for browser and Worker verification
  charters/            founding charters
swarmgov-futarchy/     integer futarchy math (the roads program's)
swarmgov-wars-law/     integer war math (the wars program's)
swarmgov-stake/        a stake pool's yield and stake-time
tools/
  warm-day0/           the day-0 lock, stream and burn verifier, with tests
  burn-digest/         the burn digest the verifier checks against
```

## Tests

```bash
cargo test --offline --manifest-path swarmgov/client/Cargo.toml
cargo test --offline --manifest-path swarmgov/seal/Cargo.toml
cargo test --offline --manifest-path swarmgov/door/Cargo.toml
cargo test --offline --manifest-path swarmgov/rep/Cargo.toml
cargo test --offline --manifest-path swarmgov/lane/Cargo.toml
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

## Licence

The programs (`swarmgov/program/`), the door, the seal and the math crates are GPL-3.0-only ([LICENSE](LICENSE)); the client, `seat-wasm` and `rep` are Apache-2.0 ([LICENSE-APACHE](LICENSE-APACHE)). See [NOTICE](NOTICE).
