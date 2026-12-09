// THE FOLLOWER (SWARM-MODE AND SOLO-MODE ARE SPLIT, Dec 8 2026): the swarm's newest seal among main's landings since production, and the
// command once on it. Its four ways, pure (follow_plan) and through the binary on a scratch repository (no chain is reached: the road's node is
// this machine's closed port).
use swarmgov_seal::{fill, follow_plan, Follow};
use std::path::{Path, PathBuf};
use std::process::Command;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn no_road_says_only_and_asks_nothing() {
    let f = follow_plan(false, &s(&[A]), None, |_| false, |_| panic!("no road: the seal is not asked"));
    assert!(matches!(&f, Follow::SayOnly(w) if w.contains("SAY-ONLY UNTIL A ROAD IS NAMED")), "{f:?}");
}

#[test]
fn nothing_new_runs_nothing() {
    assert_eq!(follow_plan(true, &[], Some(A), |_| false, |_| panic!("no landing: the seal is not asked")), Follow::Nothing("no landing of main since production".into()));
    assert_eq!(follow_plan(true, &s(&[B]), Some(A), |_| false, |_| Ok(Err("none of the 1 commit read is sealed RATUM by polis 1".into()))), Follow::Nothing("none of the 1 commit read is sealed RATUM by polis 1".into()));
    assert!(matches!(follow_plan(true, &s(&[B, A]), Some(A), |_| false, |_| Ok(Ok(A.into()))), Follow::Nothing(w) if w.contains("which production holds")), "the seal names production's own commit");
    assert!(matches!(follow_plan(true, &s(&[B]), Some(A), |c| c == B, |_| Ok(Ok(B.into()))), Follow::Nothing(_)), "production already holds the sealed commit");
}

#[test]
fn a_newer_sealed_commit_is_followed_once() {
    let mut asked = 0;
    let f = follow_plan(true, &s(&[B, A]), None, |_| false, |cs| {
        asked += 1;
        assert_eq!(cs, s(&[B, A]).as_slice(), "the commits newest first");
        Ok(Ok(B.into()))
    });
    assert_eq!((f, asked), (Follow::Ship(B.into()), 1));
    assert_eq!(fill(&s(&["ship", "--commit", "{commit}", "--by", "the swarm's seal at {commit}"]), B), s(&["ship", "--commit", B, "--by", &format!("the swarm's seal at {B}")]));
}

#[test]
fn a_seal_not_read_runs_nothing() {
    assert_eq!(follow_plan(true, &s(&[B]), Some(A), |_| false, |_| Err("getMultipleAccounts: refused".into())), Follow::NotRead("getMultipleAccounts: refused".into()));
}

// through the binary
fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_swarmgov-seal")
}
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("swarmgov-seal-follow-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn git(d: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(d).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}
/// a repository with main two commits long, production at the first; a road to this machine's closed port; the command a marker's touch
fn house(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let d = scratch(name);
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&repo, &["update-ref", "refs/heads/green", "HEAD"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let road = d.join("road.json");
    std::fs::write(&road, r#"{"rpc":"http://127.0.0.1:1","program":"AJdsmjxQjHnBxDEdRxwEk2UMRW7bgNmvEMUwMziRTyab","polis":1}"#).unwrap();
    (repo, road, d.join("ran"))
}
fn follow(args: &[&str], marker: &Path) -> std::process::Output {
    let mut a: Vec<String> = s(&["follow"]);
    a.extend(s(args));
    a.extend(s(&["--", "/usr/bin/touch", marker.to_str().unwrap()]));
    Command::new(bin()).args(&a).output().unwrap()
}

#[test]
fn the_binary_says_one_line_with_no_road() {
    let (repo, _, ran) = house("no-road");
    let o = follow(&["--repo", repo.to_str().unwrap()], &ran);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.contains("SAY-ONLY UNTIL A ROAD IS NAMED") && o.stderr.is_empty(), "{out}");
    assert!(!ran.exists(), "nothing runs");
}

#[test]
fn the_binary_with_nothing_new_says_only_its_json() {
    let (repo, road, ran) = house("nothing-new");
    git(&repo, &["update-ref", "refs/heads/green", "main"]);
    let o = follow(&["--road", road.to_str().unwrap(), "--repo", repo.to_str().unwrap()], &ran);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!((v["followed"].as_bool(), v["why"].as_str()), (Some(false), Some("no landing of main since production")));
    assert!(!ran.exists());
}

#[test]
fn the_binary_runs_nothing_when_the_seal_is_not_read() {
    let (repo, road, ran) = house("not-read");
    let o = follow(&["--road", road.to_str().unwrap(), "--repo", repo.to_str().unwrap(), "--json"], &ran);
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(2), "{out} {err}");
    assert!(err.contains("NOT READ"), "the reason is said: {err}");
    let v: serde_json::Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!((v["followed"].as_bool(), v["read"].as_bool()), (Some(false), Some(false)));
    assert!(!ran.exists(), "nothing runs");
    // a road that names proposers is not read either
    std::fs::write(&road, r#"{"rpc":"http://127.0.0.1:1","program":"AJdsmjxQjHnBxDEdRxwEk2UMRW7bgNmvEMUwMziRTyab","polis":1,"proposers":[]}"#).unwrap();
    let o = follow(&["--road", road.to_str().unwrap(), "--repo", repo.to_str().unwrap()], &ran);
    assert_eq!(o.status.code(), Some(2));
    assert!(!ran.exists());
}

#[test]
fn the_binary_wants_a_command() {
    let o = Command::new(bin()).args(["follow", "--road", "x"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
}
