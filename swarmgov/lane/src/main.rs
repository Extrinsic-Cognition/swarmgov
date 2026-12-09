//! CLI for `swarmgov-lane`: clean ML-DSA-87 lane envelopes with `trace_sha256` binding,
//! hostile-ask prompt-injection firewall (`scan`, `brief`), ATProto two-party garden proofs
//! (`garden`), PQ Concilium ballot gossip (`sign-ballot`, `collect-ballots`), and Review Board.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use swarmclock_sign::{hex, unhex, Signer};
use swarmgov_lane::atproto::{
    sync_atproto_and_tangled, verify_two_party_garden, ConciliumAcceptance, LaneDelivery, WishSeed,
};
use swarmgov_lane::concilium::{
    judge_lane_with_chair, run_concilium_round, run_fenced_check, settle_concilium_quorum,
    ChairBackend,
};
use swarmgov_lane::envelope::{
    pack_bundle, pack_bundle_with_trace_file, verify_and_unpack, LaneEnvelope,
};
use swarmgov_lane::gossip::{collect_ballots_with_policy, BallotRecord, GossipPolicy};
use swarmgov_lane::review_board::{build_review_board, render_html};
use swarmgov_lane::scan::{build_safe_brief, scan_ask};
use swarmgov_rep::{fold, EventLog, FoldParams};

fn usage() -> &'static str {
    "usage:\n  swarmgov-lane keygen <seed.hex>\n  swarmgov-lane pack --repo <dir> --base <sha> --commit <sha> --receipt <file> --swarm <id> --branch <name> --store <dir> --key <seed.hex> [--trace <sha> | --trace-file <file>] --out <env.json>\n  swarmgov-lane unpack --envelope <env.json> --store <dir> --repo <dir>\n  swarmgov-lane sign-ballot --release <id> --commit <sha> --voter <id> --choice PRO|CONTRA|ABSTAIN --key <seed.hex> [--reason <txt>] [--proof <sha>] [--screen <sha>] [--value-clause <txt>] [--precedent <id>] --out <ballot.json>\n  swarmgov-lane collect-ballots --dir <gossip_dir> [--dir <gossip_dir2>...] [--verify-pq] [--keyring <keys.json>] [--out <ballots.json>]\n  swarmgov-lane board --events <events.json> --epoch <N> [--envelopes <dir>] [--ballots <dir>] [--verify-pq] [--keyring <keys.json>] [--format json|html] [--out <file>]\n  swarmgov-lane scan --file <ask.md> [--strict]\n  swarmgov-lane brief --seed <seed.json> [--salt <str>] [--out <brief.md>]\n  swarmgov-lane garden --deliveries <dir> --acceptances <dir> [--out <garden.json>]\n  swarmgov-lane concilium check --dir <scratch> --cmd <prog> [--arg <a1> ...] [--timeout <sec>]\n  swarmgov-lane concilium run --events <events.json> --epoch <N> [--envelopes <dir>] [--ballots <dir>] [--verify-pq] [--keyring <keys.json>] [--quorum <N>] [--public-safe] [--out-dir <dir>]\n  swarmgov-lane concilium sync --pds <url> --did <did> [--repo <tangled_or_git_url>] --out-dir <dir>\n  swarmgov-lane concilium judge --release <id> --commit <sha> --voter <id> --diff <file> --values <file> --key <seed.hex> (--chair-url <url> --model <name> [--api-key <k>] | --chair-cmd <prog> [--arg <a>...]) [--screen <png>] [--proof <sha>] --out <ballot.json>\n  swarmgov-lane concilium settle --events <events.json> --epoch <N> --envelopes <dir> --ballots <dir> [--verify-pq] [--keyring <keys.json>] [--quorum <N>] [--pool-lamports <u64>] [--builder-bps <u64>] [--polis-unit <u64>] [--rpc <url>] [--out <settlement.json>]"
}

fn opt_str<'a>(args: &'a [String], flag: &str) -> Result<Option<&'a str>, String> {
    let Some(i) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    args.get(i + 1)
        .map(|s| Some(s.as_str()))
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn req_str<'a>(args: &'a [String], flag: &str) -> Result<&'a str, String> {
    opt_str(args, flag)?.ok_or_else(|| format!("{flag} is required"))
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn all_opts<'a>(args: &'a [String], flag: &str) -> Result<Vec<&'a str>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            let v = args
                .get(i + 1)
                .ok_or_else(|| format!("{flag} requires a value"))?;
            out.push(v.as_str());
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn load_signer(path: &Path) -> Result<Signer, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read key {}: {e}", path.display()))?;
    let bytes = unhex(raw.trim()).ok_or_else(|| format!("key {} is not valid hex", path.display()))?;
    if bytes.len() != 32 {
        return Err(format!("key {} must be 32-byte seed hex", path.display()));
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&bytes);
    Signer::from_seed(&seed).map_err(|e| format!("load ML-DSA-87 key: {e}"))
}

fn load_keyring(path: Option<&str>) -> Result<Option<BTreeMap<String, String>>, String> {
    let Some(p) = path else {
        return Ok(None);
    };
    let raw = fs::read_to_string(p).map_err(|e| format!("read keyring {p}: {e}"))?;
    let map: BTreeMap<String, String> =
        serde_json::from_str(&raw).map_err(|e| format!("parse keyring {p}: {e}"))?;
    Ok(Some(map))
}

fn load_json_dir<T: serde::de::DeserializeOwned>(dir: &str) -> Result<Vec<T>, String> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("read {dir}: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let raw = fs::read_to_string(&f).map_err(|e| format!("read {}: {e}", f.display()))?;
        let rec: T =
            serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", f.display()))?;
        out.push(rec);
    }
    Ok(out)
}

fn run(args: &[String]) -> Result<String, String> {
    let cmd = args.get(1).map(String::as_str).ok_or_else(|| usage().to_string())?;
    match cmd {
        "keygen" => {
            let out_path = args.get(2).ok_or_else(|| "seed path required".to_string())?;
            let mut seed = [0u8; 32];
            let mut f = fs::File::open("/dev/urandom").map_err(|e| format!("urandom: {e}"))?;
            std::io::Read::read_exact(&mut f, &mut seed).map_err(|e| format!("read urandom: {e}"))?;
            let signer = Signer::from_seed(&seed).map_err(|e| format!("from_seed: {e}"))?;
            fs::write(out_path, format!("{}\n", hex(&seed)))
                .map_err(|e| format!("write {out_path}: {e}"))?;
            Ok(serde_json::json!({
                "algorithm": swarmclock_sign::THE_NAME,
                "key_id": hex(&signer.key_name()),
                "seed_path": out_path
            })
            .to_string())
        }
        "pack" => {
            let repo = Path::new(req_str(args, "--repo")?);
            let base = req_str(args, "--base")?;
            let commit = req_str(args, "--commit")?;
            let receipt = Path::new(req_str(args, "--receipt")?);
            let swarm = req_str(args, "--swarm")?;
            let branch = req_str(args, "--branch")?;
            let store = Path::new(req_str(args, "--store")?);
            let key = Path::new(req_str(args, "--key")?);
            let out_path = req_str(args, "--out")?;
            let signer = load_signer(key)?;
            let env = if let Some(tf) = opt_str(args, "--trace-file")? {
                pack_bundle_with_trace_file(
                    repo,
                    base,
                    commit,
                    receipt,
                    Path::new(tf),
                    swarm,
                    branch,
                    store,
                    &signer,
                )?
            } else {
                let trace = opt_str(args, "--trace")?.map(str::to_string);
                pack_bundle(repo, base, commit, receipt, trace, swarm, branch, store, &signer)?
            };
            let text = serde_json::to_string_pretty(&env).map_err(|e| format!("serialize: {e}"))?;
            fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
            Ok(text)
        }
        "unpack" => {
            let env_path = req_str(args, "--envelope")?;
            let store = Path::new(req_str(args, "--store")?);
            let repo = Path::new(req_str(args, "--repo")?);
            let raw = fs::read_to_string(env_path).map_err(|e| format!("read {env_path}: {e}"))?;
            let env: LaneEnvelope =
                serde_json::from_str(&raw).map_err(|e| format!("parse {env_path}: {e}"))?;
            let unpacked = verify_and_unpack(&env, store, repo)?;
            serde_json::to_string_pretty(&unpacked).map_err(|e| format!("serialize: {e}"))
        }
        "sign-ballot" => {
            let release = req_str(args, "--release")?.to_string();
            let commit = req_str(args, "--commit")?.to_string();
            let voter = req_str(args, "--voter")?.to_string();
            let choice = req_str(args, "--choice")?.to_string();
            let key = Path::new(req_str(args, "--key")?);
            let reason = opt_str(args, "--reason")?.unwrap_or("").to_string();
            let proof_sha256 = opt_str(args, "--proof")?.map(str::to_string);
            let screen_sha256 = opt_str(args, "--screen")?.map(str::to_string);
            let value_clause = opt_str(args, "--value-clause")?.map(str::to_string);
            let precedent_id = opt_str(args, "--precedent")?.map(str::to_string);
            let out_path = req_str(args, "--out")?;
            let signer = load_signer(key)?;
            let mut ballot = BallotRecord {
                release,
                commit,
                voter,
                choice,
                reason,
                proof_sha256,
                screen_sha256,
                value_clause,
                precedent_id,
                voter_key_id: None,
                voter_pubkey_hex: None,
                signature: None,
            };
            ballot.sign_pq(&signer)?;
            let text = serde_json::to_string_pretty(&ballot).map_err(|e| format!("serialize: {e}"))?;
            fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
            Ok(text)
        }
        "collect-ballots" => {
            let dirs_s = all_opts(args, "--dir")?;
            if dirs_s.is_empty() {
                return Err("at least one --dir is required".to_string());
            }
            let policy = GossipPolicy {
                require_pq_signature: has_flag(args, "--verify-pq"),
                keyring: load_keyring(opt_str(args, "--keyring")?)?,
            };
            let dirs: Vec<&Path> = dirs_s.iter().map(|s| Path::new(*s)).collect();
            let collected = collect_ballots_with_policy(&dirs, &policy)?;
            let text =
                serde_json::to_string_pretty(&collected).map_err(|e| format!("serialize: {e}"))?;
            if let Some(out_path) = opt_str(args, "--out")? {
                fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
            }
            Ok(text)
        }
        "board" => {
            let events_path = req_str(args, "--events")?;
            let epoch: u64 = req_str(args, "--epoch")?
                .parse()
                .map_err(|_| "--epoch must be an integer".to_string())?;
            let raw_events =
                fs::read_to_string(events_path).map_err(|e| format!("read {events_path}: {e}"))?;
            let log: EventLog = serde_json::from_str(&raw_events)
                .map_err(|e| format!("parse {events_path}: {e}"))?;
            let state = fold(&log, epoch, &FoldParams::default());

            let mut envelopes = Vec::new();
            if let Some(env_dir) = opt_str(args, "--envelopes")? {
                for env in load_json_dir::<LaneEnvelope>(env_dir)? {
                    env.verify_signature()?;
                    envelopes.push(env);
                }
            }

            let policy = GossipPolicy {
                require_pq_signature: has_flag(args, "--verify-pq"),
                keyring: load_keyring(opt_str(args, "--keyring")?)?,
            };
            let collected = match opt_str(args, "--ballots")? {
                Some(bdir) => collect_ballots_with_policy(&[Path::new(bdir)], &policy)?,
                None => Vec::new(),
            };

            let board = build_review_board(&state, &envelopes, &collected);
            let format = opt_str(args, "--format")?.unwrap_or("json");
            let rendered = match format {
                "html" => render_html(&board),
                "json" => serde_json::to_string_pretty(&board)
                    .map_err(|e| format!("serialize: {e}"))?,
                other => return Err(format!("unknown --format '{other}' (expected json or html)")),
            };
            if let Some(out_path) = opt_str(args, "--out")? {
                fs::write(out_path, &rendered).map_err(|e| format!("write {out_path}: {e}"))?;
            }
            Ok(rendered)
        }
        "scan" => {
            let file = req_str(args, "--file")?;
            let raw = fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
            let report = scan_ask(&raw);
            let text =
                serde_json::to_string_pretty(&report).map_err(|e| format!("serialize: {e}"))?;
            if has_flag(args, "--strict") && !report.clean {
                return Err(format!("hostile ask findings detected:\n{text}"));
            }
            Ok(text)
        }
        "brief" => {
            let seed_path = req_str(args, "--seed")?;
            let raw = fs::read_to_string(seed_path).map_err(|e| format!("read {seed_path}: {e}"))?;
            let seed: WishSeed =
                serde_json::from_str(&raw).map_err(|e| format!("parse {seed_path}: {e}"))?;
            let _ = seed.validate()?;
            let salt = opt_str(args, "--salt")?.unwrap_or("swarmbook-brief");
            let (brief, _report) = build_safe_brief(
                &seed.at_uri(),
                &seed.repo_url,
                &seed.title,
                &seed.spec_md,
                salt,
            );
            if let Some(out_path) = opt_str(args, "--out")? {
                fs::write(out_path, &brief).map_err(|e| format!("write {out_path}: {e}"))?;
            }
            Ok(brief)
        }
        "garden" => {
            let deliveries = load_json_dir::<LaneDelivery>(req_str(args, "--deliveries")?)?;
            let acceptances =
                load_json_dir::<ConciliumAcceptance>(req_str(args, "--acceptances")?)?;
            let entries = verify_two_party_garden(&deliveries, &acceptances);
            let text =
                serde_json::to_string_pretty(&entries).map_err(|e| format!("serialize: {e}"))?;
            if let Some(out_path) = opt_str(args, "--out")? {
                fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
            }
            Ok(text)
        }
        "concilium" => {
            let sub = args.get(2).map(String::as_str).unwrap_or("");
            let sub_args = &args[2..];
            match sub {
                "check" => {
                    let dir = PathBuf::from(req_str(sub_args, "--dir")?);
                    let prog = PathBuf::from(req_str(sub_args, "--cmd")?);
                    let cmd_args: Vec<String> = all_opts(sub_args, "--arg")?
                        .into_iter()
                        .map(str::to_string)
                        .collect();
                    let timeout_s: u64 = opt_str(sub_args, "--timeout")?
                        .unwrap_or("60")
                        .parse()
                        .map_err(|_| "--timeout must be integer seconds".to_string())?;
                    let report = run_fenced_check(
                        &dir,
                        &prog,
                        &cmd_args,
                        std::time::Duration::from_secs(timeout_s),
                    );
                    serde_json::to_string_pretty(&report)
                        .map_err(|e| format!("serialize: {e}"))
                }
                "run" => {
                    let events_path = req_str(sub_args, "--events")?;
                    let epoch: u64 = req_str(sub_args, "--epoch")?
                        .parse()
                        .map_err(|_| "--epoch must be an integer".to_string())?;
                    let raw_events = fs::read_to_string(events_path)
                        .map_err(|e| format!("read {events_path}: {e}"))?;
                    let log: EventLog = serde_json::from_str(&raw_events)
                        .map_err(|e| format!("parse {events_path}: {e}"))?;
                    let mut envelopes = Vec::new();
                    if let Some(env_dir) = opt_str(sub_args, "--envelopes")? {
                        envelopes = load_json_dir::<LaneEnvelope>(env_dir)?;
                    }
                    let ballot_dirs_s = all_opts(sub_args, "--ballots")?;
                    let ballot_dirs: Vec<&Path> =
                        ballot_dirs_s.iter().map(|s| Path::new(*s)).collect();
                    let policy = GossipPolicy {
                        require_pq_signature: has_flag(sub_args, "--verify-pq"),
                        keyring: load_keyring(opt_str(sub_args, "--keyring")?)?,
                    };
                    let quorum: usize = opt_str(sub_args, "--quorum")?
                        .unwrap_or("1")
                        .parse()
                        .map_err(|_| "--quorum must be an integer".to_string())?;
                    let public_safe = has_flag(sub_args, "--public-safe");
                    let out_dir = opt_str(sub_args, "--out-dir")?.map(Path::new);
                    let report = run_concilium_round(
                        &log,
                        epoch,
                        &envelopes,
                        &ballot_dirs,
                        &policy,
                        quorum,
                        public_safe,
                        out_dir,
                    )?;
                    serde_json::to_string_pretty(&report)
                        .map_err(|e| format!("serialize: {e}"))
                }
                "sync" => {
                    let pds = req_str(sub_args, "--pds")?;
                    let did = req_str(sub_args, "--did")?;
                    let repo = opt_str(sub_args, "--repo")?;
                    let out_dir = PathBuf::from(req_str(sub_args, "--out-dir")?);
                    let summary = sync_atproto_and_tangled(pds, did, repo, &out_dir)?;
                    serde_json::to_string_pretty(&summary)
                        .map_err(|e| format!("serialize: {e}"))
                }
                "judge" => {
                    let release = req_str(sub_args, "--release")?;
                    let commit = req_str(sub_args, "--commit")?;
                    let voter = req_str(sub_args, "--voter")?;
                    let diff_path = req_str(sub_args, "--diff")?;
                    let values_path = req_str(sub_args, "--values")?;
                    let key_path = Path::new(req_str(sub_args, "--key")?);
                    let diff_text = fs::read_to_string(diff_path)
                        .map_err(|e| format!("read {diff_path}: {e}"))?;
                    let values_text = fs::read_to_string(values_path)
                        .map_err(|e| format!("read {values_path}: {e}"))?;
                    let signer = load_signer(key_path)?;
                    let screen = opt_str(sub_args, "--screen")?.map(Path::new);
                    let proof = opt_str(sub_args, "--proof")?.map(str::to_string);
                    let backend = if let Some(url) = opt_str(sub_args, "--chair-url")? {
                        ChairBackend::OpenAiHttp {
                            url: url.to_string(),
                            model: req_str(sub_args, "--model")?.to_string(),
                            api_key: opt_str(sub_args, "--api-key")?.map(str::to_string),
                        }
                    } else {
                        let prog = req_str(sub_args, "--chair-cmd")?;
                        let cmd_args: Vec<String> = all_opts(sub_args, "--arg")?
                            .into_iter()
                            .map(str::to_string)
                            .collect();
                        ChairBackend::CommandExec {
                            program: prog.to_string(),
                            args: cmd_args,
                        }
                    };
                    let ballot = judge_lane_with_chair(
                        release,
                        commit,
                        voter,
                        &diff_text,
                        &values_text,
                        screen,
                        proof,
                        &backend,
                        &signer,
                    )?;
                    let text = serde_json::to_string_pretty(&ballot)
                        .map_err(|e| format!("serialize: {e}"))?;
                    let out_path = req_str(sub_args, "--out")?;
                    fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
                    Ok(text)
                }
                "settle" => {
                    let events_path = req_str(sub_args, "--events")?;
                    let epoch: u64 = req_str(sub_args, "--epoch")?
                        .parse()
                        .map_err(|_| "--epoch must be an integer".to_string())?;
                    let raw_events = fs::read_to_string(events_path)
                        .map_err(|e| format!("read {events_path}: {e}"))?;
                    let log: EventLog = serde_json::from_str(&raw_events)
                        .map_err(|e| format!("parse {events_path}: {e}"))?;
                    let envelopes = load_json_dir::<LaneEnvelope>(req_str(sub_args, "--envelopes")?)?;
                    let ballot_dirs_s = all_opts(sub_args, "--ballots")?;
                    let ballot_dirs: Vec<&Path> =
                        ballot_dirs_s.iter().map(|s| Path::new(*s)).collect();
                    let policy = GossipPolicy {
                        require_pq_signature: has_flag(sub_args, "--verify-pq"),
                        keyring: load_keyring(opt_str(sub_args, "--keyring")?)?,
                    };
                    let quorum: usize = opt_str(sub_args, "--quorum")?
                        .unwrap_or("1")
                        .parse()
                        .map_err(|_| "--quorum must be an integer".to_string())?;
                    let pool_lamports: u64 = opt_str(sub_args, "--pool-lamports")?
                        .unwrap_or("1000000000")
                        .parse()
                        .map_err(|_| "--pool-lamports must be u64".to_string())?;
                    let builder_bps: u64 = opt_str(sub_args, "--builder-bps")?
                        .unwrap_or("7000")
                        .parse()
                        .map_err(|_| "--builder-bps must be u64".to_string())?;
                    let polis_unit: u64 = opt_str(sub_args, "--polis-unit")?
                        .unwrap_or("1")
                        .parse()
                        .map_err(|_| "--polis-unit must be u64".to_string())?;
                    let rpc = opt_str(sub_args, "--rpc")?;
                    let round = run_concilium_round(
                        &log,
                        epoch,
                        &envelopes,
                        &ballot_dirs,
                        &policy,
                        quorum,
                        false,
                        None,
                    )?;
                    let tallies = collect_ballots_with_policy(&ballot_dirs, &policy)?;
                    let receipts = settle_concilium_quorum(
                        &round,
                        &envelopes,
                        &tallies,
                        pool_lamports,
                        builder_bps,
                        polis_unit,
                        rpc,
                    );
                    let text = serde_json::to_string_pretty(&receipts)
                        .map_err(|e| format!("serialize: {e}"))?;
                    if let Some(out_path) = opt_str(sub_args, "--out")? {
                        fs::write(out_path, &text).map_err(|e| format!("write {out_path}: {e}"))?;
                    }
                    Ok(text)
                }
                _ => Err(usage().to_string()),
            }
        }
        _ => Err(usage().to_string()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match run(&args) {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("swarmgov-lane: {err}");
            ExitCode::FAILURE
        }
    }
}
