// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Task Lane queues and conflict-aware scheduling.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Mutex, Notify, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::contracts::errors::AgentError;
use crate::contracts::models::TaskId;

/// Scheduling class of a Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskClass {
    /// Fast, short-running Tasks.
    Fast,
    /// Workspace-mutating Tasks.
    Workspace,
    /// Long-running, resource-heavy Tasks.
    Heavy,
}

impl TaskClass {
    /// Default concurrent execution limit for this class.
    pub const fn default_limit(self) -> usize {
        match self {
            Self::Fast => 4,
            Self::Workspace => 2,
            Self::Heavy => 1,
        }
    }
}

/// One background Task submitted to the Task Lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSpec {
    /// Task identity.
    pub task_id: TaskId,
    /// Queue class.
    pub class: TaskClass,
    /// Resources that must not be used concurrently by two running Tasks.
    pub resource_keys: BTreeSet<String>,
    /// Input passed to the runner.
    pub input: String,
}

/// Executes one Task body.
#[async_trait]
pub trait TaskRunner: Send + Sync {
    /// Runs a Task while respecting cancellation.
    async fn run(
        &self,
        spec: TaskSpec,
        cancellation: CancellationToken,
    ) -> Result<String, AgentError>;
}

#[derive(Debug)]
struct QueuedTask {
    spec: TaskSpec,
    cancellation: CancellationToken,
    result: oneshot::Sender<Result<String, AgentError>>,
}

#[derive(Debug, Default)]
struct SchedulerState {
    queued: VecDeque<QueuedTask>,
    active: HashMap<TaskClass, usize>,
    resources: HashMap<String, TaskId>,
    task_ids: HashSet<TaskId>,
}

#[derive(Debug)]
enum SchedulerCommand {
    Submit { task: QueuedTask },
    Stop,
}

struct TaskLaneInner {
    commands: mpsc::UnboundedSender<SchedulerCommand>,
    notify: Arc<Notify>,
    state: Arc<Mutex<SchedulerState>>,
    running: Arc<std::sync::Mutex<HashMap<TaskId, RunningTask>>>,
    completion: Arc<Notify>,
}

impl Drop for TaskLaneInner {
    fn drop(&mut self) {
        // Only the final clone drops this shared sender, so exactly one Stop wakes the
        // background scheduler when the public handle graph is gone.
        let _ = self.commands.send(SchedulerCommand::Stop);
    }
}

/// Handle to one submitted Task.
pub struct TaskHandle {
    result: oneshot::Receiver<Result<String, AgentError>>,
    cancellation: CancellationToken,
    notify: Arc<Notify>,
}

impl TaskHandle {
    /// Waits for the Task result.
    pub async fn result(self) -> Result<String, AgentError> {
        self.result
            .await
            .map_err(|_| AgentError::EngineUnavailable {
                reason: "task scheduler stopped without a result".to_string(),
            })?
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.cancellation.cancel();
        self.notify.notify_one();
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }
}

/// FIFO, conflict-aware Task scheduler with per-class concurrency limits.
#[derive(Clone)]
pub struct TaskLane {
    inner: Arc<TaskLaneInner>,
}

struct RunningTask {
    cancellation: CancellationToken,
}

impl TaskLane {
    /// Creates a Task Lane with the default limits 4 / 2 / 1.
    pub fn new(runner: Arc<dyn TaskRunner>) -> Self {
        Self::with_limits(
            runner,
            TaskClass::Fast.default_limit(),
            TaskClass::Workspace.default_limit(),
            TaskClass::Heavy.default_limit(),
        )
        .expect("default task class limits are valid")
    }

    /// Creates a Task Lane with explicit limits; zero limits are rejected.
    pub fn with_limits(
        runner: Arc<dyn TaskRunner>,
        fast: usize,
        workspace: usize,
        heavy: usize,
    ) -> Result<Self, AgentError> {
        if fast == 0 || workspace == 0 || heavy == 0 {
            return Err(AgentError::EngineUnavailable {
                reason: "task class limits must be greater than zero".to_string(),
            });
        }

        let (commands, command_rx) = mpsc::unbounded_channel();
        let notify = Arc::new(Notify::new());
        let state = Arc::new(Mutex::new(SchedulerState::default()));
        let limits = HashMap::from([
            (TaskClass::Fast, fast),
            (TaskClass::Workspace, workspace),
            (TaskClass::Heavy, heavy),
        ]);
        let running_tasks = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let completion = Arc::new(Notify::new());
        tokio::spawn(run_scheduler(
            runner,
            limits,
            command_rx,
            Arc::clone(&notify),
            Arc::clone(&state),
            Arc::clone(&running_tasks),
            Arc::clone(&completion),
        ));
        Ok(Self {
            inner: Arc::new(TaskLaneInner {
                commands,
                notify,
                state,
                running: running_tasks,
                completion,
            }),
        })
    }

    /// Enqueues a Task and returns a handle for its result.
    pub fn submit(&self, spec: TaskSpec) -> Result<TaskHandle, AgentError> {
        let (result, result_rx) = oneshot::channel();
        let cancellation = CancellationToken::new();
        let task = QueuedTask {
            spec,
            cancellation: cancellation.clone(),
            result,
        };
        self.inner
            .commands
            .send(SchedulerCommand::Submit { task })
            .map_err(|_| AgentError::EngineUnavailable {
                reason: "task scheduler is stopped".to_string(),
            })?;
        self.inner.notify.notify_one();
        Ok(TaskHandle {
            result: result_rx,
            cancellation,
            notify: Arc::clone(&self.inner.notify),
        })
    }

    /// Waits until all submitted work has completed, then stops the scheduler loop.
    ///
    /// Running tasks are not aborted: cancellation must be propagated by the TaskRunner.
    /// This keeps process cleanup cooperative and avoids silently killing a side effect
    /// before it can report its result.
    pub async fn run_until_idle(&self, shutdown: CancellationToken) {
        loop {
            {
                let state = self.inner.state.lock().await;
                if shutdown.is_cancelled() {
                    for task in &state.queued {
                        task.cancellation.cancel();
                    }
                }
                let has_work = !state.queued.is_empty() || !state.resources.is_empty();
                drop(state);
                let running_count = self
                    .inner
                    .running
                    .lock()
                    .expect("running task state is valid")
                    .len();
                let has_work = has_work || running_count > 0;
                if !has_work {
                    let _ = self.inner.commands.send(SchedulerCommand::Stop);
                    return;
                }
            }
            tokio::select! {
                _ = self.inner.completion.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(1)) => {}
            }
            if shutdown.is_cancelled() {
                for task in self
                    .inner
                    .running
                    .lock()
                    .expect("running task state is valid")
                    .values()
                {
                    task.cancellation.cancel();
                }
                self.inner.notify.notify_one();
            }
        }
    }
}

async fn run_scheduler(
    runner: Arc<dyn TaskRunner>,
    limits: HashMap<TaskClass, usize>,
    mut command_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
    notify: Arc<Notify>,
    state: Arc<Mutex<SchedulerState>>,
    running_tasks: Arc<std::sync::Mutex<HashMap<TaskId, RunningTask>>>,
    completion: Arc<Notify>,
) {
    let mut running: JoinSet<()> = JoinSet::new();
    let running_tasks = running_tasks;
    let mut stopping = false;

    loop {
        while let Ok(command) = command_rx.try_recv() {
            if stopping {
                if let SchedulerCommand::Submit { task } = command {
                    let _ = task.result.send(Err(AgentError::Cancelled));
                }
            } else if handle_command(&state, command, &limits).await {
                stopping = true;
                launch_ready(
                    Arc::clone(&runner),
                    &state,
                    &notify,
                    &mut running,
                    &limits,
                    Arc::clone(&running_tasks),
                    Arc::clone(&completion),
                )
                .await;
            }
        }

        drain_cancelled(&state).await;

        if !stopping {
            launch_ready(
                Arc::clone(&runner),
                &state,
                &notify,
                &mut running,
                &limits,
                Arc::clone(&running_tasks),
                Arc::clone(&completion),
            )
            .await;
        }

        if let Some(_completed) = running.try_join_next() {
            notify.notify_one();
            continue;
        }

        {
            let scheduler = state.lock().await;
            if command_rx.is_empty() && scheduler.queued.is_empty() && running.is_empty() {
                return;
            }
        }

        tokio::select! {
            _ = async {
                while !running.is_empty() {
                    let _ = running.join_next().await;
                }
                let queued_len = state.lock().await.queued.len();
                if queued_len > 0 {
                    loop {
                        let mut scheduler = state.lock().await;
                        let Some(task) = scheduler.queued.pop_front() else {
                            break;
                        };
                        scheduler.task_ids.remove(&task.spec.task_id);
                        drop(scheduler);
                        let _ = task.result.send(Err(AgentError::Cancelled));
                    }
                }
            }, if stopping => {}
            command = command_rx.recv() => {
                match command {
                    Some(command) => {
                        if stopping {
                            if let SchedulerCommand::Submit { task } = command {
                                let _ = task.result.send(Err(AgentError::Cancelled));
                            }
                        } else if handle_command(&state, command, &limits).await {
                            stopping = true;
                            launch_ready(
                                Arc::clone(&runner),
                                &state,
                                &notify,
                                &mut running,
                                &limits,
                                Arc::clone(&running_tasks),
                                Arc::clone(&completion),
                            )
                            .await;
                        }
                    }
                    None => {
                        stopping = true;
                        notify.notify_one();
                    }
                }
            }
            _ = notify.notified() => {}
        }
    }
}

async fn drain_cancelled(state: &Arc<Mutex<SchedulerState>>) {
    let mut scheduler = state.lock().await;
    let mut indexes = Vec::new();
    for (index, task) in scheduler.queued.iter().enumerate() {
        if task.cancellation.is_cancelled() {
            indexes.push(index);
        }
    }
    for index in indexes.into_iter().rev() {
        if let Some(task) = scheduler.queued.remove(index) {
            let _ = task.result.send(Err(AgentError::Cancelled));
            scheduler.task_ids.remove(&task.spec.task_id);
        }
    }
}

async fn handle_command(
    state: &Arc<Mutex<SchedulerState>>,
    command: SchedulerCommand,
    limits: &HashMap<TaskClass, usize>,
) -> bool {
    let mut scheduler = state.lock().await;
    match command {
        SchedulerCommand::Submit { task } => {
            if scheduler.task_ids.contains(&task.spec.task_id) {
                let _ = task.result.send(Err(AgentError::EngineUnavailable {
                    reason: format!("task {} is already queued or running", task.spec.task_id),
                }));
            } else {
                scheduler.task_ids.insert(task.spec.task_id.clone());
                scheduler.queued.push_back(task);
            }
        }
        SchedulerCommand::Stop => return true,
    }
    let _ = limits;
    false
}

async fn launch_ready(
    runner: Arc<dyn TaskRunner>,
    state: &Arc<Mutex<SchedulerState>>,
    notify: &Arc<Notify>,
    running: &mut JoinSet<()>,
    limits: &HashMap<TaskClass, usize>,
    running_tasks: Arc<std::sync::Mutex<HashMap<TaskId, RunningTask>>>,
    completion: Arc<Notify>,
) {
    let mut scheduler = state.lock().await;
    let mut selected = Vec::new();
    let mut claimed_resources: HashSet<String> = HashSet::new();

    for (index, task) in scheduler.queued.iter().enumerate() {
        if task.cancellation.is_cancelled() {
            selected.push(index);
            continue;
        }

        let active = scheduler.active.get(&task.spec.class).copied().unwrap_or(0);
        let limit = limits.get(&task.spec.class).copied().unwrap_or_default();
        let conflict = task.spec.resource_keys.iter().any(|resource| {
            scheduler.resources.contains_key(resource) || claimed_resources.contains(resource)
        });
        if active < limit && !conflict {
            selected.push(index);
            for resource in &task.spec.resource_keys {
                claimed_resources.insert(resource.clone());
            }
        }
    }

    for index in selected.into_iter().rev() {
        let Some(task) = scheduler.queued.remove(index) else {
            continue;
        };
        if task.cancellation.is_cancelled() {
            let _ = task.result.send(Err(AgentError::Cancelled));
            scheduler.task_ids.remove(&task.spec.task_id);
            continue;
        }

        for resource in &task.spec.resource_keys {
            scheduler
                .resources
                .insert(resource.clone(), task.spec.task_id.clone());
        }
        *scheduler.active.entry(task.spec.class).or_insert(0) += 1;

        let runner = Arc::clone(&runner);
        let notify = Arc::clone(notify);
        let state = Arc::clone(state);
        let spec = task.spec.clone();
        let cancellation = task.cancellation.clone();
        let completion = Arc::clone(&completion);
        running_tasks
            .lock()
            .expect("running task state is valid")
            .insert(
                spec.task_id.clone(),
                RunningTask {
                    cancellation: cancellation.clone(),
                },
            );
        let running_tasks_for_task = Arc::clone(&running_tasks);
        running.spawn(async move {
            let result = runner.run(spec.clone(), cancellation).await;
            {
                let mut scheduler = state.lock().await;
                for resource in &spec.resource_keys {
                    scheduler.resources.remove(resource);
                }
                *scheduler.active.entry(spec.class).or_insert(0) -= 1;
                scheduler.task_ids.remove(&spec.task_id);
            }
            let _ = task.result.send(result);
            running_tasks_for_task
                .lock()
                .expect("running task state is valid")
                .remove(&spec.task_id);
            completion.notify_one();
            notify.notify_one();
        });
    }
}
