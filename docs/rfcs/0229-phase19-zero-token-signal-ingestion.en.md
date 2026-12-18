---
title: "RFC 0229: Phase 19 — 0-Token Signal Ingestion"
description: "Phase 19 proposal: a deterministic directory and feed watcher that spends no model tokens."
---

English | [简体中文](0229-phase19-zero-token-signal-ingestion.md)

- Proposal Name: `phase19_zero_token_signal_ingestion`
- Start Date: 2026-12-18
- RFC PR: [dubbogo/nature#229](https://github.com/dubbogo/nature/pull/229)
- Tracking Issue: [dubbogo/nature#219](https://github.com/dubbogo/nature/issues/219)

# Summary

Phase 19 defines a deterministic local poller, `SignalWatcher`. On a fixed interval it observes
a controlled directory or an HTTPS feed, persists what changed as `ExternalSignal` rows, and then
stops. The whole path opens no Engine session, calls no model, calls no tool, sends no
notification and creates no Task, so its token usage is zero.

This RFC fixes the signal model, `SignalSourcePort`, the security boundary of the directory and
feed adapters, polling and cancellation semantics, the SQLite cursor and deduplication, and how
the 0-Token property is proven. A follow-up issue carries the implementation.

# Motivation

Users want the runtime to "notice" external change (a new file in a directory, a new feed item)
without spending model tokens on it, and without an unreviewed signal triggering an action.
Phase 19 separates noticing from understanding and acting: noticing is deterministic, auditable
and free of tokens; salience, quiet hours, notices and Task creation belong to Phase 20 and later.

Both sources take user-controlled input, so each has one boundary that must be closed:

- Directory: path and symlink escape, otherwise "watch this directory" becomes "read any file".
- Feed: SSRF, otherwise "subscribe to this URL" becomes "make the service reach the intranet or a
  cloud metadata endpoint".

# Guide-level explanation

Configuration declares signal sources. Each source has a stable `source_id`, a kind
(`directory` or `feed`) and kind-specific parameters. All sources are validated at startup; one
invalid source fails startup instead of running degraded.

`SignalWatcher` keeps one timer per source: it polls every 5 minutes by default, 10 seconds at
the minimum. One poll is "read the source's cursor → the adapter returns `Unchanged`, or a new
cursor plus entries → write the signals and advance the cursor in one write transaction". The
next timer only starts after a poll completes, so a slow request can never re-enter.

Seeing the same entry again (restart, a rewound cursor, two sources pointing at one file) does
not produce a second signal: the signal's unique key is source, entry identity and content digest.

On shutdown the cancellation token interrupts both the sleep and a poll in flight; an uncommitted
batch is discarded as a whole and the next start resumes from the last committed cursor, so no
half-applied state exists.

# Reference-level explanation

## 1. Signal model and port

The contract lives in `contracts/signals.rs` and uses only domain and primitive types (spec §4.6):

```rust
pub enum SignalSourceKind { Directory, Feed }

pub struct SignalSourceId(String);   // stable id from configuration, `[a-z0-9_-]{1,64}`
pub struct ExternalSignal {
    pub source_id: SignalSourceId,
    pub key: String,                 // stable entry identity within the source
    pub content_digest: [u8; 32],    // SHA-256 of the content bytes
    pub headline: String,            // human-readable summary, ≤ 512 bytes; no body
    pub observed_at_millis: i64,     // epoch millis of first observation
}

pub struct SourceCursor {
    pub value: String,               // opaque, source-defined cursor
    pub validators: ConditionalValidators, // feed: ETag / Last-Modified; empty for directories
}

pub enum SourcePoll {
    Unchanged,
    Changed { cursor: SourceCursor, entries: Vec<ExternalSignal> },
}

#[async_trait]
pub trait SignalSourcePort: Send + Sync {
    async fn poll(&self, cursor: Option<&SourceCursor>) -> Result<SourcePoll, SignalSourceError>;
}
```

`SignalSourceError` is a classified error: `InvalidConfig`, `ForbiddenTarget` (escape / SSRF),
`TooLarge`, `Timeout`, `Transport`, `Malformed`, `BudgetExhausted`, `Cancelled`. Control flow never
depends on string matching.

Phase 19 does not persist entry bodies. How content enters a context (whether it is summarised,
whether the original file is read again) is decided by the Phase 20 RFC; this phase only
guarantees that "which content changed" is identified without duplicates.

## 2. Directory source

- Configuration: `root` (absolute path). At startup `root` is canonicalised and must be a real
  directory; if `root` itself is a symlink the source is rejected (`symlink_metadata`), while
  ancestors are not restricted because temporary directories on some systems live below a symlink.
  The canonical path is the only comparison base at run time.
- The walk follows directory entries only and **never follows a symlink**: each entry is inspected
  with `symlink_metadata`; a symlink is counted as `skipped_symlink` and skipped. The entry is
  then canonicalised as "canonical root + relative path" and must still have the canonical root as
  prefix, otherwise it is counted as `skipped_escape`. Because the walk never dereferences a link
  and never joins `..`, there is no reachable path escape.
- Budget: at most 10,000 files, 1 MiB per file and 64 MiB in total per poll; all three limits are
  configurable. A file above the per-file limit is counted as `skipped_too_large` and yields no
  signal; when the total budget is exhausted the poll stops with `BudgetExhausted`, commits what
  was processed, and leaves the rest for the next poll.
- Cursor: `value` is the SHA-256 of the current file manifest (sorted relative paths); SQLite
  additionally stores `(rel_path, mtime_millis, len, digest)` per file. Every poll recomputes
  the digest of every file in the manifest instead of trusting mtime + length, so "same mtime,
  different content" is always detected.
- The entry key is the relative path (`/`-separated, UTF-8). The first poll has no cursor, so
  every current non-empty file yields one signal as the baseline. Deleting a file produces no
  fact; when a file is recreated under the same name, an identical digest is deduplicated and a
  different digest yields a new signal. Empty files yield no signal.
- `headline` is the file name, truncated to 512 bytes.

## 3. Feed source

### 3.1 Protocol and format

- Only `https` URLs with a host are accepted; userinfo, fragments and ports other than 443 are
  rejected unless the port is given explicitly in configuration. `http` is always rejected.
- The only supported format is **JSON Feed 1.1** (`application/feed+json`, or
  `application/json` carrying that media type). Atom / RSS would require an XML parser dependency
  and its XML-specific attack surface such as entity expansion; this phase adds no dependency and
  leaves them to a separate RFC.
- The response body is capped at 1 MiB. A `Content-Length` above the cap is rejected with
  `TooLarge` before reading; without `Content-Length` the body is streamed and aborted at the cap.

### 3.2 SSRF boundary

- The client is built with `redirect(Policy::none())`, `no_proxy()` and `https_only(true)`. DNS
  resolution goes through a validating resolver injected with `dns_resolver`: it resolves first
  and then checks **every** returned address; if any address is invalid the whole resolution
  fails (it never "picks a valid one to connect to"). Connections use only validated addresses,
  so there is no validate-then-resolve-again race.
- An IP-literal host (including an IPv4-mapped IPv6 literal) never reaches the resolver, so
  configuration loading and every redirect hop apply the same rejection check to the literal
  directly; host names and IP literals share one `is_forbidden_address` decision, and the
  table-driven tests cover both.
- Rejected set: unspecified, loopback, private (10/8, 172.16/12, 192.168/16), link-local
  (169.254/16, which covers cloud metadata addresses), CGNAT (100.64/10), multicast and reserved
  ranges; for IPv6 `::1`, `fc00::/7`, `fe80::/10`, multicast and IPv4-mapped addresses (decoded
  to IPv4 first).
- Redirects are never followed automatically. A 3xx is followed manually for at most 3 hops; each
  `Location` is resolved to an absolute URL and then goes through the full protocol, host and DNS
  validation again; any failing hop is `ForbiddenTarget`. Conditional request headers are sent
  only when the URL is identical to the one the validators were saved for, never across origins.

### 3.3 Conditional requests and timeouts

- Each source persists `ETag` and `Last-Modified`; requests carry `If-None-Match` /
  `If-Modified-Since`, and a `304` is `Unchanged`.
- On `200` the new validators are saved. A source without validators falls back to comparing the
  response body digest; an unchanged digest is `Unchanged`.
- Each request (redirect hops and body reading included) has a total timeout of 8 seconds;
  `RequestBuilder::timeout` and the connect timeout are both 8 seconds. A timeout is `Timeout`,
  it is not retried, and the next poll tries again.

### 3.4 Entries

- The entry key is `id` first (JSON Feed requires `id` to be globally unique and stable), then
  `url`, then the SHA-256 of `content_html`/`content_text`; an entry with none of the three is
  counted as `skipped_no_identity`.
- `content_digest` is the SHA-256 of the canonically serialised entry object; editing the content
  of one `id` yields a new digest and therefore a new signal.
- `headline` is `title`, truncated to 512 bytes. Bodies never enter the signal and never enter logs.

## 4. Polling, re-entrancy and cancellation

`runtime/signal_watcher.rs`; the `WatcherTiming` configuration follows the constructor style of
`PublisherTiming`: the default `poll_interval` is 300 s; anything below 10 seconds, or zero,
returns `InvalidTiming` at construction and fails startup.

```text
loop {
    select! { _ = token.cancelled() => break, _ = sleep(interval) => {} }
    select! {
        _ = token.cancelled() => break,          // discard the uncommitted batch
        outcome = source.poll(cursor) => persist(outcome),
    }
}
```

One task per source. The timer starts only after a poll completes, so one source never re-enters.
On cancellation an in-flight HTTP request is dropped with its future. Directory reads and hashing
are synchronous file IO; they run per file inside `spawn_blocking` and never block a runtime
worker thread. Cancellation waits for the one file being read (≤ 1 MiB) to finish, so the exit
bound is one bounded read. After cancellation no timer wakes any task again.

## 5. Persistence, cursor and deduplication

Migration `0010_signal_ingestion.sql`:

```sql
CREATE TABLE external_signals (
  source_id    TEXT NOT NULL,
  key          TEXT NOT NULL,
  content_digest BLOB NOT NULL,
  headline     TEXT NOT NULL,
  observed_at_millis INTEGER NOT NULL,
  token_class  TEXT NOT NULL DEFAULT 'zero' CHECK (token_class = 'zero'),
  PRIMARY KEY (source_id, key, content_digest)
) WITHOUT ROWID;

CREATE TABLE signal_source_state (
  source_id   TEXT PRIMARY KEY,
  cursor_value TEXT NOT NULL,
  etag         TEXT,
  last_modified TEXT,
  body_digest  BLOB,
  last_polled_at_millis INTEGER NOT NULL
);

CREATE TABLE signal_source_files (
  source_id TEXT NOT NULL, rel_path TEXT NOT NULL,
  mtime_millis INTEGER NOT NULL, len INTEGER NOT NULL, digest BLOB NOT NULL,
  PRIMARY KEY (source_id, rel_path)
) WITHOUT ROWID;
```

The port `SignalRepository::commit_poll(source_id, signals, cursor_state)` inserts the signals
(`ON CONFLICT DO NOTHING`) and replaces the source and file state inside one `BEGIN IMMEDIATE`
transaction, returning the number of newly inserted rows. Signals and cursor commit together:
after a restart either both are in effect or neither, so an acknowledged signal is never generated
twice and a written signal is never lost. All queries are run-time queries, `.sqlx/` stays empty,
as it has since Phase 4.

In Phase 19 `token_class` only allows `zero`; if Phase 20 introduces signal kinds that spend
tokens it must relax the constraint through a migration and may not write other values silently.

## 6. Dependencies

No new crate. The only change is that `nature-core` enables the `net` feature of `tokio`: the
validating resolver needs `tokio::net::lookup_host`, and that feature is currently dev-only.
`reqwest` already enables `net` through hyper, so `Cargo.lock` is unchanged and the
`nature-archcheck` dependency allowlist is unaffected; the implementation PR must still note the
feature change in the Phase 19 row of spec §15.2.

Verified against the local `reqwest 0.12.28` sources: `redirect::Policy::none()`,
`ClientBuilder::{dns_resolver, no_proxy, https_only, connect_timeout}`, `RequestBuilder::timeout`,
`Response::{content_length, bytes_stream}` and `reqwest::dns::{Resolve, Name, Addrs, Resolving}`
are public API (checked on 2026-12-18).

## 7. Production wiring and observability

- When at least one source is configured, `build_persistent` constructs the `SignalWatcher` and
  attaches it through `ServiceLifecycle::with_task`; with zero sources no task is started.
- Logs contain only `source_id`, duration, per-class counters (`inserted` / `unchanged` /
  `skipped_*`) and the error class; never file content, feed bodies, the query part of a URL,
  credentials or sensitive paths.
- Routes, Tasks, Operations and the Outbox do not change because of a signal in Phase 19; a signal
  is only a new row in a table.

## 8. Test mapping (spec §17.19)

Planned test file `tests/phase19_signal_ingestion.rs`, using an injectable `WatcherTiming` and a
controllable clock, never waiting on production intervals:

| Spec case | Planned test |
| --- | --- |
| Poll defaults, 10-second minimum | `defaults_are_five_minutes`; `nine_seconds_is_rejected` |
| Slow request does not re-enter | `slow_source_is_not_polled_concurrently` (counter inside the source, max concurrency asserted as 1) |
| Cancellation | `cancel_during_poll_discards_the_batch`; `cancel_while_idle_exits_promptly` |
| Restart recovery | `restart_resumes_from_committed_cursor` (rebuild the watcher, assert no duplicate rows) |
| Directory escape | `escape_via_parent_segment_is_skipped`; `root_through_symlink_is_rejected` |
| Symlinks | `symlinked_entry_is_skipped` |
| Oversized file | `oversized_file_is_skipped_without_signal` |
| Delete / recreate | `recreated_same_content_is_deduplicated`; `recreated_new_content_is_new_signal` |
| Same mtime, different content | `same_mtime_different_content_is_detected` |
| Feed 304 | `not_modified_is_unchanged` |
| ETag update | `changed_etag_yields_entries` |
| Timeout | `slow_feed_times_out_without_retry` |
| Oversized response | `oversized_body_is_rejected` (including the streaming case without `Content-Length`) |
| Redirects | `redirect_is_revalidated_per_hop`; `redirect_to_private_host_is_rejected` |
| Intranet / metadata addresses, illegal protocol | table-driven cases for loopback, private, link-local, `169.254.169.254`, IPv4-mapped, `http`, `file` |
| Duplicate input | `duplicate_input_yields_one_row`; `two_sources_same_file_yield_two_rows` |
| 0-Token | `watcher_never_touches_engine_or_tools` |

The 0-Token proof has two parts:

1. Behaviour: the composition root injects probe Engine / Router / Tool Registry implementations
   that record and panic on any call; after several polls the probes show zero calls, the row
   counts of `sessions`, `operations` and `outbox` are unchanged, and every
   `external_signals.token_class` is `zero`.
2. Structure: the `use` lists of `runtime/signal_watcher.rs` and both adapters contain no engine,
   model provider or tool registry; review is based on that list.

# Drawbacks

- Every poll re-hashes every file in the directory: at the 10,000 × 1 MiB limits that is about
  64 MiB of reads in the worst case (bounded by the total budget). The price buys determinism that
  does not depend on mtime.
- JSON Feed only: most existing feeds are RSS / Atom, so the first version can subscribe to a
  limited set.
- Enabling the `net` feature of `tokio` adds a block of network primitives to the product crate,
  even though only the validating resolver uses them.
- Content that returns to a previously seen digest (A → B → A) yields no new signal: the unique
  key treats "back to old content" as an already acknowledged signal. Phase 19 accepts this in
  exchange for strict deduplication.

# Rationale and alternatives

- **inotify / ReadDirectoryChangesW instead of polling**: rejected. The two platforms differ, and
  after lost events a full reconciliation is still needed; polling is simpler and easier to prove
  deterministic.
- **Detecting change by mtime + length**: rejected. The spec explicitly requires detecting "same
  mtime, different content".
- **Validating IPs after resolution and letting the client resolve again**: rejected. That leaves a
  race between validation and use; validation must happen inside the resolver.
- **Allowing up to N automatic redirects**: rejected. Redirects are the most common SSRF bypass,
  and per-hop validation is cheap.
- **Adding an XML parser dependency for Atom / RSS**: deferred. The benefit is clear, but it is a
  new dependency and a new class of attack surface, to be reviewed in its own RFC.
- **Storing entry bodies**: deferred. The Phase 19 consumer only needs "what changed"; digesting
  bodies and their DLP rules belong to Phase 20.

# Prior art

The polling loop, injectable timing and bounded exit of a background task follow the Phase 18
Outbox Publisher; SQLite write transactions follow the Phase 4 `BEGIN IMMEDIATE` rule; the
migration number continues after Phase 18.

# Unresolved questions

- Atom / RSS support: whether to add an XML parser dependency, and the matching entity-expansion
  defences.
- Conditional validators are stored per source; if one feed is configured under two `source_id`s,
  both request it independently. Sharing a cache for one upstream is outside this RFC.

# Future possibilities

Phase 20 defines salience, quiet hours and the Inbox on top of this contract; later RFCs may add
Atom / RSS, platform file-system events as an "wake early" hint for polling, and a read-only query
over signals.
