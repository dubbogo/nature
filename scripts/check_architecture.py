#!/usr/bin/env python3
# Copyright (c) 2026 nature Authors.
# SPDX-License-Identifier: Apache-2.0
"""Architecture boundary checks (spec §3.2, §4.6, §16 Phase 0 dependency scope).

Four things are checked:

1. Layer dependency direction: `contracts/` depends on no upper layer; `domain/` depends only
   on `contracts`; `kernel/` depends only on `contracts` and `domain`; `runtime/` does not
   depend on `adapters/`; `adapters/` does not depend back on `runtime/`; `bootstrap/` may
   wire everything.
2. `contracts/` purity: no paths or types from `sqlx`, `rusqlite`, `reqwest`, `rmcp`,
   `agent_client_protocol`, and no SQLite connection/transaction types.
3. The storage driver appears only in `adapters/storage/`.
4. Phase 0 dependency scope: dependencies of `crates/nature-core/Cargo.toml` must stay within
   the allowlist in spec §16; the root `Cargo.toml` must `exclude` `reference/`.

`reference/` is an external snapshot that is not compiled, so it is skipped explicitly.

Usage: `python3 scripts/check_architecture.py` (works from any directory in the repository).
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

try:  # Python 3.11+
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - fallback for older interpreters
    tomllib = None  # type: ignore[assignment]

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "crates" / "nature-core" / "src"
CRATE_MANIFEST = ROOT / "crates" / "nature-core" / "Cargo.toml"
ROOT_MANIFEST = ROOT / "Cargo.toml"

# Layers each layer may depend on (itself included). `""` stands for lib.rs / main.rs directly
# under src.
LAYER_DEPS: dict[str, set[str]] = {
    "contracts": {"contracts"},
    "domain": {"contracts", "domain"},
    "kernel": {"contracts", "domain", "kernel"},
    "runtime": {"contracts", "domain", "kernel", "runtime"},
    "adapters": {"contracts", "domain", "kernel", "adapters"},
    "bootstrap": {"contracts", "domain", "kernel", "runtime", "adapters", "bootstrap"},
    "": {"contracts", "bootstrap"},
}

LAYER_HINT = {
    "contracts": "Ports and shared types are the core boundary and must not depend on host layers.",
    "domain": "Domain logic must stay IO-free and infrastructure-free so it can be tested exhaustively.",
    "kernel": "kernel carries local rules only; it must not depend on runtime / adapters.",
    "runtime": "runtime reaches infrastructure through Ports; it must not depend on adapters directly.",
    "adapters": "adapters implement Ports and must not depend back on runtime.",
    "": "main.rs only loads configuration and starts up; it carries no business logic.",
}

# Spec §4.6: implementation details that must not appear in contracts/.
FORBIDDEN_IN_CONTRACTS = [
    (re.compile(r"\bsqlx\b"), "sqlx"),
    (re.compile(r"\brusqlite\b"), "rusqlite"),
    (re.compile(r"\bSqlitePool\b"), "SqlitePool"),
    (re.compile(r"\bSqliteConnection\b"), "SqliteConnection"),
    (re.compile(r"\bTransaction<"), "a transaction handle"),
    (re.compile(r"\bRow\b"), "a driver Row type"),
    (re.compile(r"\breqwest\b"), "reqwest"),
    (re.compile(r"\brmcp\b"), "rmcp"),
    (re.compile(r"\bagent_client_protocol\b"), "agent_client_protocol"),
]

# The storage driver may appear only under adapters/storage/ (spec §3.2 item 5).
STORAGE_ONLY = [
    (re.compile(r"\bsqlx\b"), "sqlx"),
    (re.compile(r"\brusqlite\b"), "rusqlite"),
]
STORAGE_PREFIX = "adapters/storage"

# External crates contracts/ may use (anything else counts as a boundary violation).
CONTRACTS_ALLOWED_EXTERNAL = {
    "serde",
    "thiserror",
    "async_trait",
    "tokio",
    "tokio_util",
    "tracing",
}

# Direct and dev dependencies allowed in Phase 0 (spec §16).
PHASE0_ALLOWED_DEPS = {
    "tokio",
    "tokio-util",
    "async-trait",
    "serde",
    "serde_json",
    "thiserror",
    "anyhow",
    "tracing",
    "uuid",
}
PHASE0_ALLOWED_DEV_DEPS = {
    "serde_json",
    "tempfile",
    "tokio",
    "async-trait",
}

BUILTIN_ROOTS = {"crate", "self", "super", "std", "core", "alloc", "nature_core"}

BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
LINE_COMMENT_RE = re.compile(r"//[^\n]*")
STRING_RE = re.compile(r'r?#?"(?:\\.|[^"\\])*"', re.DOTALL)
CHAR_RE = re.compile(r"'(?:\\.|[^'\\])'")
USE_RE = re.compile(r"\buse\s+([^;]+);", re.DOTALL)


class Report:
    def __init__(self) -> None:
        self.violations: list[str] = []
        self.files = 0
        self.edges = 0

    def fail(self, message: str) -> None:
        self.violations.append(message)

    def ok(self) -> bool:
        return not self.violations


def strip_non_code(text: str) -> str:
    """Remove comments and string literals, keeping newlines so line numbers stay valid."""

    def blank(match: re.Match[str]) -> str:
        return "\n" * match.group(0).count("\n")

    text = BLOCK_COMMENT_RE.sub(blank, text)
    text = LINE_COMMENT_RE.sub("", text)
    text = STRING_RE.sub(blank, text)
    return CHAR_RE.sub("", text)


def line_of(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


def iter_rust_files() -> list[Path]:
    if not SRC.is_dir():
        raise SystemExit(f"source directory not found: {SRC.relative_to(ROOT)}")
    return sorted(p for p in SRC.rglob("*.rs") if p.is_file())


def layer_of(path: Path) -> str:
    rel = path.relative_to(SRC)
    parts = rel.parts
    return parts[0] if len(parts) > 1 else ""


def split_top_level(text: str) -> list[str]:
    """Split the items of a `use` brace group on top-level commas."""
    parts: list[str] = []
    depth = 0
    current: list[str] = []
    for char in text:
        if char in "{(":
            depth += 1
        elif char in "})":
            depth -= 1
        if char == "," and depth == 0:
            parts.append("".join(current))
            current = []
        else:
            current.append(char)
    parts.append("".join(current))
    return [p.strip() for p in parts if p.strip()]


def referenced_layers(use_text: str) -> set[str]:
    layers: set[str] = set()
    for group in re.finditer(r"\bcrate::\{([^}]*)\}", use_text, re.DOTALL):
        for item in split_top_level(group.group(1)):
            head = re.match(r"([A-Za-z_][A-Za-z0-9_]*)", item)
            if head:
                layers.add(head.group(1))
    for match in re.finditer(r"\bcrate::([A-Za-z_][A-Za-z0-9_]*)", use_text):
        layers.add(match.group(1))
    for match in re.finditer(r"\bnature_core::([A-Za-z_][A-Za-z0-9_]*)", use_text):
        layers.add(match.group(1))
    return layers


def roots_of_use(use_text: str) -> set[str]:
    """Return the **first segment** crate name of every item in a `use` statement.

    Taking the first segment matters: the root of `use super::models::{TaskId}` is `super`,
    not `models`; otherwise a sibling module name would be mistaken for an external crate.
    """
    roots: set[str] = set()
    text = use_text.strip()
    if text.startswith("{"):
        inner = text[1 : text.rfind("}")] if "}" in text else text[1:]
        for part in split_top_level(inner):
            roots |= roots_of_use(part)
        return roots

    head = re.match(r"([A-Za-z_][A-Za-z0-9_]*)", text)
    if head:
        roots.add(head.group(1))
    return roots


def check_layer_direction(report: Report, path: Path, code: str) -> None:
    layer = layer_of(path)
    allowed = LAYER_DEPS.get(layer)
    rel = path.relative_to(ROOT).as_posix()
    if allowed is None:
        report.fail(f"{rel}: unknown layer `{layer}`; register it in LAYER_DEPS in check_architecture.py")
        return

    for match in USE_RE.finditer(code):
        use_text = match.group(1)
        for target in referenced_layers(use_text):
            if target == "":
                continue
            # Registered layers are checked even before their directory exists: Phase 0 has
            # only some layers, and skipping on "directory exists" would let a reverse
            # dependency written ahead of time slip through.
            if target not in LAYER_DEPS and not (SRC / target).exists():
                continue
            report.edges += 1
            if target not in allowed:
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: "
                    f"`{layer or 'src root'}` must not depend on `{target}` — {LAYER_HINT.get(layer, '')}"
                )


def check_contracts_purity(report: Report, path: Path, code: str) -> None:
    rel = path.relative_to(ROOT).as_posix()
    is_contracts = rel.startswith("crates/nature-core/src/contracts/")

    for pattern, label in FORBIDDEN_IN_CONTRACTS:
        for match in pattern.finditer(code):
            if is_contracts:
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: contracts/ contains {label} (§4.6 forbids leaking driver types)"
                )

    for pattern, label in STORAGE_ONLY:
        for match in pattern.finditer(code):
            if not rel.startswith(f"crates/nature-core/src/{STORAGE_PREFIX}"):
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: {label} may only appear in "
                    f"{STORAGE_PREFIX}/ (§3.2 item 5)"
                )

    if is_contracts:
        for match in USE_RE.finditer(code):
            for root in roots_of_use(match.group(1)):
                if root in BUILTIN_ROOTS:
                    continue
                if root not in CONTRACTS_ALLOWED_EXTERNAL:
                    report.fail(
                        f"{rel}:{line_of(code, match.start())}: contracts/ references unauthorized external crate `{root}`"
                    )


def parse_manifest_deps(path: Path) -> tuple[dict[str, str], dict[str, str]]:
    """Return (dependencies, dev-dependencies), keeping raw declarations for error messages."""
    if not path.is_file():
        raise SystemExit(f"manifest not found: {path.relative_to(ROOT)}")

    if tomllib is not None:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
        deps = dict(data.get("dependencies", {}))
        dev = dict(data.get("dev-dependencies", data.get("dev_dependencies", {})))
        return deps, dev

    deps: dict[str, str] = {}
    dev: dict[str, str] = {}
    section = ""
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if line.startswith("[") and line.endswith("]"):
            section = line.strip("[]")
            continue
        key = re.match(r"([A-Za-z0-9_.-]+)\s*=", line)
        if not key:
            continue
        if section == "dependencies":
            deps[key.group(1)] = line
        elif section in {"dev-dependencies", "dev_dependencies"}:
            dev[key.group(1)] = line
    return deps, dev


def check_phase0_dependencies(report: Report) -> None:
    deps, dev = parse_manifest_deps(CRATE_MANIFEST)
    rel = CRATE_MANIFEST.relative_to(ROOT).as_posix()

    for name in sorted(deps):
        if name not in PHASE0_ALLOWED_DEPS:
            report.fail(f"{rel}: dependency `{name}` is outside the Phase 0 allowlist (§16)")

    for name in sorted(dev):
        if name not in PHASE0_ALLOWED_DEV_DEPS:
            report.fail(f"{rel}: dev-dependency `{name}` is outside the Phase 0 allowlist (§16)")


def check_workspace_manifest(report: Report) -> None:
    if not ROOT_MANIFEST.is_file():
        report.fail("root Cargo.toml is missing")
        return

    if tomllib is None:  # fallback: degrade to a text check
        text = ROOT_MANIFEST.read_text(encoding="utf-8")
        if "reference" not in text.split("[workspace]")[-1]:
            report.fail('root Cargo.toml does not declare exclude = ["reference"]')
        return

    data = tomllib.loads(ROOT_MANIFEST.read_text(encoding="utf-8"))
    workspace = data.get("workspace", {})
    exclude = workspace.get("exclude", [])
    members = workspace.get("members", [])

    if "reference" not in exclude:
        report.fail(
            'root Cargo.toml must set exclude = ["reference"], otherwise cargo treats the snapshot as a stray package'
        )
    if any("reference" in member for member in members):
        report.fail("reference/ must not appear in workspace members")


def main() -> int:
    report = Report()

    for path in iter_rust_files():
        report.files += 1
        code = strip_non_code(path.read_text(encoding="utf-8"))
        check_layer_direction(report, path, code)
        check_contracts_purity(report, path, code)

    check_phase0_dependencies(report)
    check_workspace_manifest(report)

    if report.violations:
        print(f"architecture check failed: {len(report.violations)} violation(s)\n", file=sys.stderr)
        for item in report.violations:
            print(f"  - {item}", file=sys.stderr)
        return 1

    print(
        f"architecture check passed: {report.files} source files, {report.edges} layer dependency edges; "
        f"contracts/ purity, Phase 0 dependency scope and workspace exclude all match the spec"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
