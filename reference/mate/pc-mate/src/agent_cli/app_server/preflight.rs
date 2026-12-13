// Copyright (c) 2026 OceanBase.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Ask the installed Codex build what it speaks, before trusting it with a turn.
//!
//! A version string alone is a weak contract: the same version can be rebuilt
//! against a different protocol, and a different version can keep a compatible
//! surface. `codex app-server generate-json-schema` publishes the build's own
//! contract, so the adapter compares *that* against a recorded snapshot and
//! reports the missing method by name.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use super::protocol::{self, Compatibility, Snapshot};
use crate::util::run_command;

/// What one build declares about itself.
#[derive(Debug, Clone)]
pub struct Probe {
    pub version: String,
    /// `sha256:` over the sorted `relpath<TAB>sha256` lines of the schema bundle.
    pub fingerprint: String,
    pub schema_files: usize,
    pub client_requests: Vec<String>,
    pub server_requests: Vec<String>,
    pub server_notifications: Vec<String>,
}

impl Probe {
    pub fn compatibility(&self, snapshots: &[Snapshot]) -> Compatibility {
        protocol::evaluate(
            &self.version,
            &self.fingerprint,
            &self.client_requests,
            &self.server_requests,
            &self.server_notifications,
            snapshots,
        )
    }
}

/// Probe `binary` without ever sending a protocol message.
///
/// Cost is one `--version` call plus one schema generation (measured at ~0.5 s
/// for 312 files). It runs once per adapter start, never per turn.
pub async fn probe(
    binary: &str,
    env: Option<&BTreeMap<OsString, OsString>>,
    timeout: Duration,
) -> Result<Probe> {
    let version = read_version(binary, env, timeout).await?;

    let dir = temp_dir("mate-protocol")?;
    let schema_dir = dir.join("schema");
    // The guard removes the bundle even on the error paths below.
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir);

    let args = vec![
        "app-server".to_string(),
        "generate-json-schema".to_string(),
        // Experimental methods are requested on purpose: some approval shapes are
        // flagged experimental, and a snapshot that hides them would claim a
        // capability the build actually has.
        "--experimental".to_string(),
        "--out".to_string(),
        schema_dir.to_string_lossy().into_owned(),
    ];
    let output = run_command(binary, &args, Path::new("."), env, None, timeout).await?;
    if !output.success() {
        bail!(
            "this Codex build cannot publish its protocol schema (`app-server generate-json-schema` \
             failed): {}",
            output.combined()
        );
    }

    let files = collect(&schema_dir)
        .with_context(|| format!("schema bundle missing at {}", schema_dir.display()))?;
    if files.is_empty() {
        bail!("the Codex build produced an empty protocol schema bundle");
    }

    let fingerprint = fingerprint(&files);
    let read = |name: &str| {
        methods(&schema_dir, name)
            .with_context(|| format!("could not read the `{name}` union from the schema bundle"))
    };

    Ok(Probe {
        version,
        fingerprint,
        schema_files: files.len(),
        client_requests: read("ClientRequest.json")?.unwrap_or_default(),
        server_requests: read("ServerRequest.json")?.unwrap_or_default(),
        server_notifications: read("ServerNotification.json")?.unwrap_or_default(),
    })
}

async fn read_version(
    binary: &str,
    env: Option<&BTreeMap<OsString, OsString>>,
    timeout: Duration,
) -> Result<String> {
    let output = run_command(
        binary,
        &["--version".to_string()],
        Path::new("."),
        env,
        None,
        timeout,
    )
    .await?;
    if !output.success() {
        bail!("`{binary} --version` failed: {}", output.combined());
    }
    parse_version(&output.stdout)
        .with_context(|| format!("could not parse a version from `{binary} --version` output"))
}

/// Pull the first version-shaped token out of the CLI banner.
///
/// Codex prints `codex-cli 0.137.0`; pre-release builds append a suffix such as
/// `-alpha.17`, which is kept because it changes the protocol surface.
pub fn parse_version(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let candidate =
            token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-');
        let mut parts = candidate.split(['.', '-']);
        let major = parts.next().unwrap_or_default();
        let minor = parts.next().unwrap_or_default();
        let patch = parts.next().unwrap_or_default();
        if !major.is_empty()
            && major.chars().all(|c| c.is_ascii_digit())
            && minor.chars().all(|c| c.is_ascii_digit())
            && !minor.is_empty()
            && patch.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some(candidate.to_string());
        }
    }
    None
}

fn temp_dir(prefix: &str) -> Result<PathBuf> {
    let unique = format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path)
        .with_context(|| format!("could not create {}", path.display()))?;
    Ok(path)
}

/// All schema files as `relpath -> signature lines`.
///
/// The signature deliberately ignores formatting, key order and numbers. Codex
/// generates its bundle from in-memory maps, so two runs of the *same* build
/// produce byte-different files; a byte hash would flag every restart as a
/// protocol change. What actually matters for compatibility is the shape (which
/// keys exist) and the vocabulary (which enum words exist), and both are stable.
fn collect(root: &Path) -> Result<BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read(&path)?;
                let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                    // A file the build wrote but cannot parse is itself a signal;
                    // hash its length so the fingerprint still moves.
                    out.insert(
                        format!("{rel}#unparsed"),
                        vec![format!("L {}", bytes.len())],
                    );
                    continue;
                };
                let mut lines = vec![format!("F {rel}")];
                walk_keys("", &value, false, &mut lines);
                lines.sort();
                out.insert(rel, lines);
            }
        }
    }
    Ok(out)
}

fn walk_keys(path: &str, value: &serde_json::Value, in_vocabulary: bool, out: &mut Vec<String>) {
    let child_path = |key: &str| {
        if path.is_empty() {
            key.to_string()
        } else {
            format!("{path}.{key}")
        }
    };
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                let path = child_path(key);
                out.push(format!("K {path}"));
                // `enum`/`const` carry the protocol vocabulary: method names and
                // the decision words a client must send back.
                let vocabulary = key == "enum" || key == "const";
                walk_keys(&path, child, vocabulary, out);
            }
        }
        serde_json::Value::Array(items) => {
            out.push(format!("A {path}[]"));
            for item in items {
                walk_keys(path, item, in_vocabulary, out);
            }
        }
        serde_json::Value::String(word) if in_vocabulary => {
            out.push(format!("E {path}={word}"));
        }
        _ => {}
    }
}

fn hex_of(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut acc, byte| {
        let _ = write!(acc, "{byte:02x}");
        acc
    })
}

fn fingerprint(files: &BTreeMap<String, Vec<String>>) -> String {
    let mut hasher = Sha256::new();
    // BTreeMap iterates in sorted key order and each signature is pre-sorted, so
    // the digest does not depend on directory iteration order.
    for (rel, lines) in files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\n");
        for line in lines {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
    }
    format!("sha256:{}", hex_of(&hasher.finalize()))
}

/// Method names declared by one union schema.
///
/// Every file with that name is read, not just the first one `read_dir` happens
/// to yield: the bundle nests versioned subdirectories, and two same-named
/// unions under different versions would otherwise make the reported surface —
/// and with it the compatibility verdict — depend on directory iteration order.
/// The union is sorted and de-duplicated so the result is order-independent.
///
/// `Ok(None)` means the bundle declares no file with that name, which is a
/// statement about the build. Everything else — a directory that cannot be
/// read, a union that does not parse, a same-named file that carries no `oneOf`
/// — is an `Err`, because collapsing those into "no methods" makes the probe
/// report the required methods as missing and points the operator at the wrong
/// cause: the build is fine, our reading of it is not.
fn methods(root: &Path, name: &str) -> Result<Option<Vec<String>>> {
    let mut found: Vec<String> = Vec::new();
    let mut any_file = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .with_context(|| format!("cannot read {} while looking for {name}", dir.display()))?;
        for entry in entries {
            let entry =
                entry.with_context(|| format!("cannot read an entry of {}", dir.display()))?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                any_file = true;
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                let doc: serde_json::Value = serde_json::from_slice(&bytes)
                    .with_context(|| format!("{} is not valid JSON", path.display()))?;
                let variants = doc
                    .get("oneOf")
                    .and_then(serde_json::Value::as_array)
                    .with_context(|| {
                        format!(
                            "{} declares no `oneOf` union, so the methods it speaks cannot be read",
                            path.display()
                        )
                    })?;
                for variant in variants {
                    // A variant without a `method` enum contributes nothing; the
                    // union is still readable, so that is not an error.
                    let names = variant
                        .get("properties")
                        .and_then(|properties| properties.get("method"))
                        .and_then(|method| method.get("enum"))
                        .and_then(serde_json::Value::as_array)
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(|value| value.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    found.extend(names);
                }
            }
        }
    }
    if !any_file {
        return Ok(None);
    }
    found.sort();
    found.dedup();
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_banner_yields_the_version() {
        assert_eq!(parse_version("codex-cli 0.137.0\n"), Some("0.137.0".into()));
    }

    #[test]
    fn a_prerelease_suffix_is_kept_because_it_changes_the_surface() {
        assert_eq!(
            parse_version("codex-cli 0.174.0-alpha.17"),
            Some("0.174.0-alpha.17".into())
        );
    }

    #[test]
    fn a_banner_without_a_version_is_rejected_rather_than_guessed() {
        assert_eq!(parse_version("codex-cli unknown"), None);
        assert_eq!(parse_version(""), None);
    }

    fn bundle(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(rel, lines)| {
                let mut lines: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
                lines.sort();
                ((*rel).to_string(), lines)
            })
            .collect()
    }

    #[test]
    fn the_fingerprint_ignores_directory_order() {
        let a = bundle(&[("z.json", &["K a"]), ("a.json", &["K b"])]);
        let b = bundle(&[("a.json", &["K b"]), ("z.json", &["K a"])]);
        assert_eq!(fingerprint(&a), fingerprint(&b));
        assert!(fingerprint(&a).starts_with("sha256:"));
    }

    #[test]
    fn a_changed_key_changes_the_fingerprint() {
        let a = bundle(&[("x.json", &["K a"])]);
        let b = bundle(&[("x.json", &["K b"])]);
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }

    #[test]
    fn a_changed_vocabulary_word_changes_the_fingerprint() {
        // Adding or renaming an enum word is a protocol change even when every
        // key stays the same.
        let a = bundle(&[("x.json", &["K a", "E a.enum=accept"])]);
        let b = bundle(&[("x.json", &["K a", "E a.enum=acceptForSession"])]);
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }

    #[test]
    fn a_signature_sees_keys_arrays_and_vocabulary_but_not_descriptions() {
        let value = serde_json::json!({
            "description": "changes freely without affecting compatibility",
            "properties": {
                "decision": { "enum": ["accept", "decline"] },
                "count": { "default": 3 }
            }
        });
        let mut lines = vec!["F x.json".to_string()];
        walk_keys("", &value, false, &mut lines);
        lines.sort();

        assert!(lines.contains(&"K properties.decision".to_string()));
        assert!(lines.contains(&"E properties.decision.enum=decline".to_string()));
        assert!(lines.contains(&"A properties.decision.enum[]".to_string()));
        assert!(
            !lines.iter().any(|l| l.contains("changes freely")),
            "descriptions must not churn the fingerprint: {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.contains('3')),
            "numbers must not churn the fingerprint: {lines:?}"
        );
    }

    /// Two unions with the same file name must be merged, not raced.
    ///
    /// `read_dir` order is unspecified, so returning the first match would make
    /// the reported surface depend on the filesystem.
    #[test]
    fn duplicate_union_files_are_merged_in_a_stable_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let write = |rel: &str, methods: &[&str]| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            let variants: Vec<serde_json::Value> = methods
                .iter()
                .map(|name| serde_json::json!({ "properties": { "method": { "enum": [name] } } }))
                .collect();
            std::fs::write(&path, serde_json::json!({ "oneOf": variants }).to_string())
                .expect("write schema");
        };
        write("ClientRequest.json", &["turn/start"]);
        write("v2/ClientRequest.json", &["initialize", "turn/start"]);

        assert_eq!(
            methods(dir.path(), "ClientRequest.json").expect("read the unions"),
            Some(vec!["initialize".to_string(), "turn/start".to_string()])
        );
        assert_eq!(
            methods(dir.path(), "ServerRequest.json").expect("read the unions"),
            None,
            "a bundle that declares no such union is a statement about the build, not a failure"
        );
    }

    /// A union that cannot be read must fail the probe, not empty the method list.
    ///
    /// Folding the failure into "no methods" makes `evaluate()` report the
    /// required methods as missing, so the operator is told the build is
    /// incompatible when the real problem is that we could not read its schema.
    #[test]
    fn an_unreadable_union_is_an_error_rather_than_an_empty_method_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("ClientRequest.json"), "{ not json")
            .expect("write broken union");

        let error = methods(dir.path(), "ClientRequest.json")
            .expect_err("a union that does not parse must fail")
            .to_string();
        assert!(
            error.contains("ClientRequest.json") && error.contains("not valid JSON"),
            "the failure must name the file and the reason: {error}"
        );
    }

    #[test]
    fn a_same_named_file_without_a_union_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("ClientRequest.json"), "{}").expect("write empty object");

        let error = methods(dir.path(), "ClientRequest.json")
            .expect_err("a file we cannot read methods from must fail")
            .to_string();
        assert!(
            error.contains("oneOf"),
            "the failure must say what shape was expected: {error}"
        );
    }

    /// Manual check against the Codex build on this machine.
    ///
    /// Ignored by default because it needs a real binary and takes about a
    /// second; run it with `cargo test -- --ignored probe_a_real_build`.
    #[tokio::test]
    #[ignore = "requires an installed Codex build"]
    async fn probe_a_real_build() {
        let binary = std::env::var("MATE_CODEX_BIN").unwrap_or_else(|_| "codex".to_string());
        let probe = probe(&binary, None, Duration::from_secs(60))
            .await
            .expect("probe the installed build");
        let outcome = probe.compatibility(&protocol::snapshots());
        assert!(
            outcome.is_startable(),
            "installed build {probe:?} is not startable: {outcome:?}"
        );
        assert!(probe.schema_files > 0);
        println!(
            "version={} files={} fingerprint={} outcome={outcome:?}",
            probe.version, probe.schema_files, probe.fingerprint
        );
    }
}
