//! swarmgov-seal · A RELEASE IS A VOTE: the one reader of the seal (the law: src/lib.rs).
//!
//!   swarmgov-seal read <commit> --road R [--json]               is <commit> sealed RATUM by the house's polis? one getMultipleAccounts for every nonce's
//!                                                              proposal and session, then the proposal's signatures and its two transactions
//!   swarmgov-seal verify <commit> --road R --seal S [--json]    the device's check of a seal a manifest carries: the name, then its two transactions
//!   swarmgov-seal newest <commits> --road R [--json]            THE SWARM SHIPS THE UPDATE: of the commits in the file <commits> (one a line, newest
//!                                                              first), the newest the polis sealed RATUM: six commits' accounts a call, from the
//!                                                              newest down, and the first that passed read whole as `read` reads it
//!   swarmgov-seal follow --road R --repo D [--production P] [--main M] [--json] -- <command> {commit} ...
//!                                                              THE FOLLOWER: of main's first parents since production (git in D; P
//!                                                              refs/heads/green, M main by default), the newest the polis sealed; when
//!                                                              production does not hold it, the command runs once with {commit} replaced,
//!                                                              its exit the verb's. No road: one line, nothing runs, 0. Nothing new: its
//!                                                              JSON line only, 0. The seal not read: nothing runs, the reason said, 2
//!
//! R is the road (JSON: rpc, program, polis), the install's; it names no proposer (any member proposes, the swarm decides); S a seal as `read` prints it. The chain is read at `finalized`: a seal that
//! could still be rolled back is no seal yet. Exit 0 sealed, 1 not sealed (said once, why), 2 not read. The last line of stdout is the JSON.

use swarmgov_seal::{accounts_word, commit_bytes, fill, follow_plan, proposal_at, proposal_of, quorum_seal, release_lineage_at, session_at, verify, Follow, ReleaseLineageHead, Road, Seal, Word, FOLLOW_NEWEST, NONCES};
use serde_json::{json, Value};
use std::io::Write as _;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

struct Rpc {
    url: String,
    calls: std::cell::Cell<u32>,
}
impl Rpc {
    /// The node: https anywhere, or http to this machine only (the practice chain).
    fn new(url: &str) -> Result<Self, String> {
        let local = ["http://127.0.0.1:", "http://[::1]:", "http://localhost:"].iter().any(|p| url.starts_with(p));
        if !(url.starts_with("https://") || local) || url.bytes().any(|b| b <= b' ' || b >= 0x7f || b == b'@' || b == b'\\') {
            return Err(format!("{url:?}: a node is reached by https://, or by http:// on this machine"));
        }
        Ok(Self { url: url.into(), calls: Default::default() })
    }
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.calls.set(self.calls.get() + 1);
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let mut child = Command::new("/usr/bin/curl")
            .args(["-sS", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", "--max-time", "30", "--connect-timeout", "10"])
            .args(["--proto", "=http,https", "--max-redirs", "0", "--fail-with-body", &self.url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("curl: {e}"))?;
        child.stdin.take().ok_or("curl's stdin")?.write_all(body.as_bytes()).map_err(|e| format!("curl: {e}"))?;
        let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
        if !out.status.success() {
            return Err(format!("{method}: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("{method}: the node's answer is not JSON ({e})"))?;
        if let Some(e) = v.get("error") {
            return Err(format!("{method}: {e}"));
        }
        Ok(v["result"].clone())
    }
    fn tx(&self, sig: &str) -> Result<Value, String> {
        self.call("getTransaction", json!([sig, { "encoding": "json", "commitment": "finalized", "maxSupportedTransactionVersion": 0 }]))
    }
}

fn opt(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned()
}
fn file_json(path: &str) -> Result<Value, String> {
    serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?).map_err(|e| format!("{path}: {e}"))
}

type Pairs = Vec<(Option<Vec<u8>>, Option<Vec<u8>>)>;
/// Each commit's eight nonces' proposal and session, in one getMultipleAccounts (six commits at most: 96 accounts of the call's 100), under
/// the program the road names (the launch's SwarmGov is the sitting's own id).
fn accounts(commits: &[String], road: &Road, rpc: &Rpc) -> Result<Vec<Pairs>, String> {
    let program = road.id()?;
    let mut keys = Vec::new();
    for commit in commits {
        let c = commit_bytes(commit)?;
        for n in 0..NONCES {
            let h = proposal_of(&c, road.polis, n);
            keys.extend([proposal_at(&program, &h).to_string(), session_at(&program, &h, road.polis).to_string()]);
        }
    }
    let v = rpc.call("getMultipleAccounts", json!([keys, { "encoding": "base64", "commitment": "finalized" }]))?;
    let data = |a: &Value| -> Option<Vec<u8>> {
        use base64::Engine as _;
        (a["owner"].as_str() == Some(road.program.as_str())).then(|| a["data"][0].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())).flatten()
    };
    let arr = v["value"].as_array().filter(|a| a.len() == keys.len()).ok_or("getMultipleAccounts: no value of every account asked")?;
    Ok(arr.chunks(2 * NONCES as usize).map(|c| c.chunks(2).map(|p| (data(&p[0]), data(&p[1]))).collect()).collect())
}

/// Resolve a finalized seal for a single `(commit, nonce, proposal)` purely from the proposal PDA's finalized transaction history.
/// Used both after accounts_word says PASSED and as the closed-account fallback once a proposal account has been reclaimed after expiry.
fn verify_nonce_from_txs(commit: &str, road: &Road, rpc: &Rpc, nonce: u64, proposal: [u8; 32], known_proposer: Option<String>) -> Result<Result<Seal, String>, String> {
    let program = road.id()?;
    let sigs = rpc.call("getSignaturesForAddress", json!([proposal_at(&program, &proposal).to_string(), { "limit": 100, "commitment": "finalized" }]))?;
    let landed: Vec<(String, u64)> = sigs
        .as_array()
        .ok_or("getSignaturesForAddress: no list")?
        .iter()
        .filter(|s| s["err"].is_null())
        .filter_map(|s| Some((s["signature"].as_str()?.to_string(), s["slot"].as_u64()?)))
        .collect();
    if landed.is_empty() {
        return Ok(Err(format!("nonce {nonce}: no finalized transactions on proposal address")));
    }
    let mut cache = std::collections::HashMap::new();
    let mut tx = |sig: &str| -> Result<Value, String> {
        if let Some(t) = cache.get(sig) {
            return Ok(Value::clone(t));
        }
        let t = rpc.tx(sig)?;
        cache.insert(sig.to_string(), t.clone());
        Ok(t)
    };
    let logs = |t: &Value| -> Vec<String> { t["meta"]["logMessages"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(String::from)).collect()).unwrap_or_default() };
    let mut sealed = None;
    for (s, slot) in &landed {
        // newest first: the seal is the last thing a release proposal's address sees (its execute is refused, and fails)
        let t = tx(s)?;
        if swarmgov_seal::seal_outcome(&logs(&t), &road.program, &proposal, road.polis) == Some(swarmgov_treasury::STATE_PASSED) {
            sealed = Some((s.clone(), *slot, t));
            break;
        }
    }
    let mut proposed = None;
    for (s, _) in landed.iter().rev() {
        // oldest first: the proposal is the first thing its address saw
        let t = tx(s)?;
        if let Some(p) = swarmgov_seal::proposer_in(&t, &road.program, &proposal) {
            proposed = Some((s.clone(), p, t));
            break;
        }
    }
    let (Some((signature, slot, st)), Some((proposed, tx_proposer, pt))) = (sealed, proposed) else {
        return Ok(Err(format!("nonce {nonce}: the seal's or the proposal's transaction is not among the address's last 100")));
    };
    let proposer = known_proposer.unwrap_or(tx_proposer);
    let seal = Seal { commit: commit.into(), program: road.program.clone(), polis: road.polis, nonce, proposal, proposer, slot, signature, proposed };
    Ok(verify(&seal, commit, road, &st, &pt).map(|()| seal))
}

/// read: the accounts first (one call for every nonce), then, for the nonce that passed, the proposal's own signatures and its two transactions.
/// Closed-proposal fallback: if no open PASSED account stands (e.g. proposal account closed after MAX_WINDOW_SLOTS), scan finalized txs of nonces 0..NONCES.
fn read_one(commit: &str, road: &Road, rpc: &Rpc) -> Result<Result<Seal, String>, String> {
    let c = commit_bytes(commit)?;
    let pairs = accounts(&[commit.to_string()], road, rpc)?.remove(0);
    match accounts_word(commit, road, &pairs)? {
        Word::Passed { nonce, proposal, proposer } => verify_nonce_from_txs(commit, road, rpc, nonce, proposal, Some(proposer)),
        Word::Not(why) => {
            for n in 0..NONCES {
                let proposal = proposal_of(&c, road.polis, n);
                if let Ok(seal) = verify_nonce_from_txs(commit, road, rpc, n, proposal, None)? {
                    return Ok(Ok(seal));
                }
            }
            Ok(Err(why))
        }
    }
}

/// newest: the commits from the newest, six a call, and the first whose accounts say PASSED (or closed-tx fallback if all open accounts empty) read whole.
fn newest_one(commits: &[String], road: &Road, rpc: &Rpc) -> Result<Result<Seal, String>, String> {
    let mut notes = Vec::new();
    for six in commits.chunks(6) {
        for (commit, pairs) in six.iter().zip(accounts(six, road, rpc)?) {
            if let Word::Passed { .. } = accounts_word(commit, road, &pairs)? {
                match read_one(commit, road, rpc)? {
                    Ok(seal) => return Ok(Ok(seal)),
                    Err(why) => notes.push(format!("{}: {why}", &commit[..12.min(commit.len())])),
                }
            }
        }
    }
    Ok(Err(format!("none of the {} commit{} read is sealed RATUM by polis {}{}", commits.len(), if commits.len() == 1 { "" } else { "s" }, road.polis, if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) })))
}

fn read(commit: &str, road: &Road, rpcs: &[Rpc]) -> Result<Result<Seal, String>, String> {
    let outcomes: Vec<_> = rpcs.iter().map(|rpc| read_one(commit, road, rpc)).collect();
    quorum_seal(&outcomes, road.quorum())
}

fn newest(commits: &[String], road: &Road, rpcs: &[Rpc]) -> Result<Result<Seal, String>, String> {
    if rpcs.len() == 1 {
        return newest_one(commits, road, &rpcs[0]);
    }
    let outcomes: Vec<_> = rpcs.iter().map(|rpc| newest_one(commits, road, rpc)).collect();
    quorum_seal(&outcomes, road.quorum())
}

fn fetch_release_lineage(road: &Road, rpcs: &[Rpc]) -> Option<ReleaseLineageHead> {
    use base64::Engine as _;
    let program = road.id().ok()?;
    let pda = release_lineage_at(&program, road.polis).to_string();
    for rpc in rpcs {
        if let Ok(v) = rpc.call("getAccountInfo", json!([pda, { "encoding": "base64", "commitment": "finalized" }])) {
            let val = &v["value"];
            if val["owner"].as_str() == Some(road.program.as_str()) {
                if let Some(raw) = val["data"][0].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok()) {
                    if let Some(head) = ReleaseLineageHead::parse(&raw) {
                        if head.unit == road.polis {
                            return Some(head);
                        }
                    }
                }
            }
        }
    }
    None
}

fn verify_quorum(seal: &Seal, commit: &str, road: &Road, rpcs: &[Rpc]) -> Result<Result<Seal, String>, String> {
    let outcomes: Vec<_> = rpcs
        .iter()
        .map(|rpc| {
            let st = rpc.tx(&seal.signature)?;
            let pt = rpc.tx(&seal.proposed)?;
            Ok(verify(seal, commit, road, &st, &pt).map(|()| seal.clone()))
        })
        .collect();
    quorum_seal(&outcomes, road.quorum())
}

fn git(repo: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new("git").arg("-C").arg(repo).args(args).output().map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// follow: the swarm's newest seal among main's landings since production, and the command once on it (swarmgov_seal::follow_plan).
fn follow(args: &[String]) -> ExitCode {
    let (opts, command) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], args[i + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    let json_out = opts.iter().any(|a| a == "--json");
    let said = |f: &Follow, commit: Option<&str>, exit: u8| {
        let (followed, why) = match f {
            Follow::Ship(_) => (true, None),
            Follow::SayOnly(w) | Follow::Nothing(w) | Follow::NotRead(w) => (false, Some(w.as_str())),
        };
        let v = json!({ "followed": followed, "read": !matches!(f, Follow::NotRead(_)), "commit": commit, "why": why, "exit": exit });
        match f {
            Follow::SayOnly(w) if !json_out => println!("{w}"),
            Follow::SayOnly(w) | Follow::NotRead(w) => {
                eprintln!("{w}");
                println!("{v}");
            }
            _ => println!("{v}"),
        }
        ExitCode::from(exit)
    };
    if command.is_empty() {
        eprintln!("usage: swarmgov-seal follow --road R --repo D [--production P] [--main M] [--json] -- <command> {{commit}} ...");
        return ExitCode::from(2);
    }
    let road_path = opt(opts, "--road").filter(|p| !p.is_empty());
    let Some(road_path) = road_path else {
        return said(&follow_plan(false, &[], None, |_| false, |_| unreachable!()), None, 0);
    };
    let road = match file_json(&road_path).and_then(|v| Road::parse(&v)) {
        Ok(r) => r,
        Err(e) => return said(&Follow::NotRead(format!("NOT READ: the road: {e}")), None, 2),
    };
    let rpcs: Vec<Rpc> = match road.endpoints().into_iter().map(Rpc::new).collect() {
        Ok(r) => r,
        Err(e) => return said(&Follow::NotRead(format!("NOT READ: {e}")), None, 2),
    };
    let repo = opt(opts, "--repo").unwrap_or_else(|| ".".into());
    let production_ref = opt(opts, "--production").unwrap_or_else(|| "refs/heads/green".into());
    let main_ref = opt(opts, "--main").unwrap_or_else(|| "main".into());
    let main = match git(&repo, &["rev-parse", "--verify", "-q", &format!("{main_ref}^{{commit}}")]) {
        Ok(m) => m,
        Err(e) => return said(&Follow::NotRead(format!("NOT READ: main ({main_ref}) names no commit: {e}")), None, 2),
    };
    let production = git(&repo, &["rev-parse", "--verify", "-q", &format!("{production_ref}^{{commit}}")]).ok().filter(|p| !p.is_empty());
    let range = production.as_ref().map_or(main.clone(), |p| format!("{p}..{main}"));
    let commits: Vec<String> = match git(&repo, &["rev-list", "--first-parent", "-n", &FOLLOW_NEWEST.to_string(), &range]) {
        Ok(t) => t.split_whitespace().map(str::to_string).collect(),
        Err(e) => return said(&Follow::NotRead(format!("NOT READ: {e}")), None, 2),
    };
    let held = |c: &str| production.as_ref().is_some_and(|p| Command::new("git").arg("-C").arg(&repo).args(["merge-base", "--is-ancestor", c, p]).status().is_ok_and(|s| s.success()));
    let plan = follow_plan(true, &commits, production.as_deref(), held, |cs| match newest(cs, &road, &rpcs) {
        // the reader's own rule, as `newest` says it: a seal behind the polis's ReleaseLineage head was rolled back
        Ok(Ok(seal)) => match fetch_release_lineage(&road, &rpcs) {
            Some(h) if seal.proposal != h.last_ratum_hash && seal.slot < h.last_opened => Ok(Err(format!("rolled back behind on-chain ReleaseLineage head (seal slot {} < head opened {} at height {})", seal.slot, h.last_opened, h.height))),
            _ => Ok(Ok(seal.commit)),
        },
        Ok(Err(why)) => Ok(Err(why)),
        Err(e) => Err(format!("NOT READ: the seal: {e}")),
    });
    let Follow::Ship(commit) = &plan else {
        let exit = if matches!(plan, Follow::NotRead(_)) { 2 } else { 0 };
        return said(&plan, None, exit);
    };
    let words = fill(&command, commit);
    eprintln!("SEALED {}: the swarm's newest seal since production; {} runs once", &commit[..12.min(commit.len())], words[0]);
    let exit = match Command::new(&words[0]).args(&words[1..]).status() {
        Ok(s) => s.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)),
        Err(e) => {
            eprintln!("{}: {e}", words[0]);
            127
        }
    };
    said(&plan, Some(commit), exit)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("follow") {
        return follow(&args[1..]);
    }
    let (Some(step), Some(given)) = (args.first().cloned(), args.get(1).cloned()) else {
        eprintln!("usage: swarmgov-seal read <commit> --road R [--json] | verify <commit> --road R --seal S [--json] | newest <commits> --road R [--json] | follow --road R --repo D -- <command> {{commit}}");
        return ExitCode::from(2);
    };
    let t0 = Instant::now();
    // the commit said: the one given, or the newest the swarm sealed (newest)
    let require_lineage_head = args.iter().any(|a| a == "--require-lineage-head");
    let said = |sealed: Option<bool>, why: &str, seal: Option<&Seal>, lineage: Option<&ReleaseLineageHead>, rpcs: &[Rpc]| {
        let commit = seal.map(|s| s.commit.clone()).unwrap_or_else(|| if step == "newest" { "the newest".into() } else { given.clone() });
        let calls: u32 = rpcs.iter().map(|r| r.calls.get()).sum();
        let ms = t0.elapsed().as_millis() as u64;
        let line = match (sealed, seal) {
            (Some(true), Some(s)) => format!("SEALED {}: polis {}'s proposal {} (nonce {}), class SIGNAL, RATUM at slot {} ({}), proposed by {}; {calls} calls, {ms} ms", &commit[..12.min(commit.len())], s.polis, &swarmgov_seal::hex(&s.proposal)[..12], s.nonce, s.slot, &s.signature[..12.min(s.signature.len())], s.proposer),
            (Some(_), _) => format!("NOT SEALED {}: {why}; {calls} calls, {ms} ms", &commit[..12.min(commit.len())]),
            (None, _) => format!("NOT READ {}: {why}", &commit[..12.min(commit.len())]),
        };
        if args.iter().any(|a| a == "--json") {
            eprintln!("{line}");
            println!("{}", json!({ "sealed": sealed == Some(true), "read": sealed.is_some(), "commit": commit, "why": if sealed == Some(true) { Value::Null } else { json!(why) }, "seal": seal.map(Seal::to_json), "release_lineage": lineage.map(ReleaseLineageHead::to_json), "calls": calls, "ms": ms }));
        } else {
            println!("{line}");
        }
        ExitCode::from(match sealed { Some(true) => 0, Some(false) => 1, None => 2 })
    };
    let road = match opt(&args, "--road").ok_or("no --road".to_string()).and_then(|p| file_json(&p)).and_then(|v| Road::parse(&v)) {
        Ok(r) => r,
        Err(e) => return said(None, &format!("the road: {e}"), None, None, &[]),
    };
    let rpcs: Vec<Rpc> = match road.endpoints().into_iter().map(Rpc::new).collect() {
        Ok(r) => r,
        Err(e) => return said(None, &e, None, None, &[]),
    };
    let check_lineage = |seal: &Seal, lineage: &Option<ReleaseLineageHead>| -> Result<(), String> {
        if let Some(head) = lineage {
            let is_head = seal.proposal == head.last_ratum_hash;
            if require_lineage_head && !is_head {
                return Err(format!("not on-chain ReleaseLineage head (height {} commit {})", head.height, &head.last_commit[..12.min(head.last_commit.len())]));
            }
            if !is_head && seal.slot < head.last_opened {
                return Err(format!("rolled back behind on-chain ReleaseLineage head (seal slot {} < head opened {} at height {})", seal.slot, head.last_opened, head.height));
            }
        } else if require_lineage_head {
            return Err("no on-chain ReleaseLineage PDA found for polis".to_string());
        }
        Ok(())
    };
    match step.as_str() {
        "read" => match read(&given, &road, &rpcs) {
            Ok(Ok(seal)) => {
                let lin = fetch_release_lineage(&road, &rpcs);
                match check_lineage(&seal, &lin) {
                    Ok(()) => said(Some(true), "", Some(&seal), lin.as_ref(), &rpcs),
                    Err(why) => said(Some(false), &why, Some(&seal), lin.as_ref(), &rpcs),
                }
            }
            Ok(Err(why)) => said(Some(false), &why, None, None, &rpcs),
            Err(e) => said(None, &e, None, None, &rpcs),
        },
        "verify" => {
            let seal = match opt(&args, "--seal").ok_or("no --seal".to_string()).and_then(|p| file_json(&p)).and_then(|v| Seal::parse(&v)) {
                Ok(s) => s,
                Err(e) => return said(Some(false), &e, None, None, &rpcs),
            };
            match verify_quorum(&seal, &given, &road, &rpcs) {
                Ok(Ok(s)) => {
                    let lin = fetch_release_lineage(&road, &rpcs);
                    match check_lineage(&s, &lin) {
                        Ok(()) => said(Some(true), "", Some(&s), lin.as_ref(), &rpcs),
                        Err(why) => said(Some(false), &why, Some(&s), lin.as_ref(), &rpcs),
                    }
                }
                Ok(Err(why)) => said(Some(false), &why, None, None, &rpcs),
                Err(e) => said(None, &e, None, None, &rpcs),
            }
        }
        "newest" => match std::fs::read_to_string(&given).map_err(|e| format!("{given}: {e}")).and_then(|t| newest(&t.split_whitespace().map(str::to_string).collect::<Vec<_>>(), &road, &rpcs)) {
            Ok(Ok(seal)) => {
                let lin = fetch_release_lineage(&road, &rpcs);
                match check_lineage(&seal, &lin) {
                    Ok(()) => said(Some(true), "", Some(&seal), lin.as_ref(), &rpcs),
                    Err(why) => said(Some(false), &why, Some(&seal), lin.as_ref(), &rpcs),
                }
            }
            Ok(Err(why)) => said(Some(false), &why, None, None, &rpcs),
            Err(e) => said(None, &e, None, None, &rpcs),
        },
        _ => said(None, &format!("no step {step:?}: read, verify or newest"), None, None, &[]),
    }
}
