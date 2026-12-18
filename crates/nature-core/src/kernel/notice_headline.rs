// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Notice headline sanitisation for Phase 20 (RFC 0246 section 6).
//!
//! A notice headline is the only signal text that leaves the ledger through the Inbox, so it
//! passes the Phase 19 [`sanitise_headline`] first and then the notice-specific rules:
//!
//! 1. path tokens (Unix absolute, home-relative, Windows drive letters and UNC shares) are
//!    replaced by `[path]`;
//! 2. credential patterns (`token=`-style assignments, `Bearer` tokens, `AKIA` access key ids
//!    and PEM `-----BEGIN` blocks) are replaced by `[credential]`;
//! 3. anything still longer than [`MAX_NOTICE_HEADLINE_BYTES`] is replaced by `[redacted]`.
//!
//! The function is pure and idempotent: neither marker contains a path or credential shape.

use super::signal_headline::{MAX_HEADLINE_BYTES, sanitise_headline};

/// Maximum notice headline length in bytes before the whole line is redacted.
pub const MAX_NOTICE_HEADLINE_BYTES: usize = MAX_HEADLINE_BYTES;

/// Marker that replaces a path token.
pub const PATH_MARKER: &str = "[path]";
/// Marker that replaces a credential.
pub const CREDENTIAL_MARKER: &str = "[credential]";
/// Marker that replaces an oversized headline.
pub const REDACTED_MARKER: &str = "[redacted]";

const CREDENTIAL_KEYS: [&str; 6] = [
    "token=",
    "password=",
    "passwd=",
    "secret=",
    "api_key=",
    "apikey=",
];

/// Returns the Inbox-safe form of a signal headline.
pub fn sanitise_notice_headline(raw: &str) -> String {
    let base = sanitise_headline(raw);
    let stripped = strip_credentials(&strip_paths(&base));
    if stripped.len() > MAX_NOTICE_HEADLINE_BYTES {
        return REDACTED_MARKER.to_string();
    }
    stripped
}

/// Token boundaries: a token is a maximal run of characters that are not ASCII whitespace or
/// one of the structural separators that commonly terminate a value (`&`, `,`, `;`, `"`).
fn is_separator(character: char) -> bool {
    character.is_ascii_whitespace() || matches!(character, '&' | ',' | ';' | '"' | '?')
}

/// Splits `text` into alternating separator and token spans, preserving every byte.
fn token_spans(text: &str) -> Vec<(usize, usize, bool)> {
    let mut spans = Vec::new();
    let mut start = 0;
    let mut in_token = text
        .chars()
        .next()
        .is_some_and(|character| !is_separator(character));
    for (index, character) in text.char_indices() {
        let token = !is_separator(character);
        if token != in_token {
            spans.push((start, index, in_token));
            start = index;
            in_token = token;
        }
    }
    if start < text.len() {
        spans.push((start, text.len(), in_token));
    }
    spans
}

/// Replaces whitespace-separated path tokens with [`PATH_MARKER`].
fn strip_paths(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut last = 0;
    for &(start, end, is_token) in token_spans(text).iter() {
        if is_token && is_path_token(&text[start..end]) {
            output.push_str(&text[last..start]);
            output.push_str(PATH_MARKER);
            last = end;
        }
    }
    output.push_str(&text[last..]);
    output
}

fn is_path_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if token.starts_with('/') && token.len() > 1 && token[1..].contains('/') {
        return true;
    }
    if token.starts_with("~/") {
        return true;
    }
    if let Some(rest) = token.strip_prefix(r"\\") {
        // UNC: `\\server\share\...`
        return rest.contains('\\') && !rest.starts_with('\\');
    }
    if bytes.len() >= 4 {
        let drive = bytes[0].is_ascii_alphabetic();
        let separator = bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/');
        if drive && separator {
            return true;
        }
    }
    false
}

/// Replaces credential shapes with [`CREDENTIAL_MARKER`].
fn strip_credentials(text: &str) -> String {
    let lowered = text.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();

    // `key=value` assignments: the key may be glued to a longer word (`access_token=`), so the
    // range starts at the beginning of the token that contains the key.
    for key in CREDENTIAL_KEYS {
        let mut search_from = 0;
        while let Some(position) = lowered[search_from..].find(key) {
            let equal = search_from + position + key.len() - 1;
            let start = text[..equal]
                .rfind(|character: char| is_separator(character))
                .map_or(0, |index| index + 1);
            let end = text[equal + 1..]
                .find(|character: char| is_separator(character))
                .map_or(text.len(), |offset| equal + 1 + offset);
            ranges.push((start, end.max(start)));
            search_from = equal + 1;
        }
    }

    // `Bearer <token>` (case-insensitive scheme).
    let bearer = "bearer ";
    let mut search_from = 0;
    while let Some(position) = lowered[search_from..].find(bearer) {
        let start = search_from + position;
        let value_start = start + bearer.len();
        let end = text[value_start..]
            .find(|character: char| is_separator(character))
            .map_or(text.len(), |offset| value_start + offset);
        ranges.push((start, end));
        search_from = end.max(value_start);
    }

    // AWS access key ids: `AKIA` followed by 16 upper-case alphanumerics.
    let mut search_from = 0;
    while let Some(position) = text[search_from..].find("AKIA") {
        let start = search_from + position;
        let candidate = &text[start..text.len().min(start + 20)];
        let body_is_key = candidate[4..]
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        if candidate.len() == 20 && body_is_key {
            ranges.push((start, start + 20));
        }
        search_from = start + 4;
    }

    // PEM blocks: from `-----BEGIN` to the closing `-----` of the header line, or to the end of
    // the headline when the block is truncated.
    let mut search_from = 0;
    while let Some(position) = text[search_from..].find("-----BEGIN") {
        let start = search_from + position;
        let end = text[start + 10..]
            .find("-----")
            .map_or(text.len(), |offset| start + 10 + offset + 5);
        ranges.push((start, end));
        search_from = end;
    }

    ranges.sort_unstable();
    let mut output = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in ranges {
        if start > last {
            output.push_str(&text[last..start]);
        }
        if end > last {
            output.push_str(CREDENTIAL_MARKER);
            last = end;
        }
    }
    output.push_str(&text[last..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_unix_home_drive_and_unc_paths() {
        assert_eq!(
            strip_paths("read /etc/passwd and ~/.ssh/id_rsa then C:\\Users\\bob\\k.txt"),
            "read [path] and [path] then [path]"
        );
        assert_eq!(
            strip_paths(r"copied \\fileserver\share\report.doc"),
            "copied [path]"
        );
    }

    #[test]
    fn keeps_words_that_only_resemble_paths() {
        assert_eq!(
            strip_paths("and/or 3/4 a:b c:/ / alone"),
            "and/or 3/4 a:b c:/ / alone"
        );
    }

    #[test]
    fn strips_credentials() {
        assert_eq!(
            strip_credentials("token=abc123 Bearer xyz.pqr AKIAIOSFODNN7EXAMPLE"),
            "[credential] [credential] [credential]"
        );
        assert_eq!(
            strip_credentials("https://h/cb?access_token=abc123&x=1 password: hunter2"),
            "https://h/cb?[credential]&x=1 password: hunter2"
        );
        assert_eq!(
            strip_credentials("-----BEGIN PRIVATE KEY-----\nMIIEow"),
            "[credential]\nMIIEow"
        );
    }

    #[test]
    fn notice_sanitisation_is_idempotent_and_redacts_oversize_results() {
        let input = "token=abc123 /etc/passwd\u{1b}[31m";
        let once = sanitise_notice_headline(input);
        assert_eq!(once, "[credential] [path]");
        assert_eq!(sanitise_notice_headline(&once), once);

        // Each short path token grows into a longer marker, so the Phase 19 truncation alone
        // cannot keep the result under the limit.
        let expanded = vec!["/a/b"; 200].join(" ");
        assert_eq!(sanitise_notice_headline(&expanded), REDACTED_MARKER);
    }
}
