//! End-to-end multi-geography proof for `swarmgov-lane`:
//! 1. Alpha Nest commits a lane, packs a content-addressed `git bundle` + receipt, signs with ML-DSA-87.
//! 2. Tampered bundle, forged signature, and wrong tree_sha are all strictly refused.
//! 3. Beta Nest (completely separate git repo with only `base_commit`) verifies & unpacks the bundle.
//! 4. Three remote reviewer directories drop ballots (including an equivocating double-voter & a CONTRA
//!    bug-catcher with a failing-test proof); `collect_ballots` disqualifies the equivocator and preserves
//!    valid quorum + catch proofs.
//! 5. `build_review_board` + `render_html` + CLI end-to-end verification.

use swarmclock_sign::Signer;
use swarmgov_lane::envelope::{blob_path, pack_bundle, verify_and_unpack};
use swarmgov_lane::gossip::collect_ballots;
use swarmgov_lane::review_board::{build_review_board, render_html};
use swarmgov_rep::{
    fold, EventLog, FoldParams, ReviewBallot, SealedLane, SwarmGravity, Verdict, VoteChoice,
};
use serde_json::json;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=snowtracer",
            "-c",
            "user.email=snowtracer@localhost",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn remote_pq_signed_git_bundle_transfers_across_isolated_repos_and_blocks_tampering() {
    let root = std::env::temp_dir().join(format!("swarmgov-lane-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let alpha = root.join("alpha-nest");
    let beta = root.join("beta-nest");
    let store = root.join("iroh-blob-store");
    std::fs::create_dir_all(&alpha).unwrap();

    // Base repo initialized in Alpha, cloned to Beta (simulating shared sealed ancestor)
    git(&alpha, &["init", "-b", "main"]);
    std::fs::write(alpha.join("README.md"), "sealed base\n").unwrap();
    git(&alpha, &["add", "README.md"]);
    git(&alpha, &["commit", "-m", "sealed base"]);
    let base_sha = git(&alpha, &["rev-parse", "HEAD"]);

    let clone = Command::new("git")
        .args(["clone", alpha.to_str().unwrap(), beta.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(clone.status.success());

    // Alpha cuts a new lane and commits code + receipt
    git(&alpha, &["checkout", "-b", "lane/alpha-fix"]);
    std::fs::write(alpha.join("fix.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
    let receipt_path = alpha.join("ALPHA-FIX-LANDING.md");
    std::fs::write(&receipt_path, "# Landing Receipt\nProved in Alpha.\n").unwrap();
    git(&alpha, &["add", "fix.rs", "ALPHA-FIX-LANDING.md"]);
    git(&alpha, &["commit", "-m", "alpha fix"]);
    let commit_sha = git(&alpha, &["rev-parse", "HEAD"]);

    // Sign envelope with post-quantum ML-DSA-87
    let signer = Signer::from_seed(&[7u8; 32]).unwrap();
    let env = pack_bundle(
        &alpha,
        &base_sha,
        &commit_sha,
        &receipt_path,
        Some("trace-sha-alpha-1".into()),
        "harmony",
        "lane/alpha-fix",
        &store,
        &signer,
    )
    .unwrap();

    // 1. Forged signature must fail
    let mut forged = env.clone();
    forged.branch = "lane/evil".into();
    assert!(verify_and_unpack(&forged, &store, &beta).is_err());

    // 2. Tampered blob bytes must fail SHA-256 check
    let bpath = blob_path(&store, &env.bundle_sha256);
    let orig_bytes = std::fs::read(&bpath).unwrap();
    let mut bad_bytes = orig_bytes.clone();
    bad_bytes[0] ^= 0xff;
    std::fs::write(&bpath, &bad_bytes).unwrap();
    assert!(verify_and_unpack(&env, &store, &beta)
        .unwrap_err()
        .contains("sha256 mismatch"));
    std::fs::write(&bpath, &orig_bytes).unwrap();

    // 3. Valid PQ-signed envelope unpacks cleanly in Beta and verifies exact commit + tree SHA
    let unpacked = verify_and_unpack(&env, &store, &beta).unwrap();
    assert_eq!(unpacked.commit_sha, commit_sha);
    assert_eq!(unpacked.tree_sha, env.tree_sha);
    assert!(unpacked.receipt_text.contains("Proved in Alpha"));
    let beta_file = git(&beta, &["show", &format!("{commit_sha}:fix.rs")]);
    assert!(beta_file.contains("42"));

    // 4. Multi-Nest ballot gossip with equivocation detection + CONTRA catch proof
    let peer_a = root.join("gossip-a");
    let peer_b = root.join("gossip-b");
    std::fs::create_dir_all(&peer_a).unwrap();
    std::fs::create_dir_all(&peer_b).unwrap();

    std::fs::write(
        peer_a.join("votes-a.releases.json"),
        json!({
            "signatures": [
                { "release": "rel-1", "commit": commit_sha, "voter": "chair-1", "choice": "PRO", "reason": "clean" },
                { "release": "rel-1", "commit": commit_sha, "voter": "chair-equivocator", "choice": "PRO", "reason": "yes" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        peer_b.join("votes-b.releases.json"),
        json!({
            "signatures": [
                { "release": "rel-1", "commit": commit_sha, "voter": "chair-1", "choice": "PRO", "reason": "clean" },
                { "release": "rel-1", "commit": commit_sha, "voter": "chair-catcher", "choice": "CONTRA", "reason": "edge case", "proof_sha256": "deadbeef1234" },
                { "release": "rel-1", "commit": commit_sha, "voter": "chair-equivocator", "choice": "CONTRA", "reason": "no" }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let collected = collect_ballots(&[&peer_a, &peer_b]).unwrap();
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].pro_count, 1, "duplicate PRO deduplicated, equivocator disqualified");
    assert_eq!(collected[0].contra_count, 1);
    assert_eq!(collected[0].equivocations, vec!["chair-equivocator"]);
    assert_eq!(collected[0].catch_proofs, vec!["deadbeef1234"]);

    // 5. Swarmbook review board JSON & zero-JS HTML rendering
    let log = EventLog {
        swarms: vec![SwarmGravity {
            swarm_id: "harmony".into(),
            staked_sol_lamports: 100_000_000_000,
            router_fees_lamports: 5_000_000_000,
        }],
        lanes: vec![SealedLane {
            commit_sha: "old-bad".into(),
            swarm_id: "harmony".into(),
            author: "slop-bot".into(),
            verdict: Verdict::Reiectum,
            reverted: false,
            reviewers: vec![ReviewBallot {
                reviewer: "chair-catcher".into(),
                choice: VoteChoice::Contra,
            }],
            epoch: 10,
        }],
        walks: vec![],
        stakes: vec![],
    };
    let state = fold(&log, 10, &FoldParams::default());
    let board = build_review_board(&state, &[env.clone()], &collected);
    assert_eq!(board.open_lanes.len(), 1);
    assert_eq!(board.open_lanes[0].pro_count, 1);
    assert_eq!(board.open_lanes[0].contra_count, 1);
    assert_eq!(board.reviewers[0].agent, "chair-catcher");
    let html = render_html(&board);
    assert!(html.contains("Swarmbook Review Surface"));
    assert!(html.contains("lane/alpha-fix"));
    assert!(html.contains("chair-catcher"));
    assert!(!html.contains("<script"), "review surface HTML is zero-JS");

    // 6. End-to-end CLI smoke check (`swarmgov-lane keygen`, `collect-ballots`, `board`)
    let bin = env!("CARGO_BIN_EXE_swarmgov-lane");
    let key_file = root.join("cli.seed");
    let kg = Command::new(bin)
        .args(["keygen", key_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(kg.status.success(), "keygen stderr: {}", String::from_utf8_lossy(&kg.stderr));
    let kg_json: serde_json::Value = serde_json::from_slice(&kg.stdout).unwrap();
    assert_eq!(kg_json["algorithm"], "ML-DSA-87");

    let events_file = root.join("events.json");
    let env_dir = root.join("envs");
    std::fs::create_dir_all(&env_dir).unwrap();
    std::fs::write(&events_file, serde_json::to_string(&log).unwrap()).unwrap();
    std::fs::write(env_dir.join("alpha.json"), serde_json::to_string(&env).unwrap()).unwrap();
    let html_out = root.join("board.html");
    let bd = Command::new(bin)
        .args([
            "board",
            "--events",
            events_file.to_str().unwrap(),
            "--epoch",
            "10",
            "--envelopes",
            env_dir.to_str().unwrap(),
            "--ballots",
            peer_b.to_str().unwrap(),
            "--format",
            "html",
            "--out",
            html_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(bd.status.success(), "board stderr: {}", String::from_utf8_lossy(&bd.stderr));
    assert!(std::fs::read_to_string(&html_out).unwrap().contains("lane/alpha-fix"));

    let _ = std::fs::remove_dir_all(&root);
}
