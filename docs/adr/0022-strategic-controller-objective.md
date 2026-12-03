---
status: superseded in part by ADR-0053
---

# The Strategic Controller provides an opponent for novice players

The [learned policy decision](0053-learned-brush-policy.md) replaces the scripted decision rules described here.

The [Supply Edge decision](0047-stage-at-the-supply-edge-and-strike-within-charge.md) replaces the bounded planning work described here.

Standard needs a maintainable opponent that challenges a novice through the same gameplay rules available to the player. The Strategic Controller observes the game state and changes only its swarm's intent. Each planning review has bounded work, and useful plans persist while Nanobots carry them out.

The controller should sustain an economy and a fighting force, respond to pressure or lost support, replace exhausted resource sites, and finish exposed structures and distant survivors. These behaviors can be exercised in simulation. Judging the difficulty a novice actually experiences requires human play in Standard.

Early experiments compared competing policies. Their results helped identify failures in execution, but relative scores alone could not show whether the opponent was suitable for a player. The [single-policy decision](0023-one-strategic-controller-policy.md) retains the gameplay objective and the [research archive](../verification/strategic-controller-research-history.md) preserves the experimental findings.
