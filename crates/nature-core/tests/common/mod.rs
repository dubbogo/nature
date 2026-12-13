// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! A scripted HTTP endpoint for the model-provider tests.
//!
//! Real provider calls are not acceptable in automated checks: they need a key, they cost money and
//! they answer differently every time. This endpoint speaks just enough HTTP/1.1 to satisfy
//! `reqwest` and replays a scripted sequence of SSE responses, while recording what the engine
//! actually sent so tests can assert on the request body.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One scripted reply.
#[derive(Debug, Clone)]
pub enum Reply {
    /// An SSE stream, one `data:` frame per element, terminated by `[DONE]`.
    Sse(Vec<String>),
    /// An error status with a JSON body.
    Status(u16, String),
    /// Accept the connection and never answer, so the client can only time out.
    Hang,
}

/// Scripted provider endpoint.
pub struct FakeProvider {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl FakeProvider {
    /// Starts the endpoint with `replies` served in order.
    pub async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let addr = listener.local_addr().expect("read the bound address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(replies)));
        let recorded = requests.clone();

        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let script = script.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    serve(stream, script, recorded).await;
                });
            }
        });

        Self { addr, requests }
    }

    /// Base URL to hand to the engine.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Request bodies received so far, in order.
    pub fn requests(&self) -> Vec<Value> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

async fn serve(
    mut stream: TcpStream,
    script: Arc<Mutex<VecDeque<Reply>>>,
    recorded: Arc<Mutex<Vec<Value>>>,
) {
    let Some(body) = read_request(&mut stream).await else {
        return;
    };
    if let Ok(value) = serde_json::from_str::<Value>(&body)
        && let Ok(mut recorded) = recorded.lock()
    {
        recorded.push(value);
    }

    let reply = script
        .lock()
        .ok()
        .and_then(|mut script| script.pop_front())
        .unwrap_or(Reply::Status(500, "{}".to_string()));

    match reply {
        Reply::Sse(frames) => {
            let payload = render_sse(&frames);
            write_response(&mut stream, 200, "text/event-stream", &payload).await;
        }
        Reply::Status(status, body) => {
            write_response(&mut stream, status, "application/json", &body).await;
        }
        Reply::Hang => {
            // Keep the connection open without writing: the only way out is the client's timeout.
            let _ = tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    }
}

fn render_sse(frames: &[String]) -> String {
    let mut payload = String::new();
    for frame in frames {
        payload.push_str("data: ");
        payload.push_str(frame);
        payload.push_str("\n\n");
    }
    payload.push_str("data: [DONE]\n\n");
    payload
}

/// Reads one request and returns its body.
async fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);

        let Some(header_end) = find(&buffer, b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);

        let body_start = header_end + 4;
        while buffer.len() < body_start + length {
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        return Some(String::from_utf8_lossy(&buffer[body_start..]).to_string());
    }
}

async fn write_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
