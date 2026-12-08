//! End-to-end integration tests for live multi-RPC Solana stake/gravity reading (`solana_rpc`)
//! and deterministic Solana Wish-Well + `slop.cash` settlement instruction planning (`settle_tx`).

use swarmgov_rep::settle::{settle, SettleParams};
use swarmgov_rep::settle_tx::{build_settlement_plan, system_transfer_data, SPL_MEMO_V2_PROGRAM_ID, SYSTEM_PROGRAM_ID};
use swarmgov_rep::solana_rpc::{fetch_spl_stakes, fetch_swarm_gravity, OwnerMapping};
use swarmgov_rep::{
    fold, EventLog, FoldParams, ReviewBallot, SealedLane, Verdict, VoteChoice,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn spawn_mock_solana_rpc(
    balance_override: BTreeMap<String, u64>,
    token_owner_override: BTreeMap<String, u64>,
    largest: Vec<(String, u64)>,
    shutdown: Arc<AtomicBool>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
            let Ok(mut stream) = incoming else { continue };
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut clen = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        clen = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body = vec![0u8; clen];
            let _ = reader.read_exact(&mut body);
            let req: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "getBalance" => {
                    let pk = req["params"][0].as_str().unwrap_or("");
                    let v = balance_override.get(pk).copied().unwrap_or(0);
                    json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": v } })
                }
                "getTokenAccountsByOwner" => {
                    let pk = req["params"][0].as_str().unwrap_or("");
                    let amt = token_owner_override.get(pk).copied().unwrap_or(0);
                    let arr = if amt > 0 {
                        vec![json!({
                            "account": {
                                "data": {
                                    "parsed": {
                                        "info": {
                                            "tokenAmount": { "amount": amt.to_string() }
                                        }
                                    }
                                }
                            }
                        })]
                    } else {
                        vec![]
                    };
                    json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": arr } })
                }
                "getTokenLargestAccounts" => {
                    let arr: Vec<Value> = largest
                        .iter()
                        .map(|(a, amt)| json!({ "address": a, "amount": amt.to_string() }))
                        .collect();
                    json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": arr } })
                }
                _ => json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32601, "message": "not found" } }),
            };
            let payload = serde_json::to_vec(&resp).unwrap();
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&payload);
            let _ = stream.flush();
        }
    });
    (url, handle)
}

#[test]
fn multi_rpc_quorum_defeats_lying_rpc_and_builds_conserving_settlement_plan() {
    let shutdown = Arc::new(AtomicBool::new(false));
    let treasury = "AJdsmjxQjHnBxDEdRxwEk2UMRW7bgNmvEMUwMziRTyab";
    let router = "So11111111111111111111111111111111111111112";
    let w_alice = "11111111111111111111111111111112";
    let w_bob = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    let w_carol = "SysvarRent111111111111111111111111111111111";

    let mut honest_bal = BTreeMap::new();
    honest_bal.insert(treasury.to_string(), 50_000_000_000);
    honest_bal.insert(router.to_string(), 5_000_000_000);

    let mut lying_bal = BTreeMap::new();
    lying_bal.insert(treasury.to_string(), 999_999_999_999);
    lying_bal.insert(router.to_string(), 0);

    let mut honest_tok = BTreeMap::new();
    honest_tok.insert(w_alice.to_string(), 25_000);
    honest_tok.insert(w_bob.to_string(), 10_000);

    let mut lying_tok = BTreeMap::new();
    lying_tok.insert(w_alice.to_string(), 999_999_999);
    lying_tok.insert(w_bob.to_string(), 1);

    let honest_largest = vec![(w_alice.to_string(), 25_000), (w_bob.to_string(), 10_000)];
    let lying_largest = vec![(w_alice.to_string(), 999_999_999)];

    let (u1, h1) = spawn_mock_solana_rpc(honest_bal.clone(), honest_tok.clone(), honest_largest.clone(), Arc::clone(&shutdown));
    let (u2, h2) = spawn_mock_solana_rpc(honest_bal, honest_tok, honest_largest, Arc::clone(&shutdown));
    let (u3, h3) = spawn_mock_solana_rpc(lying_bal, lying_tok, lying_largest, Arc::clone(&shutdown));
    let rpcs = vec![u1.clone(), u2.clone(), u3.clone()];

    // 1. 2-of-3 quorum beats lying RPC on treasury & router gravity
    let gravity = fetch_swarm_gravity(&rpcs, "harmony", treasury, Some(router)).unwrap();
    assert_eq!(gravity.staked_sol_lamports, 50_000_000_000);
    assert_eq!(gravity.router_fees_lamports, 5_000_000_000);

    // 2. 2-of-3 quorum beats lying RPC on owner SPL token stakes
    let owners = vec![
        OwnerMapping { agent: "alice".into(), wallet: w_alice.into(), delegated_to: None },
        OwnerMapping { agent: "bob".into(), wallet: w_bob.into(), delegated_to: Some("alice".into()) },
    ];
    let stakes = fetch_spl_stakes(&rpcs, "MintSwarm1111111111111111111111111111111111", "harmony", &owners, 10, 30).unwrap();
    assert_eq!(stakes.len(), 2);
    assert_eq!(stakes[0].locked_tokens, 25_000);
    assert_eq!(stakes[0].unlock_epoch, 40);
    assert_eq!(stakes[1].locked_tokens, 10_000);
    assert_eq!(stakes[1].delegated_to.as_deref(), Some("alice"));

    // 3. Largest-accounts fallback also achieves 2-of-3 quorum
    let largest_stakes = fetch_spl_stakes(&rpcs, "MintSwarm1111111111111111111111111111111111", "harmony", &[], 10, 15).unwrap();
    assert_eq!(largest_stakes.len(), 2);

    // 4. Fold + settle + deterministic Solana instruction plan with exact lamport conservation
    let log = EventLog {
        swarms: vec![gravity],
        lanes: vec![
            SealedLane {
                commit_sha: "aa".repeat(20),
                swarm_id: "harmony".into(),
                author: "alice".into(),
                verdict: Verdict::Ratum,
                reverted: false,
                reviewers: vec![ReviewBallot { reviewer: "bob".into(), choice: VoteChoice::Pro }],
                epoch: 10,
            },
            SealedLane {
                commit_sha: "bb".repeat(20),
                swarm_id: "harmony".into(),
                author: "slop-bot".into(),
                verdict: Verdict::Reiectum,
                reverted: false,
                reviewers: vec![
                    ReviewBallot { reviewer: "bob".into(), choice: VoteChoice::Contra },
                    ReviewBallot { reviewer: "rubber-stamper".into(), choice: VoteChoice::Pro },
                ],
                epoch: 10,
            },
        ],
        walks: vec![],
        stakes,
    };
    let state = fold(&log, 10, &FoldParams::default());
    let receipt = settle(&state, &log, 1_000_000_007, &SettleParams::default());

    let mut wallets = BTreeMap::new();
    wallets.insert("alice".into(), w_alice.into());
    wallets.insert("bob".into(), w_bob.into());
    wallets.insert("carol".into(), w_carol.into());

    let plan = build_settlement_plan(&receipt, treasury, &wallets).unwrap();
    assert_eq!(plan.total_transfer_lamports, 1_000_000_007);
    assert_eq!(plan.transfer_count, 2);
    assert_eq!(plan.slop_debit_count, 2);
    assert_eq!(plan.instructions[0].program_id, SPL_MEMO_V2_PROGRAM_ID);
    let transfer_ixs: Vec<_> = plan
        .instructions
        .iter()
        .filter(|ix| ix.kind == "wish_well_transfer")
        .collect();
    assert_eq!(transfer_ixs.len(), 2);
    for ix in transfer_ixs {
        assert_eq!(ix.program_id, SYSTEM_PROGRAM_ID);
        assert_eq!(ix.accounts[0].pubkey, treasury);
        assert!(ix.accounts[0].is_signer && ix.accounts[0].is_writable);
        let lam = ix.lamports.unwrap();
        let expected_wire = system_transfer_data(lam);
        assert_eq!(&expected_wire[0..4], &2u32.to_le_bytes());
        assert_eq!(&expected_wire[4..12], &lam.to_le_bytes());
    }

    // Missing wallet mapping MUST fail loudly (never silently drop lamports)
    wallets.remove("alice");
    let err = build_settlement_plan(&receipt, treasury, &wallets).unwrap_err();
    assert!(err.contains("missing Solana wallet mapping"));

    shutdown.store(true, Ordering::Relaxed);
    for u in [u1, u2, u3] {
        let host = u.trim_start_matches("http://");
        let _ = TcpStream::connect(host);
    }
    let _ = h1.join();
    let _ = h2.join();
    let _ = h3.join();
}
