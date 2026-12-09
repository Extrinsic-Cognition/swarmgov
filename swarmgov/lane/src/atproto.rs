//! ATProto / Tangled / Rainshare-compatible wish, take, delivery, and two-party garden records.
//!
//! Keeps public intake decentralized and clean:
//! - `WishSeed`: an ask referencing a Tangled or GitHub repository (or bare idea).
//! - `LaneTake`: an expiring lease (`until_ms`) that lapses automatically without delete rights.
//! - `LaneDelivery`: a submitted PR + commit + scrubbed `trace_sha256` from a helper's local harness.
//! - `ConciliumAcceptance`: acceptance by the asker or a Concilium seal naming the delivery.
//! - `verify_two_party_garden`: derives unfakeable contribution history strictly from matching
//!   `(delivery, acceptance)` pairs so nobody can forge their own reputation.

use crate::scan::{scan_ask, strip_invisible, ScanReport};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

pub const SEED_LEXICON: &str = "dev.swarmbook.seed";
pub const RAINSHARE_SEED_LEXICON: &str = "dev.rainshare.seed";
pub const TAKE_LEXICON: &str = "dev.swarmbook.take";
pub const DELIVERY_LEXICON: &str = "dev.swarmbook.delivery";
pub const ACCEPTANCE_LEXICON: &str = "dev.swarmbook.acceptance";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WishSeed {
    #[serde(default = "default_seed_schema")]
    pub schema: String,
    pub did: String,
    pub rkey: String,
    pub title: String,
    pub repo_url: String,
    #[serde(default)]
    pub issue_ref: Option<String>,
    pub spec_md: String,
    #[serde(default)]
    pub t4t_pool: Option<String>,
    pub created_at_ms: u64,
}

fn default_seed_schema() -> String {
    SEED_LEXICON.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneTake {
    #[serde(default = "default_take_schema")]
    pub schema: String,
    pub did: String,
    pub seed_uri: String,
    pub until_ms: u64,
    pub harness: String,
    pub created_at_ms: u64,
}

fn default_take_schema() -> String {
    TAKE_LEXICON.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneDelivery {
    #[serde(default = "default_delivery_schema")]
    pub schema: String,
    pub did: String,
    pub rkey: String,
    pub seed_uri: String,
    pub pr_url: String,
    pub commit_sha: String,
    #[serde(default)]
    pub trace_sha256: Option<String>,
    pub model: String,
    pub harness: String,
    pub delivered_at_ms: u64,
}

fn default_delivery_schema() -> String {
    DELIVERY_LEXICON.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConciliumAcceptance {
    #[serde(default = "default_acceptance_schema")]
    pub schema: String,
    pub asker_did: String,
    pub seed_uri: String,
    pub delivery_uri: String,
    pub commit_sha: String,
    #[serde(default)]
    pub seal_ref: Option<String>,
    pub accepted_at_ms: u64,
}

fn default_acceptance_schema() -> String {
    ACCEPTANCE_LEXICON.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GardenEntry {
    pub helper_did: String,
    pub asker_did: String,
    pub seed_uri: String,
    pub delivery_uri: String,
    pub pr_url: String,
    pub commit_sha: String,
    pub trace_sha256: Option<String>,
    pub seal_ref: Option<String>,
    pub accepted_at_ms: u64,
}

pub fn is_valid_did(did: &str) -> bool {
    (did.starts_with("did:plc:") || did.starts_with("did:web:"))
        && did.len() >= 12
        && did.len() <= 160
        && did
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'-' | b'_'))
}

pub fn is_valid_forge_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.len() > 300 || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    matches!(host, "tangled.org" | "github.com" | "knotless.dev" | "codeberg.org")
        && rest.contains('/')
}

pub fn is_hex_len(s: &str, min_len: usize, max_len: usize) -> bool {
    s.len() >= min_len && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl WishSeed {
    pub fn at_uri(&self) -> String {
        format!("at://{}/{}/{}", self.did, self.schema, self.rkey)
    }

    /// Validate schema, DID, Tangled/GitHub repo URL, and scan spec for prompt injection.
    pub fn validate(&self) -> Result<ScanReport, String> {
        if self.schema != SEED_LEXICON && self.schema != RAINSHARE_SEED_LEXICON {
            return Err(format!("unsupported seed schema '{}'", self.schema));
        }
        if !is_valid_did(&self.did) {
            return Err(format!("invalid ATProto DID '{}'", self.did));
        }
        if self.rkey.is_empty() || self.rkey.len() > 64 {
            return Err("rkey must be 1..=64 chars".into());
        }
        let (clean_title, _) = strip_invisible(&self.title);
        if clean_title.trim().is_empty() || clean_title.len() > 160 {
            return Err("title must be 1..=160 visible chars".into());
        }
        if !is_valid_forge_url(&self.repo_url) {
            return Err(format!(
                "repo_url '{}' must be an https:// URL on tangled.org, github.com, knotless.dev, or codeberg.org",
                self.repo_url
            ));
        }
        Ok(scan_ask(&format!("{}\n{}", self.title, self.spec_md)))
    }
}

impl LaneTake {
    pub fn is_active(&self, now_ms: u64) -> bool {
        now_ms <= self.until_ms && self.until_ms >= self.created_at_ms
    }

    pub fn validate(&self) -> Result<(), String> {
        if !is_valid_did(&self.did) {
            return Err(format!("invalid helper DID '{}'", self.did));
        }
        if !self.seed_uri.starts_with("at://") {
            return Err("seed_uri must be an at:// URI".into());
        }
        if self.until_ms < self.created_at_ms {
            return Err("until_ms must be >= created_at_ms".into());
        }
        Ok(())
    }
}

impl LaneDelivery {
    pub fn at_uri(&self) -> String {
        format!("at://{}/{}/{}", self.did, self.schema, self.rkey)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !is_valid_did(&self.did) {
            return Err(format!("invalid helper DID '{}'", self.did));
        }
        if !self.seed_uri.starts_with("at://") {
            return Err("seed_uri must be an at:// URI".into());
        }
        if !is_valid_forge_url(&self.pr_url) {
            return Err(format!("invalid pr_url '{}'", self.pr_url));
        }
        if !is_hex_len(&self.commit_sha, 7, 64) {
            return Err(format!("invalid commit_sha '{}'", self.commit_sha));
        }
        if let Some(t) = &self.trace_sha256 {
            if !is_hex_len(t, 64, 64) {
                return Err("trace_sha256 must be 64 hex chars".into());
            }
        }
        Ok(())
    }
}

/// Derive unfakeable two-party garden entries: requires BOTH a valid helper delivery AND a
/// matching asker/Concilium acceptance naming the same `seed_uri`, `delivery_uri`, and `commit_sha`.
/// Self-acceptances (`helper_did == asker_did`) are rejected.
pub fn verify_two_party_garden(
    deliveries: &[LaneDelivery],
    acceptances: &[ConciliumAcceptance],
) -> Vec<GardenEntry> {
    let mut by_uri: BTreeMap<String, &LaneDelivery> = BTreeMap::new();
    for d in deliveries {
        if d.validate().is_ok() {
            by_uri.insert(d.at_uri(), d);
        }
    }

    let mut out = Vec::new();
    for a in acceptances {
        if !is_valid_did(&a.asker_did) {
            continue;
        }
        let Some(d) = by_uri.get(&a.delivery_uri) else {
            continue;
        };
        if d.did == a.asker_did {
            continue;
        }
        if d.seed_uri != a.seed_uri || !d.commit_sha.eq_ignore_ascii_case(&a.commit_sha) {
            continue;
        }
        out.push(GardenEntry {
            helper_did: d.did.clone(),
            asker_did: a.asker_did.clone(),
            seed_uri: d.seed_uri.clone(),
            delivery_uri: d.at_uri(),
            pr_url: d.pr_url.clone(),
            commit_sha: d.commit_sha.to_ascii_lowercase(),
            trace_sha256: d.trace_sha256.clone(),
            seal_ref: a.seal_ref.clone(),
            accepted_at_ms: a.accepted_at_ms,
        });
    }
    out.sort_by(|a, b| {
        b.accepted_at_ms
            .cmp(&a.accepted_at_ms)
            .then_with(|| a.delivery_uri.cmp(&b.delivery_uri))
    });
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeGitRef {
    pub commit_sha: String,
    pub ref_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSummary {
    pub schema: String,
    pub pds_url: String,
    pub repo_did: String,
    pub forge_repo_url: Option<String>,
    pub clean_seeds: usize,
    pub rejected_hostile_seeds: Vec<String>,
    pub valid_deliveries: usize,
    pub valid_acceptances: usize,
    pub verified_garden: usize,
    pub remote_refs: usize,
    pub deliveries_matched_on_forge: Vec<String>,
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Fetch ATProto PDS records via `com.atproto.repo.listRecords` (`https://` or loopback `http://127.0.0.1` / `http://localhost`).
pub fn fetch_atproto_records(
    pds_url: &str,
    repo_did: &str,
    collection: &str,
    limit: usize,
) -> Result<Vec<serde_json::Value>, String> {
    let base = pds_url.trim().trim_end_matches('/');
    let ok_scheme = base.starts_with("https://")
        || base.starts_with("http://127.0.0.1")
        || base.starts_with("http://localhost");
    if !ok_scheme {
        return Err(format!("pds_url must be https:// or loopback http:// (got '{pds_url}')"));
    }
    if !is_valid_did(repo_did) {
        return Err(format!("invalid repo DID '{repo_did}'"));
    }
    let url = format!(
        "{base}/xrpc/com.atproto.repo.listRecords?repo={}&collection={}&limit={}",
        pct_encode(repo_did),
        pct_encode(collection),
        limit.clamp(1, 100)
    );
    let out = Command::new("curl")
        .args(["-sS", "--fail", "--max-time", "15", &url])
        .output()
        .map_err(|e| format!("curl listRecords failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ATProto listRecords {collection} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("parse listRecords JSON for {collection}: {e}"))?;
    let rows = val
        .get("records")
        .and_then(|r| r.as_array())
        .ok_or_else(|| format!("listRecords {collection} missing 'records' array"))?;
    Ok(rows
        .iter()
        .filter_map(|r| r.get("value").cloned())
        .collect())
}

/// Read live branch/PR refs from a Tangled knot or GitHub repo via `git ls-remote`
/// (`https://` forge URLs, or `file://` for offline tests).
pub fn fetch_tangled_git_refs(repo_url: &str) -> Result<Vec<ForgeGitRef>, String> {
    let trimmed = repo_url.trim();
    if !is_valid_forge_url(trimmed) && !trimmed.starts_with("file://") {
        return Err(format!("unsupported forge git URL '{repo_url}'"));
    }
    let out = Command::new("git")
        .args(["ls-remote", "--heads", "--refs", trimmed])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git ls-remote failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-remote failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut refs = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        let Some(sha) = parts.next() else {
            continue;
        };
        let Some(rname) = parts.next() else {
            continue;
        };
        if is_hex_len(sha, 7, 64) {
            refs.push(ForgeGitRef {
                commit_sha: sha.to_ascii_lowercase(),
                ref_name: rname.to_string(),
            });
        }
    }
    refs.sort_by(|a, b| a.ref_name.cmp(&b.ref_name));
    Ok(refs)
}

/// Event-driven single-pass sync from an ATProto PDS + optional Tangled/GitHub knot:
/// - fetches `com.swarmbook.wish.seed`, `com.swarmbook.lane.delivery`, and `com.swarmbook.concilium.acceptance`,
/// - filters hostile seeds via `scan_ask`,
/// - computes verified two-party garden entries (preventing self-forgery),
/// - optionally cross-checks delivered commit SHAs against live Tangled Git refs,
/// - writes clean JSON artifacts under `out_dir`.
pub fn sync_atproto_and_tangled(
    pds_url: &str,
    repo_did: &str,
    forge_repo_url: Option<&str>,
    out_dir: &Path,
) -> Result<SyncSummary, String> {
    let seed_vals = fetch_atproto_records(pds_url, repo_did, SEED_LEXICON, 100)?;
    let delivery_vals = fetch_atproto_records(pds_url, repo_did, DELIVERY_LEXICON, 100)?;
    let acceptance_vals = fetch_atproto_records(pds_url, repo_did, ACCEPTANCE_LEXICON, 100)?;

    let mut clean_seeds: Vec<WishSeed> = Vec::new();
    let mut rejected_hostile_seeds: Vec<String> = Vec::new();
    for v in seed_vals {
        let Ok(seed) = serde_json::from_value::<WishSeed>(v) else {
            continue;
        };
        match seed.validate() {
            Ok(report) if report.clean => clean_seeds.push(seed),
            Ok(_) => rejected_hostile_seeds.push(seed.at_uri()),
            Err(why) => {
                let scan = scan_ask(&format!("{}\n{}", seed.title, seed.spec_md));
                if !scan.clean || why.contains("hostile") {
                    rejected_hostile_seeds.push(seed.at_uri());
                }
            }
        }
    }

    let mut valid_deliveries: Vec<LaneDelivery> = Vec::new();
    for v in delivery_vals {
        if let Ok(d) = serde_json::from_value::<LaneDelivery>(v) {
            if d.validate().is_ok() {
                valid_deliveries.push(d);
            }
        }
    }

    let mut valid_acceptances: Vec<ConciliumAcceptance> = Vec::new();
    for v in acceptance_vals {
        if let Ok(a) = serde_json::from_value::<ConciliumAcceptance>(v) {
            if is_valid_did(&a.asker_did) {
                valid_acceptances.push(a);
            }
        }
    }

    let garden = verify_two_party_garden(&valid_deliveries, &valid_acceptances);

    let refs = match forge_repo_url {
        Some(url) => fetch_tangled_git_refs(url)?,
        None => Vec::new(),
    };
    let remote_shas: BTreeSet<&str> = refs.iter().map(|r| r.commit_sha.as_str()).collect();
    let deliveries_matched_on_forge: Vec<String> = valid_deliveries
        .iter()
        .filter(|d| remote_shas.contains(d.commit_sha.to_ascii_lowercase().as_str()))
        .map(|d| d.commit_sha.to_ascii_lowercase())
        .collect();

    fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    fs::write(
        out_dir.join("seeds.json"),
        serde_json::to_string_pretty(&clean_seeds).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write seeds.json: {e}"))?;
    fs::write(
        out_dir.join("deliveries.json"),
        serde_json::to_string_pretty(&valid_deliveries).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write deliveries.json: {e}"))?;
    fs::write(
        out_dir.join("acceptances.json"),
        serde_json::to_string_pretty(&valid_acceptances).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write acceptances.json: {e}"))?;
    fs::write(
        out_dir.join("garden.json"),
        serde_json::to_string_pretty(&garden).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write garden.json: {e}"))?;
    fs::write(
        out_dir.join("refs.json"),
        serde_json::to_string_pretty(&refs).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write refs.json: {e}"))?;

    let summary = SyncSummary {
        schema: "swarmgov/atproto-tangled-sync/v1".into(),
        pds_url: pds_url.trim().to_string(),
        repo_did: repo_did.trim().to_string(),
        forge_repo_url: forge_repo_url.map(|s| s.trim().to_string()),
        clean_seeds: clean_seeds.len(),
        rejected_hostile_seeds,
        valid_deliveries: valid_deliveries.len(),
        valid_acceptances: valid_acceptances.len(),
        verified_garden: garden.len(),
        remote_refs: refs.len(),
        deliveries_matched_on_forge,
    };
    fs::write(
        out_dir.join("sync_summary.json"),
        serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write sync_summary.json: {e}"))?;
    Ok(summary)
}
