// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! EffortRouter routing tests (spec §17.1).

use nature_core::contracts::models::{EffortTier, Lane};
use nature_core::kernel::effort_router::{
    Complexity, EffortInput, EffortPolicy, EffortReason, EffortRouter,
};

/// Baseline tier table for lane + complexity.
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

/// An explicit directive takes precedence over the lane rule.
#[test]
fn explicit_tier_wins() {
    let router = EffortRouter::default();

    let routed = router
        .route(&EffortInput::new(Lane::Chat, Complexity::Trivial).with_explicit(EffortTier::High));

    assert_eq!(routed.tier, EffortTier::High);
    assert_eq!(routed.reason, EffortReason::Explicit);
    assert!(!routed.was_clamped());
}

/// An explicit directive is still bounded by the policy ceiling and marked as clamped.
#[test]
fn explicit_tier_is_clamped_by_policy() {
    let router = EffortRouter::new(EffortPolicy::new(EffortTier::Low, EffortTier::Medium));

    let routed = router
        .route(&EffortInput::new(Lane::Task, Complexity::Complex).with_explicit(EffortTier::High));

    assert_eq!(routed.tier, EffortTier::Medium);
    assert_eq!(routed.reason, EffortReason::ExplicitClamped);
    assert!(routed.was_clamped());
}

/// Without a complexity signal the policy default is used.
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

/// Results of the lane rule are clamped by the policy ceiling as well.
#[test]
fn lane_rule_is_clamped_by_policy() {
    let router = EffortRouter::new(EffortPolicy::new(EffortTier::Low, EffortTier::Low));

    let routed = router.route(&EffortInput::new(Lane::Task, Complexity::Complex));

    assert_eq!(routed.tier, EffortTier::Low);
    assert_eq!(routed.reason, EffortReason::PolicyClamped);
    assert!(routed.was_clamped());
}

/// Constructing a policy already clamps the default tier to the ceiling.
#[test]
fn policy_constructor_clamps_default_tier() {
    let policy = EffortPolicy::new(EffortTier::High, EffortTier::Low);
    assert_eq!(policy.default_tier, EffortTier::Low);
    assert_eq!(policy.max_tier, EffortTier::Low);
}

/// Routing is pure: the same input always yields the same output.
#[test]
fn routing_is_deterministic() {
    let router = EffortRouter::default();
    let input = EffortInput::new(Lane::Task, Complexity::Routine);

    let first = router.route(&input);
    for _ in 0..16 {
        assert_eq!(router.route(&input), first);
    }
}

/// The Chat lane never defaults to High.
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
