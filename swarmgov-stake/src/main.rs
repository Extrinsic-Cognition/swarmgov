//! THE HAND of harmony-stake: it reads a Solana node and says what the law (lib.rs) makes of it. It signs nothing and sends nothing; the one
//! thing it writes is a book's file, and only with --write.
//!
//!   harmony-stake read  <pool> --rpc <url> [--epoch N]
//!       the pool as the chain holds it, and the yield minted in that epoch (the current one when none is named)
//!   harmony-stake count <pool> --rpc <url> --book <file> [--except <owner>]... [--write]
//!       one more read laid on the pool's book: who held from the last read to this one, and their share of the yield since
//!   harmony-stake replay <pool> [--book <file>] < history.json
//!       preview a book from consecutive observed epochs without contacting a node or writing a book
//!   harmony-stake observe <pool> --rpc <url> [--except <owner>]...
//!       capture one finalized pool snapshot and its epoch fee for replay
//!   harmony-stake row   <pool> --rpc <url> --tank <name> --sol-usd <price> [--epoch N]
//!       that epoch's yield as the one refill row the tanks' ledger takes for it (said, never written: a refill is his hand)
//!
//! The node is the caller's word (--rpc): no address of any is kept here.

use std::collections::BTreeMap;
use std::io;
use std::process::ExitCode;
use std::time::Duration;

use swarmgov_stake::*;
use serde_json::{json, Value};

/// The classic token program: its accounts are all 165 bytes, so the node can filter by size.
const TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";

struct Node {
    url: String,
    http: ureq::Agent,
}

impl Node {
    fn ask(&self, method: &str, params: Value) -> Result<Value, String> {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let mut last = String::new();
        for attempt in 0..4u64 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            let sent = self.http.post(&self.url).header("content-type", "application/json").send(body.as_str());
            let text = match sent {
                Ok(mut r) => match r.body_mut().with_config().limit(256 << 20).read_to_string() {
                    Ok(t) => t,
                    Err(e) => {
                        last = format!("{method}: {e}");
                        continue;
                    }
                },
                Err(e) => {
                    last = format!("{method}: {e}");
                    continue;
                }
            };
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    last = format!("{method}: not JSON ({e})");
                    continue;
                }
            };
            if let Some(e) = v.get("error") {
                last = format!("{method}: the node refused: {e}");
                continue;
            }
            return v.get("result").cloned().ok_or_else(|| format!("{method}: no result"));
        }
        Err(last)
    }
}

/// The cluster's schedule, the pool and the program that owns it.
struct Chain {
    pool_slot: Option<u64>,
    schedule: Schedule,
    program: String,
    pool: Pool,
}

fn chain(ask: &impl Fn(&str, Value) -> Result<Value, String>, pool: &str) -> Result<Chain, String> {
    let s = ask("getEpochSchedule", json!([]))?;
    let num = |k: &str| s.get(k).and_then(Value::as_u64).ok_or(format!("getEpochSchedule: no {k}"));
    let schedule = Schedule { slots_per_epoch: num("slotsPerEpoch")?, first_normal_epoch: num("firstNormalEpoch")?, first_normal_slot: num("firstNormalSlot")? };
    let a = ask("getAccountInfo", json!([pool, { "encoding": "base64", "commitment": "finalized" }]))?;
    let v = a.get("value").filter(|v| !v.is_null()).ok_or(format!("no account at {pool}"))?;
    let program = v.get("owner").and_then(Value::as_str).ok_or("the account has no owner")?.to_string();
    let bytes = v.pointer("/data/0").and_then(Value::as_str).and_then(base64_of).ok_or("the account's bytes did not come as base64")?;
    let pool_slot = a.pointer("/context/slot").and_then(Value::as_u64);
    Ok(Chain { pool_slot, schedule, program, pool: pool_of(&bytes).map_err(|e| e.to_string())? })
}

/// The pool tokens minted as the fee in every epoch from `first` to `last`, both counted: the fee account's signatures back to `first`'s first
/// slot, one transaction read for each inside the span.
fn fee_between(ask: &impl Fn(&str, Value) -> Result<Value, String>, c: &Chain, pool: &str, first: u64, last: u64, through_slot: Option<u64>) -> Result<(u64, usize), String> {
    let fee_account = address(&c.pool.manager_fee_account);
    let (from, _) = c.schedule.slots_of(first).map_err(|e| e.to_string())?;
    let (_, to) = c.schedule.slots_of(last).map_err(|e| e.to_string())?;
    let to = through_slot.map_or(to, |slot| to.min(slot));
    let (mut tokens, mut read, mut before): (u64, usize, Option<String>) = (0, 0, None);
    loop {
        let mut opts = json!({ "limit": 1000 });
        if let Some(slot) = through_slot {
            opts["commitment"] = json!("finalized");
            opts["minContextSlot"] = json!(slot);
        }
        if let Some(b) = &before {
            opts["before"] = json!(b);
        }
        let page = ask("getSignaturesForAddress", json!([fee_account, opts]))?;
        let page = page.as_array().ok_or("getSignaturesForAddress: not a list")?;
        let mut done = page.len() < 1000;
        for s in page {
            let slot = s.get("slot").and_then(Value::as_u64).ok_or("a signature without its slot")?;
            let sig = s.get("signature").and_then(Value::as_str).ok_or("a signature without itself")?;
            before = Some(sig.to_string());
            if slot < from {
                done = true;
                break;
            }
            if slot > to || !s.get("err").map_or(true, Value::is_null) {
                continue;
            }
            let tx = ask("getTransaction", json!([sig, { "encoding": "jsonParsed", "commitment": "finalized", "maxSupportedTransactionVersion": 0 }]))?;
            if through_slot.is_some() && (tx["slot"].as_u64() != Some(slot) || !tx["meta"].is_object()) {
                return Err(format!("fee account transaction {sig} is unavailable at slot {slot}"));
            }
            read += 1;
            for m in fee_mints(&tx, &c.program, pool, &fee_account) {
                tokens = tokens.saturating_add(m.tokens);
            }
        }
        if done {
            return Ok((tokens, read));
        }
    }
}

/// Every token account of the pool's mint: (the account, its owner, its amount). The node sends 40 bytes of each.
fn token_accounts(ask: &impl Fn(&str, Value) -> Result<Value, String>, c: &Chain, at_slot: Option<u64>) -> Result<Vec<(String, String, u64)>, String> {
    let program = address(&c.pool.token_program);
    let mut filters = vec![json!({ "memcmp": { "offset": 0, "bytes": address(&c.pool.pool_mint) } })];
    if program == TOKEN_PROGRAM {
        filters.push(json!({ "dataSize": 165 }));
    }
    let mut opts = json!({ "encoding": "base64", "dataSlice": { "offset": 32, "length": 40 }, "filters": filters });
    if let Some(slot) = at_slot {
        opts["commitment"] = json!("finalized");
        opts["withContext"] = json!(true);
        opts["minContextSlot"] = json!(slot);
    }
    let r = ask("getProgramAccounts", json!([program, opts]))?;
    let accounts = if let Some(slot) = at_slot {
        let seen = r.pointer("/context/slot").and_then(Value::as_u64).ok_or("no holder snapshot slot")?;
        if seen != slot {
            return Err(format!("pool observed at slot {slot}, holders at slot {seen}; retry observation"));
        }
        &r["value"]
    } else {
        &r
    };
    let mut out = Vec::new();
    for a in accounts.as_array().ok_or("getProgramAccounts: not a list")? {
        let account = a.get("pubkey").and_then(Value::as_str).ok_or("a token account without its address")?;
        let b = a.pointer("/account/data/0").and_then(Value::as_str).and_then(base64_of).filter(|b| b.len() == 40).ok_or("a token account's 40 bytes did not come")?;
        let owner = bs58::encode(&b[0..32]).into_string();
        let mut amount = [0u8; 8];
        amount.copy_from_slice(&b[32..40]);
        out.push((account.to_string(), owner, u64::from_le_bytes(amount)));
    }
    Ok(out)
}

fn observe(ask: &impl Fn(&str, Value) -> Result<Value, String>, pool: &str, except: &[String]) -> Result<Value, String> {
    let chain = chain(ask, pool)?;
    let slot = chain.pool_slot.ok_or("no pool snapshot slot")?;
    let epoch = chain.schedule.epoch_of(slot).ok_or("pool snapshot is before normal epochs")?;
    let p = &chain.pool;
    if p.last_update_epoch != epoch {
        return Err(format!("pool at slot {slot} is updated through epoch {}; observation needs epoch {epoch}", p.last_update_epoch));
    }
    // The pool's rate and the holders must come from the same finalized bank.
    let accounts = token_accounts(ask, &chain, Some(slot))?;
    let holders = holders_of(&accounts, &address(&p.manager_fee_account), except);
    let (fee_tokens, _) = fee_between(ask, &chain, pool, epoch, epoch, Some(slot))?;
    let snapshot = Snapshot { epoch, total_lamports: p.total_lamports, pool_token_supply: p.pool_token_supply, holders };
    let mut row = snapshot_json(&snapshot);
    row["fee_tokens"] = json!(fee_tokens.to_string());
    row["slot"] = json!(slot);
    Ok(json!({ "pool": pool, "epochs": [row] }))
}

fn pool_json(pool: &str, c: &Chain, epoch: u64) -> Value {
    let p = &c.pool;
    json!({
        "pool": pool, "program": c.program, "epoch_now": epoch,
        "manager": address(&p.manager), "staker": address(&p.staker), "mint": address(&p.pool_mint), "fee_account": address(&p.manager_fee_account),
        "total_lamports": p.total_lamports.to_string(), "pool_token_supply": p.pool_token_supply.to_string(),
        "last_update_epoch": p.last_update_epoch, "updated_this_epoch": p.last_update_epoch == epoch,
        "epoch_fee": format!("{}/{}", p.epoch_fee.numerator, p.epoch_fee.denominator), "the_whole_yield": p.epoch_fee.is_whole(),
    })
}

struct Args {
    verb: String,
    pool: String,
    flags: BTreeMap<String, Vec<String>>,
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let verb = it.next().ok_or("say read, count, observe, replay or row")?;
    let pool = it.next().filter(|p| key_of(p).is_some()).ok_or("the pool's address comes second")?;
    let mut flags: BTreeMap<String, Vec<String>> = BTreeMap::new();
    while let Some(a) = it.next() {
        let name = a.strip_prefix("--").ok_or(format!("{a}: not a flag"))?.to_string();
        let value = if name == "write" { String::new() } else { it.next().ok_or(format!("--{name} wants a value"))? };
        flags.entry(name).or_default().push(value);
    }
    Ok(Args { verb, pool, flags })
}

fn run() -> Result<Value, String> {
    let a = args()?;
    let one = |k: &str| a.flags.get(k).and_then(|v| v.last()).cloned();
    if a.verb == "replay" {
        if a.flags.keys().any(|flag| flag != "book") {
            return Err("replay accepts only --book <file>".into());
        }
        let book = match one("book") {
            Some(file) => {
                let raw = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
                let value = serde_json::from_str(&raw).map_err(|e| format!("{file}: {e}"))?;
                book_of(&value, &a.pool).map_err(|e| format!("{file}: {e}"))?
            }
            None => Book::new(&a.pool),
        };
        let history = serde_json::from_reader(io::stdin().lock()).map_err(|e| format!("snapshot history: {e}"))?;
        return replay(book, &history).map(|book| book_json(&book));
    }
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(90))).build().into();
    let node = Node { url: one("rpc").ok_or("--rpc <url>: the node to read is the caller's word")?, http };
    let ask = |method: &str, params| node.ask(method, params);
    if a.verb == "observe" {
        if a.flags.keys().any(|flag| flag != "rpc" && flag != "except") {
            return Err("observe accepts only --rpc <url> and --except <owner>".into());
        }
        let except = a.flags.get("except").map_or(&[][..], Vec::as_slice);
        return observe(&ask, &a.pool, except);
    }
    let epoch = ask("getEpochInfo", json!([]))?.get("epoch").and_then(Value::as_u64).ok_or("getEpochInfo: no epoch")?;
    let c = chain(&ask, &a.pool)?;
    let epoch_asked = match one("epoch") {
        Some(e) => e.parse::<u64>().map_err(|_| "--epoch wants a whole number")?,
        None => epoch,
    };
    match a.verb.as_str() {
        "read" => {
            let (tokens, read) = fee_between(&ask, &c, &a.pool, epoch_asked, epoch_asked, None)?;
            let lamports = lamports_of(tokens, c.pool.total_lamports, c.pool.pool_token_supply);
            let mut out = pool_json(&a.pool, &c, epoch);
            out["yield"] = json!({ "epoch": epoch_asked, "fee_tokens": tokens.to_string(), "fee_lamports": lamports.to_string(), "transactions_read": read });
            Ok(out)
        }
        "row" => {
            let tank = one("tank").ok_or("--tank <name>: whose tank the pool's yield fills")?;
            let price = one("sol-usd").and_then(|p| p.parse::<f64>().ok()).ok_or("--sol-usd <price>: the price of SOL is the caller's word")?;
            let (tokens, _) = fee_between(&ask, &c, &a.pool, epoch_asked, epoch_asked, None)?;
            let lamports = lamports_of(tokens, c.pool.total_lamports, c.pool.pool_token_supply);
            refill_row(epoch_asked, &a.pool, &tank, lamports, price).map_err(|e| e.to_string())
        }
        "count" => {
            let file = one("book").ok_or("--book <file>: where this pool's book is kept")?;
            let book = match std::fs::read_to_string(&file) {
                Ok(t) => book_of(&serde_json::from_str(&t).map_err(|e| format!("{file}: not JSON ({e})"))?, &a.pool).map_err(|e| format!("{file}: {e}"))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Book::new(&a.pool),
                Err(e) => return Err(format!("{file}: {e}")),
            };
            if c.pool.last_update_epoch != epoch {
                return Err(format!("the pool was last updated in epoch {}, and this is epoch {epoch}: its fee for this epoch is not minted yet (anyone may send the pool's update); nothing was counted", c.pool.last_update_epoch));
            }
            let except = a.flags.get("except").cloned().unwrap_or_default();
            let holders = holders_of(&token_accounts(&ask, &c, None)?, &address(&c.pool.manager_fee_account), &except);
            let snap = Snapshot { epoch, total_lamports: c.pool.total_lamports, pool_token_supply: c.pool.pool_token_supply, holders };
            let (fee_tokens, read) = match &book.last {
                Some(last) if last.epoch < epoch => fee_between(&ask, &c, &a.pool, last.epoch + 1, epoch, None)?,
                _ => (0, 0),
            };
            let first = book.last.is_none();
            let next = count(&book, &snap, fee_tokens).map_err(|e| e.to_string())?;
            let wrote = a.flags.contains_key("write");
            if wrote {
                let tmp = format!("{file}.{}.tmp", std::process::id());
                std::fs::write(&tmp, serde_json::to_string_pretty(&book_json(&next)).map_err(|e| e.to_string())? + "\n").map_err(|e| format!("{tmp}: {e}"))?;
                std::fs::rename(&tmp, &file).map_err(|e| format!("{file}: {e}"))?;
            }
            let row = next.row.as_ref().filter(|_| !first).map(|e| {
                json!({ "epoch": e.epoch, "from": e.from, "fee_tokens": e.fee_tokens.to_string(), "fee_lamports": e.fee_lamports.to_string(),
                    "held_lamports": e.held_lamports.to_string(), "dust": e.dust.to_string(), "holders": e.holders })
            });
            Ok(json!({
                "pool": a.pool, "epoch": epoch, "holders_now": snap.holders.len(), "first_read": first, "counted": row,
                "transactions_read": read, "stakers_in_book": next.stakers.len(), "epochs_counted": next.counted, "book": file, "wrote": wrote,
            }))
        }
        other => Err(format!("{other}: say read, count, observe, replay or row")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("harmony-stake: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod observation_tests {
    use super::*;
    use std::cell::RefCell;

    fn fixture_observation(
        pool_slot_offset: u64,
        holder_slot_offset: u64,
        missing_transaction: bool,
    ) -> (Result<Value, String>, Vec<String>) {
        let pools: Value = serde_json::from_str(include_str!("../tests/fixtures/pools.json")).unwrap();
        let pool = &pools["pools"][0];
        let fees: Value = serde_json::from_str(include_str!("../tests/fixtures/fpsol-fee.json")).unwrap();
        let pool_slot = pool["slot"].as_u64().unwrap() + pool_slot_offset;
        let txs = fees["transactions"].as_array().unwrap();
        let calls = RefCell::new(Vec::new());
        let result = observe(
            &|method, params| {
                calls.borrow_mut().push(method.to_string());
                Ok(match method {
                    "getEpochSchedule" => fees["schedule"].clone(),
                    "getAccountInfo" => {
                        assert_eq!(params[1]["commitment"], "finalized");
                        json!({
                            "context": { "slot": pool_slot },
                            "value": { "owner": pool["program"], "data": [pool["data"], "base64"] },
                        })
                    }
                    "getProgramAccounts" => {
                        assert_eq!(params[1]["withContext"], true);
                        assert_eq!(params[1]["commitment"], "finalized");
                        assert_eq!(params[1]["minContextSlot"], pool_slot);
                        let data = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkoAAAAAAAAAA==";
                        let account = |key| json!({ "pubkey": key, "account": { "data": [data, "base64"] } });
                        json!({
                            "context": { "slot": pool_slot + holder_slot_offset },
                            "value": [account(address(&[3; 32])), account(address(&[4; 32])),
                                account(fees["fee_account"].as_str().unwrap().to_string())],
                        })
                    }
                    "getSignaturesForAddress" => {
                        assert_eq!(params[1]["commitment"], "finalized");
                        assert_eq!(params[1]["minContextSlot"], pool_slot);
                        let mut signatures = vec![json!({ "slot": pool_slot + 1, "signature": "after-snapshot" })];
                        signatures.extend(txs.iter().enumerate().map(|(i, tx)| {
                            json!({ "slot": tx["slot"], "signature": i.to_string() })
                        }));
                        json!(signatures)
                    }
                    "getTransaction" => {
                        let i: usize = params[0].as_str().unwrap().parse().expect("only transactions within the observed epoch and slot");
                        if missing_transaction { Value::Null } else { txs[i].clone() }
                    }
                    _ => panic!("unexpected RPC call: {method}"),
                })
            },
            pool["address"].as_str().unwrap(),
            &[],
        );
        (result, calls.into_inner())
    }

    #[test]
    fn finalized_observation_is_replay_input() {
        let (history, calls) = fixture_observation(0, 0, false);
        let history = history.unwrap();
        let row = &history["epochs"][0];
        let holder = address(&[9; 32]);
        assert_eq!(row["epoch"], 1092);
        assert_eq!(row["fee_tokens"], "25854151");
        assert_eq!(row["holders"], json!({ (holder.clone()): "80" }));
        assert_eq!(calls.len(), 7);
        let pool = history["pool"].as_str().unwrap();
        let baseline = Snapshot {
            epoch: 1091,
            total_lamports: 100,
            pool_token_supply: 100,
            holders: [(holder.clone(), 80)].into(),
        };
        let book = replay(count(&Book::new(pool), &baseline, 0).unwrap(), &history).unwrap();
        assert_eq!(book.row.unwrap().fee_tokens, 25_854_151);
        assert_eq!(book.stakers[&holder].epochs, 1);
    }

    #[test]
    fn observation_refuses_different_slots_before_reading_fees() {
        let (result, calls) = fixture_observation(0, 1, false);
        assert!(result.unwrap_err().contains("retry observation"));
        assert_eq!(calls.last().unwrap(), "getProgramAccounts");
    }

    #[test]
    fn observation_refuses_stale_pool_before_reading_holders() {
        let (result, calls) = fixture_observation(432_000, 0, false);
        assert!(result.unwrap_err().contains("observation needs epoch 1093"));
        assert_eq!(calls.last().unwrap(), "getAccountInfo");
    }

    #[test]
    fn observation_refuses_missing_fee_transaction() {
        let (result, _) = fixture_observation(0, 0, true);
        assert!(result.unwrap_err().contains("is unavailable at slot"));
    }
}
