#!/usr/bin/env bash
# Copyright (c) 2026 OceanBase.
#
# Licensed under the Apache License, Version 2.0 (the "License");
# you may not use this file except in compliance with the License.
# You may obtain a copy of the License at
#
# http://www.apache.org/licenses/LICENSE-2.0
#
# Unless required by applicable law or agreed to in writing, software
# distributed under the License is distributed on an "AS IS" BASIS,
# WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
# See the License for the specific language governing permissions and
# limitations under the License.
#
# Record which Codex App Server protocol shape a given Codex build speaks.
#
# The adapter must not learn the protocol from whatever binary happens to be on
# PATH: an upgrade would silently change request shapes and the failure would
# surface as a deserialization error in the middle of a turn. Instead we snapshot
# the build's own JSON Schema bundle, fingerprint its *shape and vocabulary*, and
# let the adapter refuse a build whose required methods are missing.
#
# The fingerprint is not a byte hash: Codex generates the bundle from in-memory
# maps, so two runs of the same build differ in key order and number formatting.
# Hashing the canonical signature (keys, array shapes, enum/const words) makes the
# digest stable across runs and across implementations (see
# pc-mate/src/agent_cli/app_server/preflight.rs, which must stay in sync).
#
# Usage:
#   scripts/protocol-snapshot.sh [CODEX_BINARY]
#   scripts/protocol-snapshot.sh --version V --from-exports FILE
#
# Writes protocol/codex-app-server/<version>.json. An existing record with the
# same fingerprint is left untouched; one with a *different* fingerprint is never
# replaced silently — the script stops and prints both digests. That case means
# the same version string is speaking two different protocols (a rebuild with a
# patched surface), which is exactly what the fingerprint exists to expose, so it
# needs a human decision: record the build under its own version string, or
# delete the record deliberately after confirming the old one is wrong. The
# script cannot invent that decision for you.
#
# `--from-exports` exists because installing a release binary is not always
# possible (an air-gapped machine, or a platform the release does not cover).
# Codex checks the generated bundle into its own tree as
# `app-server-protocol/schema/precomputed/*.json.zst`, and its CI asserts that
# bundle equals a fresh generation, so it is the same evidence without needing
# to run the binary. Provenance is recorded in the snapshot so a reader can tell
# the two sources apart.
#
# The bundle is only equivalent when the checkout sits on the release tag. A
# checkout that follows `master` is *ahead* of the release: at 3ce49efb2 it
# declares 4 client requests the released 0.175.0 does not speak
# (`fs/createUniqueDirectory`, `thread/environment/attach`, `thread/images/read`,
# `thread/metadata/list`) and 9 extra schema files. Recording those under
# `"codexVersion": "0.175.0"` would claim a surface the release does not have,
# which is exactly the silent drift this snapshot exists to prevent.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out_dir="${root}/protocol/codex-app-server"

die() {
    printf 'protocol-snapshot: %s\n' "$1" >&2
    exit 1
}

from_exports=""
pinned_version=""
codex_bin=""
while [ $# -gt 0 ]; do
    case "$1" in
        --from-exports) from_exports="${2:?--from-exports needs a file}"; shift 2 ;;
        --version) pinned_version="${2:?--version needs a value}"; shift 2 ;;
        -h|--help) sed -n '16,40p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) codex_bin="$1"; shift ;;
    esac
done

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

if [ -n "${from_exports}" ]; then
    [ -f "${from_exports}" ] || die "exports file not found: ${from_exports}"
    [ -n "${pinned_version}" ] || die "--from-exports needs --version: the bundle does not state which release it came from"
    version="${pinned_version}"
    source="precomputed-exports"
    printf 'protocol-snapshot: reading %s; this describes the *checkout*, not necessarily the %s release (see the note at the top of this file)\n' \
        "${from_exports}" "${pinned_version}" >&2

    # The bundle is either the zstd file Codex ships or an already-decompressed
    # JSON. Unpack only when needed: zstd is not guaranteed to be installed.
    bundle="${from_exports}"
    case "${from_exports}" in
        *.zst)
            command -v zstd >/dev/null 2>&1 || die "zstd is required to read ${from_exports}"
            zstd -d -c "${from_exports}" > "${work}/exports.json" || die "could not decompress ${from_exports}"
            bundle="${work}/exports.json"
            ;;
    esac

    mkdir -p "${work}/schema"
    python3 - "${bundle}" "${work}/schema" <<'MATERIALIZE'
import json
import pathlib
import sys

bundle_path, out_dir = sys.argv[1:3]
bundle = json.loads(pathlib.Path(bundle_path).read_bytes())
files = bundle.get("json_schema")
if files is None:
    sys.exit("exports bundle has no `json_schema` section; is it the app-server export?")
for rel, text in files.items():
    target = pathlib.Path(out_dir) / rel
    target.parent.mkdir(parents=True, exist_ok=True)
    # The exporter writes compact JSON; normalise so the signature walk sees the
    # same document either way.
    target.write_text(json.dumps(json.loads(text), ensure_ascii=False), encoding="utf-8")
print(len(files))
MATERIALIZE
else
    codex_bin="${codex_bin:-codex}"
    command -v "${codex_bin}" >/dev/null 2>&1 || die "codex binary not found: ${codex_bin}"

    # Mirror of `preflight.rs::parse_version()`: the *first* version-shaped token
    # on the banner wins. A greedy `sed` capture took the last one instead, so a
    # banner like `codex-cli 0.175.0 (rustc 1.90.0)` was recorded as `1.90.0` —
    # filed under the wrong version, which turns a measured build into `Untested`
    # and breaks `--version` pinning.
    version="$("${codex_bin}" --version 2>/dev/null | python3 -c '
import re
import sys

for token in sys.stdin.read().split():
    candidate = re.sub(r"^[^0-9A-Za-z.\-]+|[^0-9A-Za-z.\-]+$", "", token)
    parts = re.split(r"[.\-]", candidate)
    if len(parts) < 3:
        continue
    major, minor, patch = parts[0], parts[1], parts[2]
    if re.fullmatch(r"[0-9]+", major) and re.fullmatch(r"[0-9]+", minor) and re.match(r"[0-9]", patch):
        print(candidate)
        break
')"
    [ -n "${version}" ] || die "could not parse a version from \`${codex_bin} --version\`"
    [ -z "${pinned_version}" ] || [ "${pinned_version}" = "${version}" ] \
        || die "--version ${pinned_version} does not match the binary's ${version}"
    source="binary"

    # --experimental is deliberate: the approval methods we depend on are flagged
    # experimental in some builds, and a snapshot that omitted them would claim a
    # capability the binary actually has.
    "${codex_bin}" app-server generate-json-schema --experimental --out "${work}/schema" >/dev/null 2>&1 \
        || die "this build cannot generate a protocol schema (\`app-server generate-json-schema\` failed)"
fi

python3 - "${work}/schema" "${version}" "${out_dir}/${version}.json" "${source}" <<'PY'
import hashlib
import json
import pathlib
import sys

schema_dir, version, out_path, source = sys.argv[1:5]
schema_dir = pathlib.Path(schema_dir)

VOCABULARY_KEYS = ("enum", "const")


def walk(path: str, value, in_vocabulary: bool, out: list[str]) -> None:
    """Mirror of `walk_keys` in preflight.rs: keys, array shapes, enum words."""
    if isinstance(value, dict):
        for key, child in value.items():
            child_path = key if not path else f"{path}.{key}"
            out.append(f"K {child_path}")
            walk(child_path, child, key in VOCABULARY_KEYS, out)
    elif isinstance(value, list):
        out.append(f"A {path}[]")
        for item in value:
            walk(path, item, in_vocabulary, out)
    elif isinstance(value, str) and in_vocabulary:
        out.append(f"E {path}={value}")


signatures: dict[str, list[str]] = {}
for path in sorted(schema_dir.rglob("*.json")):
    rel = path.relative_to(schema_dir).as_posix()
    raw = path.read_bytes()
    try:
        doc = json.loads(raw)
    except json.JSONDecodeError:
        signatures[f"{rel}#unparsed"] = [f"L {len(raw)}"]
        continue
    lines = [f"F {rel}"]
    walk("", doc, False, lines)
    signatures[rel] = sorted(lines)

digest = hashlib.sha256()
for rel in sorted(signatures):
    digest.update(rel.encode())
    digest.update(b"\n")
    for line in signatures[rel]:
        digest.update(line.encode())
        digest.update(b"\n")

fingerprint = "sha256:" + digest.hexdigest()


def methods(bundle: str) -> list[str]:
    """Method names declared by every union schema file with this name.

    Mirror of `methods()` in preflight.rs: every same-named file in the bundle is
    read and merged, then sorted and de-duplicated. Returning the first match
    would drop whole methods whenever the bundle nests versioned subdirectories,
    and which file came first would depend on traversal order.
    """
    names: list[str] = []
    for path in sorted(schema_dir.rglob(bundle)):
        doc = json.loads(path.read_bytes())
        for variant in doc.get("oneOf", []):
            names.extend(variant.get("properties", {}).get("method", {}).get("enum", []))
    return sorted(set(names))


record = {
    "codexVersion": version,
    "schemaFiles": len(signatures),
    "fingerprint": fingerprint,
    "methodCounts": {},
    "clientRequests": methods("ClientRequest.json"),
    "serverRequests": methods("ServerRequest.json"),
    "serverNotifications": methods("ServerNotification.json"),
    # Provenance: both sources are the same exporter, but a reviewer updating the
    # adapter deserves to know whether a binary ran or a checked-in bundle was
    # read.
    "source": source,
}
record["methodCounts"] = {
    "clientRequests": len(record["clientRequests"]),
    "serverRequests": len(record["serverRequests"]),
    "serverNotifications": len(record["serverNotifications"]),
}

out = pathlib.Path(out_path)
if out.exists():
    existing = json.loads(out.read_text(encoding="utf-8"))
    if existing.get("fingerprint") != record["fingerprint"]:
        sys.exit(
            f"refusing to overwrite {out}\n"
            f"  recorded: {existing.get('fingerprint')} ({existing.get('source', 'unknown source')})\n"
            f"  measured: {record['fingerprint']} ({record['source']})\n"
            f"Same version string, different protocol surface. The adapter would reject one of the\n"
            f"two builds as `Untested`. Record this build under its own version string (the binary's\n"
            f"`--version` output is what `evaluate()` matches on), or delete {out.name} and re-run if\n"
            f"the old record is known to be wrong. Keeping both is not possible without a version that\n"
            f"distinguishes them."
        )
    print(f"unchanged: {out}")
    sys.exit(0)

out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(record, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
print(f"wrote {out} {record['methodCounts']} fingerprint={fingerprint}")
PY
