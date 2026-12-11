//! End-to-end solver tests against brute force, with proofs checked by the
//! built-in DRAT checker (and by `drat-trim` when `DRAT_TRIM` points to it).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_sign_loss,
    clippy::single_match_else
)]

use eda_core::DetRng;
use eda_sat::generate::{pigeonhole, random_ksat, xor_chain_miter};
use eda_sat::{
    Cnf, Heuristic, Lit, Proof, ProofFormat, RestartPolicy, SolveResult, Solver, SolverConfig, Var,
    check_drat, write_dimacs,
};
use proptest::prelude::*;

fn brute_force(cnf: &Cnf, assumptions: &[Lit]) -> Option<Vec<bool>> {
    let n = cnf.num_vars;
    assert!(n <= 20);
    (0u64..1 << n).find_map(|bits| {
        let m: Vec<bool> = (0..n).map(|i| bits >> i & 1 == 1).collect();
        (cnf.eval(&m)
            && assumptions
                .iter()
                .all(|l| m[l.var().index()] != l.is_negated()))
        .then_some(m)
    })
}

fn configs() -> Vec<SolverConfig> {
    let mut v = Vec::new();
    for h in [Heuristic::Vsids, Heuristic::Lrb, Heuristic::Chb] {
        for r in [
            RestartPolicy::Glucose,
            RestartPolicy::Luby { unit: 4 },
            RestartPolicy::Hybrid,
        ] {
            for inproc in [false, true] {
                v.push(SolverConfig {
                    heuristic: h,
                    restarts: r,
                    inprocessing: inproc,
                    inprocess_first: 20,
                    reduce_first: 30,
                    reduce_inc: 10,
                    ..SolverConfig::default()
                });
            }
        }
    }
    v
}

fn load(cnf: &Cnf, cfg: SolverConfig, proof: bool) -> Solver {
    let mut s = Solver::with_config(cfg);
    if proof {
        s.set_proof(Proof::in_memory());
    }
    s.ensure_vars(cnf.num_vars);
    for c in &cnf.clauses {
        s.add_clause(c);
    }
    s
}

/// Thread-model contract (docs/api-contracts.md): a solver can be moved to
/// another thread (one solver per thread in portfolios).
#[test]
fn solver_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<Solver>();
}

#[test]
fn random_3sat_matches_brute_force_all_configs() {
    let cfgs = configs();
    let mut sat = 0;
    let mut unsat = 0;
    for seed in 0..60u64 {
        let n = 12 + (seed % 5) as usize;
        let m = (n as f64 * (3.6 + (seed % 7) as f64 * 0.25)) as usize;
        let cnf = random_ksat(n, m, 3, seed);
        let expect = brute_force(&cnf, &[]);
        for cfg in &cfgs {
            let mut s = load(&cnf, cfg.clone(), true);
            let r = s.solve();
            match &expect {
                Some(_) => {
                    assert_eq!(r, SolveResult::Sat, "seed {seed} cfg {cfg:?}");
                    assert!(cnf.eval(s.model().unwrap()), "bad model seed {seed}");
                }
                None => {
                    assert_eq!(r, SolveResult::Unsat, "seed {seed} cfg {cfg:?}");
                    let proof = s.take_proof().unwrap();
                    check_drat(&cnf, proof.steps())
                        .unwrap_or_else(|e| panic!("seed {seed} {cfg:?}: {e}"));
                }
            }
        }
        if expect.is_some() {
            sat += 1;
        } else {
            unsat += 1;
        }
    }
    assert!(
        sat > 5 && unsat > 5,
        "unbalanced sample: {sat} sat / {unsat} unsat"
    );
}

#[test]
fn pigeonhole_unsat_with_checked_proofs() {
    for holes in 3..=6 {
        let cnf = pigeonhole(holes + 1, holes);
        for cfg in configs().into_iter().step_by(5) {
            let mut s = load(&cnf, cfg, true);
            assert_eq!(s.solve(), SolveResult::Unsat);
            let proof = s.take_proof().unwrap();
            check_drat(&cnf, proof.steps()).unwrap();
        }
        let sat = pigeonhole(holes, holes);
        let mut s = load(&sat, SolverConfig::default(), false);
        assert_eq!(s.solve(), SolveResult::Sat);
        assert!(sat.eval(s.model().unwrap()));
    }
}

#[test]
fn larger_instances() {
    // Threshold random 3-SAT with 150 variables: check models / proofs.
    for seed in 0..6 {
        let cnf = random_ksat(150, 639, 3, 1000 + seed);
        let mut s = load(&cnf, SolverConfig::default(), true);
        match s.solve() {
            SolveResult::Sat => assert!(cnf.eval(s.model().unwrap())),
            SolveResult::Unsat => check_drat(&cnf, s.take_proof().unwrap().steps()).unwrap(),
            SolveResult::Unknown => panic!("no limit was set"),
        }
    }
    let cnf = xor_chain_miter(20, 9);
    let mut s = load(&cnf, SolverConfig::default(), true);
    assert_eq!(s.solve(), SolveResult::Unsat);
    check_drat(&cnf, s.take_proof().unwrap().steps()).unwrap();
}

#[test]
fn drat_trim_external_check() {
    // Runs only when DRAT_TRIM names a drat-trim binary (set in CI).
    let Ok(bin) = std::env::var("DRAT_TRIM") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("eda-sat-drat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        pigeonhole(7, 6),
        xor_chain_miter(18, 2),
        random_ksat(60, 400, 3, 5),
    ];
    for (i, cnf) in cases.iter().enumerate() {
        for fmt in [ProofFormat::Text, ProofFormat::Binary] {
            let cnf_path = dir.join(format!("f{i}.cnf"));
            let proof_path = dir.join(format!("f{i}-{fmt:?}.drat"));
            std::fs::write(&cnf_path, write_dimacs(cnf)).unwrap();
            let file = std::fs::File::create(&proof_path).unwrap();
            let mut s = Solver::new();
            s.set_proof(Proof::to_writer(
                Box::new(std::io::BufWriter::new(file)),
                fmt,
            ));
            for c in &cnf.clauses {
                s.add_clause(c);
            }
            assert_eq!(s.solve(), SolveResult::Unsat);
            s.take_proof().unwrap().flush().unwrap();
            let out = std::process::Command::new(&bin)
                .arg(&cnf_path)
                .arg(&proof_path)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains("s VERIFIED"),
                "drat-trim rejected case {i} {fmt:?}:\n{stdout}"
            );
        }
    }
}

#[test]
fn incremental_assumptions_and_cores() {
    let mut rng = DetRng::seed_from_u64(42);
    for round in 0..40u64 {
        let n = 10;
        let cnf = random_ksat(n, 30, 3, 500 + round);
        let mut s = load(
            &cnf,
            SolverConfig {
                inprocess_first: 10,
                ..SolverConfig::default()
            },
            false,
        );
        for _ in 0..8 {
            let k = 1 + rng.below_usize(4);
            let assumptions: Vec<Lit> = (0..k)
                .map(|_| Var::new(rng.below_usize(n) as u32).lit(rng.next_bool()))
                .collect();
            let expect = brute_force(&cnf, &assumptions);
            let r = s.solve_with(&assumptions);
            match expect {
                Some(_) => {
                    assert_eq!(r, SolveResult::Sat);
                    let m = s.model().unwrap();
                    assert!(cnf.eval(m));
                    assert!(assumptions.iter().all(|&l| s.value(l) == Some(true)));
                }
                None => {
                    assert_eq!(r, SolveResult::Unsat);
                    let core = s.core().to_vec();
                    assert!(
                        core.iter().all(|l| assumptions.contains(l)),
                        "core ⊄ assumptions"
                    );
                    assert!(
                        brute_force(&cnf, &core).is_none(),
                        "core is not a refutation"
                    );
                    for &l in &core {
                        assert!(s.failed(l));
                    }
                }
            }
        }
    }
}

#[test]
fn elimination_and_reactivation() {
    // Chain x0 → x1 → … → x9: inner variables get eliminated, then clauses
    // and assumptions on them must bring them back.
    let mut s = Solver::with_config(SolverConfig {
        inprocess_first: 0,
        ..SolverConfig::default()
    });
    let v: Vec<Var> = (0..10).map(|_| s.new_var()).collect();
    s.freeze(v[0]);
    s.freeze(v[9]);
    for i in 0..9 {
        s.add_clause(&[v[i].neg(), v[i + 1].pos()]);
    }
    assert_eq!(s.solve_with(&[v[0].pos()]), SolveResult::Sat);
    assert!(
        s.stats().eliminated > 0,
        "nothing eliminated: {:?}",
        s.stats()
    );
    assert!(
        (0..10).all(|i| s.value(v[i].pos()) == Some(true)),
        "model extension"
    );
    let elim: Vec<usize> = (1..9).filter(|&i| s.is_eliminated(v[i])).collect();
    assert!(!elim.is_empty());
    // Assume an eliminated variable false while x0 true: UNSAT.
    let mid = v[elim[0]];
    assert_eq!(s.solve_with(&[v[0].pos(), mid.neg()]), SolveResult::Unsat);
    assert!(!s.is_eliminated(mid));
    // Add a clause on another eliminated variable.
    if let Some(&j) = elim.iter().find(|&&j| s.is_eliminated(v[j])) {
        s.add_clause(&[v[j].neg()]);
        assert_eq!(s.solve_with(&[v[0].pos()]), SolveResult::Unsat);
        assert_eq!(s.solve(), SolveResult::Sat);
        assert_eq!(s.value(v[0].pos()), Some(false));
    }
    s.melt(v[0]);
}

#[test]
fn limits_and_interrupt() {
    let cnf = pigeonhole(10, 9);
    let mut s = load(&cnf, SolverConfig::default(), false);
    s.set_conflict_limit(Some(100));
    assert_eq!(s.solve(), SolveResult::Unknown);
    assert!(s.is_ok());
    s.set_conflict_limit(None);
    s.set_propagation_limit(Some(1000));
    assert_eq!(s.solve(), SolveResult::Unknown);
    s.set_propagation_limit(None);
    let flag = s.interrupt_handle();
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
    // The flag is cleared at the start of solve; a fresh small problem
    // must still be solved.
    let mut t = Solver::new();
    t.add_clause(&[Var::new(0).pos()]);
    assert_eq!(t.solve(), SolveResult::Sat);
}

#[test]
fn trivial_cases() {
    let mut s = Solver::new();
    assert_eq!(s.solve(), SolveResult::Sat);
    assert!(s.add_clause(&[Var::new(3).pos(), Var::new(3).neg()]));
    assert_eq!(s.num_vars(), 4);
    assert!(s.add_clause(&[Var::new(0).pos()]));
    assert_eq!(s.fixed(Var::new(0).pos()), Some(true));
    assert!(!s.add_clause(&[Var::new(0).neg()]));
    assert!(!s.is_ok());
    assert_eq!(s.solve(), SolveResult::Unsat);
    assert!(s.core().is_empty());
    let mut e = Solver::new();
    assert!(!e.add_clause(&[]));
    assert_eq!(e.solve(), SolveResult::Unsat);
}

fn arb_cnf() -> impl Strategy<Value = Cnf> {
    (3usize..11, 1usize..45, any::<u64>()).prop_map(|(n, m, seed)| {
        let mut rng = DetRng::seed_from_u64(seed);
        let mut cnf = Cnf {
            num_vars: n,
            clauses: Vec::new(),
        };
        for _ in 0..m {
            let k = 1 + rng.below_usize(4);
            cnf.clauses.push(
                (0..k)
                    .map(|_| Var::new(rng.below_usize(n) as u32).lit(rng.next_bool()))
                    .collect(),
            );
        }
        cnf
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn prop_solver_agrees_with_brute_force(cnf in arb_cnf(), cfg_ix in 0usize..18) {
        let cfg = configs()[cfg_ix].clone();
        let mut s = load(&cnf, cfg, true);
        let r = s.solve();
        let expect = brute_force(&cnf, &[]);
        prop_assert_eq!(r == SolveResult::Sat, expect.is_some());
        if r == SolveResult::Sat {
            prop_assert!(cnf.eval(s.model().unwrap()));
        } else {
            let proof = s.take_proof().unwrap();
            prop_assert_eq!(check_drat(&cnf, proof.steps()), Ok(()));
        }
    }
}

#[cfg(feature = "cadical")]
#[test]
fn cadical_backend_agrees() {
    use eda_sat::SatBackend;
    use eda_sat::backend::CadicalBackend;
    for seed in 0..30 {
        let cnf = random_ksat(40, 170, 3, 7000 + seed);
        let mut ours = load(&cnf, SolverConfig::default(), false);
        let mut cad = CadicalBackend::new();
        for c in &cnf.clauses {
            SatBackend::add_clause(&mut cad, c);
        }
        let a = [Var::new(0).pos(), Var::new(1).neg()];
        assert_eq!(ours.solve_with(&a), cad.solve_with(&a), "seed {seed}");
        if cad.solve() == SolveResult::Sat {
            let m: Vec<bool> = (0..40)
                .map(|v| cad.value(Var::new(v).pos()).unwrap())
                .collect();
            assert!(cnf.eval(&m));
        }
    }
}
