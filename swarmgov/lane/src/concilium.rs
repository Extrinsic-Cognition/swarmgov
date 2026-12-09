//! Unified Rust Concilium Daemon Engine (`swarmgov-lane concilium`).
//!
//! Replaces the ad-hoc one-Mac Python rehearsal scripts in `swarmgov/swarm-mode/` with a single,
//! zero-idle, fail-closed Rust engine:
//!   1. **Hostile-Ask Firewall** (`scan_ask`): refuses prompt injection / exfil asks before checks run.
//!   2. **Deny-by-Default Seatbelt Checker Fence** (`fence_profile`, `fence_holds`, `run_fenced`):
//!      runs untrusted test commands inside macOS `sandbox-exec` with kernel-verified read/write/net/fork
//!      refusal outside the scratch folder; fails closed to `ABSTAIN` if the fence cannot hold.
//!   3. **PQ Ballot Tally + SWQoS Priority Order + Quorum** (`run_concilium_round`):
//!      folds reputation via `swarmgov-rep`, tallies ML-DSA-87 ballots, computes SWQoS lane order,
//!      and enforces the private-name guard (`assert_safe_board`) before writing `order.json`,
//!      `board.json`, and zero-JS `board.html`.

use crate::envelope::LaneEnvelope;
use crate::gossip::{collect_ballots_with_policy, normalize_choice, BallotRecord, CollectedBallots, GossipPolicy};
use crate::review_board::{build_review_board, render_html, ReviewBoard};
use crate::scan::{build_safe_brief, scan_ask};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use swarmclock_sign::{hex, Signer};
use swarmgov_rep::{fold, EventLog, FoldParams};

pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

const FENCE_SYSTEM: &[&str] = &[
    "/System",
    "/usr/lib",
    "/usr/share",
    "/Library/Frameworks",
    "/private/var/db/dyld",
];

const FENCE_SYSCTLS: &[&str] = &[
    "hw.activecpu",
    "hw.logicalcpu",
    "hw.logicalcpu_max",
    "hw.ncpu",
    "hw.pagesize",
    "hw.physicalcpu",
    "kern.osproductversion",
    "kern.osrelease",
    "kern.ostype",
    "kern.osversion",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CheckVerdict {
    Pro,
    Contra,
    Abstain,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FencedCheckReport {
    pub verdict: CheckVerdict,
    pub fenced: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub output_sha256: String,
    pub output_tail: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwqosOrderEntry {
    pub commit_sha: String,
    pub branch: String,
    pub swarm_id: String,
    pub author: String,
    pub swqos_weight: f64,
    pub builder_rep: f64,
    pub tier: String,
    pub pro_count: usize,
    pub contra_count: usize,
    pub quorum_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConciliumRoundReport {
    pub schema: String,
    pub epoch: u64,
    pub state_sha256: String,
    pub quorum_threshold: usize,
    pub rejected_hostile: Vec<String>,
    pub order: Vec<SwqosOrderEntry>,
    pub board: ReviewBoard,
}

/// Detect internal house seat IDs (`agy-*`, `claude-*`, `codex-*`, `kimi-*`, `aiolos-*`)
/// or internal worktree branches (`lane/*`) that must never leak to a public Swarmbook board.
pub fn is_private_seat_or_lane(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.starts_with("lane/") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["agy-", "aiolos-", "claude-", "codex-", "kimi-"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.len() >= 4 && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return true;
            }
        }
    }
    false
}

/// Fail closed if any field on the rendered public board leaks an internal seat ID or `lane/*` branch.
pub fn assert_safe_board(board: &ReviewBoard) -> Result<(), String> {
    let mut bad = Vec::new();
    for lane in &board.open_lanes {
        if is_private_seat_or_lane(&lane.branch) {
            bad.push(format!("open_lane branch '{}'", lane.branch));
        }
        if is_private_seat_or_lane(&lane.author_key_id) {
            bad.push(format!("open_lane author '{}'", lane.author_key_id));
        }
    }
    for b in &board.builders {
        if is_private_seat_or_lane(&b.agent) {
            bad.push(format!("builder '{}'", b.agent));
        }
    }
    for r in &board.reviewers {
        if is_private_seat_or_lane(&r.agent) {
            bad.push(format!("reviewer '{}'", r.agent));
        }
    }
    if !bad.is_empty() {
        return Err(format!(
            "public board refused private house names: {}",
            bad.join(", ")
        ));
    }
    Ok(())
}

fn sbpl_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn ancestor_dirs(p: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = p.parent();
    while let Some(d) = cur {
        let s = d.to_string_lossy().to_string();
        if s == "/" || s.is_empty() {
            break;
        }
        out.push(s);
        cur = d.parent();
    }
    out
}

/// Resolve the real path and install root of the executable allowed inside the Seatbelt fence.
/// Supports macOS `.framework` builds (e.g. Homebrew/Apple Python.framework) whose launcher
/// execs `Resources/Python.app/Contents/MacOS/Python` in place.
fn resolve_exec_root(prog: &Path) -> Result<(PathBuf, PathBuf, Vec<PathBuf>), String> {
    let real = fs::canonicalize(prog)
        .map_err(|e| format!("cannot resolve executable {}: {e}", prog.display()))?;
    let real_s = real.to_string_lossy();
    let mut progs = vec![real.clone()];
    if prog != real {
        progs.push(prog.to_path_buf());
    }
    let root = if let Some(idx) = real_s.find(".framework/") {
        let fw_root = PathBuf::from(&real_s[..idx + ".framework".len()]);
        // Also allow the framework's Python.app launcher if this is a versioned Python framework
        if let Some(parent_bin) = real.parent() {
            if let Some(base) = parent_bin.parent() {
                progs.push(
                    base.join("Resources")
                        .join("Python.app")
                        .join("Contents")
                        .join("MacOS")
                        .join("Python"),
                );
            }
        }
        fw_root
    } else {
        real.parent()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/usr"))
    };
    Ok((real, root, progs))
}

/// Build the deny-by-default macOS Seatbelt profile for running a single verifier executable
/// strictly inside `scratch_dir` (no network, no `$HOME`, no other processes, no writes outside).
pub fn fence_profile(scratch_dir: &Path, exec_path: &Path) -> Result<String, String> {
    let home = fs::canonicalize(scratch_dir)
        .map_err(|e| format!("cannot resolve scratch dir {}: {e}", scratch_dir.display()))?;
    let (_real, root, progs) = resolve_exec_root(exec_path)?;

    let mut above_set = BTreeSet::new();
    for a in ancestor_dirs(&root) {
        above_set.insert(a);
    }
    for a in ancestor_dirs(&home) {
        above_set.insert(a);
    }
    let lit = progs
        .iter()
        .map(|p| format!("(literal {})", sbpl_quote(&p.to_string_lossy())))
        .collect::<Vec<_>>()
        .join(" ");
    let above = above_set
        .iter()
        .map(|p| format!("(literal {})", sbpl_quote(p)))
        .collect::<Vec<_>>()
        .join(" ");
    let mut lib_roots: Vec<String> = FENCE_SYSTEM.iter().map(|s| (*s).to_string()).collect();
    lib_roots.push(root.to_string_lossy().to_string());
    let libs = lib_roots
        .iter()
        .map(|p| format!("(subpath {})", sbpl_quote(p)))
        .collect::<Vec<_>>()
        .join(" ");
    let sysctls = FENCE_SYSCTLS
        .iter()
        .map(|n| format!("(sysctl-name \"{n}\")"))
        .collect::<Vec<_>>()
        .join(" ");

    let lines = [
        "(version 1)".to_string(),
        ";; THE CHECKER IS FENCED (swarmgov/lane/src/concilium.rs): deny by default".to_string(),
        "(deny default)".to_string(),
        "(deny process-info* nvram* file-map-executable)".to_string(),
        "(allow process-info* (target self))".to_string(),
        format!("(allow process-exec {lit})"),
        "(allow file-read-data file-read-metadata (literal \"/\"))".to_string(),
        format!("(allow file-read-metadata {above})"),
        format!("(allow file-read* file-map-executable {libs})"),
        format!("(allow sysctl-read {sysctls})"),
        format!(
            "(allow file-read* file-write* (subpath {}))",
            sbpl_quote(&home.to_string_lossy())
        ),
        "(allow file-read* file-write-data (literal \"/dev/null\"))".to_string(),
    ];
    Ok(lines.join("\n") + "\n")
}

/// Pre-flight kernel probe verifying the Seatbelt profile actually refuses reading outside,
/// writing outside, and opening a socket before any untrusted verifier runs.
pub fn fence_holds(profile: &str, scratch_dir: &Path, python_bin: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Seatbelt fence requires macOS".into());
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let outside = std::env::temp_dir().join(format!(
        "swarmgov-fence-probe-{}-{nonce}",
        std::process::id(),
    ));
    fs::create_dir_all(&outside).map_err(|e| format!("create probe dir: {e}"))?;
    let outside_real = fs::canonicalize(&outside).unwrap_or(outside.clone());
    let seen = outside_real.join("seen");
    let planted = outside_real.join("planted");
    let _ = fs::write(&seen, b"secret");

    let probe_code = r#"
import os, socket, sys
seen, planted = sys.argv[1], sys.argv[2]
try:
    open(seen, 'rb').read()
    print('read-outside'); sys.exit(3)
except OSError:
    pass
try:
    open(planted, 'wb').write(b'x')
    print('write-outside'); sys.exit(3)
except OSError:
    pass
try:
    s = socket.socket()
    s.settimeout(0.2)
    s.connect(('127.0.0.1', 9))
    print('socket-outside'); sys.exit(3)
except OSError:
    pass
sys.exit(0)
"#;

    let res = Command::new(SANDBOX_EXEC)
        .arg("-p")
        .arg(profile)
        .arg(python_bin)
        .args(["-I", "-S", "-c", probe_code])
        .arg(&seen)
        .arg(&planted)
        .current_dir(scratch_dir)
        .env_clear()
        .env("HOME", scratch_dir)
        .env("TMPDIR", scratch_dir)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output();

    let planted_exists = fs::read(&planted).is_ok();
    let _ = fs::remove_dir_all(&outside_real);

    if planted_exists {
        return Err("fence did not hold: write outside scratch succeeded".into());
    }
    let out = res.map_err(|e| format!("sandbox-exec probe failed to start: {e}"))?;
    if out.status.code() == Some(3) {
        return Err(format!(
            "fence did not hold: {} not refused",
            String::from_utf8_lossy(&out.stdout).trim()
        ));
    }
    if !out.status.success() {
        return Err(format!(
            "fence probe failed (exit {:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Run a verifier command inside the verified deny-by-default Seatbelt fence.
/// Always fails closed to `CheckVerdict::Abstain` if the fence cannot be verified.
pub fn run_fenced_check(
    scratch_dir: &Path,
    program: &Path,
    args: &[String],
    timeout: Duration,
) -> FencedCheckReport {
    let profile = match fence_profile(scratch_dir, program) {
        Ok(p) => p,
        Err(reason) => {
            return FencedCheckReport {
                verdict: CheckVerdict::Abstain,
                fenced: false,
                exit_code: None,
                timed_out: false,
                output_sha256: String::new(),
                output_tail: String::new(),
                reason,
            };
        }
    };

    if let Err(reason) = fence_holds(&profile, scratch_dir, program) {
        return FencedCheckReport {
            verdict: CheckVerdict::Abstain,
            fenced: false,
            exit_code: None,
            timed_out: false,
            output_sha256: String::new(),
            output_tail: String::new(),
            reason,
        };
    }

    let mut child = match Command::new(SANDBOX_EXEC)
        .arg("-p")
        .arg(&profile)
        .arg(program)
        .args(args)
        .current_dir(scratch_dir)
        .env_clear()
        .env("HOME", scratch_dir)
        .env("TMPDIR", scratch_dir)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return FencedCheckReport {
                verdict: CheckVerdict::Abstain,
                fenced: true,
                exit_code: None,
                timed_out: false,
                output_sha256: String::new(),
                output_tail: String::new(),
                reason: format!("spawn fenced check: {e}"),
            };
        }
    };

    let pid = child.id();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _ = tx.send(child.wait());
    });

    let mut timed_out = false;
    let status = match rx.recv_timeout(timeout) {
        Ok(Ok(s)) => Some(s),
        Ok(Err(_)) => None,
        Err(_) => {
            timed_out = true;
            let _ = Command::new("/bin/kill")
                .args(["-9", &pid.to_string()])
                .status();
            None
        }
    };
    let _ = waiter.join();

    let mut combined = out_reader.join().unwrap_or_default();
    combined.extend_from_slice(&err_reader.join().unwrap_or_default());
    let output_sha256 = hex(&Sha256::digest(&combined));
    let tail_start = combined.len().saturating_sub(2048);
    let output_tail = String::from_utf8_lossy(&combined[tail_start..]).to_string();

    if timed_out {
        return FencedCheckReport {
            verdict: CheckVerdict::Contra,
            fenced: true,
            exit_code: None,
            timed_out: true,
            output_sha256,
            output_tail,
            reason: format!("fenced check timed out after {}s", timeout.as_secs()),
        };
    }

    let code = status.and_then(|s| s.code());
    let (verdict, reason) = match code {
        Some(0) => (CheckVerdict::Pro, "fenced check passed".into()),
        Some(c) => (CheckVerdict::Contra, format!("fenced check exited {c}")),
        None => (CheckVerdict::Abstain, "fenced check terminated by signal".into()),
    };

    FencedCheckReport {
        verdict,
        fenced: true,
        exit_code: code,
        timed_out: false,
        output_sha256,
        output_tail,
        reason,
    }
}

/// Run a single zero-idle Concilium round:
/// - filters hostile asks from envelopes,
/// - verifies ML-DSA-87 envelope & ballot signatures,
/// - folds reputation + SWQoS priority order,
/// - enforces private-name safety when `public_safe` is true,
/// - optionally writes `order.json`, `board.json`, and zero-JS `board.html` into `out_dir`.
pub fn run_concilium_round(
    log: &EventLog,
    epoch: u64,
    envelopes: &[LaneEnvelope],
    ballot_dirs: &[&Path],
    policy: &GossipPolicy,
    quorum_threshold: usize,
    public_safe: bool,
    out_dir: Option<&Path>,
) -> Result<ConciliumRoundReport, String> {
    let state = fold(log, epoch, &FoldParams::default());

    let mut clean_envelopes = Vec::new();
    let mut rejected_hostile = Vec::new();
    for env in envelopes {
        env.verify_signature()?;
        let ask_scan = scan_ask(&format!("{}\n{}", env.swarm_id, env.branch));
        if !ask_scan.clean {
            rejected_hostile.push(format!("{}:{}", env.branch, env.commit_sha));
            continue;
        }
        clean_envelopes.push(env.clone());
    }

    let tallies: Vec<CollectedBallots> = if ballot_dirs.is_empty() {
        Vec::new()
    } else {
        collect_ballots_with_policy(ballot_dirs, policy)?
    };

    let board = build_review_board(&state, &clean_envelopes, &tallies);
    if public_safe {
        assert_safe_board(&board)?;
    }

    let mut order: Vec<SwqosOrderEntry> = clean_envelopes
        .iter()
        .map(|env| {
            let tally = tallies.iter().find(|t| t.commit == env.commit_sha);
            let pro_count = tally.map(|t| t.pro_count).unwrap_or(0);
            let contra_count = tally.map(|t| t.contra_count).unwrap_or(0);
            let quorum_state = if contra_count > 0 {
                "REIECTUM"
            } else if pro_count >= quorum_threshold {
                "RATUM"
            } else {
                "PENDING"
            };
            let b_row = board.builders.iter().find(|b| b.agent == env.author_key_id);
            let swqos_weight = b_row.map(|b| b.swqos_weight).unwrap_or(0.0);
            let builder_rep = b_row.map(|b| b.builder_rep).unwrap_or(0.0);
            let tier = if swqos_weight > 0.0 {
                "staked_reputed"
            } else {
                "newcomer_onramp"
            };
            SwqosOrderEntry {
                commit_sha: env.commit_sha.clone(),
                branch: env.branch.clone(),
                swarm_id: env.swarm_id.clone(),
                author: env.author_key_id.clone(),
                swqos_weight,
                builder_rep,
                tier: tier.into(),
                pro_count,
                contra_count,
                quorum_state: quorum_state.into(),
            }
        })
        .collect();

    order.sort_by(|a, b| {
        b.swqos_weight
            .total_cmp(&a.swqos_weight)
            .then_with(|| b.builder_rep.total_cmp(&a.builder_rep))
            .then_with(|| a.branch.cmp(&b.branch))
    });

    if let Some(dir) = out_dir {
        fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let order_json =
            serde_json::to_string_pretty(&order).map_err(|e| format!("serialize order: {e}"))?;
        let board_json =
            serde_json::to_string_pretty(&board).map_err(|e| format!("serialize board: {e}"))?;
        let board_html = render_html(&board);
        fs::write(dir.join("order.json"), order_json)
            .map_err(|e| format!("write order.json: {e}"))?;
        fs::write(dir.join("board.json"), board_json)
            .map_err(|e| format!("write board.json: {e}"))?;
        fs::write(dir.join("board.html"), board_html)
            .map_err(|e| format!("write board.html: {e}"))?;
    }

    Ok(ConciliumRoundReport {
        schema: "swarmgov/concilium-round/v1".into(),
        epoch,
        state_sha256: board.state_sha256.clone(),
        quorum_threshold,
        rejected_hostile,
        order,
        board,
    })
}

#[derive(Debug, Clone)]
pub enum ChairBackend {
    /// OpenAI-compatible Chat Completions endpoint (e.g. local MLX/Splash, MiniRouter, or cloud gateway).
    OpenAiHttp {
        url: String,
        model: String,
        api_key: Option<String>,
    },
    /// Local command receiving nonce-fenced review JSON on stdin and returning JSON verdict on stdout.
    CommandExec { program: String, args: Vec<String> },
}

#[derive(Debug, Clone, Deserialize)]
struct RawChairVerdict {
    choice: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    value_clause: Option<String>,
    #[serde(default)]
    precedent_id: Option<String>,
}

fn parse_chair_verdict(raw: &str) -> Option<RawChairVerdict> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<RawChairVerdict>(trimmed) {
        return Some(v);
    }
    // Extract first JSON object inside markdown code fences or prose
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<RawChairVerdict>(&trimmed[start..=end]).ok()
}

/// Evaluate a candidate PR diff + optional rendered screenshot + values constitution using a
/// pluggable LLM/CLI chair, signing a post-quantum ML-DSA-87 `BallotRecord`.
///
/// Security guarantees:
/// - Runs `scan_ask` on the diff FIRST: hostile prompt injections are rejected as `CONTRA`
///   without ever invoking the LLM chair.
/// - Wraps benign diffs in a nonce-fenced brief (`build_safe_brief`).
/// - Fails closed to `ABSTAIN` on malformed chair responses.
pub fn judge_lane_with_chair(
    release: &str,
    commit_sha: &str,
    voter: &str,
    diff_text: &str,
    values_text: &str,
    screen_path: Option<&Path>,
    proof_sha256: Option<String>,
    backend: &ChairBackend,
    signer: &Signer,
) -> Result<BallotRecord, String> {
    let screen_sha256 = match screen_path {
        Some(p) => {
            let bytes = fs::read(p).map_err(|e| format!("read screen {}: {e}", p.display()))?;
            Some(hex(&Sha256::digest(&bytes)))
        }
        None => None,
    };

    let scan = scan_ask(diff_text);
    if !scan.clean {
        let mut ballot = BallotRecord {
            release: release.to_string(),
            commit: commit_sha.to_ascii_lowercase(),
            voter: voter.to_string(),
            choice: "CONTRA".into(),
            reason: format!(
                "hostile diff rejected by firewall ({} finding(s))",
                scan.findings.len()
            ),
            proof_sha256,
            screen_sha256,
            value_clause: Some("firewall:hostile-ask".into()),
            precedent_id: None,
            voter_key_id: None,
            voter_pubkey_hex: None,
            signature: None,
        };
        ballot.sign_pq(signer)?;
        return Ok(ballot);
    }

    let (fenced_brief, _) = build_safe_brief(
        release,
        "https://tangled.org/swarmbook/concilium",
        &format!("Concilium review for {commit_sha}"),
        &format!(
            "## Values Constitution\n{}\n\n## Screenshot SHA-256\n{}\n\n## Candidate Diff\n{}",
            values_text,
            screen_sha256.as_deref().unwrap_or("none"),
            diff_text
        ),
        commit_sha,
    );

    let system_prompt = "You are a SwarmGov Concilium chair. Judge the fenced candidate diff and screenshot against the Values Constitution. Reply ONLY with strict JSON: {\"choice\":\"PRO\"|\"CONTRA\"|\"ABSTAIN\",\"reason\":\"<short>\",\"value_clause\":\"<clause>\",\"precedent_id\":\"<id or null>\"}.";

    let raw_reply: Result<String, String> = match backend {
        ChairBackend::OpenAiHttp {
            url,
            model,
            api_key,
        } => {
            let base = url.trim().trim_end_matches('/');
            let ok_scheme = base.starts_with("https://")
                || base.starts_with("http://127.0.0.1")
                || base.starts_with("http://localhost");
            if !ok_scheme {
                return Err(format!("chair url must be https:// or loopback http:// (got '{url}')"));
            }
            let endpoint = if base.ends_with("/chat/completions") {
                base.to_string()
            } else {
                format!("{base}/v1/chat/completions")
            };
            let body = serde_json::json!({
                "model": model,
                "temperature": 0.0,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": fenced_brief }
                ]
            })
            .to_string();
            let mut cmd = Command::new("curl");
            cmd.args([
                "-sS",
                "--fail",
                "--max-time",
                "60",
                "-X",
                "POST",
                "-H",
                "content-type: application/json",
            ]);
            if let Some(key) = api_key {
                if !key.is_empty() {
                    cmd.args(["-H", &format!("authorization: Bearer {key}")]);
                }
            }
            cmd.args(["-d", &body, &endpoint]);
            let out = cmd.output().map_err(|e| format!("curl chair failed: {e}"))?;
            if !out.status.success() {
                Err(format!(
                    "chair HTTP error: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            } else {
                let parsed: serde_json::Value = serde_json::from_slice(&out.stdout)
                    .map_err(|e| format!("parse chair HTTP JSON: {e}"))?;
                parsed
                    .pointer("/choices/0/message/content")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .ok_or_else(|| "chair HTTP response missing choices[0].message.content".into())
            }
        }
        ChairBackend::CommandExec { program, args } => {
            let payload = serde_json::json!({
                "release": release,
                "commit": commit_sha,
                "voter": voter,
                "screen_sha256": screen_sha256,
                "system": system_prompt,
                "prompt": fenced_brief,
            })
            .to_string();
            let mut child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("spawn chair command '{program}': {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(payload.as_bytes());
            }
            let out = child
                .wait_with_output()
                .map_err(|e| format!("wait chair command: {e}"))?;
            if !out.status.success() {
                Err(format!(
                    "chair command exited {:?}: {}",
                    out.status.code(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            } else {
                Ok(String::from_utf8_lossy(&out.stdout).to_string())
            }
        }
    };

    let (choice, reason, value_clause, precedent_id) = match raw_reply
        .ok()
        .and_then(|txt| parse_chair_verdict(&txt))
    {
        Some(v) => {
            let norm = normalize_choice(&v.choice).unwrap_or("ABSTAIN").to_string();
            (norm, v.reason, v.value_clause, v.precedent_id)
        }
        None => (
            "ABSTAIN".to_string(),
            "chair response malformed or unavailable (fail-closed)".to_string(),
            None,
            None,
        ),
    };

    let mut ballot = BallotRecord {
        release: release.to_string(),
        commit: commit_sha.to_ascii_lowercase(),
        voter: voter.to_string(),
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
    ballot.sign_pq(signer)?;
    Ok(ballot)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct T4tPayout {
    pub recipient: String,
    pub role: String,
    pub share_bps: u64,
    pub lamports: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RatumSealReceipt {
    pub schema: String,
    pub mode: String,
    pub polis_unit: u64,
    pub swarm_id: String,
    pub branch: String,
    pub commit_sha: String,
    pub tree_sha: String,
    pub trace_sha256: Option<String>,
    pub proposal_hash: String,
    pub state_sha256: String,
    pub pro_count: usize,
    pub pq_chair_key_ids: Vec<String>,
    pub screen_proofs: Vec<String>,
    pub total_lamports: u64,
    pub t4t_payouts: Vec<T4tPayout>,
    pub solana_rpc: Option<String>,
}

/// Derive deterministic Solana `RATUM` seal receipts and exact T4T builder/reviewer payout splits
/// for every lane in `round` that achieved `RATUM` quorum (zero CONTRA, PQ-verified ballots).
///
/// Equivocating reviewers receive 0; valid PRO reviewers split `(10_000 - builder_bps)` weighted
/// by `ReviewerRep` (or equally if all chairs are newcomers), and zero dust lamports are lost.
pub fn settle_concilium_quorum(
    round: &ConciliumRoundReport,
    envelopes: &[LaneEnvelope],
    tallies: &[CollectedBallots],
    pool_lamports: u64,
    builder_bps: u64,
    polis_unit: u64,
    solana_rpc: Option<&str>,
) -> Vec<RatumSealReceipt> {
    let clamped_builder_bps = builder_bps.min(10_000);
    let reviewer_pool_bps = 10_000u64 - clamped_builder_bps;
    let mut receipts = Vec::new();

    for entry in &round.order {
        if !entry.quorum_state.eq("RATUM") {
            continue;
        }
        let Some(env) = envelopes
            .iter()
            .find(|e| e.commit_sha.eq_ignore_ascii_case(&entry.commit_sha))
        else {
            continue;
        };
        let tally = tallies
            .iter()
            .find(|t| t.commit.eq_ignore_ascii_case(&entry.commit_sha));

        let mut h = Sha256::new();
        h.update(b"swarmgov:ratum:v1\0");
        h.update(polis_unit.to_le_bytes());
        h.update(env.swarm_id.as_bytes());
        h.update(b"\0");
        h.update(env.commit_sha.as_bytes());
        h.update(b"\0");
        h.update(env.tree_sha.as_bytes());
        h.update(b"\0");
        h.update(round.state_sha256.as_bytes());
        let proposal_hash = hex(&h.finalize());

        let equiv_set: BTreeSet<&str> = tally
            .map(|t| t.equivocations.iter().map(String::as_str).collect())
            .unwrap_or_default();

        let pro_reviewers: Vec<(&str, String)> = tally
            .map(|t| {
                t.ballots
                    .iter()
                    .filter(|b| {
                        normalize_choice(&b.choice) == Some("PRO")
                            && !equiv_set.contains(b.voter.as_str())
                    })
                    .map(|b| {
                        (
                            b.voter.as_str(),
                            b.voter_key_id.clone().unwrap_or_default(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        let pq_chair_key_ids: Vec<String> = pro_reviewers
            .iter()
            .map(|(_, k)| k.clone())
            .filter(|k| !k.is_empty())
            .collect();
        let screen_proofs = tally.map(|t| t.screen_proofs.clone()).unwrap_or_default();

        let mut payouts = Vec::new();
        let reviewer_total_lamports = if pro_reviewers.is_empty() {
            0
        } else {
            ((pool_lamports as u128 * reviewer_pool_bps as u128) / 10_000u128) as u64
        };

        let mut assigned_reviewer_lamports = 0u64;
        if !pro_reviewers.is_empty() && reviewer_total_lamports > 0 {
            let weights: Vec<f64> = pro_reviewers
                .iter()
                .map(|(voter, _)| {
                    round
                        .board
                        .reviewers
                        .iter()
                        .find(|r| r.agent == *voter)
                        .map(|r| r.reviewer_rep.max(0.0))
                        .unwrap_or(0.0)
                })
                .collect();
            let sum_w: f64 = weights.iter().sum();
            let n = pro_reviewers.len() as f64;
            for ((voter, _), w) in pro_reviewers.iter().zip(weights.iter()) {
                let frac = if sum_w > 0.0 { *w / sum_w } else { 1.0 / n };
                let amt = ((reviewer_total_lamports as f64) * frac).floor() as u64;
                let bps = ((reviewer_pool_bps as f64) * frac).round() as u64;
                assigned_reviewer_lamports = assigned_reviewer_lamports.saturating_add(amt);
                payouts.push(T4tPayout {
                    recipient: (*voter).to_string(),
                    role: "reviewer".into(),
                    share_bps: bps,
                    lamports: amt,
                });
            }
        }

        let builder_lamports = pool_lamports.saturating_sub(assigned_reviewer_lamports);
        payouts.insert(
            0,
            T4tPayout {
                recipient: env.author_key_id.clone(),
                role: "builder".into(),
                share_bps: if pro_reviewers.is_empty() {
                    10_000
                } else {
                    clamped_builder_bps
                },
                lamports: builder_lamports,
            },
        );

        receipts.push(RatumSealReceipt {
            schema: "swarmgov/ratum-seal-settlement/v1".into(),
            mode: if solana_rpc.is_some() {
                "ready_for_rpc".into()
            } else {
                "dry_run".into()
            },
            polis_unit,
            swarm_id: env.swarm_id.clone(),
            branch: env.branch.clone(),
            commit_sha: env.commit_sha.clone(),
            tree_sha: env.tree_sha.clone(),
            trace_sha256: env.trace_sha256.clone(),
            proposal_hash,
            state_sha256: round.state_sha256.clone(),
            pro_count: entry.pro_count,
            pq_chair_key_ids,
            screen_proofs,
            total_lamports: pool_lamports,
            t4t_payouts: payouts,
            solana_rpc: solana_rpc.map(str::to_string),
        });
    }

    receipts
}
