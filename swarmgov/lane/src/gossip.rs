//! Multi-Nest Ballot Gossip Collector with ML-DSA-87 post-quantum signature verification,
//! equivocation detection, and `CONTRA` catch-proof tracking.
//!
//! Reads `*.json` ballot drops across any number of remote peer sync directories (e.g. `harmony-iroh`
//! synced folders or `swarmgov-lane serve` HTTP intake), verifies ML-DSA-87 signatures (`swarmclock-sign`),
//! deduplicates identical `(release, voter, choice)` ballots, disqualifies conflicting double-votes
//! by the same voter on the same release, and emits crank-ready aggregated ballots.

use swarmclock_sign::{hex, key_name, unhex, Signer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const BALLOT_DOMAIN: &str = "swarmgov:lane:ballot:v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BallotRecord {
    pub release: String,
    pub commit: String,
    pub voter: String,
    pub choice: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub proof_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_clause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precedent_id: Option<String>,
    #[serde(default)]
    pub voter_key_id: Option<String>,
    #[serde(default)]
    pub voter_pubkey_hex: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
}

impl BallotRecord {
    /// Canonical domain-separated body signed by the reviewer's ML-DSA-87 key.
    /// Legacy ballots without Concilium visual/precedent fields keep their exact v1 byte layout.
    pub fn canonical_body(&self) -> Vec<u8> {
        let choice = normalize_choice(&self.choice).unwrap_or(&self.choice);
        let mut s = format!(
            "v=1\nrelease={}\ncommit={}\nvoter={}\nchoice={}\nreason={}\nproof={}\nkey_id={}\n",
            self.release,
            self.commit,
            self.voter,
            choice,
            self.reason,
            self.proof_sha256.as_deref().unwrap_or(""),
            self.voter_key_id.as_deref().unwrap_or("")
        );
        if self.screen_sha256.is_some()
            || self.value_clause.is_some()
            || self.precedent_id.is_some()
        {
            s.push_str(&format!(
                "screen={}\nvalue_clause={}\nprecedent={}\n",
                self.screen_sha256.as_deref().unwrap_or(""),
                self.value_clause.as_deref().unwrap_or(""),
                self.precedent_id.as_deref().unwrap_or("")
            ));
        }
        s.into_bytes()
    }

    /// Sign this ballot with the reviewer's post-quantum ML-DSA-87 `Signer`.
    pub fn sign_pq(&mut self, signer: &Signer) -> Result<(), String> {
        let normalized = normalize_choice(&self.choice)
            .ok_or_else(|| format!("invalid ballot choice '{}'", self.choice))?;
        self.choice = normalized.to_string();
        self.voter_key_id = Some(hex(&signer.key_name()));
        self.voter_pubkey_hex = Some(hex(signer.public_key()));
        let sig = signer
            .sign(BALLOT_DOMAIN, &self.canonical_body())
            .map_err(|e| format!("sign ballot: {e}"))?;
        self.signature = Some(hex(&sig));
        Ok(())
    }

    /// Verify ML-DSA-87 signature and key binding; if `keyring` is provided, requires `voter` to
    /// be registered and its `voter_key_id` (or `voter_pubkey_hex`) to match the keyring entry.
    pub fn verify_pq(&self, keyring: Option<&BTreeMap<String, String>>) -> Result<(), String> {
        if normalize_choice(&self.choice).is_none() {
            return Err(format!("invalid choice '{}'", self.choice));
        }
        let pubkey_hex = self
            .voter_pubkey_hex
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing voter_pubkey_hex".to_string())?;
        let sig_hex = self
            .signature
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing ML-DSA-87 signature".to_string())?;
        let key_id = self
            .voter_key_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing voter_key_id".to_string())?;

        let pubkey = unhex(pubkey_hex).ok_or_else(|| "voter_pubkey_hex is invalid hex".to_string())?;
        let sig = unhex(sig_hex).ok_or_else(|| "signature is invalid hex".to_string())?;
        let computed_id = hex(&key_name(&pubkey));
        if computed_id != key_id {
            return Err(format!(
                "voter_key_id mismatch: ballot claims {key_id}, pubkey hashes to {computed_id}"
            ));
        }
        if let Some(ring) = keyring {
            let Some(expected) = ring.get(&self.voter) else {
                return Err(format!("voter '{}' is not registered in keyring", self.voter));
            };
            if expected != key_id && expected != pubkey_hex {
                return Err(format!(
                    "voter '{}' key mismatch: expected keyring entry {}, got {key_id}",
                    self.voter, expected
                ));
            }
        }
        if !swarmclock_sign::verify(&pubkey, BALLOT_DOMAIN, &self.canonical_body(), &sig) {
            return Err("ML-DSA-87 ballot signature verification failed".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct GossipPolicy {
    /// When true, every ballot MUST carry a valid ML-DSA-87 signature (unsigned ballots are rejected).
    /// Even when false, any ballot carrying `voter_pubkey_hex` + `signature` is still verified and
    /// rejected if tampered!
    pub require_pq_signature: bool,
    /// Optional map of `voter -> expected_key_id_or_pubkey_hex`.
    pub keyring: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectedBallots {
    pub release: String,
    pub commit: String,
    pub pro_count: usize,
    pub contra_count: usize,
    pub abstain_count: usize,
    pub equivocations: Vec<String>,
    #[serde(default)]
    pub rejected_ballots: Vec<String>,
    pub catch_proofs: Vec<String>,
    #[serde(default)]
    pub screen_proofs: Vec<String>,
    pub ballots: Vec<BallotRecord>,
}

pub fn normalize_choice(s: &str) -> Option<&'static str> {
    match s.trim().to_ascii_uppercase().as_str() {
        "PRO" => Some("PRO"),
        "CONTRA" => Some("CONTRA"),
        "ABSTAIN" | "ABSTENTIO" => Some("ABSTAIN"),
        _ => None,
    }
}

/// Collect, deduplicate, and equivocation-check ballots from one or more gossip directories.
/// Verifies any present ML-DSA-87 signatures; use `collect_ballots_with_policy` to enforce strict PQ-only.
pub fn collect_ballots(dirs: &[&Path]) -> Result<Vec<CollectedBallots>, String> {
    collect_ballots_with_policy(dirs, &GossipPolicy::default())
}

/// Collect, verify (per `GossipPolicy`), deduplicate, and equivocation-check ballots.
pub fn collect_ballots_with_policy(
    dirs: &[&Path],
    policy: &GossipPolicy,
) -> Result<Vec<CollectedBallots>, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        let entries = fs::read_dir(dir)
            .map_err(|e| format!("read gossip dir {}: {e}", dir.display()))?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().is_some_and(|e| e == "json") {
                files.push(p);
            }
        }
    }
    files.sort();

    // Group by release hash -> (commit, voter -> Vec<BallotRecord>, rejected)
    let mut by_release: BTreeMap<String, (String, BTreeMap<String, Vec<BallotRecord>>, Vec<String>)> =
        BTreeMap::new();

    for path in files {
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("read ballot {}: {e}", path.display()))?;
        let val: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("parse ballot {}: {e}", path.display()))?;
        let rows: Vec<&Value> = if let Some(arr) = val.as_array() {
            arr.iter().collect()
        } else if let Some(arr) = val.get("signatures").and_then(Value::as_array) {
            arr.iter().collect()
        } else if val.is_object() {
            vec![&val]
        } else {
            Vec::new()
        };

        for row in rows {
            let Some(commit) = row.get("commit").and_then(Value::as_str) else {
                continue;
            };
            let release = row
                .get("release")
                .and_then(Value::as_str)
                .unwrap_or(commit)
                .to_string();
            let Some(voter) = row
                .get("voter")
                .or_else(|| row.get("reviewer"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Some(choice_raw) = row.get("choice").and_then(Value::as_str) else {
                continue;
            };
            let Some(choice) = normalize_choice(choice_raw) else {
                continue;
            };
            let reason = row
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let proof_sha256 = row
                .get("proof_sha256")
                .and_then(Value::as_str)
                .map(str::to_string);
            let screen_sha256 = row
                .get("screen_sha256")
                .and_then(Value::as_str)
                .map(str::to_string);
            let value_clause = row
                .get("value_clause")
                .and_then(Value::as_str)
                .map(str::to_string);
            let precedent_id = row
                .get("precedent_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let voter_key_id = row
                .get("voter_key_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let voter_pubkey_hex = row
                .get("voter_pubkey_hex")
                .and_then(Value::as_str)
                .map(str::to_string);
            let signature = row
                .get("signature")
                .and_then(Value::as_str)
                .map(str::to_string);

            let rec = BallotRecord {
                release: release.clone(),
                commit: commit.to_string(),
                voter: voter.to_string(),
                choice: choice.to_string(),
                reason,
                proof_sha256,
                screen_sha256,
                value_clause,
                precedent_id,
                voter_key_id,
                voter_pubkey_hex,
                signature,
            };

            let entry = by_release
                .entry(release.clone())
                .or_insert_with(|| (commit.to_string(), BTreeMap::new(), Vec::new()));

            let has_pq_fields = rec.voter_pubkey_hex.is_some() || rec.voter_key_id.is_some();
            if policy.require_pq_signature || has_pq_fields {
                if let Err(err) = rec.verify_pq(policy.keyring.as_ref()) {
                    entry.2.push(format!("{voter}: {err}"));
                    continue;
                }
            }

            entry.1.entry(voter.to_string()).or_default().push(rec);
        }
    }

    let mut out = Vec::with_capacity(by_release.len());
    for (release, (commit, by_voter, rejected_ballots)) in by_release {
        let mut pro_count = 0usize;
        let mut contra_count = 0usize;
        let mut abstain_count = 0usize;
        let mut equivocations = Vec::new();
        let mut catch_proofs: BTreeSet<String> = BTreeSet::new();
        let mut screen_proofs: BTreeSet<String> = BTreeSet::new();
        let mut ballots = Vec::new();

        for (voter, recs) in by_voter {
            let distinct_choices: BTreeSet<&str> = recs.iter().map(|r| r.choice.as_str()).collect();
            if distinct_choices.len() > 1 {
                // Equivocating voter signed conflicting choices on the same release: disqualify ballot!
                equivocations.push(voter);
                continue;
            }
            let mut chosen = recs[0].clone();
            if chosen.proof_sha256.is_none() {
                chosen.proof_sha256 = recs.iter().find_map(|r| r.proof_sha256.clone());
            }
            if let Some(s) = &chosen.screen_sha256 {
                screen_proofs.insert(s.clone());
            }
            match chosen.choice.as_str() {
                "PRO" => pro_count += 1,
                "CONTRA" => {
                    contra_count += 1;
                    if let Some(p) = &chosen.proof_sha256 {
                        catch_proofs.insert(p.clone());
                    }
                }
                "ABSTAIN" => abstain_count += 1,
                _ => {}
            }
            ballots.push(chosen);
        }

        out.push(CollectedBallots {
            release,
            commit,
            pro_count,
            contra_count,
            abstain_count,
            equivocations,
            rejected_ballots,
            catch_proofs: catch_proofs.into_iter().collect(),
            screen_proofs: screen_proofs.into_iter().collect(),
            ballots,
        });
    }

    Ok(out)
}
