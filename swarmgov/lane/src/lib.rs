//! DISTRIBUTED LANE ENVELOPE, ASK FIREWALL, ATPROTO RECORDS & CONCILIUM BOARD (`swarmgov-lane`).
//!
//! Pure Rust, zero JavaScript, post-quantum ML-DSA-87 signatures (`swarmclock-sign`).
//! Git transport lives on Tangled / standard Git; this crate owns only what OSS forges lack:
//! - Hostile-ask prompt-injection firewall & nonce-fenced agent briefs (`scan`)
//! - ATProto / Tangled / Rainshare-compatible wish/take/delivery & two-party garden proofs (`atproto`)
//! - ML-DSA-87 signed envelopes with content-addressed `trace_sha256` binding (`envelope`)
//! - PQ ballot gossip with Concilium screen/value evidence & equivocation detection (`gossip`, `review_board`)

pub mod atproto;
pub mod concilium;
pub mod envelope;
pub mod gossip;
pub mod review_board;
pub mod scan;
