# Rust toolchain policy

**Status:** normative for all new work in this repository.

All Quervant workspace crates and first-party benchmark adapters/probes use exactly
**Rust 1.98.1** for development, builds and qualification. `rust-toolchain.toml` pins
that version plus `rustfmt`, `clippy` and `llvm-tools-preview`. There is no separately
supported minimum compiler release and no older-compiler CI or local test matrix. Do
not use floating channels. Run ordinary Cargo commands from the pinned repository
root; use the explicit pin when invoking tools outside it. Verify the actual `rustc`
and `cargo` versions before qualification. Change the pin, installer, CI and relevant
commands together only in a separately reviewed toolchain-upgrade PR. Preserve locked
dependencies and existing feature, coverage, and real-boundary correctness gates.
Historical receipts and source-specific plans describe their execution-time conditions
and are not present-day compatibility instructions. Old source-pinned receipts remain
immutable; reproduce them only under their recorded historical contract, outside
normal current qualification.

## Rationale

Earlier development work carried two compilers: a floating `stable` channel for CI and
an explicit `rust-version = "1.85"` minimum that had to be re-verified separately. That
doubled the lint/test matrix, forced dependency pins chosen for the older release, and
made installer and ad-hoc `cargo +toolchain` behaviour ambiguous. Quervant now
qualifies exactly one release. This is a forward policy change: historical records that
mention an older compiler or a minimum version remain accurate for the run they
describe.

## Setup

```sh
rustup toolchain install 1.98.1 --profile minimal \
  --component rustfmt,clippy,llvm-tools-preview
rustc --version   # must be 1.98.1
cargo --version   # must be 1.98.1
```

Cargo metadata no longer declares a `rust-version` field anywhere in this repository.
That field is a minimum-version declaration, not an exact pin; the authoritative
selection is `rust-toolchain.toml` plus the explicit pin used by the installer, CI and
child processes.

## Installer behaviour

`install.sh` installs one pinned toolchain and no other compiler:

- A fresh Rustup bootstrap passes `--default-toolchain none` and never installs a
  floating toolchain as a side effect.
- The pinned release and its components are installed once; a re-run installs only
  genuinely missing components.
- A **missing** global Rustup default is set to the pin. An existing default is left
  untouched, and nothing is uninstalled — including older toolchains a developer keeps
  for unrelated projects.
- Cargo developer tools are installed and invoked as `cargo +1.98.1 …`, so tool builds
  do not depend on an ambient default. `--skip-rust` still requires the pin to be
  present before any Cargo tool work happens; it never falls back to another compiler.
- `--mock` prints the exact argv and never invokes sudo, the package manager, rustup or
  cargo.

Using the pin explicitly outside the repository (or in a child build against a
historical source revision) keeps the compiler deterministic:

```sh
cargo +1.98.1 build --manifest-path /path/to/checkout/Cargo.toml
# or, for a whole child process group:
RUSTUP_TOOLCHAIN=1.98.1 <command>
```

Do not set a global Rustup override or shell-profile default as a substitute for the
repository pin.

## Verification

`tests/toolchain/check_policy.py` is a narrow, dependency-free guard. It verifies the
pin file, rejects any `rust-version` field in a tracked first-party manifest, checks
that `install.sh` declares the same release, and validates the actual `rustc` and
`cargo` version output. The broad CI `workspace` job runs it, the policy unit tests
and the installer contract tests before formatting, Clippy, tests, coverage and
docs; the final required `rust` job aggregates the selected jobs. Change-aware
selection is owned by [QA_EXECUTION_POLICY.md](QA_EXECUTION_POLICY.md), which keeps
the exact compiler pin and never permits an older compiler.

```sh
python3 tests/toolchain/check_policy.py
python3 -m unittest discover -s tests/toolchain -p 'test_*.py' -v
bash tests/toolchain/test-install.sh
```

The checker proves the engineering boundary; Cargo itself has no built-in mechanism
to enforce an exact compiler release. Local/hosted gate assignment follows
[QA_EXECUTION_POLICY.md](QA_EXECUTION_POLICY.md) and [AGENTS.md](../AGENTS.md). All
selected Rust gates use this pin; scope selection can omit jobs but never changes the
compiler or the toolchain-policy guard.

## Upgrade procedure

A toolchain upgrade is its own reviewed change: update `rust-toolchain.toml`, the
`PROJECT_RUST_TOOLCHAIN` literal in `install.sh`, the CI toolchain setup, the live
qualification command lists, and the documentation in one PR, then re-run the full
local and hosted gates. Dependency upgrades remain separate work with their own
semantic tests. See [TESTING.md](TESTING.md) for the mandatory quality gates.
