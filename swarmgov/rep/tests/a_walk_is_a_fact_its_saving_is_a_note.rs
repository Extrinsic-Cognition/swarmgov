//! A WALK IS A FACT, ITS SAVING IS A NOTE (Dec 2 2026; v6 Part 26.2).
//!
//! A walk is a signed stamp: a walker replayed an author's trace, named by its hash. How much compute that
//! saved is the walker's own word, and nothing measures it. So the claimed number moves no reputation and no
//! lamport, a stamp that claims nothing claims nothing (the indexer assumed half the compute for every stamp),
//! and the number rides the trace index only as what was claimed.

use swarmgov_rep::indexer::{index_receipts, IndexInputs};
use swarmgov_rep::settle::{settle, SettleParams, SettlementReceipt};
use swarmgov_rep::{fold, CosignedWalk, EventLog, FoldParams, SealedLane, SwarmGravity, Verdict};
use serde_json::json;

const SOL: u64 = 1_000_000_000;

/// A stamp's or a ledger row's instant on the test's one day, built from its numbers.
fn at(h: u32, m: u32) -> String { format!("{}-{:02}-{:02}T{h:02}:{m:02}:00Z", 2026, 11, 28) }
const EPOCH: u64 = 20;
const POOL: u64 = 10_000_000;

fn lane(commit: &str, author: &str) -> SealedLane {
    SealedLane {
        commit_sha: commit.into(),
        swarm_id: "the-box".into(),
        author: author.into(),
        verdict: Verdict::Ratum,
        reverted: false,
        reviewers: vec![],
        epoch: EPOCH,
    }
}

fn walk(trace: &str, author: &str, walker: &str, claimed: u32) -> CosignedWalk {
    CosignedWalk {
        trace_sha: trace.into(),
        author: author.into(),
        walker: walker.into(),
        saved_compute_bps: claimed,
        epoch: EPOCH,
    }
}

/// Two walkers of equal standing (one surviving lane each in one staked swarm), each walking one author's trace.
fn two_walkers(claim_on_the_lid: u32, claim_on_the_hinge: u32) -> EventLog {
    EventLog {
        swarms: vec![SwarmGravity {
            swarm_id: "the-box".into(),
            staked_sol_lamports: 300 * SOL,
            router_fees_lamports: 15 * SOL,
        }],
        lanes: vec![lane("c-walker-a", "walker-a"), lane("c-walker-b", "walker-b")],
        walks: vec![
            walk("t-lid", "lid-maker", "walker-a", claim_on_the_lid),
            walk("t-hinge", "hinge-maker", "walker-b", claim_on_the_hinge),
        ],
        stakes: vec![],
    }
}

fn royalty(receipt: &SettlementReceipt, agent: &str) -> u64 {
    receipt
        .payouts
        .iter()
        .find(|p| p.agent == agent)
        .map(|p| p.trace_royalty_lamports)
        .unwrap_or(0)
}

#[test]
fn the_claimed_saving_moves_no_reputation_and_no_lamport() {
    let params = FoldParams::default();
    let even = two_walkers(5_000, 5_000);
    let base = fold(&even, EPOCH, &params);
    let base_pay = settle(&base, &even, POOL, &SettleParams::default());

    // Equal standing and one walk each: the two authors stand equal and are paid equal.
    assert!(base.agents["lid-maker"].citation_rep > 0.0);
    assert_eq!(base.agents["lid-maker"].citation_rep, base.agents["hinge-maker"].citation_rep);
    assert_eq!(royalty(&base_pay, "lid-maker"), 1_000_000);
    assert_eq!(royalty(&base_pay, "hinge-maker"), 1_000_000);

    // Whatever each walk claims, the fold and every payout stay where they were.
    for (lid, hinge) in [(1, 10_000), (10_000, 1), (0, 10_000), (0, 0), (10_000, 10_000), (7_500, 2_500)] {
        let log = two_walkers(lid, hinge);
        let state = fold(&log, EPOCH, &params);
        assert_eq!(state.state_sha256, base.state_sha256, "the claims ({lid}, {hinge}) moved the fold");
        let pay = settle(&state, &log, POOL, &SettleParams::default());
        assert_eq!(pay.payouts, base_pay.payouts, "the claims ({lid}, {hinge}) moved a payout");
        assert_eq!(pay.distributed_lamports, POOL);
    }
}

#[test]
fn a_walk_that_claims_nothing_is_a_walk_all_the_same() {
    let log = two_walkers(0, 0);
    let state = fold(&log, EPOCH, &FoldParams::default());
    assert!(state.agents["lid-maker"].citation_rep > 0.0);

    let receipt = settle(&state, &log, POOL, &SettleParams::default());
    assert_eq!(royalty(&receipt, "lid-maker"), 1_000_000);
    let lid = receipt
        .trace_index
        .iter()
        .find(|t| t.trace_sha == "t-lid")
        .expect("the walked trace is in the index");
    assert_eq!((lid.walk_count, lid.total_saved_compute_bps), (1, 0));
}

#[test]
fn the_claim_rides_the_index_as_the_note_it_is() {
    let log = two_walkers(7_500, 0);
    let state = fold(&log, EPOCH, &FoldParams::default());
    let receipt = settle(&state, &log, POOL, &SettleParams::default());
    let note = |trace: &str| {
        receipt
            .trace_index
            .iter()
            .find(|t| t.trace_sha == trace)
            .unwrap()
            .total_saved_compute_bps
    };
    assert_eq!((note("t-lid"), note("t-hinge")), (7_500, 0));
}

#[test]
fn a_walker_splits_its_budget_by_the_traces_it_walked_whatever_each_claims() {
    // One walker, two traces of one author and one of another: two thirds and one third.
    let mut log = two_walkers(0, 0);
    log.walks = vec![
        walk("t-lid-1", "lid-maker", "walker-a", 1),
        walk("t-lid-2", "lid-maker", "walker-a", 1),
        walk("t-hinge", "hinge-maker", "walker-a", 10_000),
    ];
    let state = fold(&log, EPOCH, &FoldParams::default());
    let (lid, hinge) = (
        state.agents["lid-maker"].citation_rep,
        state.agents["hinge-maker"].citation_rep,
    );
    assert!(hinge > 0.0);
    assert!((lid / hinge - 2.0).abs() < 1e-9, "two traces to one, and it stood {lid} to {hinge}");
}

#[test]
fn duplicates_of_a_walk_are_one_edge_in_any_order_whatever_they_claim() {
    let mut log = two_walkers(0, 0);
    log.walks.push(walk("t-lid", "lid-maker", "walker-a", 10_000)); // the same walk again, claiming all
    let once = fold(&two_walkers(0, 0), EPOCH, &FoldParams::default());
    assert_eq!(fold(&log, EPOCH, &FoldParams::default()).state_sha256, once.state_sha256);

    // Two rows of one epoch that name different authors for one trace: one edge, the same in any order.
    log.walks.push(walk("t-lid", "another-maker", "walker-a", 10_000));
    let mut turned = log.clone();
    turned.walks.reverse();
    let (a, b) = (
        fold(&log, EPOCH, &FoldParams::default()),
        fold(&turned, EPOCH, &FoldParams::default()),
    );
    assert_eq!(a.state_sha256, b.state_sha256);
    assert!(a.agents["another-maker"].citation_rep > 0.0);
    assert_eq!(a.agents["lid-maker"].citation_rep, 0.0);
}

#[test]
fn the_indexer_invents_no_claim() {
    // The site's stamp carries no saving at all; a native row may claim one.
    let stamps = [
        json!({"schema":"optimism.swarmtrace/stamp/1","trace_sha":"t-lid","by":"lid-maker","stamper":"walker-a","at": at(14, 0)}),
        json!({"schema":"optimism.swarmtrace/stamp/1","trace_sha":"t-hinge","by":"hinge-maker","stamper":"walker-b","saved_compute_bps":9000,"at": at(14, 0)}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");

    let epoch = swarmgov_rep::indexer::epoch_from_iso(Some(at(15, 0).as_str()), 0);
    let log = index_receipts(&IndexInputs {
        default_swarm: "the-box".into(),
        current_epoch: epoch,
        ledger_jsonl: None,
        queue_jsonl: None,
        ballot_jsons: vec![],
        walks_jsonl: Some(stamps),
        swarms_json: None,
        stakes_json: None,
    })
    .unwrap();

    let claimed = |trace: &str| log.walks.iter().find(|w| w.trace_sha == trace).unwrap().saved_compute_bps;
    assert_eq!(claimed("t-lid"), 0, "a stamp that claims no saving claims none");
    assert_eq!(claimed("t-hinge"), 9_000, "a claim is kept as the note it is");
}

#[test]
fn an_event_log_walk_with_no_claim_parses() {
    let log: EventLog = serde_json::from_value(json!({
        "walks": [{ "trace_sha": "t-lid", "author": "lid-maker", "walker": "walker-a", "epoch": 20 }]
    }))
    .unwrap();
    assert_eq!(log.walks[0].saved_compute_bps, 0);
}
