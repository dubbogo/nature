// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Task FSM 验收测试（规格 §17.1）。
//!
//! 覆盖四类必须成立的事实：
//! 1. 规格 §8.2 的每一条转换都被接受；
//! 2. 其余全部组合（含自迁移）都被拒绝；
//! 3. 终态没有任何出边；
//! 4. 被拒绝的迁移不会改变状态机内部状态。

use nature_core::contracts::errors::TaskError;
use nature_core::contracts::models::TaskStatus;
use nature_core::domain::task_fsm::{LEGAL_TRANSITIONS, TaskStateMachine, is_allowed};

/// 规格 §8.2 的转换表必须与 `is_allowed` 完全一致。
#[test]
fn legal_transition_table_matches_predicate() {
    for (from, to) in LEGAL_TRANSITIONS {
        assert!(
            is_allowed(from, to),
            "{from} -> {to} 在转换表里，但 is_allowed 拒绝了"
        );
    }

    let legal_count = TaskStatus::ALL
        .into_iter()
        .flat_map(|from| TaskStatus::ALL.into_iter().map(move |to| (from, to)))
        .filter(|(from, to)| is_allowed(*from, *to))
        .count();

    assert_eq!(
        legal_count,
        LEGAL_TRANSITIONS.len(),
        "is_allowed 接受的边数与转换表不一致"
    );
}

/// 每一条合法迁移都能真正执行，并落到目标状态。
#[test]
fn legal_transitions_are_applied() {
    for (from, to) in LEGAL_TRANSITIONS {
        let mut fsm = TaskStateMachine::from_status(from);
        assert_eq!(fsm.status(), from);

        let applied = fsm.transition(to).expect("合法迁移不应失败");
        assert_eq!(applied, to);
        assert_eq!(fsm.status(), to);
    }
}

/// 除合法边之外的每一个组合都必须被拒绝，且不改状态。
#[test]
fn illegal_transitions_are_rejected_without_mutation() {
    let legal = |from: TaskStatus, to: TaskStatus| is_allowed(from, to);

    for from in TaskStatus::ALL {
        for to in TaskStatus::ALL {
            if legal(from, to) {
                continue;
            }

            let mut fsm = TaskStateMachine::from_status(from);
            let result = fsm.transition(to);

            match result {
                Err(TaskError::IllegalTransition { from: f, to: t }) => {
                    assert_eq!(f, from.as_str());
                    assert_eq!(t, to.as_str());
                }
                other => panic!("{from} -> {to} 应被拒绝，实际得到 {other:?}"),
            }

            assert_eq!(fsm.status(), from, "被拒绝的迁移不得改变状态");
        }
    }
}

/// 终态没有任何出边，包括「重新回到终态自身」。
#[test]
fn terminal_states_have_no_outgoing_edges() {
    for status in TaskStatus::ALL.into_iter().filter(|s| s.is_terminal()) {
        for to in TaskStatus::ALL {
            assert!(!is_allowed(status, to), "终态 {status} 不应允许迁移到 {to}");
        }

        let fsm = TaskStateMachine::from_status(status);
        assert!(fsm.allowed_next().is_empty());
    }
}

/// `Running -> Queued` 必须不合法：只能经 `WaitingApproval` 或 `NeedsHumanCheck`
/// 的显式决策路径回到队列。
#[test]
fn running_cannot_jump_back_to_queue() {
    assert!(!is_allowed(TaskStatus::Running, TaskStatus::Queued));

    let mut fsm = TaskStateMachine::from_status(TaskStatus::Running);
    assert!(matches!(
        fsm.transition(TaskStatus::Queued),
        Err(TaskError::IllegalTransition { .. })
    ));
}

/// `NeedsHumanCheck` 是挂起态而非终态，但没有到 `Running` 的直接边。
#[test]
fn needs_human_check_is_suspended_not_terminal() {
    let status = TaskStatus::NeedsHumanCheck;
    assert!(!status.is_terminal());
    assert!(status.is_suspended());

    assert!(!is_allowed(status, TaskStatus::Running));
    assert!(is_allowed(status, TaskStatus::Queued));
    assert!(is_allowed(status, TaskStatus::Cancelled));

    let fsm = TaskStateMachine::from_status(status);
    let mut next = fsm.allowed_next();
    next.sort_by_key(|s| s.as_str());
    assert_eq!(next, vec![TaskStatus::Cancelled, TaskStatus::Queued]);
}

/// 新建状态机从 `Created` 开始，且只允许入队或直接取消。
#[test]
fn new_state_machine_starts_created() {
    let fsm = TaskStateMachine::new();
    assert_eq!(fsm.status(), TaskStatus::Created);
    assert_eq!(
        fsm.allowed_next(),
        vec![TaskStatus::Queued, TaskStatus::Cancelled]
    );
}

/// 完整走通一条正常路径：Created -> Queued -> Running -> Completed。
#[test]
fn happy_path_reaches_completed() {
    let mut fsm = TaskStateMachine::default();

    for step in [
        TaskStatus::Queued,
        TaskStatus::Running,
        TaskStatus::Completed,
    ] {
        fsm.transition(step).expect("正常路径不应失败");
    }

    assert_eq!(fsm.status(), TaskStatus::Completed);
    assert!(fsm.status().is_terminal());
}
