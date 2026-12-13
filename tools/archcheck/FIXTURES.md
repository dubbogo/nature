# Recorded oracle fixtures

`tests/fixtures/` holds the differential corpus for this gate. Each case pairs an input tree with
the exact output of the Python implementation this crate replaced.

## Provenance

| Item | Value |
| --- | --- |
| Oracle | `scripts/check_architecture.py` at commit `a94a097` (deleted by the port; recover with `git show a94a097:scripts/check_architecture.py`) |
| Interpreter used to record | CPython 3.13.12 |
| Recorded on | 2026-12-13 |
| Recorder | `.workbuddy/port/record_fixtures.py` (local process artefact, not shipped in the repository) |

Re-recording a case, without changing this repository:

```bash
rm -rf /tmp/oracle && mkdir -p /tmp/oracle/repo/scripts
cp -r tools/archcheck/tests/fixtures/<case>/tree/. /tmp/oracle/repo/
git show a94a097:scripts/check_architecture.py > /tmp/oracle/repo/scripts/check_architecture.py
python3 /tmp/oracle/repo/scripts/check_architecture.py   # oracle output for that tree
```

The copy into `scripts/` is required because the oracle located the repository root from its own
file path. `nature-archcheck` takes the root explicitly (`--root`) or derives it from the current
directory, so fixtures need no scaffolding.

## Layout

```
tests/fixtures/<case>/
  tree/            # input: a minimal repository the checker is run against
  expected/
    exit_code      # "0" or "1", one line
    stdout         # exact bytes the oracle wrote to stdout
    stderr         # exact bytes the oracle wrote to stderr
```

## Cases

| Case | Target | Oracle result |
| --- | --- | --- |
| `c0_pass` | Clean minimal tree | exit 0, `5 source files, 2 layer dependency edges` |
| `v1_layer_reverse` | `domain` depends on `adapters` while `adapters/` does not exist | exit 1, 1 finding |
| `v2_contracts_sqlx` | `sqlx` imported in `contracts/` | exit 1, 4 findings (purity ×2, storage location, external crate) |
| `v3_contracts_row` | Driver `Row` type in `contracts/` | exit 1, 1 finding |
| `v4_dep_denied` | `sha2` in dev-dependencies | exit 1, 1 finding |
| `v5_no_exclude` | Root `Cargo.toml` without `exclude = ["reference"]` | exit 1, 1 finding |
| `v6_missing_src` | `crates/nature-core/src` absent | exit 1, single stderr line |
| `v7_storage_misuse` | `sqlx` under `adapters/engines/` | exit 1, 1 finding |
| `v8_unknown_layer` | Unregistered layer imported | exit 1, 2 findings |
| `v9_word_boundary` | `sqlx_code`, `_sqlx`, `Row<T>` in `contracts/` | exit 1, 1 finding (only `Row`) |
| `v10_strings_stripped` | Forbidden names inside a string literal | exit 0 (strings are stripped first) |
| `v11_slash_quirk` | `//` inside a string hides the rest of the line | exit 0 (pins quirk `F2`) |

## The one documented normalisation

The oracle's unknown-layer message ended with `; register it in LAYER_DEPS in check_architecture.py`.
The port says `; register it in LAYER_DEPS`, because the Python file no longer exists and pointing
a reader at a deleted file would be worse than dropping the file name. `tests/oracle_parity.rs`
therefore removes the substring ` in check_architecture.py` from the recorded oracle text before
comparing.

Nothing else is relaxed: exit codes, counts, wording, ordering and line numbers are compared
exactly. No wildcards, no tolerance, no reordering.

## Known oracle quirks kept as-is

These are deliberate compatibility decisions (`DECISIONS.md`, `DEC-5`): the port reproduces them,
and the fixtures pin them so a later fix is a visible, separately decided change.

- **F1** — the string stripper (`r?#?"(?:\\.|[^"\\])*"`) does not recognise raw strings with more
  than one `#` (`r##"…"##`). Text inside such a literal is scanned as code, so a forbidden name in
  it is reported as a violation.
- **F2** — a `//` inside a string is treated as a line comment, so the rest of that line is
  dropped before the string rule runs. Code after such a string on the same line is invisible to
  every check. `v11_slash_quirk` records this.

## Why the tests need no Python

Expectations are recorded artefacts, so `cargo test -p nature-archcheck` runs on a machine with no
interpreter. Re-recording is a maintainer action and requires Python; the oracle stays recoverable
from git history, which is what keeps the corpus auditable after the script was removed.
