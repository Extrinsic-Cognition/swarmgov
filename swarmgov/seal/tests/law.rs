// A RELEASE IS A VOTE: the law of the seal, on fixtures and on the vector pull.py is held to (tests/vector.json: the practice chain's own
// transactions of one sealed release, read back at `finalized`).
use swarmgov_seal::*;
use serde_json::{json, Value};

const PROGRAM: &str = "AJdsmjxQjHnBxDEdRxwEk2UMRW7bgNmvEMUwMziRTyab";

fn vector() -> Value {
    serde_json::from_str(include_str!("vector.json")).unwrap()
}
fn road(v: &Value) -> Road {
    Road::parse(&v["road"]).unwrap()
}

#[test]
fn the_name_is_the_clients_hash_of_the_release() {
    let v = vector();
    for n in v["names"].as_array().unwrap() {
        let c = commit_bytes(n["commit"].as_str().unwrap()).unwrap();
        assert_eq!(hex(&proposal_of(&c, n["polis"].as_u64().unwrap(), n["nonce"].as_u64().unwrap())), n["proposal"].as_str().unwrap());
    }
    assert!(commit_bytes("ABCDEF0123456789abcdef0123456789abcdef01").is_err(), "upper case is no commit git names");
    assert!(commit_bytes("abc").is_err());
    let c = commit_bytes(&"ab".repeat(20)).unwrap();
    assert_eq!(payload_of(&c)[..2], [1, 0x52]);
    assert_eq!(&manifest_of(&c)[..20], &c[..]);
    assert_eq!(manifest_of(&c)[20..], [0u8; 12]);
    assert_ne!(proposal_of(&c, 0, 0), proposal_of(&c, 0, 1));
    assert_ne!(proposal_of(&c, 0, 0), proposal_of(&c, 1, 0), "another polis's release is another proposal");
}

#[test]
fn a_receipt_counts_only_in_the_programs_own_frame() {
    use base64::Engine as _;
    let h = [7u8; 32];
    let mut r = swarmgov_treasury::RECEIPT_DOMAIN.to_vec();
    r.push(swarmgov_treasury::RCPT_SEAL);
    r.extend_from_slice(&0u64.to_le_bytes());
    r.extend_from_slice(&h);
    r.extend_from_slice(&[0u8; 72]);
    r.push(1);
    let b = base64::engine::general_purpose::STANDARD.encode(&r);
    let at = |frame: &str| vec![format!("Program {frame} invoke [1]"), format!("Program data: {b}"), format!("Program {frame} success")];
    assert_eq!(seal_outcome(&at(PROGRAM), PROGRAM, &h, 0), Some(1));
    assert_eq!(seal_outcome(&at("Other1111111111111111111111111111111111111"), PROGRAM, &h, 0), None, "another program's data line is not the program's word");
    let nested = vec![format!("Program {PROGRAM} invoke [1]"), "Program Other111 invoke [2]".into(), format!("Program data: {b}"), "Program Other111 success".into(), format!("Program {PROGRAM} success")];
    assert_eq!(seal_outcome(&nested, PROGRAM, &h, 0), None, "a program the seal calls speaks in its own frame");
    assert_eq!(seal_outcome(&[format!("Program log: Program data: {b}")], PROGRAM, &h, 0), None, "sol_log cannot write a data line");
    assert_eq!(seal_outcome(&at(PROGRAM), PROGRAM, &h, 1), None, "another polis's seal");
    assert_eq!(seal_outcome(&at(PROGRAM), PROGRAM, &[8u8; 32], 0), None, "another proposal's seal");
}

#[test]
fn the_accounts_word_names_why_not() {
    let r = Road { rpc: "http://127.0.0.1:1".into(), rpcs: vec![], program: PROGRAM.into(), polis: 0 };
    let c = "ab".repeat(20);
    let w = accounts_word(&c, &r, &vec![(None, None); 8]).unwrap();
    assert_eq!(w, Word::Not(format!("no proposal of polis 0 names {} (nonces 0 to 7)", &c[..12])));
    let mut squat = vec![(None, None); 8];
    squat[0] = (Some(vec![0u8; 40]), None);
    assert!(matches!(accounts_word(&c, &r, &squat).unwrap(), Word::Not(w) if w.contains("holds no proposal")));
}

#[test]
fn the_practice_chains_seal_verifies_and_nothing_else_does() {
    let v = vector();
    let r = road(&v);
    for case in v["seals"].as_array().unwrap() {
        let seal = Seal::parse(&case["seal"]).unwrap();
        let got = verify(&seal, case["commit"].as_str().unwrap(), &r, &case["seal_tx"], &case["propose_tx"]);
        match case["refused"].as_str() {
            None => assert_eq!(got, Ok(()), "{}", case["what"]),
            Some(why) => assert!(matches!(&got, Err(e) if e.contains(why)), "{}: {got:?}", case["what"]),
        }
    }
}

/// polis, and nobody who may propose; a road that names proposers, even none, is refused with words that say why.
#[test]
fn the_road_names_no_proposer() {
    let ok = json!({ "rpc": "http://127.0.0.1:1", "program": PROGRAM, "polis": 3 });
    assert_eq!(Road::parse(&ok).unwrap().polis, 3);
    for named in [json!(["k"]), json!([])] {
        assert_eq!(Road::parse(&json!({ "rpc": "x", "program": PROGRAM, "polis": 0, "proposers": named })).unwrap_err(), PROPOSERS_NAMED);
    }
    assert!(PROPOSERS_NAMED.contains("any member of the polis proposes and the swarm decides"));
    assert!(Road::parse(&json!({ "rpc": "x", "program": "Other", "polis": 0 })).unwrap_err().contains("is no address"));
}

/// THE LAUNCH NAMES THE SEAL'S ROAD: the launch's SwarmGov is the sitting's own id, so the road the press writes names it, and the reader
/// derives a proposal's and a session's addresses under it by the program's own seeds; under the practice chain's program they are the
/// client's own.
#[test]
fn the_road_names_its_program_and_its_addresses_are_that_programs() {
    let h = [7u8; 32];
    let practice: solana_pubkey::Pubkey = PROGRAM.parse().unwrap();
    assert_eq!((proposal_at(&practice, &h), session_at(&practice, &h, 0)), (swarmgov_client::proposal_pda(&h), swarmgov_client::session_pda(&h, 0)), "under the client's own program: the client's addresses");
    // a road as the launch press writes it, of a sitting's own SwarmGov: its three fields, read
    let sitting = solana_pubkey::Pubkey::new_from_array([3; 32]);
    let road = Road::parse(&json!({ "rpc": "http://127.0.0.1:23410", "program": sitting.to_string(), "polis": 0 })).unwrap();
    assert_eq!(road.id().unwrap(), sitting);
    assert_eq!(proposal_at(&sitting, &h), solana_pubkey::Pubkey::find_program_address(&[b"proposal", &h], &sitting).0);
    assert_ne!(proposal_at(&sitting, &h), swarmgov_client::proposal_pda(&h), "another program's proposal is at another address");
    assert_ne!(session_at(&sitting, &h, 0), session_at(&sitting, &h, 1), "each unit's session its own");
}

#[test]
fn multi_rpc_road_parsing_and_quorum_law() {
    let r3 = Road::parse(&json!({
        "rpcs": ["https://a.example", "https://b.example", "https://c.example"],
        "program": PROGRAM,
        "polis": 1
    }))
    .unwrap();
    assert_eq!(r3.endpoints(), vec!["https://a.example", "https://b.example", "https://c.example"]);
    assert_eq!(r3.rpc, "https://a.example");
    assert_eq!(r3.quorum(), 2);

    assert!(Road::parse(&json!({ "rpcs": [], "program": PROGRAM, "polis": 1 })).unwrap_err().contains("empty"));
    assert!(Road::parse(&json!({ "rpcs": ["https://a.example", "https://a.example"], "program": PROGRAM, "polis": 1 })).unwrap_err().contains("twice"));

    let v = vector();
    let s1 = Seal::parse(&v["seals"][0]["seal"]).unwrap();
    let mut s_diff_slot = s1.clone();
    s_diff_slot.slot += 1;

    assert_eq!(quorum_seal(&[Ok(Ok(s1.clone())), Ok(Ok(s1.clone())), Err("timeout".into())], 2), Ok(Ok(s1.clone())));
    assert_eq!(quorum_seal(&[Ok(Ok(s1.clone())), Ok(Ok(s1.clone())), Ok(Err("not sealed".into()))], 2), Ok(Ok(s1.clone())));
    assert!(matches!(quorum_seal(&[Ok(Ok(s1.clone())), Ok(Ok(s_diff_slot)), Ok(Err("nope".into()))], 2), Ok(Err(w)) if w.contains("agreed on one seal")));
    assert!(matches!(quorum_seal(&[Ok(Ok(s1)), Err("down1".into()), Err("down2".into())], 2), Err(e) if e.contains("quorum not reached")));
}

fn spawn_mock_rpc(handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static) -> String {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let handler = std::sync::Arc::new(handler);
        for stream in listener.incoming().flatten() {
            let h = handler.clone();
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            for l in hdr.lines() {
                                if let Some((k, v)) = l.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                            header_end = Some(pos + 4);
                        }
                    }
                    if let Some(end) = header_end {
                        if buf.len() >= end + content_len {
                            let req: Value = serde_json::from_slice(&buf[end..end + content_len]).unwrap_or_default();
                            let method = req["method"].as_str().unwrap_or("");
                            let result = h(method, &req["params"]);
                            let resp = json!({ "jsonrpc": "2.0", "id": 1, "result": result }).to_string();
                            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", resp.len(), resp);
                            return;
                        }
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

#[test]
fn closed_proposal_tx_fallback_and_multi_rpc_quorum_over_real_http() {
    let v = vector();
    let good = &v["seals"][0];
    let commit = good["commit"].as_str().unwrap().to_string();
    let seal = Seal::parse(&good["seal"]).unwrap();
    let seal_tx = good["seal_tx"].clone();
    let propose_tx = good["propose_tx"].clone();
    let prop_pda = proposal_at(&seal.program.parse().unwrap(), &seal.proposal).to_string();

    let make_honest = || {
        let (seal_c, st, pt, pda) = (seal.clone(), seal_tx.clone(), propose_tx.clone(), prop_pda.clone());
        spawn_mock_rpc(move |method, params| match method {
            // Simulate a closed/reclaimed proposal account (all null after MAX_WINDOW_SLOTS) so fallback MUST trigger
            "getMultipleAccounts" => {
                let n = params[0].as_array().map(|a| a.len()).unwrap_or(0);
                json!({ "value": vec![Value::Null; n] })
            }
            "getSignaturesForAddress" => {
                if params[0].as_str() == Some(pda.as_str()) {
                    json!([
                        { "signature": seal_c.signature, "slot": seal_c.slot, "err": Value::Null },
                        { "signature": seal_c.proposed, "slot": seal_c.slot.saturating_sub(5), "err": Value::Null }
                    ])
                } else {
                    json!([])
                }
            }
            "getTransaction" => {
                let sig = params[0].as_str().unwrap_or("");
                if sig == seal_c.signature {
                    st.clone()
                } else if sig == seal_c.proposed {
                    pt.clone()
                } else {
                    Value::Null
                }
            }
            _ => Value::Null,
        })
    };
    let make_liar = || {
        spawn_mock_rpc(move |method, params| match method {
            "getMultipleAccounts" => {
                let n = params[0].as_array().map(|a| a.len()).unwrap_or(0);
                json!({ "value": vec![Value::Null; n] })
            }
            "getSignaturesForAddress" => json!([]),
            _ => Value::Null,
        })
    };

    let h1 = make_honest();
    let h2 = make_honest();
    let l1 = make_liar();
    let l2 = make_liar();

    let dir = std::env::temp_dir().join(format!("swarmgov-seal-quorum-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_swarmgov-seal");

    // 1) 2 honest (with closed proposal account -> tx fallback!) + 1 liar => SEALED (exit 0)
    let road_ok = dir.join("road-ok.json");
    std::fs::write(&road_ok, json!({ "rpcs": [&h1, &h2, &l1], "program": seal.program, "polis": seal.polis }).to_string()).unwrap();
    let out = std::process::Command::new(bin).args(["read", &commit, "--road", road_ok.to_str().unwrap(), "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr: {} stdout: {}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let j: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(j["sealed"], json!(true));
    assert_eq!(j["seal"]["signature"], json!(seal.signature));

    // 2) verify with 2 honest + 1 liar => SEALED (exit 0)
    let seal_file = dir.join("seal.json");
    std::fs::write(&seal_file, seal.to_json().to_string()).unwrap();
    let out_v = std::process::Command::new(bin)
        .args(["verify", &commit, "--road", road_ok.to_str().unwrap(), "--seal", seal_file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(out_v.status.code(), Some(0), "verify failed: {}", String::from_utf8_lossy(&out_v.stderr));

    // 3) 1 honest + 2 liars => NOT SEALED (exit 1, fail closed)
    let road_bad = dir.join("road-bad.json");
    std::fs::write(&road_bad, json!({ "rpcs": [&h1, &l1, &l2], "program": seal.program, "polis": seal.polis }).to_string()).unwrap();
    let out_b = std::process::Command::new(bin).args(["read", &commit, "--road", road_bad.to_str().unwrap(), "--json"]).output().unwrap();
    assert_eq!(out_b.status.code(), Some(1), "expected NOT SEALED (exit 1), got {:?}: {}", out_b.status.code(), String::from_utf8_lossy(&out_b.stdout));

    // 4) 1 honest + 2 unreachable => NOT READ (exit 2)
    let road_down = dir.join("road-down.json");
    std::fs::write(&road_down, json!({ "rpcs": [&h1, "http://127.0.0.1:1", "http://127.0.0.1:2"], "program": seal.program, "polis": seal.polis }).to_string()).unwrap();
    let out_d = std::process::Command::new(bin).args(["read", &commit, "--road", road_down.to_str().unwrap(), "--json"]).output().unwrap();
    assert_eq!(out_d.status.code(), Some(2), "expected NOT READ (exit 2), got {:?}: {}", out_d.status.code(), String::from_utf8_lossy(&out_d.stdout));

    let _ = std::fs::remove_dir_all(&dir);
}
