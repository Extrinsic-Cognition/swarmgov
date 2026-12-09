//! Swarmbook Review Surface (`build_review_board` + zero-JS HTML/JSON renderer).
//!
//! Displays the Swarmbook split cleanly:
//! 1. Open remote lanes (`LaneEnvelope` + gossip `PRO`/`CONTRA`/`ABSTAIN` quorum + catch proofs)
//! 2. Builders leaderboard (Doing PRs — `BuilderRep`, `CitationRep`, surviving lanes)
//! 3. Reviewers leaderboard (Reviewing PRs — `ReviewerRep`, `CONTRA` catches, rubber-stamp flags)

use crate::envelope::LaneEnvelope;
use crate::gossip::CollectedBallots;
use swarmgov_rep::{AgentScore, FoldState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenLaneView {
    pub swarm_id: String,
    pub branch: String,
    pub commit_sha: String,
    pub author_key_id: String,
    pub bundle_sha256: String,
    pub trace_sha256: Option<String>,
    pub pro_count: usize,
    pub contra_count: usize,
    pub abstain_count: usize,
    pub equivocations: usize,
    pub catch_proofs: Vec<String>,
    #[serde(default)]
    pub screen_proofs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub value_clauses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub precedent_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewBoard {
    pub epoch: u64,
    pub state_sha256: String,
    pub open_lanes: Vec<OpenLaneView>,
    pub builders: Vec<AgentScore>,
    pub reviewers: Vec<AgentScore>,
}

pub fn build_review_board(
    state: &FoldState,
    envelopes: &[LaneEnvelope],
    collected: &[CollectedBallots],
) -> ReviewBoard {
    let mut ballots_by_commit: BTreeMap<&str, &CollectedBallots> = BTreeMap::new();
    for c in collected {
        ballots_by_commit.insert(c.commit.as_str(), c);
    }

    let mut open_lanes: Vec<OpenLaneView> = envelopes
        .iter()
        .map(|e| {
            let b = ballots_by_commit.get(e.commit_sha.as_str()).copied();
            OpenLaneView {
                swarm_id: e.swarm_id.clone(),
                branch: e.branch.clone(),
                commit_sha: e.commit_sha.clone(),
                author_key_id: e.author_key_id.clone(),
                bundle_sha256: e.bundle_sha256.clone(),
                trace_sha256: e.trace_sha256.clone(),
                pro_count: b.map(|x| x.pro_count).unwrap_or(0),
                contra_count: b.map(|x| x.contra_count).unwrap_or(0),
                abstain_count: b.map(|x| x.abstain_count).unwrap_or(0),
                equivocations: b.map(|x| x.equivocations.len()).unwrap_or(0),
                catch_proofs: b.map(|x| x.catch_proofs.clone()).unwrap_or_default(),
                screen_proofs: b.map(|x| x.screen_proofs.clone()).unwrap_or_default(),
                value_clauses: b
                    .map(|x| {
                        let mut v: Vec<String> = x
                            .ballots
                            .iter()
                            .filter_map(|r| r.value_clause.clone())
                            .collect();
                        v.sort();
                        v.dedup();
                        v
                    })
                    .unwrap_or_default(),
                precedent_ids: b
                    .map(|x| {
                        let mut v: Vec<String> = x
                            .ballots
                            .iter()
                            .filter_map(|r| r.precedent_id.clone())
                            .collect();
                        v.sort();
                        v.dedup();
                        v
                    })
                    .unwrap_or_default(),
                pr_url: None,
                at_uri: None,
            }
        })
        .collect();
    open_lanes.sort_by(|a, b| a.branch.cmp(&b.branch).then_with(|| a.commit_sha.cmp(&b.commit_sha)));

    let mut builders: Vec<AgentScore> = state.agents.values().cloned().collect();
    builders.sort_by(|a, b| {
        b.builder_rep
            .total_cmp(&a.builder_rep)
            .then_with(|| a.agent.cmp(&b.agent))
    });

    let mut reviewers: Vec<AgentScore> = state.agents.values().cloned().collect();
    reviewers.sort_by(|a, b| {
        b.reviewer_rep
            .total_cmp(&a.reviewer_rep)
            .then_with(|| a.agent.cmp(&b.agent))
    });

    ReviewBoard {
        epoch: state.epoch,
        state_sha256: state.state_sha256.clone(),
        open_lanes,
        builders,
        reviewers,
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Render a standalone zero-JS HTML snapshot of the Swarmbook review surface.
pub fn render_html(board: &ReviewBoard) -> String {
    let mut out = String::new();
    out.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Swarmbook Review Surface</title><style>body{font-family:system-ui,sans-serif;background:#0e1014;color:#e7ecf2;margin:24px}h1,h2{margin:16px 0 8px}table{border-collapse:collapse;width:100%;margin-bottom:24px}th,td{border:1px solid #2a3140;padding:8px 10px;text-align:left;font-size:13px}th{background:#171c26}.ok{color:#5ad487}.bad{color:#ff6b6b}code{font-family:ui-monospace,monospace}</style></head><body>");
    out.push_str(&format!(
        "<h1>Swarmbook Review Surface</h1><p>Epoch <strong>{}</strong> &middot; State <code>{}</code></p>",
        board.epoch,
        esc(&board.state_sha256[..16.min(board.state_sha256.len())])
    ));

    out.push_str("<h2>Open Remote Lanes</h2><table><thead><tr><th>Swarm</th><th>Branch</th><th>Commit / PR</th><th>Trace</th><th>Author Key</th><th>PRO / CONTRA / ABSTAIN</th><th>Concilium Proofs</th></tr></thead><tbody>");
    for l in &board.open_lanes {
        let commit_cell = match &l.pr_url {
            Some(url) if url.starts_with("https://") => format!(
                "<a href=\"{}\" target=\"_blank\" rel=\"noopener\"><code>{}</code> &#8599;</a>",
                esc(url),
                esc(&l.commit_sha[..12.min(l.commit_sha.len())])
            ),
            _ => format!("<code>{}</code>", esc(&l.commit_sha[..12.min(l.commit_sha.len())])),
        };
        let trace_cell = match &l.trace_sha256 {
            Some(t) if !t.is_empty() => format!("<code>{}</code>", esc(&t[..12.min(t.len())])),
            _ => "&mdash;".to_string(),
        };
        let mut proofs = Vec::new();
        if !l.screen_proofs.is_empty() {
            let short: Vec<String> = l
                .screen_proofs
                .iter()
                .map(|s| s[..12.min(s.len())].to_string())
                .collect();
            proofs.push(format!("screen: {}", short.join(", ")));
        }
        if !l.value_clauses.is_empty() {
            proofs.push(format!("value: {}", l.value_clauses.join("; ")));
        }
        if !l.precedent_ids.is_empty() {
            proofs.push(format!("precedent: {}", l.precedent_ids.join(", ")));
        }
        if !l.catch_proofs.is_empty() {
            proofs.push(format!("catch: {}", l.catch_proofs.join(", ")));
        }
        out.push_str(&format!(
            "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td><td><code>{}</code></td><td><span class=\"ok\">{}</span> / <span class=\"bad\">{}</span> / {} (eq {})</td><td>{}</td></tr>",
            esc(&l.swarm_id),
            esc(&l.branch),
            commit_cell,
            trace_cell,
            esc(&l.author_key_id[..12.min(l.author_key_id.len())]),
            l.pro_count,
            l.contra_count,
            l.abstain_count,
            l.equivocations,
            esc(&proofs.join(" | "))
        ));
    }
    out.push_str("</tbody></table>");

    out.push_str("<h2>Reviewers (Reviewing PRs &mdash; Swarmbook Core)</h2><table><thead><tr><th>Reviewer</th><th>ReviewerRep</th><th>PRO Good</th><th>CONTRA Catches</th><th>Rubber-Stamps</th><th>SWQoS</th></tr></thead><tbody>");
    for r in &board.reviewers {
        out.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{:.3}</td><td>{}</td><td class=\"ok\">{}</td><td class=\"bad\">{}</td><td>{:.3}</td></tr>",
            esc(&r.agent),
            r.reviewer_rep,
            r.reviews_pro_good,
            r.reviews_contra_catch,
            r.reviews_pro_bad,
            r.swqos_weight
        ));
    }
    out.push_str("</tbody></table>");

    out.push_str("<h2>Builders (Doing PRs &mdash; Trailblazing)</h2><table><thead><tr><th>Builder</th><th>BuilderRep</th><th>CitationRep</th><th>Surviving</th><th>Broken</th><th>SWQoS</th></tr></thead><tbody>");
    for b in &board.builders {
        out.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{:.3}</td><td>{:.3}</td><td class=\"ok\">{}</td><td class=\"bad\">{}</td><td>{:.3}</td></tr>",
            esc(&b.agent),
            b.builder_rep,
            b.citation_rep,
            b.surviving_lanes,
            b.broken_lanes,
            b.swqos_weight
        ));
    }
    out.push_str("</tbody></table></body></html>");
    out
}
