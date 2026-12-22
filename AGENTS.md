# Agent instructions

## Language policy: Rust only

- This repository is and must remain **100% Rust**.
- Every committed source file, tool, test, generator, validator, build helper,
  automation script, and repository script must be written in Rust.
- Never add Python, shell script files, C/C++, JavaScript/TypeScript, Perl,
  Ruby, Makefiles, or any other programming language to the repository.
- Do not use Python or any other non-Rust language to generate or mutate
  repository files, including ledger snapshots and documentation. Extend a
  Rust binary under `tools/bin/` instead.
- Keep all Rust code safe: `#![forbid(unsafe_code)]`, no C/C++ code, and no
  non-Rust tooling. Cargo/CLI invocations shown in documentation are usage
  examples, not scripts to commit.

## Translation ledger maintenance

This repository keeps a Rust-computed translation ledger for the C++ reference:

- `tools/port-ledger/ledger.tsv`: C++ module to Rust target mapping and status.
- `tools/port-ledger/cxx-authored.csv`: snapshot of authored, byte-exact C++
  functions and machine-code bytes per module.
- `tools/bin/port-ledger.rs`: Rust tool that validates and renders the ledger.
- `docs/TRANSLATION_LEDGER.md`: methodology and generated detailed table.
- `README.md`: generated **Translation Ledger** summary section.

Whenever you translate, refactor, test, or change parity for a C++ module,
update the ledger in the same change:

1. Update the matching row(s) in `tools/port-ledger/ledger.tsv`:
   - keep `cxx_module` unchanged;
   - update `rust_targets` if files move or split;
   - use `verified` only when the mapped Rust target(s) contain tests
     (`#[test]` or `#[cfg(test)]`);
   - use `ported` for implemented and wired code that does not meet the
     `verified` test rule;
   - use `partial` for known approximations or incomplete fidelity, and state
     the limitation in `notes`;
   - use `excluded` only for debug/non-runtime C++ code, with `-` as targets.
2. If C++ coverage changed, refresh `tools/port-ledger/cxx-authored.csv` from
   the local `N0zoM1z0/th10` checkout's `config/matches.csv`,
   `function-origins.csv`, and `functions.csv` (authored exact matches only)
   using the Rust tool; never use Python or a shell script generator:
   ```bash
   cargo run --release --bin port-ledger -- --reference ~/Descargas/th10 --update-snapshot
   ```
3. Regenerate the checked-in Markdown from the Rust tool; never hand-edit the
   blocks between `PORT-LEDGER` / `TRANSLATION-LEDGER` markers:
   ```bash
   cargo run --release --bin port-ledger -- --write
   cargo run --release --bin port-ledger -- --check
   cargo run --release --bin port-ledger -- --reference ~/Descargas/th10 --check
   ```
4. Before committing, run:
   ```bash
   cargo test
   cargo clippy --all-targets -- -D warnings
   cargo build --release
   cargo run --release --bin port-ledger -- --check
   cargo run --release --bin verify-ledger -- --check
   ```
5. Commit in English with a summary and technical description. Do not push.

Do not inflate statuses. Coverage percentages measure translated C++ source;
they are not proof of behavioral correctness.

## Verification ledger maintenance

The complementary verification ledger tracks format/pipeline evidence,
required runtime scenarios and engineering guardrails:

- `tools/verify-ledger/formats.tsv`: golden format/pipeline requirement
  registry with `test:<path>::<test-name>` or `-` gaps.
- `tools/verify-ledger/scenarios.tsv`: required headless/live-assets scenario
  registry with `test:`/`example:` evidence or `-` gaps.
- `tools/bin/verify-ledger.rs`: Rust validator/generator for both registries
  and generated Markdown.
- `docs/VERIFICATION_LEDGER.md`: methodology and generated tables.
- `README.md`: generated **Verification Ledger** summary section.

Rules:

- Every tool, test, script and generator for this ledger must be Rust; never
  add Python, shell scripts or other languages.
- When a test or live gameplay case is added, renamed or removed, update the
  matching TSV row in the same change. Recompute generated blocks with the Rust
  tool; never hand-edit the blocks between `VERIFICATION-LEDGER` / `VERIFY-LEDGER`
  markers:
  ```bash
  cargo run --release --bin verify-ledger -- --write
  cargo run --release --bin verify-ledger -- --check
  ```
- Never inflate coverage. A row counts only when the referenced Rust
  `#[test]`/case literal really exists in the repository. Leave unautomated
  requirements in the TSV with `-` and document the gap.
- A covered row is evidence, not proof of full semantic equivalence or visual
  parity; run `cargo test`, clippy, release build and the live gameplay harness
  when assets are available.
