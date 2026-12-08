//! On-chain Post-Quantum Winternitz WOTS+-128 (`register_pq_key` tag 58, `attest_pq` tag 59)
//! proof on the compiled SBF v3 binary via Mollusk (real `sol_sha256` syscall, zero mocks,
//! zero elliptic curves for vote verification).

mod built;
use mollusk_svm::{program::keyed_account_for_system_program, result::Check, Mollusk};
use mollusk_svm_programs_token::token as spl_token;
use swarmgov_client::pq::{
    anchor_lineage, anchor_release_lineage, attest_pq, lineage_pda, pq_key_pda, register_pq_key,
    release_lineage_pda, seal_with_lineage, seal_with_release_lineage, LineageView, PqKeyTree,
    PqKeyView, ReleaseLineageView,
};
use swarmgov_client::{
    claim_seat, code, commit_seat_bid, init_config, open_genesis, propose, propose_raw_of,
    proposal_hash, ratify_genesis, reveal_seat_bid, seal, seat_commitment, session_pda,
    settle_seats, GenesisSpec, Payload, SwarmGovError, SessionView, CLASS_SIGNAL, PROGRAM_ID,
    ROOT_UNIT, STATE_PASSED, TOKEN_PROGRAM_ID, VOTE_CONTRA, VOTE_PRO,
};
use solana_account::Account;
use solana_instruction::Instruction;
use solana_program_error::ProgramError;
use solana_pubkey::Pubkey;

const SOL: u64 = 1_000_000_000;
const WINDOW: u64 = 1_000;
const MANIFEST: [u8; 32] = [0x53u8; 32];

fn refuse(e: SwarmGovError) -> Check<'static> {
    Check::err(ProgramError::Custom(code(e)))
}
fn ok() -> Check<'static> {
    Check::success()
}

struct World {
    mollusk: Mollusk,
    accounts: Vec<(Pubkey, Account)>,
    seed: u8,
}

impl World {
    fn new() -> Self {
        std::env::set_var("SBF_OUT_DIR", built::program_dir());
        let mut mollusk = Mollusk::new(&PROGRAM_ID, "swarmgov_treasury");
        mollusk.compute_budget.compute_unit_limit = 400_000;
        spl_token::add_program(&mut mollusk);
        Self {
            mollusk,
            accounts: vec![keyed_account_for_system_program(), spl_token::keyed_account()],
            seed: 1,
        }
    }
    fn wallet(&mut self, lamports: u64) -> Pubkey {
        self.seed += 1;
        let key = Pubkey::new_from_array([self.seed; 32]);
        self.accounts.push((key, Account::new(lamports, 0, &Pubkey::default())));
        key
    }
    fn mint(&mut self) -> Pubkey {
        let key = Pubkey::new_unique();
        let mut data = vec![0u8; 82];
        data[45] = 1;
        let lamports = self.mollusk.sysvars.rent.minimum_balance(82);
        self.accounts.push((
            key,
            Account { lamports, data, owner: TOKEN_PROGRAM_ID, executable: false, rent_epoch: 0 },
        ));
        key
    }
    fn touch(&mut self, key: Pubkey) {
        if !self.accounts.iter().any(|(k, _)| *k == key) {
            self.accounts.push((key, Account::default()));
        }
    }
    fn data(&self, key: &Pubkey) -> Vec<u8> {
        self.accounts.iter().find(|(k, _)| k == key).map(|(_, a)| a.data.clone()).unwrap_or_default()
    }
    fn run(&mut self, ix: Instruction, checks: &[Check]) -> u64 {
        for meta in &ix.accounts {
            self.touch(meta.pubkey);
        }
        let result = self.mollusk.process_and_validate_instruction(&ix, &self.accounts, checks);
        if result.program_result.is_ok() {
            for (k, a) in result.resulting_accounts {
                if let Some(slot) = self.accounts.iter_mut().find(|(ek, _)| *ek == k) {
                    slot.1 = a;
                } else {
                    self.accounts.push((k, a));
                }
            }
        }
        result.compute_units_consumed
    }
    fn warp(&mut self, slot: u64) {
        self.mollusk.warp_to_slot(slot);
    }
    fn open(&mut self, proposer: &Pubkey, nonce: u64) -> [u8; 32] {
        let payload = Payload::Window { origin: ROOT_UNIT, window: 2_000, codex_window: 6_000 };
        let hash = proposal_hash(payload.class(), payload.origin(), &MANIFEST, &payload.hash(), nonce);
        self.run(propose(*proposer, hash, MANIFEST, &payload, &[ROOT_UNIT]), &[ok()]);
        hash
    }
}

fn setup_estate() -> (World, Pubkey, Vec<Pubkey>, Pubkey, Pubkey, Pubkey) {
    let mut w = World::new();
    let payer = w.wallet(100 * SOL);
    let crank = w.wallet(100 * SOL);
    let usdc = w.mint();
    w.run(init_config(payer, usdc), &[ok()]);
    let founders: Vec<Pubkey> = (0..12).map(|_| w.wallet(SOL)).collect();
    let g = GenesisSpec {
        charter: [7u8; 32],
        plan_cap: 10 * SOL,
        plan_period: 1_000_000,
        window: WINDOW,
        rung: 1,
        reserve: 1_000_000,
        deposit: 5_000_000,
        commit_end: 100,
        reveal_end: 200,
        founders: founders.clone(),
        name: b"PQ SOCIETY".to_vec(),
        desc: b"curve-free Winternitz SBF verification".to_vec(),
    };
    w.run(open_genesis(payer, &g), &[ok()]);
    let alice = w.wallet(SOL);
    let bob = w.wallet(SOL);
    let carol = w.wallet(SOL);
    let bids = vec![
        (alice, 0, 3_000_000),
        (alice, 1, 3_000_000),
        (alice, 2, 3_000_000),
        (bob, 0, 2_000_000),
        (bob, 1, 2_000_000),
        (carol, 0, 1_500_000),
    ];
    let salt = |nonce: u64, price: u64| {
        let mut s = [0u8; 32];
        s[0] = nonce as u8 + 1;
        s[1..9].copy_from_slice(&price.to_le_bytes());
        s
    };
    for (who, nonce, price) in &bids {
        w.run(
            commit_seat_bid(*who, ROOT_UNIT, 0, *nonce, seat_commitment(*price, *nonce, &salt(*nonce, *price), who)),
            &[ok()],
        );
    }
    w.warp(100);
    for (who, nonce, price) in &bids {
        w.run(reveal_seat_bid(*who, ROOT_UNIT, 0, *nonce, *price, salt(*nonce, *price)), &[ok()]);
    }
    w.warp(200);
    w.run(settle_seats(crank, ROOT_UNIT, 0), &[ok()]);
    for (who, nonce, _) in &bids {
        w.run(claim_seat(*who, ROOT_UNIT, 0, *nonce, ROOT_UNIT), &[ok()]);
    }
    w.run(ratify_genesis(crank), &[ok()]);
    (w, crank, founders, alice, bob, carol)
}

#[test]
fn onchain_sbf_winternitz_pq_registers_verifies_blocks_replay_rotates_and_seals_ratum() {
    let (mut w, crank, founders, alice, bob, _carol) = setup_estate();

    // 1. Register height-6 (64-vote) Winternitz PQ roots for alice, bob, and 7 founders
    let alice_tree = PqKeyTree::from_seed(&[0xa1; 32], ROOT_UNIT, &alice, 6);
    let bob_tree = PqKeyTree::from_seed(&[0xb2; 32], ROOT_UNIT, &bob, 6);
    let founder_trees: Vec<PqKeyTree> = founders
        .iter()
        .take(7)
        .enumerate()
        .map(|(i, f)| PqKeyTree::from_seed(&[(0xc0 + i as u8); 32], ROOT_UNIT, f, 4))
        .collect();

    let reg_cu = w.run(register_pq_key(alice, ROOT_UNIT, alice_tree.root(), 6), &[ok()]);
    w.run(register_pq_key(bob, ROOT_UNIT, bob_tree.root(), 6), &[ok()]);
    for (f, tree) in founders.iter().take(7).zip(founder_trees.iter()) {
        w.run(register_pq_key(*f, ROOT_UNIT, tree.root(), 4), &[ok()]);
    }

    let kv = PqKeyView::parse(&w.data(&pq_key_pda(ROOT_UNIT, &alice))).expect("PqKeyView parses");
    assert_eq!(kv.root, alice_tree.root());
    assert_eq!(kv.height, 6);
    assert_eq!(kv.used_bitmap, 0);

    // 2. Open proposal
    let hash = w.open(&alice, 1);

    // 3. Tampered 1-bit Winternitz signature is rejected on-chain (`BadPqSignature`)
    let alice_sig0 = alice_tree.sign_vote(&hash, VOTE_PRO, 0);
    let mut bad_sig = alice_sig0.clone();
    bad_sig.wots_sig[17] ^= 0x01;
    w.run(
        attest_pq(crank, alice, hash, ROOT_UNIT, VOTE_PRO, &bad_sig),
        &[refuse(SwarmGovError::BadPqSignature)],
    );

    // Wrong choice for valid signature is rejected (`BadPqSignature`)
    w.run(
        attest_pq(crank, alice, hash, ROOT_UNIT, VOTE_CONTRA, &alice_sig0),
        &[refuse(SwarmGovError::BadPqSignature)],
    );

    // 4. Valid height-6 Winternitz PQ vote lands on SBF via native `sol_sha256`!
    let attest_cu = w.run(attest_pq(crank, alice, hash, ROOT_UNIT, VOTE_PRO, &alice_sig0), &[ok()]);
    let kv_after = PqKeyView::parse(&w.data(&pq_key_pda(ROOT_UNIT, &alice))).unwrap();
    assert!(kv_after.is_leaf_used(0), "leaf 0 must be marked consumed on-chain");
    assert!(!kv_after.is_leaf_used(1));

    // 5. Replaying leaf 0 on a second proposal is blocked on-chain (`PqLeafReused`)
    let hash2 = w.open(&bob, 2);
    let replay_sig = alice_tree.sign_vote(&hash2, VOTE_PRO, 0);
    w.run(
        attest_pq(crank, alice, hash2, ROOT_UNIT, VOTE_PRO, &replay_sig),
        &[refuse(SwarmGovError::PqLeafReused)],
    );

    // 6. Bob + 7 founders cast pure PQ votes on proposal 1 -> seals RATUM with ZERO elliptic curves!
    let bob_sig = bob_tree.sign_vote(&hash, VOTE_PRO, 3);
    w.run(attest_pq(crank, bob, hash, ROOT_UNIT, VOTE_PRO, &bob_sig), &[ok()]);
    for (f, tree) in founders.iter().take(7).zip(founder_trees.iter()) {
        let sig = tree.sign_vote(&hash, VOTE_PRO, 0);
        w.run(attest_pq(crank, *f, hash, ROOT_UNIT, VOTE_PRO, &sig), &[ok()]);
    }
    w.run(seal(crank, hash, ROOT_UNIT), &[ok()]);

    let sess = SessionView::parse(&w.data(&session_pda(&hash, ROOT_UNIT))).unwrap();
    assert_eq!(sess.state, STATE_PASSED, "pure PQ votes must seal session RATUM");
    assert_eq!(sess.pent_pro, 7);
    assert_eq!(sess.hex_pro, 5); // alice 3 + bob 2

    // 7. Key rotation resets used_bitmap cleanly so leaf 0 works on the new root
    let alice_tree_v2 = PqKeyTree::from_seed(&[0xee; 32], ROOT_UNIT, &alice, 4);
    w.run(register_pq_key(alice, ROOT_UNIT, alice_tree_v2.root(), 4), &[ok()]);
    let kv_rot = PqKeyView::parse(&w.data(&pq_key_pda(ROOT_UNIT, &alice))).unwrap();
    assert_eq!(kv_rot.root, alice_tree_v2.root());
    assert_eq!(kv_rot.used_bitmap, 0);
    let sig_v2 = alice_tree_v2.sign_vote(&hash2, VOTE_PRO, 0);
    w.run(attest_pq(crank, alice, hash2, ROOT_UNIT, VOTE_PRO, &sig_v2), &[ok()]);

    println!(
        "ON-CHAIN SBF WINTERNITZ PQ PROOF GREEN: register_pq_key={} CU | attest_pq(height=6, 64 leaves)={} CU | 9 pure-PQ votes sealed RATUM (zero curves)",
        reg_cu, attest_cu
    );
}

fn swarmclock_0x53_payload(poh: u64, entries: u64, root: [u8; 32], prev: [u8; 32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(90);
    out.push(CLASS_SIGNAL);
    out.push(0x53);
    out.extend_from_slice(&1_795_900_000u64.to_le_bytes());
    out.extend_from_slice(&poh.to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&root);
    out.extend_from_slice(&prev);
    out
}

#[test]
fn anchor_lineage_advances_ratum_chain_and_rejects_fork_on_chain() {
    let (mut w, crank, founders, alice, bob, _carol) = setup_estate();
    let alice_tree = PqKeyTree::from_seed(&[0x31; 32], ROOT_UNIT, &alice, 4);
    let bob_tree = PqKeyTree::from_seed(&[0x32; 32], ROOT_UNIT, &bob, 4);
    w.run(register_pq_key(alice, ROOT_UNIT, alice_tree.root(), 4), &[ok()]);
    w.run(register_pq_key(bob, ROOT_UNIT, bob_tree.root(), 4), &[ok()]);
    let founder_trees: Vec<PqKeyTree> = founders
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let t = PqKeyTree::from_seed(&[0x80 + i as u8; 32], ROOT_UNIT, f, 4);
            w.run(register_pq_key(*f, ROOT_UNIT, t.root(), 4), &[ok()]);
            t
        })
        .collect();

    let open_and_vote = |w: &mut World, nonce: u64, leaf: u16, payload: &[u8], vote: bool| -> [u8; 32] {
        let ph = proposal_hash(CLASS_SIGNAL, ROOT_UNIT, &MANIFEST, &MANIFEST, nonce);
        w.run(propose_raw_of(ROOT_UNIT, alice, ph, CLASS_SIGNAL, ROOT_UNIT, MANIFEST, payload, &[ROOT_UNIT]), &[ok()]);
        if vote {
            w.run(attest_pq(crank, alice, ph, ROOT_UNIT, VOTE_PRO, &alice_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            w.run(attest_pq(crank, bob, ph, ROOT_UNIT, VOTE_PRO, &bob_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            for (f, t) in founders.iter().take(7).zip(founder_trees.iter()) {
                w.run(attest_pq(crank, *f, ph, ROOT_UNIT, VOTE_PRO, &t.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            }
        }
        ph
    };

    // 1. Unsealed (VOTING) checkpoint must be rejected on-chain by `anchor_lineage` (`SessionOpen`)
    let pl_open = swarmclock_0x53_payload(1, 1, [0x10; 32], [0u8; 32]);
    let ph_open = open_and_vote(&mut w, 100, 0, &pl_open, false);
    w.run(anchor_lineage(crank, ph_open, ROOT_UNIT), &[refuse(SwarmGovError::SessionOpen)]);

    // 2. Omitting `[lineage, system]` on 90-byte chained 0x53 `seal` MUST be refused (no bypass!)
    let root0 = [0xAA; 32];
    let pl0 = swarmclock_0x53_payload(10, 10, root0, [0u8; 32]);
    let cp0 = open_and_vote(&mut w, 101, 0, &pl0, true);
    w.run(seal(crank, cp0, ROOT_UNIT), &[Check::err(ProgramError::NotEnoughAccountKeys)]);

    // 3. Genesis 0x53 `seal_with_lineage` seals RATUM AND initializes SwarmClockLineage PDA atomically (height = 1)
    let cu0 = w.run(seal_with_lineage(crank, cp0, ROOT_UNIT), &[ok()]);
    let lv0 = LineageView::parse(&w.data(&lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((lv0.unit, lv0.height, lv0.last_ratum_hash, lv0.last_book_root), (ROOT_UNIT, 1, cp0, root0));
    let s0 = SessionView::parse(&w.data(&session_pda(&cp0, ROOT_UNIT))).unwrap();
    assert_eq!(s0.state, STATE_PASSED);

    // 4. Chained Hop-2 0x53 `seal_with_lineage` (`prev = cp0`) seals RATUM + advances height = 2 atomically
    let root1 = [0xBB; 32];
    let pl1 = swarmclock_0x53_payload(20, 20, root1, cp0);
    let cp1 = open_and_vote(&mut w, 102, 1, &pl1, true);
    let cu1 = w.run(seal_with_lineage(crank, cp1, ROOT_UNIT), &[ok()]);
    let lv1 = LineageView::parse(&w.data(&lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((lv1.height, lv1.last_ratum_hash, lv1.last_book_root), (2, cp1, root1));

    // 5. Fork attempt (`prev = cp0` instead of `cp1`) MUST be rejected AT SEAL TIME (`LineageFork = Custom: 80`)!
    //    The forked session stays VOTING (0) and can NEVER seal RATUM!
    let pl_fork = swarmclock_0x53_payload(25, 25, [0xCC; 32], cp0);
    let cp_fork = open_and_vote(&mut w, 103, 2, &pl_fork, true);
    w.run(seal_with_lineage(crank, cp_fork, ROOT_UNIT), &[refuse(SwarmGovError::LineageFork)]);
    let s_fork = SessionView::parse(&w.data(&session_pda(&cp_fork, ROOT_UNIT))).unwrap();
    assert_eq!(s_fork.state, 0, "forked 0x53 session must remain VOTING and never seal RATUM");

    // 6. Re-anchoring an older RATUM (`cp0`) via `anchor_lineage` is also rejected (`LineageFork = Custom: 80`)
    w.run(anchor_lineage(crank, cp0, ROOT_UNIT), &[refuse(SwarmGovError::LineageFork)]);

    println!(
        "ON-CHAIN SBF ATOMIC SEAL+LINEAGE FORK GUARD GREEN: genesis={} CU | hop2={} CU | fork blocked BEFORE RATUM (Custom: 80)",
        cu0, cu1
    );
}

#[test]
fn anchor_release_lineage_advances_0x52_chain_and_rejects_rollback_on_chain() {
    let (mut w, crank, founders, alice, bob, _carol) = setup_estate();
    let alice_tree = PqKeyTree::from_seed(&[0x41; 32], ROOT_UNIT, &alice, 4);
    let bob_tree = PqKeyTree::from_seed(&[0x42; 32], ROOT_UNIT, &bob, 4);
    w.run(register_pq_key(alice, ROOT_UNIT, alice_tree.root(), 4), &[ok()]);
    w.run(register_pq_key(bob, ROOT_UNIT, bob_tree.root(), 4), &[ok()]);
    let founder_trees: Vec<PqKeyTree> = founders
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let t = PqKeyTree::from_seed(&[0x90 + i as u8; 32], ROOT_UNIT, f, 4);
            w.run(register_pq_key(*f, ROOT_UNIT, t.root(), 4), &[ok()]);
            t
        })
        .collect();

    let open_seal_0x52 = |w: &mut World, nonce: u64, leaf: u16, commit20: [u8; 20], do_seal: bool| -> [u8; 32] {
        let mut pl = Vec::with_capacity(22);
        pl.push(CLASS_SIGNAL);
        pl.push(0x52);
        pl.extend_from_slice(&commit20);
        let mut man = [0u8; 32];
        man[..20].copy_from_slice(&commit20);
        let ph = proposal_hash(CLASS_SIGNAL, ROOT_UNIT, &man, &man, nonce);
        w.run(propose_raw_of(ROOT_UNIT, alice, ph, CLASS_SIGNAL, ROOT_UNIT, man, &pl, &[ROOT_UNIT]), &[ok()]);
        if do_seal {
            w.run(attest_pq(crank, alice, ph, ROOT_UNIT, VOTE_PRO, &alice_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            w.run(attest_pq(crank, bob, ph, ROOT_UNIT, VOTE_PRO, &bob_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            for (f, t) in founders.iter().take(7).zip(founder_trees.iter()) {
                w.run(attest_pq(crank, *f, ph, ROOT_UNIT, VOTE_PRO, &t.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
            }
            w.run(seal(crank, ph, ROOT_UNIT), &[ok()]);
        }
        ph
    };

    // 1. Unsealed 0x52 proposal rejected (SessionOpen)
    let r_open = open_seal_0x52(&mut w, 200, 0, [0x11; 20], false);
    w.run(anchor_release_lineage(crank, r_open, ROOT_UNIT, [0u8; 32]), &[refuse(SwarmGovError::SessionOpen)]);

    // 2. Genesis 0x52 RATUM anchors height = 1 (slot 10)
    w.mollusk.sysvars.clock.slot = 10;
    let c0 = [0xAA; 20];
    let r0 = open_seal_0x52(&mut w, 201, 0, c0, true);
    let cu0 = w.run(anchor_release_lineage(crank, r0, ROOT_UNIT, [0u8; 32]), &[ok()]);
    let rv0 = ReleaseLineageView::parse(&w.data(&release_lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((rv0.unit, rv0.height, rv0.last_ratum_hash, rv0.last_opened), (ROOT_UNIT, 1, r0, 10));
    assert_eq!(&rv0.last_commit[..20], &c0);

    // 3. Hop-2 0x52 RATUM at later slot 20 advances height = 2
    w.mollusk.sysvars.clock.slot = 20;
    let c1 = [0xBB; 20];
    let r1 = open_seal_0x52(&mut w, 202, 1, c1, true);
    let cu1 = w.run(anchor_release_lineage(crank, r1, ROOT_UNIT, r0), &[ok()]);
    let rv1 = ReleaseLineageView::parse(&w.data(&release_lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((rv1.height, rv1.last_ratum_hash, rv1.last_opened), (2, r1, 20));
    assert_eq!(&rv1.last_commit[..20], &c1);

    // 4. Rollback to older r0 (opened=10 <= 20) OR stale prev OR duplicate commit c1 MUST be rejected (LineageFork = Custom: 80)
    w.mollusk.sysvars.clock.slot = 30;
    w.run(anchor_release_lineage(crank, r0, ROOT_UNIT, r1), &[refuse(SwarmGovError::LineageFork)]);
    w.run(anchor_release_lineage(crank, r1, ROOT_UNIT, r1), &[refuse(SwarmGovError::LineageFork)]);
    let r_dup = open_seal_0x52(&mut w, 203, 2, c1, true);
    w.run(anchor_release_lineage(crank, r_dup, ROOT_UNIT, r1), &[refuse(SwarmGovError::LineageFork)]);

    println!(
        "ON-CHAIN SBF 0x52 RELEASE LINEAGE GUARD GREEN: genesis={} CU | hop2={} CU | rollback/replay blocked (Custom: 80)",
        cu0, cu1
    );
}

#[test]
fn seal_with_release_lineage_enforces_0x52_anti_rollback_atomically_before_ratum() {
    let (mut w, crank, founders, alice, bob, _carol) = setup_estate();
    let alice_tree = PqKeyTree::from_seed(&[0x51; 32], ROOT_UNIT, &alice, 4);
    let bob_tree = PqKeyTree::from_seed(&[0x52; 32], ROOT_UNIT, &bob, 4);
    w.run(register_pq_key(alice, ROOT_UNIT, alice_tree.root(), 4), &[ok()]);
    w.run(register_pq_key(bob, ROOT_UNIT, bob_tree.root(), 4), &[ok()]);
    let founder_trees: Vec<PqKeyTree> = founders
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let t = PqKeyTree::from_seed(&[0xa0 + i as u8; 32], ROOT_UNIT, f, 4);
            w.run(register_pq_key(*f, ROOT_UNIT, t.root(), 4), &[ok()]);
            t
        })
        .collect();

    let open_and_vote_0x52 = |w: &mut World, nonce: u64, leaf: u16, commit20: [u8; 20]| -> [u8; 32] {
        let mut pl = Vec::with_capacity(22);
        pl.push(CLASS_SIGNAL);
        pl.push(0x52);
        pl.extend_from_slice(&commit20);
        let mut man = [0u8; 32];
        man[..20].copy_from_slice(&commit20);
        let ph = proposal_hash(CLASS_SIGNAL, ROOT_UNIT, &man, &man, nonce);
        w.run(propose_raw_of(ROOT_UNIT, alice, ph, CLASS_SIGNAL, ROOT_UNIT, man, &pl, &[ROOT_UNIT]), &[ok()]);
        w.run(attest_pq(crank, alice, ph, ROOT_UNIT, VOTE_PRO, &alice_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
        w.run(attest_pq(crank, bob, ph, ROOT_UNIT, VOTE_PRO, &bob_tree.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
        for (f, t) in founders.iter().take(7).zip(founder_trees.iter()) {
            w.run(attest_pq(crank, *f, ph, ROOT_UNIT, VOTE_PRO, &t.sign_vote(&ph, VOTE_PRO, leaf)), &[ok()]);
        }
        ph
    };

    // 1. Genesis 0x52 atomic seal_with_release_lineage -> seals RATUM + height = 1 in one tx
    w.mollusk.sysvars.clock.slot = 100;
    let c0 = [0x11; 20];
    let r0 = open_and_vote_0x52(&mut w, 301, 0, c0);
    let cu0 = w.run(seal_with_release_lineage(crank, r0, ROOT_UNIT), &[ok()]);
    let rv0 = ReleaseLineageView::parse(&w.data(&release_lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((rv0.height, rv0.last_ratum_hash, rv0.last_opened), (1, r0, 100));
    assert_eq!(SessionView::parse(&w.data(&session_pda(&r0, ROOT_UNIT))).unwrap().state, STATE_PASSED);

    // 2. Hop-2 0x52 atomic seal_with_release_lineage -> seals RATUM + height = 2 in one tx
    w.mollusk.sysvars.clock.slot = 200;
    let c1 = [0x22; 20];
    let r1 = open_and_vote_0x52(&mut w, 302, 1, c1);
    let cu1 = w.run(seal_with_release_lineage(crank, r1, ROOT_UNIT), &[ok()]);
    let rv1 = ReleaseLineageView::parse(&w.data(&release_lineage_pda(ROOT_UNIT))).unwrap();
    assert_eq!((rv1.height, rv1.last_ratum_hash, rv1.last_opened), (2, r1, 200));

    // 3. Duplicate commit c1 at later slot MUST be rejected atomically BEFORE RATUM (LineageFork = Custom: 80)
    w.mollusk.sysvars.clock.slot = 300;
    let r_dup = open_and_vote_0x52(&mut w, 303, 2, c1);
    w.run(seal_with_release_lineage(crank, r_dup, ROOT_UNIT), &[refuse(SwarmGovError::LineageFork)]);
    assert_eq!(
        SessionView::parse(&w.data(&session_pda(&r_dup, ROOT_UNIT))).unwrap().state,
        0,
        "rolled-back/duplicate 0x52 release must remain VOTING and never seal RATUM"
    );

    println!(
        "ON-CHAIN SBF ATOMIC 0x52 SEAL+LINEAGE GREEN: genesis={} CU | hop2={} CU | duplicate/rollback blocked BEFORE RATUM (Custom: 80)",
        cu0, cu1
    );
}
