//! Post-quantum ML-DSA-87 signed, content-addressed `git bundle` envelopes for multi-geography hands.
//!
//! Any contributor Nest packs `base_commit..commit_sha` into a content-addressed blob (`<store>/sha256/<hex>`),
//! stores its landing receipt blob beside it, signs the canonical envelope under `"swarmgov:lane:envelope:v1"`
//! with `swarmclock-sign` (ML-DSA-87 FIPS 204), and ships only hashes + blobs over `harmony-iroh` / R2.
//! Remote verifier Nests verify the PQ signature, blob hashes, `git bundle verify`, and exact `tree_sha`.

use swarmclock_sign::{hex, key_name, unhex, Signer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const ENVELOPE_DOMAIN: &str = "swarmgov:lane:envelope:v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneEnvelope {
    pub version: u32,
    pub swarm_id: String,
    pub branch: String,
    pub base_commit: String,
    pub commit_sha: String,
    pub tree_sha: String,
    pub bundle_sha256: String,
    pub receipt_sha256: String,
    #[serde(default)]
    pub trace_sha256: Option<String>,
    pub author_key_id: String,
    pub author_pubkey_hex: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnpackedLane {
    pub branch: String,
    pub commit_sha: String,
    pub tree_sha: String,
    pub author_key_id: String,
    pub receipt_text: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn git_out(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn blob_path(store: &Path, sha256: &str) -> PathBuf {
    store.join("sha256").join(sha256)
}

fn put_blob(store: &Path, bytes: &[u8]) -> Result<String, String> {
    let hash = sha256_hex(bytes);
    let dir = store.join("sha256");
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let dest = dir.join(&hash);
    if !dest.exists() {
        fs::write(&dest, bytes).map_err(|e| format!("write blob {}: {e}", dest.display()))?;
    }
    Ok(hash)
}

fn get_verified_blob(store: &Path, expected_sha256: &str) -> Result<Vec<u8>, String> {
    let path = blob_path(store, expected_sha256);
    let bytes =
        fs::read(&path).map_err(|e| format!("missing blob {}: {e}", path.display()))?;
    let actual = sha256_hex(&bytes);
    if actual != expected_sha256 {
        return Err(format!(
            "blob sha256 mismatch: expected {expected_sha256}, got {actual}"
        ));
    }
    Ok(bytes)
}

impl LaneEnvelope {
    /// Canonical domain-separated bytes signed by the contributor's ML-DSA-87 key.
    pub fn canonical_body(&self) -> Vec<u8> {
        format!(
            "v={}\nswarm={}\nbranch={}\nbase={}\ncommit={}\ntree={}\nbundle={}\nreceipt={}\ntrace={}\nauthor={}\n",
            self.version,
            self.swarm_id,
            self.branch,
            self.base_commit,
            self.commit_sha,
            self.tree_sha,
            self.bundle_sha256,
            self.receipt_sha256,
            self.trace_sha256.as_deref().unwrap_or(""),
            self.author_key_id
        )
        .into_bytes()
    }

    /// Verify ML-DSA-87 key identity and signature over the canonical envelope body.
    pub fn verify_signature(&self) -> Result<(), String> {
        let pubkey = unhex(&self.author_pubkey_hex)
            .ok_or_else(|| "author_pubkey_hex is invalid hex".to_string())?;
        let sig = unhex(&self.signature_hex)
            .ok_or_else(|| "signature_hex is invalid hex".to_string())?;
        let expected_id = hex(&key_name(&pubkey));
        if expected_id != self.author_key_id {
            return Err(format!(
                "author_key_id mismatch: envelope claims {}, pubkey hashes to {expected_id}",
                self.author_key_id
            ));
        }
        if !swarmclock_sign::verify(&pubkey, ENVELOPE_DOMAIN, &self.canonical_body(), &sig) {
            return Err("ML-DSA-87 envelope signature verification failed".to_string());
        }
        Ok(())
    }
}

/// Pack `base_commit..commit_sha` into a content-addressed `git bundle` + receipt blob and sign with ML-DSA-87.
#[allow(clippy::too_many_arguments)]
pub fn pack_bundle(
    repo: &Path,
    base_commit: &str,
    commit_sha: &str,
    receipt_path: &Path,
    trace_sha256: Option<String>,
    swarm_id: &str,
    branch: &str,
    blob_store: &Path,
    signer: &Signer,
) -> Result<LaneEnvelope, String> {
    let base_full = git_out(repo, &["rev-parse", "--verify", base_commit])?;
    let commit_full = git_out(repo, &["rev-parse", "--verify", commit_sha])?;
    let tree_full = git_out(repo, &["rev-parse", "--verify", &format!("{commit_full}^{{tree}}")])?;

    // Ensure branch ref points at commit_full inside the bundle using a temporary ref name.
    let tmp_bundle = std::env::temp_dir().join(format!(
        "swarmgov-lane-pack-{}-{}.bundle",
        std::process::id(),
        &commit_full[..12.min(commit_full.len())]
    ));
    let _ = fs::remove_file(&tmp_bundle);
    let range = format!("{base_full}..{commit_full}");
    let ref_name = format!("refs/heads/{branch}");
    // Create bundle carrying the range and branch ref.
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["bundle", "create"])
        .arg(&tmp_bundle)
        .arg(&range)
        .arg(&ref_name)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|e| format!("git bundle create: {e}"))?;
    if !status.status.success() {
        let _ = fs::remove_file(&tmp_bundle);
        return Err(format!(
            "git bundle create failed: {}",
            String::from_utf8_lossy(&status.stderr).trim()
        ));
    }

    let bundle_bytes = fs::read(&tmp_bundle).map_err(|e| format!("read bundle: {e}"))?;
    let _ = fs::remove_file(&tmp_bundle);
    let receipt_bytes =
        fs::read(receipt_path).map_err(|e| format!("read receipt {}: {e}", receipt_path.display()))?;

    let bundle_sha256 = put_blob(blob_store, &bundle_bytes)?;
    let receipt_sha256 = put_blob(blob_store, &receipt_bytes)?;

    let mut env = LaneEnvelope {
        version: 1,
        swarm_id: swarm_id.to_string(),
        branch: branch.to_string(),
        base_commit: base_full,
        commit_sha: commit_full,
        tree_sha: tree_full,
        bundle_sha256,
        receipt_sha256,
        trace_sha256,
        author_key_id: hex(&signer.key_name()),
        author_pubkey_hex: hex(signer.public_key()),
        signature_hex: String::new(),
    };
    let sig = signer
        .sign(ENVELOPE_DOMAIN, &env.canonical_body())
        .map_err(|e| format!("sign envelope: {e}"))?;
    env.signature_hex = hex(&sig);
    Ok(env)
}

/// Store a scrubbed `swarmtrace` blob content-addressed in `<store>/sha256/<hex>` and return its SHA-256 hex.
pub fn store_trace_blob(blob_store: &Path, trace_path: &Path) -> Result<String, String> {
    let bytes =
        fs::read(trace_path).map_err(|e| format!("read trace {}: {e}", trace_path.display()))?;
    if bytes.is_empty() {
        return Err(format!("trace file {} is empty", trace_path.display()));
    }
    put_blob(blob_store, &bytes)
}

/// Pack `base_commit..commit_sha` + receipt + scrubbed trace file into content-addressed blobs and sign with ML-DSA-87.
#[allow(clippy::too_many_arguments)]
pub fn pack_bundle_with_trace_file(
    repo: &Path,
    base_commit: &str,
    commit_sha: &str,
    receipt_path: &Path,
    trace_path: &Path,
    swarm_id: &str,
    branch: &str,
    blob_store: &Path,
    signer: &Signer,
) -> Result<LaneEnvelope, String> {
    let trace_sha = store_trace_blob(blob_store, trace_path)?;
    pack_bundle(
        repo,
        base_commit,
        commit_sha,
        receipt_path,
        Some(trace_sha),
        swarm_id,
        branch,
        blob_store,
        signer,
    )
}

/// Verify PQ signature + content-addressed blobs, validate bundle against `target_repo`, fetch commit,
/// and assert exact `commit_sha` and `tree_sha` match. If `trace_sha256` is set and present in `blob_store`,
/// verifies its SHA-256 digest too.
pub fn verify_and_unpack(
    envelope: &LaneEnvelope,
    blob_store: &Path,
    target_repo: &Path,
) -> Result<UnpackedLane, String> {
    if envelope.version != 1 {
        return Err(format!("unsupported envelope version {}", envelope.version));
    }
    envelope.verify_signature()?;
    let bundle_bytes = get_verified_blob(blob_store, &envelope.bundle_sha256)?;
    let receipt_bytes = get_verified_blob(blob_store, &envelope.receipt_sha256)?;
    if let Some(trace_sha) = envelope.trace_sha256.as_deref().filter(|s| !s.is_empty()) {
        match fs::read(blob_path(blob_store, trace_sha)) {
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if actual != trace_sha {
                    return Err(format!(
                        "trace blob sha256 mismatch: expected {trace_sha}, got {actual}"
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("read trace blob: {e}")),
        }
    }
    let receipt_text = String::from_utf8(receipt_bytes)
        .map_err(|e| format!("receipt blob is not UTF-8: {e}"))?;

    // Check target repo actually contains base_commit before verifying bundle
    git_out(target_repo, &["cat-file", "-e", &format!("{}^{{commit}}", envelope.base_commit)])
        .map_err(|_| format!("target repo lacks base_commit {}", envelope.base_commit))?;

    let bundle_file = blob_path(blob_store, &envelope.bundle_sha256);
    // Double-check bundle integrity via git bundle verify
    let _ = bundle_bytes;
    git_out(
        target_repo,
        &["bundle", "verify", bundle_file.to_str().ok_or("non-utf8 path")?],
    )?;

    let refspec = format!(
        "refs/heads/{}:refs/remotes/swarmgov-lane/{}",
        envelope.branch, envelope.branch
    );
    git_out(
        target_repo,
        &[
            "fetch",
            "--no-tags",
            bundle_file.to_str().ok_or("non-utf8 path")?,
            &refspec,
        ],
    )?;

    let fetched_commit = git_out(
        target_repo,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/swarmgov-lane/{}", envelope.branch),
        ],
    )?;
    if fetched_commit != envelope.commit_sha {
        return Err(format!(
            "unpacked commit mismatch: expected {}, got {fetched_commit}",
            envelope.commit_sha
        ));
    }
    let fetched_tree = git_out(
        target_repo,
        &["rev-parse", "--verify", &format!("{fetched_commit}^{{tree}}")],
    )?;
    if fetched_tree != envelope.tree_sha {
        return Err(format!(
            "unpacked tree_sha mismatch: expected {}, got {fetched_tree}",
            envelope.tree_sha
        ));
    }

    Ok(UnpackedLane {
        branch: envelope.branch.clone(),
        commit_sha: fetched_commit,
        tree_sha: fetched_tree,
        author_key_id: envelope.author_key_id.clone(),
        receipt_text,
    })
}
