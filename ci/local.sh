#!/usr/bin/env bash
# Runs the CI quality gates locally (same commands as .github/workflows/ci.yml).
# Optional tools (cargo-deny, cargo-vet, the MSRV toolchain) are skipped with
# a note when missing. Usage: ci/local.sh [--quick]   (--quick: fmt, clippy, tests)
set -u
cd "$(dirname "$0")/.."

failed=()
run() {
    local name=$1
    shift
    printf '\n==> %s: %s\n' "$name" "$*"
    if "$@"; then
        printf '    ok\n'
    else
        printf '    FAILED\n'
        failed+=("$name")
    fi
}
have() { command -v "$1" >/dev/null 2>&1; }

run fmt cargo fmt --all -- --check
run fmt-fuzz sh -c 'cd fuzz && cargo fmt --check'
run clippy cargo clippy --workspace --all-targets -- -D warnings
run test cargo test --workspace
if [ "${1:-}" != "--quick" ]; then
    run doc env RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
    if rustup toolchain list 2>/dev/null | grep -q '^1\.88'; then
        run msrv cargo +1.88 check --workspace --all-targets
    else
        printf '\n==> msrv: skipped (rustup toolchain install 1.88)\n'
    fi
    if have cargo-deny; then run deny cargo deny check; else printf '\n==> deny: skipped (cargo install cargo-deny --locked)\n'; fi
    if have cargo-vet; then run vet cargo vet --locked; else printf '\n==> vet: skipped (cargo install cargo-vet --locked)\n'; fi
    run fuzz-build sh -c 'cd fuzz && cargo check --quiet'
fi

if [ ${#failed[@]} -eq 0 ]; then
    printf '\nAll gates passed.\n'
else
    printf '\nFailed: %s\n' "${failed[*]}"
    exit 1
fi
