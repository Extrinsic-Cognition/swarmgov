#![cfg(feature = "hand")]

use std::io::Write;
use std::process::{Command, Output, Stdio};

use swarmgov_stake::{address, book_of, count, replay, Book, Snapshot};
use serde_json::{json, Value};

fn observed(epoch: u64, holders: Value, fee_tokens: u64) -> Value {
    json!({
        "epoch": epoch,
        "total_lamports": 1000,
        "pool_token_supply": 1000,
        "holders": holders,
        "fee_tokens": fee_tokens,
    })
}

fn preview(pool: &str, history: &Value) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_harmony-stake"))
        .args(["replay", pool])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(history.to_string().as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn replay_counts_a_holder_seen_only_inside_the_gap() {
    let pool = address(&[8; 32]);
    let first = Snapshot {
        epoch: 5,
        total_lamports: 1000,
        pool_token_supply: 1000,
        holders: [("resident".to_string(), 100)].into(),
    };
    let last = Snapshot { epoch: 8, ..first.clone() };
    let baseline = count(&Book::new(&pool), &first, 0).unwrap();
    let collapsed = count(&baseline, &last, 300).unwrap();
    assert_eq!(collapsed.stakers["resident"].light, 300);
    assert!(!collapsed.stakers.contains_key("visitor"));

    let history = json!({"pool": pool, "epochs": [
        observed(5, json!({"resident": 100}), 0),
        observed(6, json!({"resident": 100, "visitor": 100}), 100),
        observed(7, json!({"resident": 100, "visitor": 100}), 100),
        observed(8, json!({"resident": 100}), 100),
    ]});
    let out = preview(&pool, &history);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let book = book_of(&serde_json::from_slice(&out.stdout).unwrap(), &pool).unwrap();
    assert_eq!(book.counted, 3);
    assert_eq!(book.stakers["visitor"].epochs, 1);
    assert_eq!(book.stakers["visitor"].light, 50);
    assert_eq!(book.stakers["resident"].light, 250);
    assert_eq!(book.fee_lamports, 300);
    assert_eq!(book.dust, 0);

    let mut remaining = history;
    remaining["epochs"].as_array_mut().unwrap().remove(0);
    assert_eq!(replay(baseline, &remaining).unwrap(), book);
}

#[test]
fn replay_refuses_a_missing_epoch_without_emitting_a_partial_book() {
    let pool = address(&[8; 32]);
    let history = json!({"pool": pool, "epochs": [
        observed(5, json!({}), 0),
        observed(6, json!({}), 100),
        observed(8, json!({}), 100),
    ]});
    let out = preview(&pool, &history);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected the epoch after 6, got 8"));
}
