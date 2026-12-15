// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Chat Session pool with one active prompt per Session.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::contracts::errors::AgentError;
use crate::contracts::events::AgentEvent;
use crate::contracts::models::{EffortTier, Lane, SessionId};
use crate::contracts::ports::{AgentEnginePort, AgentSession, SessionOptions};

/// A running Chat prompt and its observable output.
pub struct ChatPrompt {
    /// Events streamed by the Engine.
    pub events: mpsc::Receiver<AgentEvent>,
    result: oneshot::Receiver<Result<String, AgentError>>,
    cancellation: CancellationToken,
}

impl ChatPrompt {
    /// Waits for the final prompt result.
    pub async fn result(self) -> Result<String, AgentError> {
        self.result
            .await
            .map_err(|_| AgentError::EngineUnavailable {
                reason: "chat prompt task stopped without a result".to_string(),
            })?
    }

    /// Requests cancellation of the prompt.
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    /// Waits for completion or caller cancellation.
    pub async fn wait(&mut self) -> Result<String, AgentError> {
        tokio::select! {
            result = &mut self.result => {
                result.map_err(|_| AgentError::EngineUnavailable {
                    reason: "chat prompt task stopped without a result".to_string(),
                })?
            }
            _ = self.cancellation.cancelled() => Err(AgentError::Cancelled),
        }
    }
}

struct SessionEntry {
    session: Arc<dyn AgentSession>,
    active: bool,
}

/// Creates and reuses Chat Sessions while preserving their identities.
#[derive(Clone)]
pub struct ChatSessionPool {
    engine: Arc<dyn AgentEnginePort>,
    workdir: String,
    effort: EffortTier,
    model: Option<String>,
    sessions: Arc<Mutex<HashMap<SessionId, SessionEntry>>>,
}

impl ChatSessionPool {
    /// Creates a pool backed by one Engine.
    pub fn new(engine: Arc<dyn AgentEnginePort>, workdir: String) -> Self {
        Self {
            engine,
            workdir,
            effort: EffortTier::Low,
            model: None,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Sets the initial effort and optional model for new Sessions.
    pub fn with_defaults(mut self, effort: EffortTier, model: Option<String>) -> Self {
        self.effort = effort;
        self.model = model;
        self
    }

    /// Starts one prompt, refusing a second active prompt on the same Session.
    ///
    /// Cancellation is returned by [`ChatPrompt::wait`] while the Engine owns the prompt.
    /// The Session remains marked active until the Engine returns, which preserves the
    /// one-turn invariant instead of allowing interleaved transcript writes.
    pub async fn prompt(
        &self,
        session_id: SessionId,
        input: String,
    ) -> Result<ChatPrompt, AgentError> {
        let session = self.get_or_create(session_id.clone()).await?;

        {
            let mut sessions = self.sessions.lock().await;
            let entry = sessions
                .get_mut(&session_id)
                .ok_or_else(|| AgentError::SessionClosed {
                    session_id: session_id.as_str().to_string(),
                })?;
            if entry.active {
                return Err(AgentError::SessionBusy {
                    session_id: session_id.as_str().to_string(),
                });
            }
            entry.active = true;
        }

        let (event_tx, event_rx) = mpsc::channel(64);
        let (result_tx, result_rx) = oneshot::channel();
        let cancellation = CancellationToken::new();
        let pool = self.clone();
        let prompt_session_id = session_id.clone();
        tokio::spawn(async move {
            let outcome = session.prompt(input, event_tx).await;
            let mut sessions = pool.sessions.lock().await;
            if let Some(entry) = sessions.get_mut(&prompt_session_id) {
                entry.active = false;
            }
            let _ = result_tx.send(outcome);
        });

        Ok(ChatPrompt {
            events: event_rx,
            result: result_rx,
            cancellation,
        })
    }

    async fn get_or_create(
        &self,
        session_id: SessionId,
    ) -> Result<Arc<dyn AgentSession>, AgentError> {
        let mut sessions = self.sessions.lock().await;
        if let Some(entry) = sessions.get(&session_id) {
            return Ok(Arc::clone(&entry.session));
        }

        let session = self
            .engine
            .create_session(SessionOptions {
                lane: Lane::Chat,
                workdir: self.workdir.clone(),
                effort: self.effort,
                model: self.model.clone(),
            })
            .await?;
        let session = Arc::from(session);
        sessions.insert(
            session_id,
            SessionEntry {
                session: Arc::clone(&session),
                active: false,
            },
        );
        Ok(session)
    }
}
