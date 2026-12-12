# ADR-005 — Choice nodes

**Decision.** Functionally equivalent alternatives (from rewriting or
FRAIG) are kept as a ring per representative (`choice_next`, with phase),
added by `add_choice(repr, alt)`. Choice members receive *virtual
references* so dangling-node removal keeps them; `dfs_from_sinks(true)`
visits them; `compact` preserves classes whose members survive. Cut
enumeration and mapping (stage 3) will consume the rings (Chatterjee,
Mishchenko et al., "Reducing structural bias in technology mapping", 2006).

**Consequences.** Choices cost one `u32` per node only when used;
`clear_choices` drops them before passes that cannot handle them.
