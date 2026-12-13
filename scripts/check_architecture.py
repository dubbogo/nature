#!/usr/bin/env python3
# Copyright (c) 2026 nature Authors.
# SPDX-License-Identifier: Apache-2.0
"""架构边界检查（规格 §3.2、§4.6、§16 Phase 0 依赖范围）。

检查四件事：

1. 分层依赖方向：`contracts/` 不依赖任何上层；`domain/` 只依赖 `contracts`；
   `kernel/` 只依赖 `contracts` 与 `domain`；`runtime/` 不依赖 `adapters/`；
   `adapters/` 不反向依赖 `runtime/`；`bootstrap/` 可以装配一切。
2. `contracts/` 纯度：不出现 `sqlx`、`rusqlite`、`reqwest`、`rmcp`、
   `agent_client_protocol` 的路径或类型，也不出现 SQLite 连接/事务类型。
3. 存储驱动只在 `adapters/storage/` 出现。
4. Phase 0 依赖范围：`crates/nature-core/Cargo.toml` 的依赖必须落在规格 §16
   允许的清单内；根 `Cargo.toml` 必须 `exclude` 掉 `reference/`。

`reference/` 是外部实现快照，不参与编译，这里显式跳过。

用法：`python3 scripts/check_architecture.py`（在仓库任意位置均可执行）。
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

try:  # Python 3.11+
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - 老解释器兜底
    tomllib = None  # type: ignore[assignment]

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "crates" / "nature-core" / "src"
CRATE_MANIFEST = ROOT / "crates" / "nature-core" / "Cargo.toml"
ROOT_MANIFEST = ROOT / "Cargo.toml"

# 各层允许依赖的层（含自身）。`""` 表示 src 根下的 lib.rs / main.rs。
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
    "contracts": "Ports 与公共类型是核心边界，不能反过来依赖宿主层。",
    "domain": "领域逻辑必须无 IO、无基础设施依赖，才能被穷尽测试。",
    "kernel": "kernel 只承载本地规则，不能依赖 runtime / adapters。",
    "runtime": "runtime 通过 Ports 使用基础设施，不能直接依赖 adapters。",
    "adapters": "adapters 实现 Ports，不能反向依赖 runtime。",
    "": "main.rs 只做配置加载与启动，不承载业务逻辑。",
}

# 规格 §4.6：contracts/ 不得出现的实现细节。
FORBIDDEN_IN_CONTRACTS = [
    (re.compile(r"\bsqlx\b"), "sqlx"),
    (re.compile(r"\brusqlite\b"), "rusqlite"),
    (re.compile(r"\bSqlitePool\b"), "SqlitePool"),
    (re.compile(r"\bSqliteConnection\b"), "SqliteConnection"),
    (re.compile(r"\bTransaction<"), "事务句柄"),
    (re.compile(r"\bRow\b"), "驱动 Row 类型"),
    (re.compile(r"\breqwest\b"), "reqwest"),
    (re.compile(r"\brmcp\b"), "rmcp"),
    (re.compile(r"\bagent_client_protocol\b"), "agent_client_protocol"),
]

# 存储驱动只允许出现在 adapters/storage/ 下（规格 §3.2 第 5 条）。
STORAGE_ONLY = [
    (re.compile(r"\bsqlx\b"), "sqlx"),
    (re.compile(r"\brusqlite\b"), "rusqlite"),
]
STORAGE_PREFIX = "adapters/storage"

# contracts/ 允许使用的外部 crate（其余一律视为越界）。
CONTRACTS_ALLOWED_EXTERNAL = {
    "serde",
    "thiserror",
    "async_trait",
    "tokio",
    "tokio_util",
    "tracing",
}

# 规格 §16 Phase 0 允许的直接依赖与测试依赖。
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
    """去掉注释与字符串字面量，保留换行数以维持行号。"""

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
        raise SystemExit(f"找不到源码目录：{SRC.relative_to(ROOT)}")
    return sorted(p for p in SRC.rglob("*.rs") if p.is_file())


def layer_of(path: Path) -> str:
    rel = path.relative_to(SRC)
    parts = rel.parts
    return parts[0] if len(parts) > 1 else ""


def split_top_level(text: str) -> list[str]:
    """按顶层逗号切分 `use` 花括号里的条目。"""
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
    """取 `use` 语句里每个条目的**首段** crate 名。

    只取首段很重要：`use super::models::{TaskId}` 的根是 `super`，不是 `models`；
    否则会把同层的模块名误判成外部 crate。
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
        report.fail(f"{rel}: 未知分层 `{layer}`，请在 check_architecture.py 的 LAYER_DEPS 中登记")
        return

    for match in USE_RE.finditer(code):
        use_text = match.group(1)
        for target in referenced_layers(use_text):
            if target == "":
                continue
            # 已登记的分层即使目录尚未创建也要校验：Phase 0 只有部分分层存在，
            # 若按「目录存在」跳过，提前写下的反向依赖就不会被发现。
            if target not in LAYER_DEPS and not (SRC / target).exists():
                continue
            report.edges += 1
            if target not in allowed:
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: "
                    f"`{layer or 'src root'}` 不允许依赖 `{target}` —— {LAYER_HINT.get(layer, '')}"
                )


def check_contracts_purity(report: Report, path: Path, code: str) -> None:
    rel = path.relative_to(ROOT).as_posix()
    is_contracts = rel.startswith("crates/nature-core/src/contracts/")

    for pattern, label in FORBIDDEN_IN_CONTRACTS:
        for match in pattern.finditer(code):
            if is_contracts:
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: contracts/ 出现 {label}（§4.6 禁止驱动类型外泄）"
                )

    for pattern, label in STORAGE_ONLY:
        for match in pattern.finditer(code):
            if not rel.startswith(f"crates/nature-core/src/{STORAGE_PREFIX}"):
                report.fail(
                    f"{rel}:{line_of(code, match.start())}: {label} 只能出现在 "
                    f"{STORAGE_PREFIX}/（§3.2 第 5 条）"
                )

    if is_contracts:
        for match in USE_RE.finditer(code):
            for root in roots_of_use(match.group(1)):
                if root in BUILTIN_ROOTS:
                    continue
                if root not in CONTRACTS_ALLOWED_EXTERNAL:
                    report.fail(
                        f"{rel}:{line_of(code, match.start())}: contracts/ 引用了未授权的外部 crate `{root}`"
                    )


def parse_manifest_deps(path: Path) -> tuple[dict[str, str], dict[str, str]]:
    """返回 (dependencies, dev-dependencies)，值保留原始声明以便报错。"""
    if not path.is_file():
        raise SystemExit(f"找不到 manifest：{path.relative_to(ROOT)}")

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
            report.fail(f"{rel}: 依赖 `{name}` 不在 Phase 0 允许范围内（§16）")

    for name in sorted(dev):
        if name not in PHASE0_ALLOWED_DEV_DEPS:
            report.fail(f"{rel}: 测试依赖 `{name}` 不在 Phase 0 允许范围内（§16）")


def check_workspace_manifest(report: Report) -> None:
    if not ROOT_MANIFEST.is_file():
        report.fail("根 Cargo.toml 不存在")
        return

    if tomllib is None:  # 兜底：退化为文本检查
        text = ROOT_MANIFEST.read_text(encoding="utf-8")
        if "reference" not in text.split("[workspace]")[-1]:
            report.fail("根 Cargo.toml 未声明 exclude = [\"reference\"]")
        return

    data = tomllib.loads(ROOT_MANIFEST.read_text(encoding="utf-8"))
    workspace = data.get("workspace", {})
    exclude = workspace.get("exclude", [])
    members = workspace.get("members", [])

    if "reference" not in exclude:
        report.fail('根 Cargo.toml 必须 exclude = ["reference"]，否则快照会被 cargo 当成游离 package')
    if any("reference" in member for member in members):
        report.fail("reference/ 不得出现在 workspace members 中")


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
        print(f"架构检查失败：{len(report.violations)} 处违规\n", file=sys.stderr)
        for item in report.violations:
            print(f"  - {item}", file=sys.stderr)
        return 1

    print(
        f"架构检查通过：{report.files} 个源文件，{report.edges} 条分层依赖边；"
        f"contracts/ 纯度、Phase 0 依赖范围与 workspace exclude 均符合规格"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
