# Fixture corpus

`tests/fixtures/` is the regression corpus for this gate. Each case pairs an input tree with the
exact output the checker must produce: exit code, stdout and stderr, compared byte for byte by
`tests/fixtures_corpus.rs` (library level and binary level).

## Provenance

| Item | Value |
| --- | --- |
| Oracle | `scripts/check_architecture.py` at commit `a94a097` (deleted by the port; recover with `git show a94a097:scripts/check_architecture.py`) |
| Interpreter used to record the oracle cases | CPython 3.13.12 |
| Recorded on | 2026-12-13 |
| Spec-derived cases reviewed on | 2026-12-13 (review rounds `PR #2`, `PR #7`, and the self/glob follow-up) |
| Phase-scope cases `v28`–`v31` recorded on | 2026-12-14 (phase-aware allowlist, spec §15.2) |
| Phase 8 scope cases `v43`–`v44` recorded on | 2026-12-16 (Operation Ledger review phase, spec §15.2/§16) |
| Phase 18 scope cases `v49`–`v50` recorded on | 2026-12-17 (Runtime Closure phase, spec §15.2/§16) |
| Phase 19 scope cases `v51`–`v52` recorded on | 2026-12-18 (0-Token Signal Ingestion phase, RFC 0229, spec §15.2/§16) |
| Phase 21 scope cases `v55`–`v56` recorded on | 2026-12-19 (Controlled Evolution phase, RFC 0268, spec §15.2/§16) |
| `v30_phase_undefined` re-recorded on | 2026-12-19 (the allowed-phase list in its message now ends with `21`; same rule, same exit code) |
| Dependency-table coverage cases `v32`–`v35` recorded on | 2026-12-14 (target, build and undeclared-phase tables) |

A case's `expected/` files come from one of two sources, marked in the table below:

- **oracle** — the exact output the Python gate produced for that tree. Those expectations were
  not edited except for the one cleanup noted under "Deltas from the oracle".
- **spec** — written from the message format and the rule in `docs/PROJECT_SPEC.md`, then run
  against the implementation. Any disagreement was treated as a defect in one of the two, not as
  a reason to overwrite the expectation.

Re-recording an **oracle** case requires the deleted script:

```bash
rm -rf /tmp/oracle && mkdir -p /tmp/oracle/repo/scripts
cp -r tools/archcheck/tests/fixtures/<case>/tree/. /tmp/oracle/repo/
git show a94a097:scripts/check_architecture.py > /tmp/oracle/repo/scripts/check_architecture.py
python3 /tmp/oracle/repo/scripts/check_architecture.py   # oracle output for that tree
```

The copy into `scripts/` is required because the oracle located the repository root from its own
file path. `nature-archcheck` takes the root explicitly (`--root`) or derives it from the current
directory, so fixtures need no scaffolding. The oracle reference stays in git history, which is
what keeps the recorded expectations auditable.

## Layout

```
tests/fixtures/<case>/
  tree/            # input: a minimal repository the checker is run against
  expected/
    exit_code      # "0" or "1", one line
    stdout         # exact bytes written to stdout
    stderr         # exact bytes written to stderr
```

## Cases

| Case | Source | Target |
| --- | --- | --- |
| `c0_pass` | oracle | Clean minimal tree: exit 0, `5 source files, 2 layer dependency edges` |
| `c1_composition_root_pass` | spec | `bootstrap/composition_root.rs` wires an adapter: allowed (§3.2 item 6) |
| `v1_layer_reverse` | oracle | `domain` imports `adapters` while `adapters/` does not exist |
| `v2_contracts_sqlx` | oracle | `sqlx` imported in `contracts/`: 4 findings (purity ×2, storage location, external crate) |
| `v3_contracts_row` | oracle | Driver `Row` type in `contracts/` |
| `v4_dep_denied` | oracle | `sha2` in dev-dependencies |
| `v6_missing_src` | oracle | `crates/nature-core/src` absent |
| `v7_storage_misuse` | oracle | `sqlx` under `adapters/engines/` |
| `v8_unknown_layer` | oracle | Unregistered layer directory |
| `v9_word_boundary` | oracle | `sqlx_code`, `_sqlx`, `Row<T>` in `contracts/`: only `Row` is reported |
| `v10_strings_stripped` | oracle | Forbidden name inside a cooked string: not a violation |
| `v11_slash_in_string` | spec | `//` inside a string followed by `use sqlx::Pool;` on the same line: 3 findings |
| `v12_inline_layer_path` | spec | `crate::adapters::…` written in an expression, no `use` statement |
| `v13_super_escape` | spec | `super::super::adapters` from `domain/nested/mod.rs` |
| `v14_bootstrap_wiring` | spec | `bootstrap/config.rs` wires an adapter: rejected |
| `v15_contracts_inline_dep` | spec | `serde_json::…` reached through an inline path in `contracts/` |
| `v16_raw_string` | spec | Raw literal with `##` containing a quote and a forbidden name: not scanned |
| `v17_nested_block_comment` | spec | `crate::adapters` between an inner and the outer comment terminator |
| `v18_raw_identifier` | spec | `crate::r#adapters::storage` — a raw identifier is the same dependency as `crate::adapters` |
| `v19_second_crate` | spec | A second product crate whose `domain/` imports `sqlx` and whose manifest declares `sha2`: both are found |
| `v20_inline_mod_super` | spec | `super::super::adapters` inside `mod nested { … }` stays in `domain` (not reported), while a real `crate::adapters` in a sibling file is (1 finding, not 2) |
| `v21_crate_root_inline_mod` | spec | `src/lib.rs` holds `mod outer { mod inner { … } }`: the chain now reaches `crate::adapters`, a reverse dependency from the root layer that the file-path-only reading skipped |
| `v22_macro_mod_def_site` | spec | A `mod` declared inside `macro_rules!` in `lib.rs` is not resolved at its definition site (1 finding from the real violation in `domain/`, not 2) |
| `v23_unicode_mod_name` | spec | `mod λόγος { … }` adds a level like any other module, so the block's `super` chain stays in `domain` (1 finding, not 2) |
| `v24_brace_group` | spec | A reverse dependency hidden in `crate::{contracts::Lane, adapters::storage}`: the group is expanded and `adapters` is found |
| `v25_self_path` | spec | `use self::adapters::storage;` in `src/lib.rs` is `crate::adapters` and is reported; the same spelling inside `domain/mod.rs` stays in `domain` |
| `v26_root_glob` | spec | `use crate::{*};` has no first segment; it expands to every registered product layer, so the root layer is reported against `domain`, `kernel`, `runtime` and `adapters` |
| `v27_crate_alias` | spec | `use crate as k;` then `k::adapters::storage` in `domain/`: the alias is the crate root, so the reverse dependency is reported |
| `v28_phase1_allowlist` | spec | Root manifest declares `phase = 1`: `agent-client-protocol` and `reqwest` (Phase 1, spec §15.2) pass, summary names Phase 1 |
| `v29_phase1_denied` | spec | `phase = 1` with `rmcp` (Phase 2): rejected as outside the Phase 1 allowlist |
| `v30_phase_undefined` | spec | `phase = 255`, outside the phases defined by spec §16: `exit 1` lists the defined phases |
| `v31_phase_not_integer` | spec | `phase = "one"`: `exit 1` on the type instead of silently reading Phase 0 |
| `v32_target_dep_denied` | spec | `[target.'cfg(unix)'.dependencies]` with `sqlx` under `phase = 1`: rejected, and the diagnostic names the target |
| `v33_target_dev_dep_denied` | spec | `[target.'cfg(unix)'.dev-dependencies]` with `sha2` under `phase = 1`: rejected as a target-conditional dev-dependency |
| `v34_build_dep_denied` | spec | `[build-dependencies]` with `sha2` under `phase = 1`: rejected, because a build script is compiled with the crate |
| `v35_phase_undeclared` | spec | No `[workspace.metadata.nature]` table at all, with `reqwest` (Phase 1) declared: the gate falls back to Phase 0 and rejects it |
| `v36_phase4_allowlist` | spec | Root manifest declares `phase = 4`: `sqlx`, `sha2` and the still-used `getrandom` pass, summary names Phase 4 |
| `v37_phase4_denied` | spec | `phase = 4` with `axum` (Phase 6): rejected as outside the Phase 4 allowlist |
| `v38_phase3_getrandom` | spec | Root manifest declares `phase = 3` and the crate declares `getrandom`: the Phase 2 dependency remains allowed in the cumulative Phase 3 row |
| `v39_phase6_allowlist` | spec | Root manifest declares `phase = 6`: the Phase 6 dependency `axum` and prior cumulative dependencies pass, summary names Phase 6 |
| `v40_phase6_denied` | spec | `phase = 6` with `tower`: rejected as outside the Phase 6 allowlist even though it is a common Axum-adjacent dependency |
| `v41_phase7_allowlist` | spec | Root manifest declares `phase = 7`: the Phase 7 dependency `cargo-nextest` and prior cumulative dependencies pass, summary names Phase 7 |
| `v42_phase7_denied` | spec | `phase = 7` with `tracing-subscriber`: rejected as outside the Phase 7 allowlist |
| `v43_phase8_allowlist` | spec | Root manifest declares `phase = 8`: the cumulative Phase 7 set remains allowed and the summary names Phase 8 |
| `v44_phase8_denied` | spec | `phase = 8` with `tracing-subscriber`: rejected as outside the Phase 8 allowlist |
| `v45_phase9_allowlist` | spec | Root manifest declares `phase = 9`: the cumulative Phase 8 set remains allowed and the summary names Phase 9 |
| `v46_phase9_denied` | spec | `phase = 9` with `tracing-subscriber`: rejected as outside the Phase 9 allowlist |
| `v47_phase17_allowlist` | spec | Root manifest declares `phase = 17`: the cumulative Phase 9 set remains allowed and the summary names Phase 17 |
| `v48_phase17_denied` | spec | `phase = 17` with `tracing-subscriber`: rejected as outside the Phase 17 allowlist |
| `v49_phase18_allowlist` | spec | Root manifest declares `phase = 18`: Phase 18 reuses the cumulative Phase 17 set without new dependencies and the summary names Phase 18 |
| `v50_phase18_denied` | spec | `phase = 18` with `tracing-subscriber`: rejected as outside the Phase 18 allowlist |
| `v51_phase19_allowlist` | spec | Root manifest declares `phase = 19`: the cumulative Phase 19 set plus the Windows-only `cap-primitives` dependency from RFC 0229 A3 is allowed |
| `v52_phase19_denied` | spec | `phase = 19` with `tracing-subscriber`: rejected as outside the cumulative Phase 19 allowlist |
| `v53_phase19_windows_only_denied` | spec | `phase = 19` with `cap-primitives` in unconditional, Unix-target and build-dependency tables: only `[target.'cfg(windows)'.dependencies]` is allowed |
| `v54_phase19_cap_std_denied` | spec | `phase = 19` with `cap-std`: rejected because A3 selects only `cap-primitives` as the audited Windows abstraction |
| `v55_phase21_allowlist` | spec | Root manifest declares `phase = 21`: Phase 21 introduces no dependency, so the cumulative set is identical to Phase 19 (including the Windows-only `cap-primitives`) |
| `v56_phase21_denied` | spec | `phase = 21` with `tracing-subscriber`: rejected as outside the cumulative Phase 21 allowlist |

## Deltas from the oracle

The port keeps the oracle's rules, message wording and finding order, and deliberately differs in
thirteen places. Each difference is pinned by a case, so reverting one breaks the corpus:

1. **One-pass lexing.** The oracle removed line comments before string literals, so a `//` inside
   a string truncated the line. Code after such a string became invisible (`v11` used to pass
   with exit 0; the SQLite path in `contracts/` was never reported). The port scans once and masks
   each literal as it is entered.
2. **Raw literals with several `#`.** The oracle's `r?#?"…"` pattern did not match `r##"…"##`
   wholesale: for a literal containing a quote it masked only up to the first quote, leaving the
   rest as code. `v16` would have been a false positive.
3. **Nested block comments.** Rust allows `/* /* */ */`; only the port honours the nesting, so the
   reference in `v17` stays inside the comment.
4. **Layer references beyond `use`.** The oracle only read `use` statements. Inline paths
   (`v12`), `super` chains (`v13`) and the composition-root restriction (`v14`, `c1`) are checked
   here; the first three would have passed silently before.
5. **Raw identifiers.** `crate::r#adapters` is a legal spelling of `crate::adapters`. Parsing
   stopped at `#` and read the segment `r`, which is no layer, so the dependency vanished (`v18`).
   Raw identifiers are now normalised before the layer is resolved.
6. **Scan scope.** The oracle scanned `crates/nature-core/src` and read that one manifest. A second
   product crate was therefore outside every check, with no warning: `v19` keeps both its
   dependency and its storage-driver violation visible. Crates are now discovered from `crates/`.
7. **Inline `mod` blocks.** `super` is counted from where it is written, so a `mod name { … }` block
   adds a level. Two consequences, in opposite directions, both pinned:

   - removed false positive: reading only the file path popped one level too many and reported a
     dependency on `adapters` that was really the current layer (`v20`);
   - added detection: in `src/lib.rs` / `src/main.rs` the module path is empty, so the old reading
     skipped every `super` chain (`pops > module.len()` with `len == 0`) and never reported a
     reverse dependency from the root layer. With blocks counted, `v21` is reachable and reported.

   A chain long enough to touch the crate root is otherwise caught under either reading, because
   every `super` token in a chain is also parsed as its own head.
8. **Macro token trees.** A `mod` inside `macro_rules!` is a module where the macro is expanded, not
   where it is written, and a `super` / `self` there resolves against the expansion site. Treating the
   definition site as the module path invented a root-layer dependency for `v22`; such chains are now
   unjudged. `crate::` paths inside a macro body are still judged, because they resolve the same way
   wherever the expansion happens. This is a deliberate coverage gap: the gate does not expand
   macros, so it cannot know the call site.
9. **Unicode module names.** Rust identifiers are Unicode. Reading module names as ASCII dropped
   `mod λόγος { … }` from the module path and reported an invented dependency (`v23`).
10. **`self` paths.** The oracle and the first Rust port only recognised `crate`, the crate's own
    name and `super`; `self` fell through and the dependency vanished. `self::…` now resolves
    against the module where it is written (`v25`). Inside a macro token tree it stays unjudged,
    because the expansion site decides the module.
11. **Root globs.** A bare `*` after a root (`crate::*`, `self::*`, `super::*`, and `{*}` groups)
    has no first segment and used to produce no reference. It now expands to the module it globs:
    the crate root yields every registered product layer (`v26`), a layer's own module yields that
    layer, and an inline `mod` under the crate root stays in the root layer. `crate::*` is still
    judged inside a macro; `self` / `super` token trees are not.
12. **Root aliases.** `use crate as k;` — and `extern crate self as k;`, `use crate::{self as k}`,
    `pub use crate as k;` — rename a path root. `k` is not a built-in root, so `k::adapters::…`
    resolved to nothing and a legal spelling of the violation was cheaper than the plain one
    (`v27`). Aliases now resolve like the root they name: a crate alias is the crate root (`k::*`
    expands to every registered layer), a `self` / `super` alias is the module written at the
    `use`. Scope is approximated per file — visible throughout the file, including sibling inline
    `mod` blocks — which can only add a finding. A same-named mention after `::` stays a path
    segment (`crate::k::adapters` is not `crate::adapters`).
13. **Phase-scoped dependency allowlist.** The oracle (and the first port) had one hard-coded
    Phase 0 list, so introducing the next phase's dependency would either fail the gate or force
    the list to be widened for every phase at once. The current phase is now declared by
    `[workspace.metadata.nature] phase` in the root manifest and selects one cumulative row of
    `PHASE_SCOPES`; a missing key stays at Phase 0, and a non-integer or undefined phase is an
    error. `v28`–`v31` pin the four behaviours (allowed, denied, undefined, non-integer).
14. **Dependency-table coverage.** The phase check read only `[dependencies]` and
    `[dev-dependencies]`, so a crate declared under `[target.<spec>]` or `[build-dependencies]`
    was compiled into the product while the gate reported success — the live instance was
    `rustix` under `[target.'cfg(unix)'.dependencies]`. All four tables are now read and judged
    against the same rows, and the diagnostic names the target when the table is conditional.
    `[workspace.dependencies]` stays out of scope by design: a version declared at the workspace
    root is not a dependency of any product crate until that crate lists it, which is where this
    check sees it. `v32`–`v35` pin a target dependency, a target dev-dependency, a build
    dependency and the undeclared-phase fallback.

Two smaller consequences:

- `v8`'s recorded message ended with `; register it in LAYER_DEPS in check_architecture.py`. That
  file no longer exists, so the trailing ` in check_architecture.py` was dropped from the
  expectation instead of being normalised away at comparison time.
- The summary line counts **unique `(file, dependency layer)` pairs**, not the number of `use`
  statements. Both `c0_pass` and every other oracle case keep the same count; the rule only
  differs when a file mentions one layer several times.

## Negative controls

Each check was disabled in turn and the corpus had to fail. Results, produced by editing
`src/lib.rs`, running `cargo test -p nature-archcheck --test fixtures_corpus`, and restoring:

| Mutation | Case that fails |
| --- | --- |
| Read layer references only from `use` statements | `v12_inline_layer_path` (exit 1 → 0) |
| Drop the keyword's own level in `super` resolution | `v13_super_escape` (panic in path resolution) |
| Allow adapter wiring in every bootstrap file | `v14_bootstrap_wiring` (exit 1 → 0) |
| Stop recognising raw literals | `v16_raw_string` (exit 0 → 1) |
| Treat the first `*/` as the end of a block comment | `v17_nested_block_comment` (exit 0 → 1) |
| Strip line comments before literals, as the oracle did | `v11_slash_in_string` (exit 1 → 0) |
| Read no paths at all | `c0_pass` (edge count 2 → 0) |
| Stop stripping the `r#` prefix in path segments | `v18_raw_identifier` (exit 1 → 0) |
| Discover only `crates/nature-core` | `v19_second_crate` (exit 1 → 0) |
| Resolve `super` against the file path instead of the enclosing inline `mod` | `v20_inline_mod_super` (1 finding → 2) |
| Skip inline blocks entirely, i.e. the old file-path reading | `v21_crate_root_inline_mod` (exit 1 → 0) |
| Parse `mod` inside macro token trees as a module at the definition site | `v22_macro_mod_def_site` (1 finding → 2) |
| Read module names as ASCII only | `v23_unicode_mod_name` (1 finding → 2) |
| Ignore brace groups in a path root | `v24_brace_group` (exit 1 → 0) |
| Treat `self` as an unrecognised root | `v25_self_path` (exit 1 → 0) |
| Drop a bare root glob | `v26_root_glob` (exit 1 → 0) |
| Stop collecting `use … as …` root aliases | `v27_crate_alias` (exit 1 → 0) |
| Read the phase as a constant instead of from the root manifest | `v28_phase1_allowlist` (exit 0 → 1) |
| Fall back to Phase 0 for a phase the plan does not define | `v30_phase_undefined` (exit 1 → 0) |
| Coerce a non-integer `phase` to the default | `v31_phase_not_integer` (exit 1 → 0) |
| Drop `getrandom` from the Phase 4 row | `v36_phase4_allowlist` (exit 0 → 1) |
| Allow every declared dependency in Phase 4 | `v37_phase4_denied` (exit 1 → 0) |
| Read only `[dependencies]` / `[dev-dependencies]`, as before | `v32_target_dep_denied` (exit 1 → 0) |
| Skip `[target.<spec>.dev-dependencies]` | `v33_target_dev_dep_denied` (exit 1 → 0) |
| Skip `[build-dependencies]` | `v34_build_dep_denied` (exit 1 → 0) |
| Fall back to the newest phase row when `phase` is absent | `v35_phase_undeclared` (exit 1 → 0) |
| Drop `getrandom` from the Phase 3 cumulative row | `v38_phase3_getrandom` (exit 0 → 1) |
| Drop `axum` from the Phase 6 row | `v39_phase6_allowlist` (exit 0 → 1) |
| Add `tower` to the Phase 6 row without a spec dependency entry | `v40_phase6_denied` (exit 1 → 0) |
| Drop `cargo-nextest` from the Phase 7 row | `v41_phase7_allowlist` (exit 0 → 1) |
| Add `tracing-subscriber` to Phase 7 without a spec dependency entry | `v42_phase7_denied` (exit 1 → 0) |
| Drop `cargo-nextest` from the Phase 8 row | `v43_phase8_allowlist` (exit 0 → 1) |
| Add `tracing-subscriber` to Phase 8 without a spec dependency entry | `v44_phase8_denied` (exit 1 → 0) |
| Drop the Phase 18 row, so `phase = 18` becomes an undefined phase | `v49_phase18_allowlist` (exit 0 → 1) |
| Add `tracing-subscriber` to Phase 18 without a spec dependency entry | `v50_phase18_denied` (exit 1 → 0) |
| Drop the Phase 19 row, so `phase = 19` becomes an undefined phase | `v51_phase19_allowlist` (exit 0 → 1) |
| Add `tracing-subscriber` to Phase 19 without a spec dependency entry | `v52_phase19_denied` (exit 1 → 0) |
| Drop `cap-primitives` from Phase 19 or allow it outside the Windows normal-dependency table | `v51_phase19_allowlist` (exit 0 → 1) or `v53_phase19_windows_only_denied` (exit 1 → 0) |
| Add `cap-std` to Phase 19 without a spec dependency entry | `v54_phase19_cap_std_denied` (exit 1 → 0) |
| Drop the Phase 21 row, so `phase = 21` becomes an undefined phase | `v55_phase21_allowlist` (exit 0 → 1) |
| Add `tracing-subscriber` to Phase 21 without a spec dependency entry | `v56_phase21_denied` (exit 1 → 0) |
| Always use the newest phase's allowlist instead of the declared one | `v19_second_crate` (stderr differs: `sha2` becomes allowed; the whole corpus unravels from there) |

Unit tests in `src/lib.rs` carry the same controls at function level: literal forms,
`super` chains, inline `mod` resolution, macro token trees, Unicode module names, brace-group
expansion, `self` paths, root globs, root aliases, the composition-root split, the inline-path
scan and word boundaries.

## Why the tests need no Python

Expectations are committed artefacts, so `cargo test -p nature-archcheck` runs on a machine with
no interpreter. Re-recording is a maintainer action and requires Python 3.11+ (the oracle used
`tomllib`); the oracle stays recoverable from git history.
