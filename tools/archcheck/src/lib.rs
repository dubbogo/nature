// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Architecture boundary checker (spec §3.2, §4.6, §16 Phase 0 dependency scope).
//!
//! Five things are checked:
//!
//! 1. Layer dependency direction: `contracts/` depends on no upper layer; `domain/` depends only
//!    on `contracts`; `kernel/` depends only on `contracts` and `domain`; `runtime/` does not
//!    depend on `adapters/`; `adapters/` does not depend back on `runtime`; `bootstrap/` may wire
//!    everything, but only `bootstrap/composition_root.rs` may name a concrete adapter
//!    (§3.2 item 6).
//! 2. `contracts/` purity: no path or type from a driver crate, and no dependency outside the
//!    allowlist (§4.6).
//! 3. The storage driver appears only in `adapters/storage/` (§3.2 item 5).
//! 4. Phase 0 dependency scope: dependencies of `crates/nature-core/Cargo.toml` stay within the
//!    allowlist in §16.
//! 5. The root `Cargo.toml` must `exclude` `reference/`.
//!
//! Layer references are read from the whole file, not only from `use` statements: inline paths
//! such as `crate::adapters::storage::SqliteRepo::new()` are dependencies too. Paths are resolved
//! against the module path of the file, so `super::super::adapters` is checked exactly like
//! `crate::adapters`. The one assumption is one module per file: a `super` written inside a
//! nested `mod { … }` block is resolved from the file's own module path, not from the block's.
//! `crate::` and `nature_core::` paths do not depend on that assumption.
//!
//! `reference/` is an external snapshot that is not compiled, so it is skipped implicitly: the
//! scanner only walks `crates/nature-core/src`.
//!
//! `tests/fixtures/` holds the regression corpus; `FIXTURES.md` records where each expectation
//! comes from and which review finding it pins down.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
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

/// `bootstrap/` files other than the composition root. Spec §3.2 item 6 makes
/// `composition_root.rs` the only place allowed to name a concrete adapter, so every other
/// bootstrap file may reach `runtime` and below but not `adapters`.
const BOOTSTRAP_WITHOUT_ADAPTERS: &[&str] =
    &["contracts", "domain", "kernel", "runtime", "bootstrap"];

/// Layer directory whose wiring rights depend on the file.
const BOOTSTRAP_LAYER: &str = "bootstrap";

/// The only file that may wire concrete adapters (spec §3.2 item 6).
const COMPOSITION_ROOT_FILE: &str = "composition_root.rs";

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
        "bootstrap",
        "bootstrap assembles the application; only composition_root.rs may name concrete adapters.",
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

/// Path roots that are never external crates.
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

/// Any `crate`, `nature_core`, `super` or `self` keyword. Segment parsing happens in code
/// because a regex for arbitrarily long `a::b::c` chains is harder to read than the loop.
static PATH_ROOT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:crate|nature_core|super|self)\b").expect("path root regex"));

/// A `root::` in path position, e.g. `serde_json::json!` or `sqlx::query`.
static PATH_IDENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*::").expect("path identifier regex is valid")
});

/// A `use` statement; the captured group is everything between `use` and `;`.
static USE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\buse\s+([^;]+);").expect("use regex is valid"));

static IDENT_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*").expect("ident regex is valid"));

/// Spec §4.6: implementation details that must not appear in `contracts/`.
///
/// The patterns run over comment- and literal-free code, so they also match inline paths
/// (`SqlitePool::connect`, `sqlx::query!`) and not only `use` statements.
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

/// Dependency names declared by the product crate, normalized for use as path roots
/// (`async-trait` is imported as `async_trait`).
#[derive(Default)]
struct DeclaredDependencies {
    roots: BTreeSet<String>,
}

impl DeclaredDependencies {
    fn insert(&mut self, name: &str) {
        self.roots.insert(name.to_string());
        self.roots.insert(name.replace('-', "_"));
    }

    fn contains(&self, root: &str) -> bool {
        self.roots.contains(root)
    }
}

/// One `crate::` / `nature_core::` / `super::` reference and the layer it resolves to.
struct LayerReference {
    offset: usize,
    layer: String,
}

/// Accumulated findings of one run.
#[derive(Default)]
struct Report {
    violations: Vec<String>,
    files: usize,
    /// Unique `(file, target layer)` pairs. Counting per occurrence would make the number depend
    /// on how often a layer is mentioned instead of on how many dependencies exist.
    edges: BTreeSet<(String, String)>,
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

    let crate_manifest = rel(root, &paths.crate_manifest);
    let (deps, dev) = match manifest_dependencies(&paths.crate_manifest, &crate_manifest) {
        Ok(value) => value,
        Err(message) => {
            return Outcome {
                exit_code: 1,
                stdout: String::new(),
                stderr: message,
            };
        }
    };

    let mut report = Report::default();
    check_phase0_dependencies(&mut report, root, &paths.crate_manifest, &deps, &dev);

    let mut declared = DeclaredDependencies::default();
    for name in deps.iter().chain(dev.iter()) {
        declared.insert(name);
    }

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
        check_contracts_purity(&mut report, root, &path, &code, &declared);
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
            report.files,
            report.edges.len()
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
    module_path(src, path).first().cloned().unwrap_or_default()
}

/// Module path of a file, e.g. `src/domain/task_fsm.rs` → `["domain", "task_fsm"]`.
///
/// `lib.rs`, `main.rs` and `mod.rs` name their directory, so their path does not add a segment.
fn module_path(src: &Path, path: &Path) -> Vec<String> {
    let Ok(stripped) = path.strip_prefix(src) else {
        return Vec::new();
    };
    let parts: Vec<String> = stripped
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some((file_name, dirs)) = parts.split_last() else {
        return Vec::new();
    };
    let mut module: Vec<String> = dirs.to_vec();
    let stem = file_name.strip_suffix(".rs").unwrap_or(file_name);
    if stem != "mod" && stem != "lib" && stem != "main" {
        module.push(stem.to_string());
    }
    module
}

fn allowed_targets(layer: &str, path: &Path) -> Option<&'static [&'static str]> {
    let (_, targets) = LAYER_DEPS.iter().find(|(name, _)| *name == layer)?;
    if layer == BOOTSTRAP_LAYER && !is_composition_root(path) {
        return Some(BOOTSTRAP_WITHOUT_ADAPTERS);
    }
    Some(targets)
}

fn is_composition_root(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy() == COMPOSITION_ROOT_FILE)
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

/// Advances `index` by one character, masking it while keeping newlines.
fn mask_char(text: &str, index: usize, out: &mut String) -> usize {
    let ch = text[index..].chars().next().expect("index inside text");
    out.push(if ch == '\n' { '\n' } else { ' ' });
    index + ch.len_utf8()
}

fn mask_slice(slice: &str, out: &mut String) {
    for ch in slice.chars() {
        out.push(if ch == '\n' { '\n' } else { ' ' });
    }
}

/// Index just past the literal that starts at `start`, or `None` when no literal starts there.
///
/// Covers cooked strings (`"…"`), raw strings with any number of `#` (`r##"…"##`), their `b` /
/// `c` prefixed forms, and char literals. A single quote that opens a lifetime (`'a`) is not a
/// literal and is left in the code.
fn literal_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if start >= bytes.len() {
        return None;
    }
    if start > 0 {
        let previous = bytes[start - 1];
        if previous == b'_' || previous.is_ascii_alphanumeric() {
            return None;
        }
    }

    let mut index = start;
    if matches!(bytes[index], b'b' | b'c')
        && index + 1 < bytes.len()
        && matches!(bytes[index + 1], b'"' | b'r' | b'\'')
    {
        index += 1;
    }

    if bytes[index] == b'r' {
        let mut probe = index + 1;
        let mut hashes = 0usize;
        while probe < bytes.len() && bytes[probe] == b'#' {
            hashes += 1;
            probe += 1;
        }
        if probe >= bytes.len() || bytes[probe] != b'"' {
            return None;
        }
        let content = probe + 1;
        let closing = format!("\"{}", "#".repeat(hashes));
        return Some(match text[content..].find(&closing) {
            Some(offset) => content + offset + closing.len(),
            None => text.len(),
        });
    }

    if bytes[index] == b'"' {
        let mut probe = index + 1;
        while probe < bytes.len() {
            match bytes[probe] {
                b'\\' => probe += 2,
                b'"' => return Some(probe + 1),
                _ => probe += 1,
            }
        }
        return Some(text.len());
    }

    if bytes[index] == b'\'' {
        return char_literal_end(bytes, index);
    }

    None
}

/// End of a char literal, or `None` when the quote opens a lifetime.
///
/// A literal is either `'\<escape>'`, `'\''` or `'<one char>'`; anything else (`'a`, `'static`)
/// is a lifetime and stays in the scanned code.
fn char_literal_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut probe = start + 1;
    if probe >= bytes.len() {
        return None;
    }

    if bytes[probe] == b'\\' {
        probe += 1;
        if probe >= bytes.len() {
            return None;
        }
        probe += char_len(bytes, probe);
        while probe < bytes.len() && bytes[probe] != b'\'' {
            probe += char_len(bytes, probe);
        }
        return (probe < bytes.len()).then_some(probe + 1);
    }

    probe += char_len(bytes, probe);
    if probe < bytes.len() && bytes[probe] == b'\'' {
        return Some(probe + 1);
    }
    None
}

fn char_len(bytes: &[u8], index: usize) -> usize {
    let byte = bytes[index];
    if byte < 0x80 {
        1
    } else if byte >> 5 == 0b110 {
        2
    } else if byte >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

/// Removes comments and literals in one pass, keeping newlines so line numbers stay valid.
///
/// A single pass is what makes the result trustworthy: a `//` inside a string is part of the
/// string, a `/*` inside a string does not open a comment, and a comment marker cannot swallow
/// code that follows a string on the same line. Block comments nest, as they do in Rust.
fn strip_non_code(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index = mask_char(text, index, &mut out);
            }
            continue;
        }

        if bytes[index..].starts_with(b"/*") {
            let mut depth = 0usize;
            while index < bytes.len() {
                if bytes[index..].starts_with(b"/*") {
                    depth += 1;
                    out.push_str("  ");
                    index += 2;
                } else if bytes[index..].starts_with(b"*/") {
                    depth -= 1;
                    out.push_str("  ");
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index = mask_char(text, index, &mut out);
                }
            }
            continue;
        }

        if let Some(end) = literal_end(text, index) {
            mask_slice(&text[index..end], &mut out);
            index = end;
            continue;
        }

        let ch = text[index..].chars().next().expect("index inside text");
        out.push(ch);
        index += ch.len_utf8();
    }

    out
}

/// Reads `::name` segments starting at `position`, allowing whitespace around `::`.
fn parse_segments(code: &str, position: usize) -> Vec<String> {
    let bytes = code.as_bytes();
    let mut segments = Vec::new();
    let mut cursor = position;

    loop {
        let mut probe = cursor;
        while probe < bytes.len() && bytes[probe].is_ascii_whitespace() {
            probe += 1;
        }
        if code.get(probe..probe + 2) != Some("::") {
            break;
        }
        probe += 2;
        while probe < bytes.len() && bytes[probe].is_ascii_whitespace() {
            probe += 1;
        }
        let start = probe;
        if start >= bytes.len() || !(bytes[start] == b'_' || bytes[start].is_ascii_alphabetic()) {
            break;
        }
        probe += 1;
        while probe < bytes.len() && (bytes[probe] == b'_' || bytes[probe].is_ascii_alphanumeric())
        {
            probe += 1;
        }
        segments.push(code[start..probe].to_string());
        cursor = probe;
    }

    segments
}

/// Every layer reference in `code`, with `super` chains resolved against `module`.
fn layer_references(code: &str, module: &[String]) -> Vec<LayerReference> {
    let mut references = Vec::new();

    for mat in PATH_ROOT_RE.find_iter(code) {
        let keyword = mat.as_str();
        let segments = parse_segments(code, mat.end());
        if segments.is_empty() {
            continue;
        }

        let (base, rest) = match keyword {
            "crate" | "nature_core" => (Vec::new(), segments.as_slice()),
            "super" => {
                // The keyword itself pops one level, and every `super` segment pops one more.
                let pops = 1 + segments
                    .iter()
                    .take_while(|part| part.as_str() == "super")
                    .count();
                if pops > module.len() {
                    continue;
                }
                (
                    module[..module.len() - pops].to_vec(),
                    &segments[pops - 1..],
                )
            }
            _ => continue,
        };

        let mut resolved = base;
        resolved.extend(rest.iter().cloned());
        let Some(layer) = resolved.first() else {
            continue;
        };
        references.push(LayerReference {
            offset: mat.start(),
            layer: layer.clone(),
        });
    }

    references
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
    let Some(allowed) = allowed_targets(&layer, path) else {
        report.fail(format!(
            "{rel_path}: unknown layer `{layer}`; register it in LAYER_DEPS"
        ));
        return;
    };

    let module = module_path(src, path);
    for reference in layer_references(code, &module) {
        let target = reference.layer;
        // Registered layers are checked even before their directory exists: Phase 0 has only
        // some layers, and skipping on "directory exists" would let a reverse dependency written
        // ahead of time slip through. Names that are neither registered nor a directory are items
        // of the crate root, such as `crate::VERSION`.
        if !is_registered_layer(&target) && !src.join(&target).exists() {
            continue;
        }
        report.edges.insert((rel_path.clone(), target.clone()));
        if allowed.contains(&target.as_str()) {
            continue;
        }

        let from = if layer.is_empty() { "src root" } else { &layer };
        let hint = if layer == BOOTSTRAP_LAYER && target == "adapters" {
            "only bootstrap/composition_root.rs may wire concrete adapters (§3.2 item 6)"
                .to_string()
        } else {
            hint_of(&layer).to_string()
        };
        report.fail(format!(
            "{rel_path}:{}: `{from}` must not depend on `{target}` — {hint}",
            line_of(code, reference.offset)
        ));
    }
}

fn check_contracts_purity(
    report: &mut Report,
    root: &Path,
    path: &Path,
    code: &str,
    declared: &DeclaredDependencies,
) {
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

    if !is_contracts {
        return;
    }

    // One finding per crate name and file. Without this, a crate imported by `use` and also
    // named in an expression would be reported twice for the same violation.
    let mut reported: BTreeMap<String, usize> = BTreeMap::new();

    for caps in USE_RE.captures_iter(code) {
        let Some(statement) = caps.get(0) else {
            continue;
        };
        for root_name in roots_of_use(&caps[1]) {
            if is_allowed_root(&root_name) {
                continue;
            }
            reported.entry(root_name).or_insert(statement.start());
        }
    }

    // Inline paths such as `serde_json::json!` bypass `use` entirely. Only declared dependencies
    // are considered here: an arbitrary `Foo::new()` in contracts is an in-scope type, not a
    // crate, and reporting those would make the gate unusable.
    for caps in PATH_IDENT_RE.captures_iter(code) {
        let Some(root_name) = caps.get(1) else {
            continue;
        };
        let name = root_name.as_str();
        if is_allowed_root(name) || !declared.contains(name) {
            continue;
        }
        reported
            .entry(name.to_string())
            .or_insert(root_name.start());
    }

    for (root_name, offset) in reported {
        report.fail(format!(
            "{rel_path}:{}: contracts/ references unauthorized external crate `{root_name}`",
            line_of(code, offset)
        ));
    }
}

fn is_allowed_root(root_name: &str) -> bool {
    BUILTIN_ROOTS.contains(&root_name) || CONTRACTS_ALLOWED_EXTERNAL.contains(&root_name)
}

/// Parses dependency and dev-dependency names from a crate manifest.
///
/// `rel_path` is used only in diagnostics, so a missing or malformed manifest is reported the way
/// a reader sees the repository instead of with an absolute path.
fn manifest_dependencies(
    path: &Path,
    rel_path: &str,
) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    if !path.is_file() {
        return Err(format!("manifest not found: {rel_path}\n"));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {rel_path}: {error}\n"))?;
    let value: Value =
        toml::from_str(&text).map_err(|error| format!("cannot parse {rel_path}: {error}\n"))?;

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
    deps: &BTreeSet<String>,
    dev: &BTreeSet<String>,
) {
    let rel_path = rel(root, crate_manifest);

    for name in deps {
        if !PHASE0_ALLOWED_DEPS.contains(&name.as_str()) {
            report.fail(format!(
                "{rel_path}: dependency `{name}` is outside the Phase 0 allowlist (§16)"
            ));
        }
    }
    for name in dev {
        if !PHASE0_ALLOWED_DEV_DEPS.contains(&name.as_str()) {
            report.fail(format!(
                "{rel_path}: dev-dependency `{name}` is outside the Phase 0 allowlist (§16)"
            ));
        }
    }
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

    /// The same dependency written as an expression path instead of a `use` statement. A gate
    /// that only reads `use` statements lets this through.
    #[test]
    fn inline_layer_path_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path().join("crates/nature-core/src/domain/mod.rs"),
            "pub fn f() {\n    let _ = crate::adapters::storage::SqliteRepo::new();\n}\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome
                .stderr
                .contains("`domain` must not depend on `adapters`"),
            "stderr: {}",
            outcome.stderr
        );
    }

    /// `super` chains are resolved against the module path, so `super::super::adapters` from
    /// `domain/nested/mod.rs` is a reference to the crate-root `adapters` layer.
    #[test]
    fn super_chain_resolves_to_layer() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path()
                .join("crates/nature-core/src/domain/nested/mod.rs"),
            "use super::super::adapters::storage;\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome
                .stderr
                .contains("`domain` must not depend on `adapters`"),
            "stderr: {}",
            outcome.stderr
        );
    }

    /// Spec §3.2 item 6: bootstrap may wire adapters only in the composition root.
    #[test]
    fn only_composition_root_may_wire_adapters() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path()
                .join("crates/nature-core/src/bootstrap/config.rs"),
            "use crate::adapters::storage::SqliteRepo;\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome
                .stderr
                .contains("only bootstrap/composition_root.rs may wire concrete adapters"),
            "stderr: {}",
            outcome.stderr
        );

        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path()
                .join("crates/nature-core/src/bootstrap/composition_root.rs"),
            "use crate::adapters::storage::SqliteRepo;\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 0, "stderr: {}", outcome.stderr);
    }

    /// Negative control for the literal scanner: text inside any literal form stays out of the
    /// scan, including raw strings with several `#` and `//` inside a cooked string.
    #[test]
    fn literals_never_leak_into_the_scan() {
        // (source, whether the literal-free code must still contain `sqlx`)
        let cases = [
            ("const S: &str = \"sqlx\";\n", false),
            ("const R: &str = r#\"sqlx\"#;\n", false),
            ("const R: &str = r##\"use sqlx::Pool;\"##;\n", false),
            ("const C: u8 = b'\"';\n", false),
            ("const Q: char = '\\''; use sqlx::Pool;\n", true),
            // The fix under review: a `//` inside a literal no longer hides the rest of the line.
            ("const U: &str = \"http://x\"; use sqlx::Pool;\n", true),
        ];

        for (text, expect_sqlx) in cases {
            let code = strip_non_code(text);
            assert_eq!(
                code.contains("sqlx"),
                expect_sqlx,
                "unexpected scan result for {text:?}: {code:?}"
            );
        }
    }

    /// Block comments nest in Rust; the inner terminator must not end the outer comment.
    #[test]
    fn block_comments_nest() {
        let code = strip_non_code("/* outer /* inner */ use crate::adapters; */ let x = 1;\n");
        assert!(!code.contains("adapters"), "stripped text: {code}");
        assert!(code.contains("let x = 1;"), "stripped text: {code}");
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

    /// A dependency reached through an inline path is as forbidden in `contracts/` as one
    /// reached through `use`.
    #[test]
    fn inline_dependency_path_in_contracts_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        minimal_tree(dir.path());
        write(
            &dir.path().join("crates/nature-core/Cargo.toml"),
            "[package]\nname = \"nature-core\"\n\n[dependencies]\nserde = \"1\"\nserde_json = \"1\"\n",
        );
        write(
            &dir.path()
                .join("crates/nature-core/src/contracts/models.rs"),
            "pub fn f() -> String {\n    serde_json::json!({}).to_string()\n}\n",
        );
        let outcome = run(dir.path());
        assert_eq!(outcome.exit_code, 1);
        assert!(
            outcome
                .stderr
                .contains("unauthorized external crate `serde_json`"),
            "stderr: {}",
            outcome.stderr
        );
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
