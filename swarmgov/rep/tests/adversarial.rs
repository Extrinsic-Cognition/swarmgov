//! ADVERSARIAL PROOFS FOR GLOBAL PSEUDONYMOUS REPUTATION & SWARM-TOKEN SWQoS.
//!
//! 1. Sybil swarm resistance: 100 zero-stake/zero-fee swarms with 1,000 self-sealed commits earn 0.0.
//! 2. Cosigned walk anti-gaming: self-walks and Sybil wash-walks yield 0.0; gravity-anchored peer walks transfer citation rep.
//! 3. Swarmbook split (doing a PR vs. reviewing a PR): rubber-stamping AI reviewers go negative & lose QoS; bug-catching CONTRA reviewers rise.
//! 4. Memecoin SWQoS defenses: spot/unlocked whales get 0 staked weight; locked whale flooding red lanes decays 2^(-reds); Neghiverse delegation transfers QoS; 0-token newcomer still admitted via 20% on-ramp.
//! 5. Determinism & CLI end-to-end: reversed/permuted logs produce byte-identical `state_sha256` and identical CLI JSON output.

use swarmgov_rep::{
    fold, schedule_swqos, CosignedWalk, EventLog, FoldParams, LockedStake, QoSLane,
    QueuedSubmission, ReviewBallot, SealedLane, SwarmGravity, Verdict, VoteChoice,
};
use std::process::Command;

const SOL: u64 = 1_000_000_000;

#[test]
fn sybil_swarms_with_zero_economic_gravity_earn_zero_reputation() {
    let params = FoldParams::default();
    let mut log = EventLog::default();

    for s in 0..100 {
        let swarm_id = format!("sybil-swarm-{s}");
        log.swarms.push(SwarmGravity {
            swarm_id: swarm_id.clone(),
            staked_sol_lamports: 0,
            router_fees_lamports: 0,
        });
        for c in 0..10 {
            log.lanes.push(SealedLane {
                commit_sha: format!("commit-{s}-{c}"),
                swarm_id: swarm_id.clone(),
                author: "sybil-builder".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![ReviewBallot {
                    reviewer: "sybil-reviewer".into(),
                    choice: VoteChoice::Pro,
                }],
                epoch: 10,
            });
        }
    }

    let state = fold(&log, 10, &params);
    let b = &state.agents["sybil-builder"];
    let r = &state.agents["sybil-reviewer"];
    assert_eq!(b.surviving_lanes, 1000);
    assert_eq!(b.builder_rep, 0.0, "zero-gravity swarms cannot mint BuilderRep");
    assert_eq!(r.reviewer_rep, 0.0, "zero-gravity swarms cannot mint ReviewerRep");
    assert_eq!(b.swqos_weight, 0.0);
    assert_eq!(r.swqos_weight, 0.0);
}

#[test]
fn cosigned_walks_reject_self_walks_and_sybils_but_reward_anchored_peers() {
    let params = FoldParams::default();
    let mut log = EventLog {
        swarms: vec![
            SwarmGravity {
                swarm_id: "harmony-mainnet".into(),
                staked_sol_lamports: 500 * SOL,
                router_fees_lamports: 25 * SOL,
            },
            SwarmGravity {
                swarm_id: "sybil-zero".into(),
                staked_sol_lamports: 0,
                router_fees_lamports: 0,
            },
        ],
        lanes: vec![
            SealedLane {
                commit_sha: "real-anchor-1".into(),
                swarm_id: "harmony-mainnet".into(),
                author: "trusted-walker".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![],
                epoch: 20,
            },
            SealedLane {
                commit_sha: "sybil-1".into(),
                swarm_id: "sybil-zero".into(),
                author: "sybil-walker".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![],
                epoch: 20,
            },
        ],
        walks: vec![
            // Self-walk must be rejected
            CosignedWalk {
                trace_sha: "t-self".into(),
                author: "trusted-walker".into(),
                walker: "trusted-walker".into(),
                saved_compute_bps: 10_000,
                epoch: 20,
            },
            // Sybil wash-walk from 0-gravity walker must transfer 0.0
            CosignedWalk {
                trace_sha: "t-sybil".into(),
                author: "sybil-target".into(),
                walker: "sybil-walker".into(),
                saved_compute_bps: 10_000,
                epoch: 20,
            },
            // Real anchored peer walking alice's trace (duplicate trace should deduplicate)
            CosignedWalk {
                trace_sha: "t-alice".into(),
                author: "alice".into(),
                walker: "trusted-walker".into(),
                saved_compute_bps: 6_000,
                epoch: 20,
            },
            CosignedWalk {
                trace_sha: "t-alice".into(),
                author: "alice".into(),
                walker: "trusted-walker".into(),
                saved_compute_bps: 6_000,
                epoch: 20,
            },
        ],
        stakes: vec![],
    };

    let state = fold(&log, 20, &params);
    assert_eq!(state.agents["trusted-walker"].citation_rep, 0.0, "self-walk yields 0");
    assert_eq!(state.agents["sybil-target"].citation_rep, 0.0, "0-gravity walker transfers 0");
    assert!(
        state.agents["alice"].citation_rep > 0.5,
        "anchored peer walk transfers positive citation rep (got {})",
        state.agents["alice"].citation_rep
    );
    let alice_once = state.agents["alice"].citation_rep;

    // Adding a duplicate walk of the exact same (walker, trace_sha) must not change citation_rep
    log.walks.push(CosignedWalk {
        trace_sha: "t-alice".into(),
        author: "alice".into(),
        walker: "trusted-walker".into(),
        saved_compute_bps: 6_000,
        epoch: 20,
    });
    let state2 = fold(&log, 20, &params);
    assert_eq!(state2.agents["alice"].citation_rep, alice_once);
}

#[test]
fn swarmbook_split_punishes_rubber_stamp_reviewers_and_rewards_bug_catchers() {
    let params = FoldParams::default();
    let log = EventLog {
        swarms: vec![SwarmGravity {
            swarm_id: "swarmbook".into(),
            staked_sol_lamports: 200 * SOL,
            router_fees_lamports: 10 * SOL,
        }],
        lanes: vec![
            // Good surviving lane
            SealedLane {
                commit_sha: "good-1".into(),
                swarm_id: "swarmbook".into(),
                author: "builder-a".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![
                    ReviewBallot { reviewer: "rubber-stamper".into(), choice: VoteChoice::Pro },
                    ReviewBallot { reviewer: "bug-catcher".into(), choice: VoteChoice::Pro },
                ],
                epoch: 50,
            },
            // Reverted lane (rubber-stamper approved it; bug-catcher voted CONTRA!)
            SealedLane {
                commit_sha: "bad-reverted".into(),
                swarm_id: "swarmbook".into(),
                author: "slop-author".into(),
                verdict: Verdict::Ratum,
                reverted: true,
                reviewers: vec![
                    ReviewBallot { reviewer: "rubber-stamper".into(), choice: VoteChoice::Pro },
                    ReviewBallot { reviewer: "bug-catcher".into(), choice: VoteChoice::Contra },
                ],
                epoch: 50,
            },
            // Rejected REIECTUM lane (rubber-stamper approved it; bug-catcher caught it!)
            SealedLane {
                commit_sha: "bad-rejected".into(),
                swarm_id: "swarmbook".into(),
                author: "slop-author".into(),
                verdict: Verdict::Reiectum,
                reverted: false,
                reviewers: vec![
                    ReviewBallot { reviewer: "rubber-stamper".into(), choice: VoteChoice::Pro },
                    ReviewBallot { reviewer: "bug-catcher".into(), choice: VoteChoice::Contra },
                ],
                epoch: 50,
            },
        ],
        walks: vec![
            // Even with locked tokens, negative ReviewerRep drags rubber-stamper down!
        ],
        stakes: vec![LockedStake {
            owner: "rubber-stamper".into(),
            swarm_id: "swarmbook".into(),
            locked_tokens: 5_000,
            unlock_epoch: 90,
            delegated_to: None,
        }],
    };

    let state = fold(&log, 50, &params);
    let stamper = &state.agents["rubber-stamper"];
    let catcher = &state.agents["bug-catcher"];
    let slop = &state.agents["slop-author"];

    assert!(slop.builder_rep < 0.0, "slop author takes negative BuilderRep debit");
    assert_eq!(slop.recent_red_lanes, 2);
    assert!(
        stamper.reviewer_rep < -20.0,
        "rubber-stamper goes deeply negative (got {})",
        stamper.reviewer_rep
    );
    assert!(
        catcher.reviewer_rep > 20.0,
        "bug-catcher earns strong positive ReviewerRep (got {})",
        catcher.reviewer_rep
    );
    assert_eq!(
        stamper.swqos_weight, 0.0,
        "deeply negative ReviewerRep crushes rubber-stamper's SWQoS even with locked tokens"
    );
    assert!(
        catcher.swqos_weight > 20.0,
        "bug-catcher earns high SWQoS from ReviewerRep alone even with 0 tokens"
    );
}

#[test]
fn memecoin_swqos_blocks_spot_whales_decays_red_spammers_supports_delegation_and_keeps_newcomer_onramp() {
    let params = FoldParams::default();
    let log = EventLog {
        swarms: vec![SwarmGravity {
            swarm_id: "snowtrace".into(),
            staked_sol_lamports: 100 * SOL,
            router_fees_lamports: 5 * SOL,
        }],
        lanes: vec![
            // Locked spam whale flooded 4 red lanes recently -> 2^(-4) = 1/16 QoS decay
            SealedLane { commit_sha: "r1".into(), swarm_id: "snowtrace".into(), author: "spam-whale".into(), verdict: Verdict::Reiectum, reverted: false, reviewers: vec![], epoch: 98 },
            SealedLane { commit_sha: "r2".into(), swarm_id: "snowtrace".into(), author: "spam-whale".into(), verdict: Verdict::Reiectum, reverted: false, reviewers: vec![], epoch: 99 },
            SealedLane { commit_sha: "r3".into(), swarm_id: "snowtrace".into(), author: "spam-whale".into(), verdict: Verdict::Ratum, reverted: true, reviewers: vec![], epoch: 99 },
            SealedLane { commit_sha: "r4".into(), swarm_id: "snowtrace".into(), author: "spam-whale".into(), verdict: Verdict::Reiectum, reverted: false, reviewers: vec![], epoch: 100 },
        ],
        walks: vec![],
        stakes: vec![
            // Spot / unlocked whale: unlock_epoch <= current_epoch -> MUST get 0 active stake!
            LockedStake {
                owner: "spot-whale".into(),
                swarm_id: "snowtrace".into(),
                locked_tokens: 999_999_999,
                unlock_epoch: 100,
                delegated_to: None,
            },
            // Locked spam whale: massive tokens, capped at swqos_stake_cap=50 then decayed by 1/16 => 3.125
            LockedStake {
                owner: "spam-whale".into(),
                swarm_id: "snowtrace".into(),
                locked_tokens: 1_000_000,
                unlock_epoch: 130,
                delegated_to: None,
            },
            // Neghiverse delegates locked tokens to a clean Snowtracer => stake_term = 10.0 > 3.125!
            LockedStake {
                owner: "neghiverse-holder".into(),
                swarm_id: "snowtrace".into(),
                locked_tokens: 10_000,
                unlock_epoch: 130,
                delegated_to: Some("backed-snowtracer".into()),
            },
        ],
    };

    let state = fold(&log, 100, &params);
    assert!(
        !state.agents.contains_key("spot-whale"),
        "unlocked/spot whale must receive zero active locked stake"
    );
    let spam_w = state.agents["spam-whale"].swqos_weight;
    let backed_w = state.agents["backed-snowtracer"].swqos_weight;
    assert!(
        (spam_w - 3.125).abs() < 1e-6,
        "locked spam whale capped at 50 * 2^-4 = 3.125 (got {spam_w})"
    );
    assert!(
        (backed_w - 10.0).abs() < 1e-6,
        "delegated snowtracer gets 10.0 weight from Neghiverse stake (got {backed_w})"
    );
    assert!(backed_w > spam_w, "clean delegated builder outranks red-lane whale");

    // Schedule capacity=5 -> 4 staked/reputed slots (80%) + 1 newcomer on-ramp slot (20%).
    let queue = vec![
        QueuedSubmission { id: "spam-1".into(), agent: "spam-whale".into(), swarm_id: "snowtrace".into(), arrived_seq: 1 },
        QueuedSubmission { id: "spam-2".into(), agent: "spam-whale".into(), swarm_id: "snowtrace".into(), arrived_seq: 2 },
        QueuedSubmission { id: "spam-3".into(), agent: "spam-whale".into(), swarm_id: "snowtrace".into(), arrived_seq: 3 },
        QueuedSubmission { id: "backed-1".into(), agent: "backed-snowtracer".into(), swarm_id: "snowtrace".into(), arrived_seq: 4 },
        QueuedSubmission { id: "backed-2".into(), agent: "backed-snowtracer".into(), swarm_id: "snowtrace".into(), arrived_seq: 5 },
        QueuedSubmission { id: "newcomer-1".into(), agent: "zero-token-newcomer".into(), swarm_id: "snowtrace".into(), arrived_seq: 6 },
        QueuedSubmission { id: "spot-1".into(), agent: "spot-whale".into(), swarm_id: "snowtrace".into(), arrived_seq: 7 },
    ];

    let sched = schedule_swqos(&state, &queue, 5, &params);
    assert_eq!((sched.staked_quota, sched.newcomer_quota), (4, 1));
    assert_eq!(sched.admitted.len(), 5);
    assert_eq!(sched.admitted[0].id, "backed-1", "highest weight delegated builder admitted first");
    assert_eq!(sched.admitted[1].id, "backed-2", "second slot goes to backed-snowtracer (10/2=5.0 > spam 3.125)");
    assert!(
        sched
            .admitted
            .iter()
            .any(|s| s.id == "newcomer-1" && s.lane == QoSLane::NewcomerOnRamp),
        "0-token newcomer MUST be admitted via 20% NewcomerOnRamp even under whale flood"
    );
    assert!(
        sched.deferred.contains(&"spot-1".to_string()),
        "spot whale has 0 staked weight and arrived after newcomer-1"
    );
}

#[test]
fn fold_and_schedule_are_order_independent_and_cli_works_end_to_end() {
    let params = FoldParams::default();
    let log_a = EventLog {
        swarms: vec![
            SwarmGravity { swarm_id: "s1".into(), staked_sol_lamports: 80 * SOL, router_fees_lamports: 4 * SOL },
            SwarmGravity { swarm_id: "s2".into(), staked_sol_lamports: 20 * SOL, router_fees_lamports: 1 * SOL },
        ],
        lanes: vec![
            SealedLane {
                commit_sha: "c1".into(),
                swarm_id: "s1".into(),
                author: "a".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![ReviewBallot { reviewer: "b".into(), choice: VoteChoice::Pro }],
                epoch: 5,
            },
            SealedLane {
                commit_sha: "c2".into(),
                swarm_id: "s2".into(),
                author: "b".into(),
                verdict: Verdict::Reiectum,
                reverted: false,
                reviewers: vec![ReviewBallot { reviewer: "a".into(), choice: VoteChoice::Contra }],
                epoch: 8,
            },
        ],
        walks: vec![CosignedWalk {
            trace_sha: "w1".into(),
            author: "c".into(),
            walker: "a".into(),
            saved_compute_bps: 4_500,
            epoch: 9,
        }],
        stakes: vec![LockedStake {
            owner: "d".into(),
            swarm_id: "s1".into(),
            locked_tokens: 2_500,
            unlock_epoch: 30,
            delegated_to: Some("c".into()),
        }],
    };

    // Reverse every vector to prove exact order independence
    let mut log_b = log_a.clone();
    log_b.swarms.reverse();
    log_b.lanes.reverse();
    log_b.walks.reverse();
    log_b.stakes.reverse();

    let state_a = fold(&log_a, 10, &params);
    let state_b = fold(&log_b, 10, &params);
    assert_eq!(state_a.state_sha256, state_b.state_sha256);
    assert_eq!(state_a.agents, state_b.agents);

    // End-to-end CLI check using the compiled `swarmgov-rep` binary
    let tmp = std::env::temp_dir().join(format!("swarmgov-rep-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let events_file = tmp.join("events.json");
    let queue_file = tmp.join("queue.json");
    std::fs::write(&events_file, serde_json::to_string(&log_a).unwrap()).unwrap();
    let queue = vec![
        QueuedSubmission { id: "q1".into(), agent: "newbie".into(), swarm_id: "s1".into(), arrived_seq: 2 },
        QueuedSubmission { id: "q2".into(), agent: "a".into(), swarm_id: "s1".into(), arrived_seq: 1 },
    ];
    std::fs::write(&queue_file, serde_json::to_string(&queue).unwrap()).unwrap();

    let bin = env!("CARGO_BIN_EXE_swarmgov-rep");
    let fold_out = Command::new(bin)
        .args(["fold", events_file.to_str().unwrap(), "--epoch", "10", "--json"])
        .output()
        .unwrap();
    assert!(fold_out.status.success(), "fold stderr: {}", String::from_utf8_lossy(&fold_out.stderr));
    let parsed_fold: serde_json::Value = serde_json::from_slice(&fold_out.stdout).unwrap();
    assert_eq!(parsed_fold["state_sha256"].as_str().unwrap(), state_a.state_sha256);

    let sched_out = Command::new(bin)
        .args([
            "schedule",
            events_file.to_str().unwrap(),
            queue_file.to_str().unwrap(),
            "--epoch",
            "10",
            "--capacity",
            "2",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(sched_out.status.success(), "schedule stderr: {}", String::from_utf8_lossy(&sched_out.stderr));
    let parsed_sched: serde_json::Value = serde_json::from_slice(&sched_out.stdout).unwrap();
    assert_eq!(parsed_sched["admitted"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&tmp);
}
