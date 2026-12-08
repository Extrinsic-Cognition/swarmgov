//! Real end-to-end proofs for `swarmgov-rep` receipt indexing, Snowtrace settlement,
//! lamport conservation, `slop.cash` debits, and Space Router trace indexing.

use swarmgov_rep::indexer::{index_receipts, IndexInputs};
use swarmgov_rep::settle::{settle, SettleParams};
use swarmgov_rep::{fold, FoldParams};
use serde_json::json;
use std::process::Command;

const SOL: u64 = 1_000_000_000;

/// A stamp's or a ledger row's instant on the test's one day, built from its numbers.
fn at(h: u32, m: u32) -> String { format!("{}-{:02}-{:02}T{h:02}:{m:02}:00Z", 2026, 11, 28) }

#[test]
fn indexer_ingests_lander_ledger_chair_ballots_and_swarmtrace_stamps_into_exact_settlement() {
    let ledger = [
        json!({"at": at(10, 0),"outcome":"landed","branch":"lane/good","commit":"aaa111","merge":"mmm111","by":"builder-good"}),
        json!({"at": at(11, 0),"outcome":"landed","branch":"lane/buggy","commit":"bbb222","merge":"mmm222","by":"builder-slop"}),
        json!({"at": at(12, 0),"outcome":"reverted","branch":"lane/buggy","reverts":"mmm222"}),
        json!({"at": at(13, 0),"outcome":"refused","branch":"lane/spam","commit":"ccc333","by":"builder-slop"}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");

    // Two chair release files in `press chair --releases` shape
    let ballot_catcher = json!({
        "voter": "reviewer-catcher",
        "signatures": [
            { "commit": "mmm111", "voter": "reviewer-catcher", "choice": "PRO" },
            { "commit": "mmm222", "voter": "reviewer-catcher", "choice": "CONTRA" },
            { "commit": "ccc333", "voter": "reviewer-catcher", "choice": "CONTRA" }
        ]
    })
    .to_string();

    let ballot_stamper = json!({
        "voter": "reviewer-stamper",
        "signatures": [
            { "commit": "mmm111", "voter": "reviewer-stamper", "choice": "PRO" },
            { "commit": "mmm222", "voter": "reviewer-stamper", "choice": "PRO" },
            { "commit": "ccc333", "voter": "reviewer-stamper", "choice": "PRO" }
        ]
    })
    .to_string();

    // Cosigned swarmtrace-stamp walks (`optimism.swarmtrace/stamp/1`)
    let walks = [
        json!({"schema":"optimism.swarmtrace/stamp/1","trace_sha":"trace-trailblazer-1","by":"trailblazer","stamper":"builder-good","saved_compute_bps":7500,"at": at(14, 0)}),
        // Self-stamp MUST be ignored
        json!({"schema":"optimism.swarmtrace/stamp/1","trace_sha":"trace-self","by":"builder-good","stamper":"builder-good","saved_compute_bps":10000,"at": at(14, 5)}),
    ]
    .iter()
    .map(|v| v.to_string())
    .collect::<Vec<_>>()
    .join("\n");

    let swarms = json!([
        { "swarm_id": "harmony", "staked_sol_lamports": 300 * SOL, "router_fees_lamports": 15 * SOL }
    ])
    .to_string();

    let epoch = swarmgov_rep::indexer::epoch_from_iso(Some(at(15, 0).as_str()), 0);
    let log = index_receipts(&IndexInputs {
        default_swarm: "harmony".into(),
        current_epoch: epoch,
        ledger_jsonl: Some(ledger),
        queue_jsonl: None,
        ballot_jsons: vec![ballot_catcher, ballot_stamper],
        walks_jsonl: Some(walks),
        swarms_json: Some(swarms),
        stakes_json: None,
    })
    .unwrap();

    assert_eq!(log.lanes.len(), 3);
    assert_eq!(log.walks.len(), 1, "self-stamp filtered out during indexing");

    let state = fold(&log, epoch, &FoldParams::default());
    let pool = 10_000_003u64; // prime lamport count to prove zero rounding drift
    let receipt = settle(&state, &log, pool, &SettleParams::default());

    // Exact lamport conservation
    assert_eq!(receipt.distributed_lamports, pool);
    let sum: u64 = receipt.payouts.iter().map(|p| p.total_lamports).sum();
    assert_eq!(sum, pool);

    let pay_of = |agent: &str| {
        receipt
            .payouts
            .iter()
            .find(|p| p.agent == agent)
            .cloned()
            .unwrap_or_default()
    };

    // Builder earned direct builder share; trailblazer earned walked-trace royalty; catcher earned reviewer share
    assert!(pay_of("builder-good").builder_lamports > 0);
    assert!(pay_of("trailblazer").trace_royalty_lamports > 0);
    assert_eq!(pay_of("reviewer-catcher").reviewer_lamports, 4_000_001);
    assert_eq!(
        pay_of("reviewer-stamper").total_lamports,
        0,
        "rubber-stamper gets 0 lamports"
    );
    assert_eq!(
        pay_of("builder-slop").total_lamports,
        0,
        "slop author gets 0 lamports"
    );

    // Explicit slop.cash debits emitted for both slop author and rubber-stamper
    let slop_author = receipt
        .slop_debits
        .iter()
        .find(|d| d.agent == "builder-slop")
        .unwrap();
    assert_eq!((slop_author.broken_lanes, slop_author.debit_points), (2, 200));

    let slop_stamper = receipt
        .slop_debits
        .iter()
        .find(|d| d.agent == "reviewer-stamper")
        .unwrap();
    assert_eq!(
        (slop_stamper.rubber_stamps, slop_stamper.debit_points),
        (2, 300)
    );

    // Space Router trace index contains the gravity-backed walked trail
    assert_eq!(receipt.trace_index.len(), 1);
    assert_eq!(receipt.trace_index[0].trace_sha, "trace-trailblazer-1");
    assert_eq!(receipt.trace_index[0].total_saved_compute_bps, 7500);
}

#[test]
fn cli_index_and_settle_work_end_to_end() {
    let tmp = std::env::temp_dir().join(format!("swarmgov-rep-idx-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ballots_dir = tmp.join("ballots");
    std::fs::create_dir_all(&ballots_dir).unwrap();

    let ledger_path = tmp.join("ledger.jsonl");
    let swarms_path = tmp.join("swarms.json");
    let events_path = tmp.join("events.json");

    std::fs::write(
        &ledger_path,
        format!(
            "{}\n",
            json!({"at": at(10, 0),"outcome":"landed","branch":"lane/a","commit":"111","merge":"222","by":"alice"})
        ),
    )
    .unwrap();
    std::fs::write(
        ballots_dir.join("bob.releases.json"),
        json!({"signatures":[{"commit":"222","voter":"bob","choice":"PRO"}]}).to_string(),
    )
    .unwrap();
    std::fs::write(
        &swarms_path,
        json!([{"swarm_id":"harmony","staked_sol_lamports":100 * SOL,"router_fees_lamports":5 * SOL}])
            .to_string(),
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_swarmgov-rep");
    let idx = Command::new(bin)
        .args([
            "index",
            "--ledger",
            ledger_path.to_str().unwrap(),
            "--ballots",
            ballots_dir.to_str().unwrap(),
            "--swarms",
            swarms_path.to_str().unwrap(),
            "--epoch",
            "20785",
            "--out",
            events_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(idx.status.success(), "index stderr: {}", String::from_utf8_lossy(&idx.stderr));

    let st = Command::new(bin)
        .args([
            "settle",
            events_path.to_str().unwrap(),
            "--epoch",
            "20785",
            "--pool-lamports",
            "1000000",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(st.status.success(), "settle stderr: {}", String::from_utf8_lossy(&st.stderr));
    let parsed: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(parsed["distributed_lamports"].as_u64().unwrap(), 1_000_000);
    assert_eq!(parsed["payouts"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&tmp);
}
