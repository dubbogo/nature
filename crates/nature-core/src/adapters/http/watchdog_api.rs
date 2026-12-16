// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Axum SSE boundary for runtime Task watchdog events.

use std::convert::Infallible;

use axum::response::sse::{Event, Sse};
use futures_util::stream::Stream;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

/// A sanitized event sent to SSE clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskWatchdogEvent {
    task_id: String,
    event_type: &'static str,
}

impl TaskWatchdogEvent {
    /// Creates a timeout event for one Task.
    pub fn timeout(task_id: impl Into<String>) -> Self {
        Self {
            task_id: task_id.into(),
            event_type: "task_timeout",
        }
    }

    /// Stable SSE event type.
    pub fn event_type(&self) -> &'static str {
        self.event_type
    }

    /// Task identity.
    pub fn task_id(&self) -> &str {
        &self.task_id
    }
}

/// A channel from which the HTTP boundary streams watchdog events.
#[derive(Clone)]
pub struct TaskWatchdogEventTx {
    sender: mpsc::Sender<TaskWatchdogEvent>,
}

impl TaskWatchdogEventTx {
    /// Creates one event channel and its SSE stream.
    pub fn channel() -> (Self, TaskWatchdogEventStream) {
        let (sender, receiver) = mpsc::channel(16);
        (
            Self { sender },
            TaskWatchdogEventStream {
                stream: ReceiverStream::new(receiver),
            },
        )
    }

    /// Sends one event in order.
    pub async fn send(&self, event: TaskWatchdogEvent) -> bool {
        self.sender.send(event).await.is_ok()
    }
}

/// Ordered stream of watchdog events.
pub struct TaskWatchdogEventStream {
    stream: ReceiverStream<TaskWatchdogEvent>,
}

impl TaskWatchdogEventStream {
    /// Builds the Axum SSE response. Dropping the response cancels the source receiver.
    pub fn into_response(
        self,
    ) -> Sse<impl Stream<Item = Result<Event, Infallible>> + Send + 'static> {
        Sse::new(futures_util::StreamExt::map(self.stream, |event| {
            Ok(Event::default()
                .event(event.event_type())
                .data(event.task_id()))
        }))
    }

    /// Returns the ordered receiving channel, for protocol adapter tests.
    pub fn into_inner_for_test(self) -> tokio::sync::mpsc::Receiver<TaskWatchdogEvent> {
        self.stream.into_inner()
    }
}

/// Runs a task until cancellation and returns its clean-stop result.
pub async fn run_until_cancelled<F>(future: F, cancellation: CancellationToken) -> bool
where
    F: std::future::Future<Output = ()>,
{
    tokio::select! {
        _ = cancellation.cancelled() => true,
        _ = future => false,
    }
}
