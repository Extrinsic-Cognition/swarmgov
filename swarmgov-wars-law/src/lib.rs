//! swarmgov-wars-law: the price wars' one law.
//!
//!
//! `law` is the war's one law in integers: pump.fun's curve priced in SOL, the stake that opens a raid, the line each side must beat, the last
//! stand, his burn for whoever deserts or changes sides, the settlement that converts the loser's holders into the winner's coin, and the dump
//! tax. It is the CORE: no allocation, no std, no dependency (it builds with no feature at all), what the war's program on a chain
//! (swarmgov/program/swarmgov_wars) calls whole, one call for each number it moves.
//!
//! `war` (feature std, on by default) is the whole war run minute by minute over a script, the way the owner's model runs it
//! (tests/reference/meme-royale-rulebook-sim.py, `fight(name, script, stand_reserve, burn=True, nested=False)`), built on the core: the same
//! arithmetic, not a copy of it. Its tests replay the model's four reference wars and hold every number to the unit
//! (tests/reference/reference-in-sol.json).
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
pub mod law;
#[cfg(feature = "std")]
pub mod war;
#[cfg(feature = "std")]
pub mod march;
