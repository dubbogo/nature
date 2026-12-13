// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! EffortRouter 路由测试（规格 §17.1）。

use nature_core::contracts::models::{EffortTier, Lane};
use nature_core::kernel::effort_router::{
    Complexity, EffortInput, EffortPolicy, EffortReason, EffortRouter,
};

/// 轨道 + 复杂度的基准分档表。
#[test]
fn lane_and_complexity_table() {
    let router = EffortRouter::default();

    let cases = [
        (Lane::Chat, Complexity::Trivial, EffortTier::Low),
        (Lane::Chat, Complexity::Routine, EffortTier::Low),
        (Lane::Chat, Complexity::Complex, EffortTier::Medium),
        (Lane::Task, Complexity::Trivial, EffortTier::Low),
        (Lane::Task, Complexity::Routine, EffortTier::Medium),
        (Lane::Task, Complexity::Complex, EffortTier::High),
    ];

    for (lane, complexity, expected) in cases {
        let routed = router.route(&EffortInput::new(lane, complexity));
        assert_eq!(routed.tier, expected, "{lane}/{complexity:?}");
        assert_eq!(routed.reason, EffortReason::LaneRule);
        assert!(!routed.was_clamped());
    }
}

/// 显式指令优先于轨道规则。
#[test]
fn explicit_tier_wins() {
    let router = EffortRouter::default();

    let routed = router
        .route(&EffortInput::new(Lane::Chat, Complexity::Trivial).with_explicit(EffortTier::High));

    assert_eq!(routed.tier, EffortTier::High);
    assert_eq!(routed.reason, EffortReason::Explicit);
    assert!(!routed.was_clamped());
}

/// 显式指令同样受策略上限约束，并标记为被裁剪。
#[test]
fn explicit_tier_is_clamped_by_policy() {
    let router = EffortRouter::new(EffortPolicy::new(EffortTier::Low, EffortTier::Medium));

    let routed = router
        .route(&EffortInput::new(Lane::Task, Complexity::Complex).with_explicit(EffortTier::High));

    assert_eq!(routed.tier, EffortTier::Medium);
    assert_eq!(routed.reason, EffortReason::ExplicitClamped);
    assert!(routed.was_clamped());
}

/// 没有复杂度信号时使用策略默认档位。
#[test]
fn unknown_complexity_uses_policy_default() {
    let router = EffortRouter::new(EffortPolicy::new(EffortTier::Medium, EffortTier::High));

    let routed = router.route(&EffortInput {
        lane: Lane::Task,
        complexity: None,
        explicit: None,
    });

    assert_eq!(routed.tier, EffortTier::Medium);
    assert_eq!(routed.reason, EffortReason::PolicyDefault);
    assert!(!routed.was_clamped());
}

/// 轨道规则的结果也会被策略上限裁剪。
#[test]
fn lane_rule_is_clamped_by_policy() {
    let router = EffortRouter::new(EffortPolicy::new(EffortTier::Low, EffortTier::Low));

    let routed = router.route(&EffortInput::new(Lane::Task, Complexity::Complex));

    assert_eq!(routed.tier, EffortTier::Low);
    assert_eq!(routed.reason, EffortReason::PolicyClamped);
    assert!(routed.was_clamped());
}

/// 策略构造时默认档位就会被裁到上限之内。
#[test]
fn policy_constructor_clamps_default_tier() {
    let policy = EffortPolicy::new(EffortTier::High, EffortTier::Low);
    assert_eq!(policy.default_tier, EffortTier::Low);
    assert_eq!(policy.max_tier, EffortTier::Low);
}

/// 路由是纯函数：同样输入必得同样输出。
#[test]
fn routing_is_deterministic() {
    let router = EffortRouter::default();
    let input = EffortInput::new(Lane::Task, Complexity::Routine);

    let first = router.route(&input);
    for _ in 0..16 {
        assert_eq!(router.route(&input), first);
    }
}

/// Chat 轨道默认不会升到 High。
#[test]
fn chat_lane_never_defaults_to_high() {
    let router = EffortRouter::default();

    for complexity in [
        Complexity::Trivial,
        Complexity::Routine,
        Complexity::Complex,
    ] {
        let routed = router.route(&EffortInput::new(Lane::Chat, complexity));
        assert!(routed.tier < EffortTier::High);
    }
}
