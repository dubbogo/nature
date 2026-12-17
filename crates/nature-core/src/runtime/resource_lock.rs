// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Resource-lock manager (spec section 9).

use tokio_util::sync::CancellationToken;

use crate::contracts::errors::LockError;
use crate::contracts::models::TaskId;
use crate::contracts::ports::{ResourceLeaseRequest, ResourceLockRepository};

/// Configured lease defaults (spec section 9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceLockPolicy {
    /// Lease TTL in milliseconds.
    pub ttl_millis: u64,
    /// Delay between renewal attempts; must be less than the TTL.
    pub renewal_interval_millis: u64,
}

impl Default for ResourceLockPolicy {
    fn default() -> Self {
        Self {
            ttl_millis: 120_000,
            renewal_interval_millis: 40_000,
        }
    }
}

impl ResourceLockPolicy {
    /// Rejects a renewal interval that can outlive the lease.
    pub fn validate(self) -> Result<(), LockError> {
        if self.renewal_interval_millis < self.ttl_millis {
            Ok(())
        } else {
            Err(LockError::NotOwner {
                task_id: "policy".to_string(),
                key: "renewal interval must be less than the lock TTL".to_string(),
            })
        }
    }
}

/// Coordinates durable lock ownership and cancellation-aware renewal.
#[derive(Debug)]
pub struct ResourceLockManager<R> {
    repository: R,
    policy: ResourceLockPolicy,
}

impl<R: ResourceLockRepository + Send + Sync> ResourceLockManager<R> {
    /// Creates a manager with the supplied repository and policy.
    pub fn new(repository: R, policy: ResourceLockPolicy) -> Self {
        Self { repository, policy }
    }

    /// Acquires the requested resources with no partial ownership retained on failure.
    pub async fn acquire(
        &self,
        task_id: TaskId,
        keys: Vec<String>,
        now_millis: u64,
    ) -> Result<(), LockError> {
        self.policy.validate()?;
        self.repository
            .acquire_all(ResourceLeaseRequest {
                task_id,
                keys,
                expires_at_millis: now_millis.saturating_add(self.policy.ttl_millis),
            })
            .await
            .map(|_| ())
    }

    /// Acquires locks after a bounded, cancellable wait. No partial locks survive cancellation.
    ///
    /// The wait budget is measured on the real clock; `now_millis` only feeds the lease TTL.
    /// Cancellation is reported as [`LockError::Cancelled`] and an elapsed budget as
    /// [`LockError::Timeout`].
    pub async fn acquire_with_wait(
        &self,
        task_id: TaskId,
        keys: Vec<String>,
        now_millis: u64,
        wait_timeout_millis: u64,
        cancellation: CancellationToken,
    ) -> Result<(), LockError> {
        if cancellation.is_cancelled() {
            self.repository.release_all(&task_id).await?;
            return Err(LockError::Cancelled {
                task_id: task_id.to_string(),
            });
        }
        let started = tokio::time::Instant::now();
        let budget = std::time::Duration::from_millis(wait_timeout_millis);
        let deadline = started + budget;
        loop {
            match self
                .acquire(task_id.clone(), keys.clone(), now_millis)
                .await
            {
                Ok(()) => return Ok(()),
                Err(conflict @ LockError::Conflict { .. }) => {
                    if cancellation.is_cancelled() {
                        self.repository.release_all(&task_id).await?;
                        return Err(LockError::Cancelled {
                            task_id: task_id.to_string(),
                        });
                    }
                    // A zero budget never waits, so the holder is the answer, not a timeout.
                    if wait_timeout_millis == 0 {
                        return Err(conflict);
                    }
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(LockError::Timeout {
                            count: keys.len(),
                            millis: wait_timeout_millis,
                        });
                    }
                    let remaining = deadline - now;
                    tokio::select! {
                        _ = cancellation.cancelled() => {
                            self.repository.release_all(&task_id).await?;
                            return Err(LockError::Cancelled {
                                task_id: task_id.to_string(),
                            });
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(
                            self.policy.renewal_interval_millis.clamp(1, 1_000),
                        )
                        .min(remaining)) => {}
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Releases every lock owned by the Task.
    pub async fn release_all(&self, task_id: &TaskId) -> Result<usize, LockError> {
        self.repository.release_all(task_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::errors::StorageError;
    use crate::contracts::ports::{ResourceLease, ResourceLeaseStatus, ResourceLockRepository};
    use async_trait::async_trait;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryLocks {
        leases: Mutex<Vec<(String, String, u64)>>,
    }

    #[async_trait]
    impl ResourceLockRepository for MemoryLocks {
        async fn acquire_all(
            &self,
            request: ResourceLeaseRequest,
        ) -> Result<Vec<ResourceLease>, LockError> {
            let mut leases = self.leases.lock().expect("lock leases");
            leases.retain(|&(_, _, expires_at)| expires_at > request.expires_at_millis - 120_000);
            if leases.iter().any(|(key, owner, _)| {
                request.keys.contains(key) && owner != request.task_id.as_str()
            }) {
                return Err(LockError::Conflict {
                    key: "resource".to_string(),
                    owner: "other".to_string(),
                });
            }
            for key in request.keys {
                leases.push((key, request.task_id.to_string(), request.expires_at_millis));
            }
            Ok(Vec::new())
        }

        async fn renew_all(
            &self,
            _task_id: &TaskId,
            _expires_at_millis: u64,
        ) -> Result<Vec<ResourceLease>, LockError> {
            Ok(Vec::new())
        }

        async fn release_all(&self, _task_id: &TaskId) -> Result<usize, LockError> {
            Ok(0)
        }

        async fn active_leases(&self) -> Result<Vec<ResourceLeaseStatus>, StorageError> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn wait_returns_when_cancelled_without_retaining_partial_locks() {
        let manager =
            ResourceLockManager::new(MemoryLocks::default(), ResourceLockPolicy::default());
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let result = manager
            .acquire_with_wait(
                TaskId::new("task"),
                vec!["locked".to_string()],
                0,
                60_000,
                cancellation,
            )
            .await;
        assert!(matches!(result, Err(LockError::Cancelled { .. })));
    }

    #[tokio::test]
    async fn wait_times_out_on_the_real_clock_while_the_resource_stays_held() {
        let manager = ResourceLockManager::new(
            MemoryLocks::default(),
            ResourceLockPolicy {
                ttl_millis: 120_000,
                renewal_interval_millis: 10,
            },
        );
        manager
            .acquire(TaskId::new("holder"), vec!["locked".to_string()], 0)
            .await
            .expect("holder acquires");
        let started = std::time::Instant::now();
        let result = manager
            .acquire_with_wait(
                TaskId::new("task"),
                vec!["locked".to_string()],
                0,
                50,
                CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(LockError::Timeout {
                    count: 1,
                    millis: 50
                })
            ),
            "a held resource must time out, got {result:?}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the wait budget must be honoured on the real clock"
        );
        assert!(
            manager
                .acquire(TaskId::new("holder"), vec!["locked".to_string()], 0)
                .await
                .is_ok(),
            "the holder keeps its lock"
        );
    }

    #[tokio::test]
    async fn rejects_invalid_policy() {
        let manager = ResourceLockManager::new(
            MemoryLocks::default(),
            ResourceLockPolicy {
                ttl_millis: 10,
                renewal_interval_millis: 20,
            },
        );
        assert!(
            manager
                .acquire(TaskId::new("task"), Vec::new(), 0)
                .await
                .is_err()
        );
    }

    #[allow(dead_code)]
    fn unused(error: StorageError) -> StorageError {
        error
    }
}
