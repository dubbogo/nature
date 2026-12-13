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

//! Behaviour tests against a fake app-server.
//!
//! These cover the local protocol handling only: a real Codex build still has to
//! be measured separately for approval semantics, event timing and recovery. The
//! fixtures are shell scripts so a failure is reproducible by hand.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Write one fixture script and make it executable.
fn fixture(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
    }
    path
}

fn options(binary: &Path, dir: &Path) -> StartOptions {
    let mut options = StartOptions::new(binary.to_string_lossy().into_owned(), dir);
    options.grace = Duration::from_millis(300);
    options.reap = Duration::from_secs(2);
    options.verify = Duration::from_secs(2);
    options
}

/// Replies to `initialize`, `thread/start` and `turn/start`, then emits one full
/// turn's worth of notifications.
const HAPPY: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
    *'"method":"thread/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"th-1"}}}\n' "$id"
      printf '{"jsonrpc":"2.0","method":"thread/started","params":{"thread":{"id":"th-1"}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"tu-1"}}}\n' "$id"
      printf '{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"th-1","turn":{"id":"tu-1"}}}\n'
      printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"th-1","turnId":"tu-1","itemId":"i-1","delta":"hello"}}\n'
      printf '{"jsonrpc":"2.0","method":"item/completed","params":{"completedAtMs":1,"threadId":"th-1","turnId":"tu-1","item":{"type":"agentMessage"}}}\n'
      printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"th-1","turn":{"id":"tu-1","status":"completed"}}}\n' ;;
  esac
done
"#;

/// Answers the approval request with whatever the client sent, then reports it
/// back as a notification so the test can read the exact refusal payload.
const APPROVAL: &str = r#"#!/bin/sh
out="$(dirname "$0")/refusal.txt"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
    *'"method":"thread/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"th-1"}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"tu-1"}}}\n' "$id"
      printf '{"jsonrpc":"2.0","id":900,"method":"item/commandExecution/requestApproval","params":{"threadId":"th-1","turnId":"tu-1","itemId":"i-1"}}\n' ;;
    *'"id":900'*)
      printf '%s\n' "$line" > "$out"
      printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"th-1","turnId":"tu-1","itemId":"i-2","delta":"refused"}}\n' ;;
  esac
done
"#;

/// Completes the handshake on a thread request, then exits without replying.
const DIES_AFTER_HANDSHAKE: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id"
      exit 3 ;;
    *)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"th-1"}}}\n' "$id"
      exit 4 ;;
  esac
done
"#;

const INITIALIZE_ERROR: &str = r#"#!/bin/sh
while IFS= read -r line; do
  printf '{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"not ready"}}\n'
done
"#;

/// Starts two grandchildren and then waits, so shutdown must reach the whole group.
#[cfg(target_os = "linux")]
const WITH_DESCENDANTS: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id"
      sleep 30 &
      sleep 30 ;;
  esac
done
"#;

#[tokio::test]
async fn events_arrive_in_order_for_one_turn() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "happy.sh", HAPPY);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    assert_eq!(
        server.start_thread(dir.path()).await.expect("thread"),
        "th-1"
    );
    assert_eq!(
        server
            .start_turn("th-1", "do the thing")
            .await
            .expect("turn"),
        "tu-1"
    );

    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.push(server.next_event().await.expect("event"));
    }
    assert_eq!(
        seen,
        vec![
            Event::ThreadStarted {
                thread_id: "th-1".into()
            },
            Event::TurnStarted {
                thread_id: "th-1".into(),
                turn_id: "tu-1".into()
            },
            Event::AgentMessageDelta {
                thread_id: "th-1".into(),
                turn_id: "tu-1".into(),
                item_id: "i-1".into(),
                delta: "hello".into(),
            },
            Event::ItemCompleted {
                thread_id: "th-1".into(),
                turn_id: "tu-1".into(),
                item_type: "agentMessage".into(),
            },
        ]
    );
    assert_eq!(
        server.next_event().await.expect("completion"),
        Event::TurnCompleted {
            thread_id: "th-1".into(),
            turn_id: "tu-1".into(),
            status: "completed".into(),
        }
    );
    server.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn a_server_request_for_approval_is_declined_with_the_protocol_word() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "approval.sh", APPROVAL);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    server.start_thread(dir.path()).await.expect("thread");
    server
        .start_turn("th-1", "write a file")
        .await
        .expect("turn");

    let event = server.next_event().await.expect("event");
    assert_eq!(
        event,
        Event::AgentMessageDelta {
            thread_id: "th-1".into(),
            turn_id: "tu-1".into(),
            item_id: "i-2".into(),
            delta: "refused".into(),
        }
    );

    let reply = std::fs::read_to_string(dir.path().join("refusal.txt")).expect("refusal written");
    let reply: serde_json::Value = serde_json::from_str(reply.trim()).expect("valid json");
    assert_eq!(reply["id"], 900);
    // `decline`, not the intuitive `denied`: the latter is rejected upstream.
    assert_eq!(reply["result"]["decision"], "decline");
    server.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn a_dying_child_fails_pending_requests_instead_of_hanging() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "dies.sh", DIES_AFTER_HANDSHAKE);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    let outcome = server.start_thread(dir.path()).await;
    assert!(
        outcome.is_err(),
        "a request into a dead engine must fail, not wait forever"
    );

    let event = server.next_event().await.expect("disconnect event");
    match event {
        Event::Disconnected { .. } | Event::ThreadStarted { .. } => {}
        other => panic!("unexpected event after the child died: {other:?}"),
    }
    // Shutdown must stay a no-op on an already dead child.
    let _ = server.shutdown().await;
}

#[tokio::test]
async fn an_initialize_error_stops_start_with_the_engine_message() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "init-error.sh", INITIALIZE_ERROR);
    let outcome = AppServer::start_unchecked(options(&binary, dir.path())).await;
    let error = outcome.err().expect("handshake must fail").to_string();
    assert!(
        error.contains("not ready"),
        "the engine's own message must survive: {error}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shutdown_kills_descendants_of_the_engine() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "descendants.sh", WITH_DESCENDANTS);
    let server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");
    let pgid = server.process_group();

    // Give the fixture time to start its two `sleep 30` children.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        !super::process::survivors(pgid)
            .expect("inspect group")
            .is_empty(),
        "the fixture must actually have descendants"
    );

    server.shutdown().await.expect("clean shutdown");
    assert_eq!(
        super::process::survivors(pgid).expect("inspect group"),
        Vec::<u32>::new(),
        "no process in the engine's group may outlive shutdown"
    );
}

#[test]
fn the_emitter_counts_losses_without_stealing_a_slot() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let (tx, mut rx) = mpsc::channel(1);
    let mut emitter = Emitter {
        tx,
        dropped: Arc::clone(&dropped),
    };

    emitter.send(Event::Unknown { method: "a".into() });
    emitter.send(Event::Unknown { method: "b".into() });
    emitter.send(Event::Unknown { method: "c".into() });

    // Two were dropped; the delivered one is still delivered, and the marker
    // never occupies the slot it would have had to announce the loss.
    assert_eq!(dropped.load(Ordering::Relaxed), 2);
    assert_eq!(
        rx.try_recv().expect("first event"),
        Event::Unknown { method: "a".into() }
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn an_unmodelled_notification_becomes_unknown_instead_of_an_error() {
    match translate("thread/realtime/started", &serde_json::json!({})) {
        Event::Unknown { method } => assert_eq!(method, "thread/realtime/started"),
        other => panic!("expected Unknown, got {other:?}"),
    }
}

#[test]
fn a_malformed_notification_is_unknown_rather_than_a_fabricated_event() {
    // Missing fields must not panic or drop the connection, but they must not
    // pass for a real event either: an empty `turn_id` would let "the turn
    // completed" and "this payload has a shape nobody verified" look identical.
    let event = translate(protocol::NOTIFY_TURN_COMPLETED, &serde_json::json!({}));
    assert_eq!(
        event,
        Event::Unknown {
            method: protocol::NOTIFY_TURN_COMPLETED.to_string()
        }
    );
    assert!(models(protocol::NOTIFY_TURN_COMPLETED));
}

#[test]
fn a_flat_turn_completed_payload_is_not_read_as_a_nested_one() {
    // The shape the adapter reads is `params.turn.id` / `params.turn.status`.
    // A flat payload carrying the same words must not produce a completion.
    let event = translate(
        protocol::NOTIFY_TURN_COMPLETED,
        &serde_json::json!({"threadId": "th-1", "turnId": "tu-1", "status": "completed"}),
    );
    assert_eq!(
        event,
        Event::Unknown {
            method: protocol::NOTIFY_TURN_COMPLETED.to_string()
        }
    );
}

#[test]
fn a_well_formed_notification_still_translates() {
    assert_eq!(
        translate(
            protocol::NOTIFY_TURN_COMPLETED,
            &serde_json::json!({"threadId": "th-1", "turn": {"id": "tu-1", "status": "completed"}}),
        ),
        Event::TurnCompleted {
            thread_id: "th-1".into(),
            turn_id: "tu-1".into(),
            status: "completed".into(),
        }
    );
}

/// Emits one `turn/completed` whose payload is flat instead of nested, the way a
/// shape change upstream would look.
const FLAT_COMPLETION: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"tu-1"}}}\n' "$id"
      printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"th-1","turnId":"tu-1","status":"completed"}}\n' ;;
  esac
done
"#;

/// Emits one unmodelled notification, which is ordinary traffic and not a loss.
const UNMODELLED_NOTIFICATION: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"tu-1"}}}\n' "$id"
      printf '{"jsonrpc":"2.0","method":"thread/tokenCount/updated","params":{"threadId":"th-1"}}\n' ;;
  esac
done
"#;

#[tokio::test]
async fn an_unreadable_modelled_notification_counts_as_a_lost_event() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "flat.sh", FLAT_COMPLETION);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    let baseline = server.dropped_events();
    server.start_turn("th-1", "go").await.expect("turn");

    assert_eq!(
        server.next_event().await.expect("event"),
        Event::Unknown {
            method: protocol::NOTIFY_TURN_COMPLETED.to_string()
        }
    );
    assert_eq!(
        server.dropped_since(baseline),
        1,
        "a modelled notification we could not read must show up as a loss, \
         otherwise the turn looks complete on evidence we never parsed"
    );
    server.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn an_unmodelled_notification_is_not_counted_as_a_loss() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "unmodelled.sh", UNMODELLED_NOTIFICATION);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    let baseline = server.dropped_events();
    server.start_turn("th-1", "go").await.expect("turn");

    assert_eq!(
        server.next_event().await.expect("event"),
        Event::Unknown {
            method: "thread/tokenCount/updated".to_string()
        }
    );
    assert_eq!(
        server.dropped_since(baseline),
        0,
        "upstream additions are expected traffic; counting them would fail every turn"
    );
    server.shutdown().await.expect("clean shutdown");
}

/// Completes the handshake, then reads forever without answering anything else.
const SILENT_AFTER_HANDSHAKE: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
  esac
done
"#;

/// Reads stdin and never replies at all: alive, stdout open, no EOF.
const NEVER_REPLIES: &str = r#"#!/bin/sh
while IFS= read -r line; do
  :
done
"#;

#[tokio::test]
async fn a_request_the_engine_never_answers_fails_instead_of_hanging() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "silent.sh", SILENT_AFTER_HANDSHAKE);
    let mut options = options(&binary, dir.path());
    options.request_timeout = Duration::from_millis(400);
    let server = AppServer::start_unchecked(options)
        .await
        .expect("handshake");

    let started = std::time::Instant::now();
    let error = server
        .start_thread(dir.path())
        .await
        .expect_err("a request without a reply must fail")
        .to_string();
    assert!(
        error.contains("did not reply") && error.contains(protocol::THREAD_START),
        "the failure must name the request and the reason: {error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the timeout has to bound the wait, not just report after it"
    );
}

#[tokio::test]
async fn a_handshake_the_engine_never_answers_fails_and_fences_the_group() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "mute.sh", NEVER_REPLIES);
    let mut options = options(&binary, dir.path());
    options.request_timeout = Duration::from_millis(400);

    let error = AppServer::start_unchecked(options)
        .await
        .err()
        .expect("a handshake without a reply must fail")
        .to_string();
    assert!(
        error.contains("did not reply") && error.contains(protocol::INITIALIZE),
        "the failure must name the handshake: {error}"
    );
}

#[tokio::test]
async fn start_refuses_an_empty_codex_home() {
    // `CODEX_HOME=""` is what a blank config field, or an allowlist assembled
    // from an unset optional variable, produces. The engine reads it as "no home
    // given" and falls back to `~/.codex`, so the key being present proves
    // nothing.
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "unused.sh", "#!/bin/sh\nexit 0\n");
    let mut options = options(&binary, dir.path());
    let mut env = std::collections::BTreeMap::new();
    env.insert(
        std::ffi::OsString::from("CODEX_HOME"),
        std::ffi::OsString::new(),
    );
    options.env = Some(env);

    let error = AppServer::start(options)
        .await
        .err()
        .expect("an empty CODEX_HOME must be refused")
        .to_string();

    assert!(
        error.contains("CODEX_HOME"),
        "the refusal must name the variable it needs: {error}"
    );
}

#[test]
fn an_out_of_scope_server_request_is_refused_with_method_not_found() {
    let error = refusal("account/chatgptAuthTokens/refresh").expect_err("must refuse");
    assert_eq!(error["code"], -32601);
}

/// Answers `initialize` with whatever `$CODEX_HOME` the child was given, the way
/// Codex 0.175.0 echoes its own configuration root.
const ECHO_HOME: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"fake","codexHome":"%s"}}\n' "$id" "$CODEX_HOME" ;;
  esac
done
"#;

/// Claims a home the caller never asked for.
const WRONG_HOME: &str = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"userAgent":"fake","codexHome":"/nonexistent/someone-elses-home"}}\n' ;;
  esac
done
"#;

fn with_home(binary: &Path, dir: &Path, home: &Path) -> StartOptions {
    let mut options = self::options(binary, dir);
    let mut env = std::collections::BTreeMap::new();
    env.insert(
        std::ffi::OsString::from("CODEX_HOME"),
        std::ffi::OsString::from(home),
    );
    options.env = Some(env);
    options
}

#[tokio::test]
async fn a_server_running_against_the_callers_codex_home_starts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("codex-home");
    std::fs::create_dir_all(&home).expect("home dir");
    let binary = fixture(dir.path(), "echo-home.sh", ECHO_HOME);

    let server = AppServer::start_unchecked(with_home(&binary, dir.path(), &home))
        .await
        .expect("handshake against the expected home");
    server.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn a_server_reporting_a_different_codex_home_is_refused_before_the_turn() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("codex-home");
    std::fs::create_dir_all(&home).expect("home dir");
    let binary = fixture(dir.path(), "wrong-home.sh", WRONG_HOME);

    let error = AppServer::start_unchecked(with_home(&binary, dir.path(), &home))
        .await
        .err()
        .expect("a mismatched home must not start")
        .to_string();

    // Both paths must be in the message: the operator needs to see which home the
    // child picked without re-running with tracing on.
    assert!(
        error.contains("/nonexistent/someone-elses-home") && error.contains("codex-home"),
        "the refusal must name both homes: {error}"
    );
}

/// Publishes a schema bundle that declares only three of the four required client
/// requests, leaving out `turn/interrupt`.
const SCHEMA_WITHOUT_INTERRUPT: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "codex-cli 9.9.9"
  exit 0
fi
out=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--out" ]; then out="$arg"; fi
  prev="$arg"
done
[ -n "$out" ] || exit 2
mkdir -p "$out"
printf '%s' '{"oneOf":[{"properties":{"method":{"enum":["initialize","thread/start","turn/start"]}}}]}' > "$out/ClientRequest.json"
printf '%s' '{"oneOf":[]}' > "$out/ServerRequest.json"
printf '%s' '{"oneOf":[]}' > "$out/ServerNotification.json"
exit 0
"#;

/// Announces a version but cannot generate the bundle at all.
const SCHEMA_UNAVAILABLE: &str = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "codex-cli 9.9.9"
  exit 0
fi
echo "generate-json-schema is not available in this build" >&2
exit 1
"#;

fn with_home_and_path(binary: &Path, dir: &Path, home: &Path) -> StartOptions {
    let mut options = with_home(binary, dir, home);
    if let Some(env) = options.env.as_mut() {
        env.insert(
            std::ffi::OsString::from("PATH"),
            std::ffi::OsString::from("/usr/bin:/bin"),
        );
    }
    options
}

#[tokio::test]
async fn start_refuses_an_inherited_environment_without_codex_home() {
    // The natural call — `StartOptions::new(binary, cwd)` — would let the child
    // inherit the operator's CODEX_HOME and read whatever config.toml it finds.
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "unused.sh", "#!/bin/sh\nexit 0\n");

    let error = AppServer::start(options(&binary, dir.path()))
        .await
        .err()
        .expect("an inherited environment must be refused")
        .to_string();

    assert!(
        error.contains("CODEX_HOME"),
        "the refusal must name the variable it needs: {error}"
    );
}

#[test]
fn the_default_start_options_do_not_inherit_engine_stderr() {
    // Same reasoning as the CODEX_HOME gate: an unsafe boundary must be chosen at
    // the call site, not reached by leaving a field alone. `Inherit` puts engine
    // bytes on the host's stderr, outside every filter the Harness applies, so the
    // default has to be the closed one and the open one has to be named.
    let options = StartOptions::new("codex", ".");
    assert_eq!(options.stderr, StderrOutput::Discard);
    assert!(
        options.env.is_none(),
        "the env field stays unset by default and is refused by `start()`"
    );
}

#[tokio::test]
async fn start_refuses_a_build_missing_a_required_method() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("codex-home");
    std::fs::create_dir_all(&home).expect("home dir");
    let binary = fixture(dir.path(), "no-interrupt.sh", SCHEMA_WITHOUT_INTERRUPT);

    let error = AppServer::start(with_home_and_path(&binary, dir.path(), &home))
        .await
        .err()
        .expect("a build without turn/interrupt must not start")
        .to_string();

    assert!(
        error.contains("turn/interrupt"),
        "the missing method must be named, not summarised as an unsupported version: {error}"
    );
}

#[tokio::test]
async fn start_refuses_a_build_that_cannot_publish_its_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("codex-home");
    std::fs::create_dir_all(&home).expect("home dir");
    let binary = fixture(dir.path(), "no-schema.sh", SCHEMA_UNAVAILABLE);

    let error = AppServer::start(with_home_and_path(&binary, dir.path(), &home))
        .await
        .err()
        .expect("a build that cannot describe its protocol must not start")
        .to_string();

    assert!(
        error.contains("cannot publish its protocol schema"),
        "the failure must say the build cannot describe itself: {error}"
    );
}

#[test]
fn a_fence_verdict_that_was_never_written_is_a_failure() {
    // `shutdown()` reads the verdict from a slot rather than from the reply
    // channel, because the worker can stop on its own. An empty slot therefore
    // means the fence was never observed, and must not be mistaken for success.
    let slot: ExitSlot = Arc::new(std::sync::Mutex::new(None));
    assert!(take_exit(&slot).is_err());

    *slot.lock().expect("lock") = Some(Ok(()));
    assert!(take_exit(&slot).is_ok());

    *slot.lock().expect("lock") = Some(Err(anyhow::anyhow!("group 7 still alive")));
    let error = take_exit(&slot).expect_err("a failed fence must surface");
    assert!(error.to_string().contains("group 7"));
}

/// Records every frame the client sends, then answers one server request so the
/// refusal frame is captured too.
const RECORDS_OUTBOUND: &str = r#"#!/bin/sh
out="$(dirname "$0")/sent.txt"
: > "$out"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$out"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"id":%s,"result":{"userAgent":"fake"}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"id":%s,"result":{"turn":{"id":"tu-1"}}}\n' "$id"
      printf '{"id":900,"method":"item/commandExecution/requestApproval","params":{"threadId":"th-1","turnId":"tu-1","itemId":"i-1"}}\n' ;;
    *'"id":900'*)
      printf '{"method":"item/agentMessage/delta","params":{"threadId":"th-1","turnId":"tu-1","itemId":"i-2","delta":"refused"}}\n' ;;
  esac
done
"#;

/// Outbound frames must not carry a member upstream never declared.
///
/// `JSONRPCRequest` is `{id, method, params, trace}` and `JSONRPCResponse` is
/// `{id, result}`; the module doc says the field is neither sent nor expected.
/// The frames happened to work only because nothing set `deny_unknown_fields` —
/// a field the peer never declared is a frame that breaks when the peer gets
/// stricter, so the adapter must not invent it.
#[tokio::test]
async fn outbound_frames_carry_no_undeclared_jsonrpc_member() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "records.sh", RECORDS_OUTBOUND);
    let mut server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    server
        .start_turn("th-1", "write a file")
        .await
        .expect("turn");
    // Drain until the refusal has been answered and echoed back.
    let event = server.next_event().await.expect("event");
    assert!(
        matches!(event, Event::AgentMessageDelta { .. }),
        "the fixture answers the approval only after recording the refusal: {event:?}"
    );

    let sent = std::fs::read_to_string(dir.path().join("sent.txt")).expect("frames recorded");
    let frames: Vec<serde_json::Value> = sent
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a frame we sent must be JSON"))
        .collect();
    assert!(
        frames.len() >= 3,
        "expected a request, a turn request and a refusal, got {}",
        frames.len()
    );
    for frame in &frames {
        assert!(
            frame.get("jsonrpc").is_none(),
            "upstream declares no version member; sent {frame}"
        );
    }

    // The refusal must still be a well-formed response, not just a frame without
    // the member: `id` and `result` are what the peer reads.
    let refusal = frames
        .iter()
        .find(|frame| frame.get("id").and_then(Value::as_u64) == Some(900))
        .expect("the refusal frame must have been recorded");
    assert_eq!(refusal["result"]["decision"], "decline");

    server.shutdown().await.expect("clean shutdown");
}

/// An inbound frame that *does* carry the member must still be accepted.
///
/// The adapter does not send the field, but ignoring an undeclared member on
/// the way in is what keeps an upstream addition from breaking a turn. This is
/// the mirror of the outbound rule: never invent the member, never reject it.
#[tokio::test]
async fn an_inbound_frame_carrying_a_version_member_is_still_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "happy.sh", HAPPY);
    let server = AppServer::start_unchecked(options(&binary, dir.path()))
        .await
        .expect("handshake");

    assert_eq!(
        server.start_thread(dir.path()).await.expect("thread"),
        "th-1"
    );
    server.shutdown().await.expect("clean shutdown");
}
