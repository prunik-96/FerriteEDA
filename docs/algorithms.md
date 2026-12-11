# Algorithms: complexity and sources

`n` = AIG nodes, `e` = edges (`≤ 2n`), `w` = simulation words per node
(64 patterns each), `C` = priority cuts kept per node, `k` = cut size,
`|F|` = clause-database literals, `|T|` = transition-relation clauses,
`L` = latches. "Expected" bounds rely on Fx hashing of `u32` keys.
Every row names the module that implements it.

## eda-core / eda-query

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Typed `u32` index vectors, arenas, CSR slice arenas | `O(1)` push/get | `size_of::<T>()` per element | rustc `IndexVec`; ADR-002 | `index`, `arena` |
| Dense bit sets | `O(n/64)` set ops | `n/8` bytes | — | `bitset` |
| String interning | `O(len)` expected | one copy per distinct string | rustc / `lasso` | `intern` |
| xoshiro256** PRNG, SplitMix64 seeding, stream fork | `O(1)` | 32 bytes | Blackman & Vigna, ACM TOMS 2021 | `rng` |
| Deterministic chunked parallel reduction; pairwise summation | `O(n)` work, `O(log n)` error growth | `O(n / chunk)` partials | Higham, SIAM J. Sci. Comput. 1993 | `par` |
| Red-green incremental queries, early cutoff, cycle detection | memo hit `O(1)`; verification `O(#deps)` once per revision | memo + dep list per key | Hammer et al., Adapton, PLDI 2014; salsa / rustc | `eda-query` |

## eda-ir

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Structural hashing with canonical fanin order | `O(1)` expected per `and` | ≈ 45 B/node SoA + ≈ 16–24 B/node hash entry | Kuehlmann & Krohm, DAC 1997; ABC `Aig_And` | `aig` |
| Two-level AND minimisation (contradiction, idempotence, subsumption, resolution, substitution) | `O(1)` per `and` | — | Brummayer & Biere, MEMICS 2006 | `aig` |
| Choice classes (union of functionally equal nodes); cycle check with fanins followed through classes, both directions | `O(choice-closed fanin cones)` per `add_choice` | 2 × `u32` per node | Chatterjee, Mishchenko, Brayton et al., ICCAD 2005; ABC `Dch_ObjCheckTfi` | `aig` |
| Acyclicity with each choice class as one node (in `check`) | `O(n)` iterative DFS | `O(n)` | — | `aig` |
| Fanout lists (intrusive doubly linked per edge) | `O(1)` insert/remove | 3 × `u32` per edge | ABC `Aig_ObjAddFanout` | `aig` |
| `replace(old, new)` with in-place rehash and cascading merges | `O(Σ fanouts of replaced nodes + level propagation)` | `O(changed)` worklist | ABC `Aig_ObjReplace` | `aig` |
| Dangling-node removal, compaction with remap | `O(n)` | `O(n)` remap | — | `aig` |
| Iterative DFS topological order, forward/reverse levels | `O(n + e)` | `O(n)` stack | Tarjan 1972 | `analysis` |
| Arrival / required / slack, unit or weighted delays | `O(n + e)` | `O(n)` | Hitchcock, DAC 1982 | `analysis` |
| Critical path; K worst paths (best-first, exact A* bound) | `O(depth)`; `O(k · depth · log(k · depth))` | `O(k · depth)` | Yen, Du, Ghanta, DAC 1989 | `analysis` |
| MFFC by reference-count dereferencing | `O(|MFFC|)` expected | `O(|MFFC|)` | ABC `Aig_NodeMffcSupp` | `analysis` |
| Priority k-cuts (k ≤ 6) with dominance filtering and `u64` truth tables | `O(n · C²)` merges, `O(k)` each | `n · (C + 1)` cuts × (k leaves + 8 B) | Mishchenko, Cho, Chatterjee, Brayton, ICCAD 2007 | `cuts` |
| NPN canonisation, 4 inputs (222 classes) | table build `222 · 768` transforms once; lookup `O(1)` | 128 KiB table | Harrison 1965 | `npn` |
| Bit-parallel simulation, 4-word blocks, rayon over blocks | `O(n · w)` | `O(n · w)` words (`O(#sinks · w)` outputs-only) | Mishchenko et al., ICCAD 2006 (simulation in CEC) | `sim` |
| Exhaustive simulation (≤ 16 inputs) | `O(n · 2^i / 64)` | `O(n · 2^i / 64)` words | — | `sim` |
| Sequential simulation with 0/1/X policies | `O(T · n · w)` | `O(n · w)` | Eichelberger, IBM J. R&D 1965 (ternary) | `sim` |
| Signatures and simulation equivalence classes | `O(n · w)` | `O(n)` hashes | Kuehlmann & Krohm, DAC 1997 | `sim` |
| Signal probabilities (independence), α = 2p(1−p) | `O(n)` | `O(n)` | Parker & McCluskey, IEEE TC 1975; Najm, IEEE TVLSI 1994 | `power` |
| Simulated switching activity, fanout-weighted dynamic power | `O(n · w)` | `O(n)` | Rabaey, *Digital Integrated Circuits*, 2003 | `power` |
| AIGER 1.9 ASCII/binary (delta + LEB128, B/C/J/F) | `O(size)` | output size | Biere, FMV TR 07/1 (2007), AIGER 1.9 (2011) | `io::aiger` |
| BLIF read/write (`.names` covers via SOP → AIG) | `O(size)` | `O(size)` | Berkeley SIS, BLIF spec 1992 | `io::blif` |
| DOT export with critical-path highlighting | `O(n)` | `O(n)` text | Graphviz | `io::dot` |
| Hierarchical netlist flattening, AIG bridge | `O(total instances)` | `O(flattened size)` | — | `netlist` |

## eda-sat

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Two watched literals, blockers, inline binary watches | `O(visited watches)` per propagation | 8 B per watch, 2 watches per clause | Moskewicz et al., DAC 2001; Chu, Harwood, Stuckey 2008; MiniSat 2.2 | `solver` |
| 1-UIP learning, recursive minimisation | `O(trail)` per conflict | `O(n)` seen flags | Marques-Silva & Sakallah, ICCAD 1996; Sörensson & Biere, SAT 2009 | `solver` |
| LBD, three-tier clause DB (core ≤ 2, tier2 ≤ 6, local), activity reduction | `O(L log L)` per reduction | arena, 3-word header | Audemard & Simon, IJCAI 2009; Oh, SAT 2015 | `solver`, `clause` |
| EVSIDS / LRB / CHB with phase saving | `O(log n)` per decision | `O(n)` heap | Eén & Sörensson, SAT 2003; Liang et al., SAT 2016 & AAAI 2016 | `solver`, `heap` |
| Glucose EMA restarts with blocking; Luby; hybrid | `O(1)` per conflict | `O(1)` | Audemard & Simon, CP 2012; Biere & Fröhlich, POS 2015; Luby et al. 1993 | `restart` |
| Root strengthening, (self-)subsumption | `O(|F| · occ)` budgeted | occurrence lists `O(|F|)` | Eén & Biere, SAT 2005 | `inprocess` |
| Bounded variable elimination with elimination stack, RAT reactivation | `O(|F|)` budgeted per round | elim stack `O(|eliminated clauses|)` | Eén & Biere, SAT 2005; Järvisalo, Heule, Biere, IJCAR 2012 | `inprocess` |
| Learnt-clause vivification (tier 1/2) | `O(|clause| · BCP)` per clause, budgeted | — | Piette, Hamadi, Saïs, ECAI 2008; Luo et al., IJCAI 2017 | `inprocess` |
| Assumptions and final-conflict core | `O(trail)` | `O(|assumptions|)` | Eén & Sörensson, ENTCS 2003 | `solver` |
| DRAT emission (text, binary) | `O(|lemma|)` per step | streaming | Wetzler, Heule, Hunt, SAT 2014 | `proof` |
| Forward RUP/RAT checker | `O(|proof| · BCP)`; RAT `O(|F|)` | `O(|F| + |P|)` | Wetzler, Heule, Hunt, SAT 2014 | `drat` |

## eda-verify

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Lazy Tseitin encoding of AIG cones, frame unroller | `O(|new cone|)` per query | 3 clauses per AND | Tseitin 1968 | `encode` |
| Joint miter (shared PIs, matched latches) / product machine | `O(|A| + |B|)` | `O(|A| + |B|)` | Kuehlmann & van Eijk, *Logic Synthesis and Verification* 2002 | `miter` |
| FRAIG / SAT sweeping, CEX-driven class refinement, distance-1 patterns | `O(n · w)` sim + ≤ 2 SAT calls per candidate | `O(n · w)` | Mishchenko, Chatterjee, Jiang, Brayton, FRAIGs, 2005; Mishchenko et al., ICCAD 2006 | `cec` |
| CEC with validated counterexamples | sweeping + one SAT call per open output | as above | Kuehlmann & Krohm, DAC 1997 | `cec` |
| BMC with incremental unrolling | `O(k · |T|)` clauses, one SAT call per depth | `O(k · |T|)` | Biere, Cimatti, Clarke, Zhu, TACAS 1999 | `mc` |
| k-induction with lazy simple-path constraints | `O(k² · L)` uniqueness clauses worst case | `O(k · |T|)` | Sheeran, Singh, Stålmarck, FMCAD 2000; Eén & Sörensson, BMC 2003 | `mc` |
| IC3/PDR: single incremental solver, activation literals, delta frames, ternary lifting, core + literal-dropping generalisation | `O(#obligations · SAT)` | `O(|T| + |lemmas|)` | Bradley, VMCAI 2011; Eén, Mishchenko, Brayton, FMCAD 2011 | `pdr` |
| Inductive-invariant certificate check | 3 SAT calls | `O(|T| + |inv|)` | Bradley 2011 | `mc` |
| SEC: product machine → BMC → k-induction → PDR | sum of engines | — | Pixley, IEEE TCAD 1992 (product machine) | `sec` |
| Counterexample replay, VCD export | `O(frames · n)` | `O(frames · n)` bits | IEEE 1364-2005 §18 (VCD) | `trace` |
| Structural CDC (2-flop synchronisers, reconvergence) and RDC | `O(L · |cone|)` | `O(n)` | Cummings, SNUG 2008 | `cdc` |
| Random function-preserving rewrites, single fault injection | `O(n)` | `O(n)` | test methodology (EPFL suite, Amarù et al., IWLS 2015) | `mutate` |

## eda-synth

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| AND-tree balancing: supergates over single-fanout non-complemented ANDs, lowest-level pairing, shared-partner search (`b`; `-l`: search all leaves) | `O(n + Σ k²)` for supergates of `k ≤ 10 000` leaves | `O(n)` | ABC `Dar_ManBalance` (`darBalance.c`) | `balance` |
| Script parsing (ABC syntax, flag toggles, byte-offset errors) | `O(script)` | `O(steps)` | ABC command syntax | `script` |
| Per-pass check: random simulation of all sinks; SAT CEC with latch controls folded in | `O(n · w)`; CEC as `eda-verify` | `O(sinks · w)` | — | `verify` |

## eda-egraph

`E` = e-nodes of a window's e-graph (≤ the node limit, 4,000 by default),
`k` = window leaves (≤ 16), `W = ⌈2^k / 64⌉` truth-table words.

| Algorithm | Time | Memory | Source | Module |
|---|---|---|---|---|
| Window growth: interior (nodes used only inside), then shared nodes, best leaf by (new leaves, level) | `O(window · leaves)` per window | `O(n)` marks | reconvergence-driven cuts as in ABC `Abc_NodeFindCut` (`abcReconv.c`) | `window` |
| Equality saturation, backoff scheduler, node/iteration limits | `O(iterations · e-matching)`, bounded by `E` | `O(E)` | Willsey et al., *egg*, POPL 2021 | `lib`, `rules` |
| Truth-table e-class analysis: merge check, functional merging of equal-function classes | `O(W)` per e-node and merge | `O(classes · W)` words | e-class analyses (Willsey et al.); functional reduction (Mishchenko et al., *FRAIGs*, 2005) | `tt` |
| Rule soundness check (both sides as truth tables) | `O(rules · W)` | — | — | `rules` (tests) |
| Depth / area tree extraction: Knuth's generalisation of Dijkstra | `O(E log E)` | `O(E)` | Knuth, IPL 1977 | `extract` |
| Randomised area extraction (seeded noise) | `O(E log E)` each | `O(E)` | E-Syn pool extraction, Chen et al., DAC 2024 | `extract` |
| Candidate rebuild with strash; exact ANDs and arrival-time depth | `O(candidate)` | `O(candidate)` | — | `extract`, `cost` |
| Window check: candidate composed with shared nodes vs cone, exhaustive simulation | `O(cone · W)` | `O(cone · W)` | — | `lib` |
| Splice-time exact gain: new nodes vs MFFC with the new nodes in place, graph levels | `O(candidate + MFFC)` | `O(MFFC)` | DAG-aware gain accounting (Mishchenko, Chatterjee, Brayton, DAC 2006; ABC `Dar_LibEval`) | `lib` |

