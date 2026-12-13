// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Architecture boundary checker (spec §3.2, §4.6, §16 Phase 0 dependency scope).
//!
//! Four things are checked:
//!
//! 1. Layer dependency direction: `contracts/` depends on no upper layer; `domain/` depends only
//!    on `contracts`; `kernel/` depends only on `contracts` and `domain`; `runtime/` does not
//!    depend on `adapters/`; `adapters/` does not depend back on `runtime/`; `bootstrap/` may
//!    wire everything.
//! 2. `contracts/` purity: no paths or types from `sqlx`, `rusqlite`, `reqwest`, `rmcp`,
//!    `agent_client_protocol`, and no SQLite connection/transaction types.
//! 3. The storage driver appears only in `adapters/storage/`.
//! 4. Phase 0 dependency scope: dependencies of `crates/nature-core/Cargo.toml` must stay within
//!    the allowlist in spec §16; the root `Cargo.toml` must `exclude` `reference/`.
//!
//! `reference/` is an external snapshot that is not compiled, so it is skipped implicitly: the
//! scanner only walks `crates/nature-core/src`.
//!
//! This crate replaces `scripts/check_architecture.py`, which was a Python gate. The behaviour
//! is a port of that implementation, and `tests/fixtures/` holds the recorded oracle outputs.
//! See `FIXTURES.md` in this directory for provenance and for the one documented normalisation
//! used when comparing against the oracle.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use toml::Value;

/// Outcome of one checker run: everything a process-level caller can observe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Process exit code: `0` when the architecture is clean, `1` when it is not.
    pub exit_code: u8,
    /// Text written to stdout. Empty when the check failed.
    pub stdout: String,
    /// Text written to stderr. Empty when the check passed.
    pub stderr: String,
}

/// Layers each layer may depend on (itself included). `""` stands for `lib.rs` / `main.rs`
/// directly under `src`.
const LAYER_DEPS: &[(&str, &[&str])] = &[
    ("contracts", &["contracts"]),
    ("domain", &["contracts", "domain"]),
    ("kernel", &["contracts", "domain", "kernel"]),
    ("runtime", &["contracts", "domain", "kernel", "runtime"]),
    ("adapters", &["contracts", "domain", "kernel", "adapters"]),
    (
        "bootstrap",
        &[
            "contracts",
            "domain",
            "kernel",
            "runtime",
            "adapters",
            "bootstrap",
        ],
    ),
    ("", &["contracts", "bootstrap"]),
];

/// Why each layer exists, quoted in violation messages.
const LAYER_HINT: &[(&str, &str)] = &[
    (
        "contracts",
        "Ports and shared types are the core boundary and must not depend on host layers.",
    ),
    (
        "domain",
        "Domain logic must stay IO-free and infrastructure-free so it can be tested exhaustively.",
    ),
    (
        "kernel",
        "kernel carries local rules only; it must not depend on runtime / adapters.",
    ),
    (
        "runtime",
        "runtime reaches infrastructure through Ports; it must not depend on adapters directly.",
    ),
    (
        "adapters",
        "adapters implement Ports and must not depend back on runtime.",
    ),
    (
        "",
        "main.rs only loads configuration and starts up; it carries no business logic.",
    ),
];

/// External crates `contracts/` may use (anything else counts as a boundary violation).
const CONTRACTS_ALLOWED_EXTERNAL: &[&str] = &[
    "serde",
    "thiserror",
    "async_trait",
    "tokio",
    "tokio_util",
    "tracing",
];

/// Direct and dev dependencies allowed in Phase 0 (spec §16).
const PHASE0_ALLOWED_DEPS: &[&str] = &[
    "tokio",
    "tokio-util",
    "async-trait",
    "serde",
    "serde_json",
    "thiserror",
    "anyhow",
    "tracing",
    "uuid",
];

/// Dev dependencies allowed in Phase 0 (spec §16).
const PHASE0_ALLOWED_DEV_DEPS: &[&str] = &["serde_json", "tempfile", "tokio", "async-trait"];

/// `use` roots that are never external crates.
const BUILTIN_ROOTS: &[&str] = &[
    "crate",
    "self",
    "super",
    "std",
    "core",
    "alloc",
    "nature_core",
];

/// Prefix of the only directory allowed to touch the storage driver (spec §3.2 item 5).
const STORAGE_PREFIX: &str = "adapters/storage";

static BLOCK_COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").expect("block comment regex is valid"));
static LINE_COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"//[^\n]*").expect("line comment regex is valid"));
static STRING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"r?#?"(?:\\.|[^"\\])*""#).expect("string regex is valid"));
static CHAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"'(?:\\.|[^'\\])'").expect("char regex is valid"));
static USE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\buse\s+([^;]+);").expect("use regex is valid"));
static CRATE_GROUP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\bcrate::\{([^}]*)\}").expect("crate group regex is valid"));
static CRATE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bcrate::([A-Za-z_][A-Za-z0-9_]*)").expect("crate path regex is valid")
});
static NATURE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bnature_core::([A-Za-z_][A-Za-z0-9_]*)").expect("nature path regex is valid")
});
static IDENT_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*").expect("ident regex is valid"));

/// Spec §4.6: implementation details that must not appear in `contracts/`.
static FORBIDDEN_IN_CONTRACTS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (Regex::new(r"\bsqlx\b").expect("regex"), "sqlx"),
        (Regex::new(r"\brusqlite\b").expect("regex"), "rusqlite"),
        (Regex::new(r"\bSqlitePool\b").expect("regex"), "SqlitePool"),
        (
            Regex::new(r"\bSqliteConnection\b").expect("regex"),
            "SqliteConnection",
        ),
        (
            Regex::new(r"\bTransaction<").expect("regex"),
            "a transaction handle",
        ),
        (Regex::new(r"\bRow\b").expect("regex"), "a driver Row type"),
        (Regex::new(r"\breqwest\b").expect("regex"), "reqwest"),
        (Regex::new(r"\brmcp\b").expect("regex"), "rmcp"),
        (
            Regex::new(r"\bagent_client_protocol\b").expect("regex"),
            "agent_client_protocol",
        ),
    ]
});

/// The storage driver may appear only under `adapters/storage/` (spec §3.2 item 5).
static STORAGE_ONLY: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (Regex::new(r"\bsqlx\b").expect("regex"), "sqlx"),
        (Regex::new(r"\brusqlite\b").expect("regex"), "rusqlite"),
    ]
});

/// Paths the checker looks at, resolved from one repository root.
struct Paths {
    src: PathBuf,
    crate_manifest: PathBuf,
    root_manifest: PathBuf,
}

impl Paths {
    fn new(root: &Path) -> Self {
        Self {
            src: root.join("crates").join("nature-core").join("src"),
            crate_manifest: root.join("crates").join("nature-core").join("Cargo.toml"),
            root_manifest: root.join("Cargo.toml"),
        }
    }
}

/// Accumulated findings of one run.
#[derive(Default)]
struct Report {
    violations: Vec<String>,
    files: usize,
    edges: usize,
}

impl Report {
    fn fail(&mut self, message: String) {
        self.violations.push(message);
    }
}

/// Runs every check against `root` and returns the observable outcome.
///
/// `root` is the repository root: the directory holding the workspace `Cargo.toml`.
/// The function performs no process-wide side effects and is safe to call from tests.
pub fn run(root: &Path) -> Outcome {
    let paths = Paths::new(root);

    if !paths.src.is_dir() {
        return Outcome {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!("source directory not found: {}\n", rel(root, &paths.src)),
        };
    }

    let mut report = Report::default();
    for path in rust_files(&paths.src) {
        report.files += 1;
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                return Outcome {
                    exit_code: 1,
                    stdout: String::new(),
                    stderr: format!("cannot read {}: {error}\n", rel(root, &path)),
                };
            }
        };
        let code = strip_non_code(&text);
        check_layer_direction(&mut report, root, &paths.src, &path, &code);
        check_contracts_purity(&mut report, root, &path, &code);
    }

    if let Err(message) = check_phase0_dependencies(&mut report, root, &paths.crate_manifest) {
        return Outcome {
            exit_code: 1,
            stdout: String::new(),
            stderr: message,
        };
    }
    check_workspace_manifest(&mut report, &paths.root_manifest);

    render(&report)
}

fn render(report: &Report) -> Outcome {
    if report.violations.is_empty() {
        let mut stdout = String::new();
        let _ = writeln!(
            stdout,
            "architecture check passed: {} source files, {} layer dependency edges; \
             contracts/ purity, Phase 0 dependency scope and workspace exclude all match the spec",
            report.files, report.edges
        );
        return Outcome {
            exit_code: 0,
            stdout,
            stderr: String::new(),
        };
    }

    let mut stderr = String::new();
    let _ = writeln!(
        stderr,
        "architecture check failed: {} violation(s)\n",
        report.violations.len()
    );
    for violation in &report.violations {
        let _ = writeln!(stderr, "  - {violation}");
    }
    Outcome {
        exit_code: 1,
        stdout: String::new(),
        stderr,
    }
}

/// Every `.rs` file under `src`, sorted so the finding order is stable.
fn rust_files(src: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![src.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));
    files
}

/// Repository-relative path using `/` separators, so output is platform independent.
fn rel(root: &Path, path: &Path) -> String {
    let stripped = path.strip_prefix(root).unwrap_or(path);
    stripped
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn layer_of(src: &Path, path: &Path) -> String {
    let Ok(stripped) = path.strip_prefix(src) else {
        return String::new();
    };
    let parts: Vec<_> = stripped.components().collect();
    if parts.len() > 1 {
        parts[0].as_os_str().to_string_lossy().into_owned()
    } else {
        String::new()
    }
}

fn allowed_targets(layer: &str) -> Option<&'static [&'static str]> {
    LAYER_DEPS
        .iter()
        .find(|(name, _)| *name == layer)
        .map(|(_, targets)| *targets)
}

fn is_registered_layer(layer: &str) -> bool {
    LAYER_DEPS.iter().any(|(name, _)| *name == layer)
}

fn hint_of(layer: &str) -> &'static str {
    LAYER_HINT
        .iter()
        .find(|(name, _)| *name == layer)
        .map(|(_, hint)| *hint)
        .unwrap_or("")
}

fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// Removes comments and string literals, keeping newlines so line numbers stay valid.
///
/// The four substitutions run in the same order as the original gate: a `//` inside a string is
/// therefore treated as a line comment. That behaviour is preserved on purpose; see `FIXTURES.md`
/// (`F1`) and `DECISIONS.md` for the follow-up unit that fixes it.
fn strip_non_code(text: &str) -> String {
    fn keep_newlines(caps: &Captures<'_>) -> String {
        "\n".repeat(caps[0].matches('\n').count())
    }

    let text = BLOCK_COMMENT_RE
        .replace_all(text, keep_newlines)
        .into_owned();
    let text = LINE_COMMENT_RE.replace_all(&text, "").into_owned();
    let text = STRING_RE.replace_all(&text, keep_newlines).into_owned();
    CHAR_RE.replace_all(&text, "").into_owned()
}

/// Splits the items of a `use` brace group on top-level commas.
fn split_top_level(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth: i32 = 0;
    for ch in text.chars() {
        if ch == '{' || ch == '(' {
            depth += 1;
        } else if ch == '}' || ch == ')' {
            depth -= 1;
        }
        if ch == ',' && depth == 0 {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Layers referenced by one `use` statement.
fn referenced_layers(use_text: &str) -> BTreeSet<String> {
    let mut layers = BTreeSet::new();

    for caps in CRATE_GROUP_RE.captures_iter(use_text) {
        for item in split_top_level(&caps[1]) {
            if let Some(head) = IDENT_PREFIX_RE.find(&item) {
                layers.insert(head.as_str().to_string());
            }
        }
    }
    for caps in CRATE_PATH_RE.captures_iter(use_text) {
        layers.insert(caps[1].to_string());
    }
    for caps in NATURE_PATH_RE.captures_iter(use_text) {
        layers.insert(caps[1].to_string());
    }
    layers
}

/// First segment of every item in one `use` statement.
///
/// Taking the first segment matters: the root of `use super::models::{TaskId}` is `super`, not
/// `models`; otherwise a sibling module name would be mistaken for an external crate.
fn roots_of_use(use_text: &str) -> BTreeSet<String> {
    let text = use_text.trim();

    if let Some(rest) = text.strip_prefix('{') {
        let inner = match rest.rfind('}') {
            Some(index) => &rest[..index],
            None => rest,
        };
        let mut roots = BTreeSet::new();
        for part in split_top_level(inner) {
            roots.extend(roots_of_use(&part));
        }
        return roots;
    }

    let mut roots = BTreeSet::new();
    if let Some(head) = IDENT_PREFIX_RE.find(text) {
        roots.insert(head.as_str().to_string());
    }
    roots
}

fn check_layer_direction(report: &mut Report, root: &Path, src: &Path, path: &Path, code: &str) {
    let layer = layer_of(src, path);
    let rel_path = rel(root, path);
    let Some(allowed) = allowed_targets(&layer) else {
        report.fail(format!(
            "{rel_path}: unknown layer `{layer}`; register it in LAYER_DEPS"
        ));
        return;
    };

    for caps in USE_RE.captures_iter(code) {
        let Some(statement) = caps.get(0) else {
            continue;
        };
        for target in referenced_layers(&caps[1]) {
            if target.is_empty() {
                continue;
            }
            // Registered layers are checked even before their directory exists: Phase 0 has only
            // some layers, and skipping on "directory exists" would let a reverse dependency
            // written ahead of time slip through.
            if !is_registered_layer(&target) && !src.join(&target).exists() {
                continue;
            }
            report.edges += 1;
            if !allowed.contains(&target.as_str()) {
                let from = if layer.is_empty() { "src root" } else { &layer };
                report.fail(format!(
                    "{rel_path}:{}: `{from}` must not depend on `{target}` — {}",
                    line_of(code, statement.start()),
                    hint_of(&layer)
                ));
            }
        }
    }
}

fn check_contracts_purity(report: &mut Report, root: &Path, path: &Path, code: &str) {
    let rel_path = rel(root, path);
    let is_contracts = rel_path.starts_with("crates/nature-core/src/contracts/");
    let storage_prefix = format!("crates/nature-core/src/{STORAGE_PREFIX}");

    for (pattern, label) in FORBIDDEN_IN_CONTRACTS.iter() {
        if !is_contracts {
            break;
        }
        for hit in pattern.find_iter(code) {
            report.fail(format!(
                "{rel_path}:{}: contracts/ contains {label} (§4.6 forbids leaking driver types)",
                line_of(code, hit.start())
            ));
        }
    }

    for (pattern, label) in STORAGE_ONLY.iter() {
        for hit in pattern.find_iter(code) {
            if !rel_path.starts_with(&storage_prefix) {
                report.fail(format!(
                    "{rel_path}:{}: {label} may only appear in {STORAGE_PREFIX}/ (§3.2 item 5)",
                    line_of(code, hit.start())
                ));
            }
        }
    }

    if is_contracts {
        for caps in USE_RE.captures_iter(code) {
            let Some(statement) = caps.get(0) else {
                continue;
            };
            for root_name in roots_of_use(&caps[1]) {
                if BUILTIN_ROOTS.contains(&root_name.as_str()) {
                    continue;
                }
                if !CONTRACTS_ALLOWED_EXTERNAL.contains(&root_name.as_str()) {
                    report.fail(format!(
                        "{rel_path}:{}: contracts/ references unauthorized external crate `{root_name}`",
                        line_of(code, statement.start())
                    ));
                }
            }
        }
    }
}

/// Parses dependency and dev-dependency names from a crate manifest.
fn manifest_dependencies(path: &Path) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("{error}"))?;
    let value: Value = toml::from_str(&text).map_err(|error| format!("{error}"))?;

    let table_keys = |name: &str| -> BTreeSet<String> {
        value
            .get(name)
            .and_then(|entry| entry.as_table())
            .map(|table| table.keys().cloned().collect())
            .unwrap_or_default()
    };

    let dev = if value.get("dev-dependencies").is_some() {
        table_keys("dev-dependencies")
    } else {
        table_keys("dev_dependencies")
    };
    Ok((table_keys("dependencies"), dev))
}

fn check_phase0_dependencies(
    report: &mut Report,
    root: &Path,
    crate_manifest: &Path,
) -> Result<(), String> {
    if !crate_manifest.is_file() {
        return Err(format!(
            "manifest not found: {}\n",
            rel(root, crate_manifest)
        ));
    }
    let (deps, dev) = manifest_dependencies(crate_manifest)
        .map_err(|error| format!("cannot parse {}: {error}\n", rel(root, crate_manifest)))?;
    let rel_path = rel(root, crate_manifest);

    for name in &deps {
        if !PHASE0_ALLOWED_DEPS.contains(&name.as_str()) {
            report.fail(format!(
                "{rel_path}: dependency `{name}` is outside the Phase 0 allowlist (§16)"
            ));
        }
    }
    for name in &dev {
        if !PHASE0_ALLOWED_DEV_DEPS.contains(&name.as_str()) {
            report.fail(format!(
                "{rel_path}: dev-dependency `{name}` is outside the Phase 0 allowlist (§16)"
            ));
        }
    }
    Ok(())
}

fn check_workspace_manifest(report: &mut Report, root_manifest: &Path) {
    if !root_manifest.is_file() {
        report.fail("root Cargo.toml is missing".to_string());
        return;
    }
    let Ok(text) = std::fs::read_to_string(root_manifest) else {
        report.fail("root Cargo.toml cannot be read".to_string());
        return;
    };
    let Ok(value) = toml::from_str::<Value>(&text) else {
        report.fail("root Cargo.toml is not valid TOML".to_string());
        return;
    };

    let workspace = value.get("workspace");
    let string_list = |key: &str| -> Vec<String> {
        workspace
            .and_then(|section| section.get(key))
            .and_then(|entry| entry.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };

    let exclude = string_list("exclude");
    let members = string_list("members");

    if !exclude.iter().any(|item| item == "reference") {
        report.fail(
            "root Cargo.toml must set exclude = [\"reference\"], otherwise cargo treats the \
             snapshot as a stray package"
                .to_string(),
        );
    }
    if members.iter().any(|item| item.contains("reference")) {
        report.fail("reference/ must not appear in workspace members".to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create fixture directory");
        }
        std::fs::write(path, text).expect("write fixture file");
    }

    fn minimal_tree(root: &Path) {
        write(
            &root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/nature-core\"]\nexclude = [\"reference\"]\n",
        );
        write(
            &root.join("crates/nature-core/Cargo.toml"),
            "[package]\nname = \"nature-core\"\n\n[dependencies]\nserde = \"1\"\n",
        );
        write(
            &root.join("crates/nature-core/src/lib.rs"),
            "pub mod contracts;\n",
        );
        write(
            &root.join("crates/nature-core/src/contracts/mod.rs"),
            "pub mod models;\n",
        );
    }

    #[test]
    fn clean_tree_passes() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 0, "stderr: {}", outcome.stderr);
        assert!(outcome.stdout.contains("architecture check passed"));
    }

    /// Negative control for the "registered layer, directory absent" rule: the reverse dependency
    /// must be reported even though `adapters/` does not exist in the tree.
    #[test]
    fn absent_but_registered_layer_is_still_checked() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path().join("crates/nature-core/src/domain/mod.rs"),
            "use crate::adapters::storage;\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome.stderr.contains("must not depend on `adapters`"),
            "stderr: {}",
            outcome.stderr
        );
    }

    /// Negative control for the word boundary in the forbidden-pattern matcher: `sqlx_code` and
    /// `_sqlx` are identifiers, not the crate, and must not be reported.
    #[test]
    fn forbidden_patterns_respect_word_boundaries() {
        assert!(FORBIDDEN_IN_CONTRACTS[0].0.is_match("use sqlx::Pool;"));
        assert!(
            !FORBIDDEN_IN_CONTRACTS[0]
                .0
                .is_match("fn f(sqlx_code: u8) {}")
        );
        assert!(!FORBIDDEN_IN_CONTRACTS[0].0.is_match("fn f(_sqlx: u8) {}"));
        assert!(
            FORBIDDEN_IN_CONTRACTS[5]
                .0
                .is_match("pub struct Boxed<T>(pub Row<T>);")
        );
    }

    /// Negative control for the stripper: strings and comments must not leak into the purity
    /// scan, otherwise every documented example would trip the gate.
    #[test]
    fn strings_and_comments_are_stripped() {
        let code = strip_non_code("// use sqlx::Pool;\nconst S: &str = \"sqlx\";\n");
        assert!(!code.contains("sqlx"), "stripped text: {code}");
    }

    /// Documents the known oracle quirk `F1`: a `//` inside a string starts a line comment, so a
    /// real `use` after it on the same line is lost. Pinned here so the follow-up unit can change
    /// it deliberately instead of by accident.
    #[test]
    fn known_quirk_slash_inside_string_hides_later_code() {
        let code = strip_non_code("const U: &str = \"http://x\"; use sqlx::Pool;\n");
        assert!(!code.contains("sqlx"), "stripped text: {code}");
    }

    #[test]
    fn unknown_layer_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path().join("crates/nature-core/src/foobar/mod.rs"),
            "pub fn f() {}\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome.stderr.contains("unknown layer `foobar`"),
            "stderr: {}",
            outcome.stderr
        );
    }
}
