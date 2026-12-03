---
status: superseded by ADR-0053
---

# Advance a bounded Frontline with Charger support

The [learned policy decision](0053-learned-brush-policy.md) replaces the scripted decision rules described here.

The [Supply Edge decision](0047-stage-at-the-supply-edge-and-strike-within-charge.md) replaces the Frontline rules, and the [large-army Charger planning decision](0048-plan-chargers-for-large-armies.md) revises the work allowance and site ranking.

The Strategic Controller adds adjacent reachable Defend paint as charged Defenders reach the leading edge. It advances when enough of that force can fight and recharge to face the local opposition. Ordinary retargeting keeps the existing Frontline and plans the next step from it. Sustained mineral delivery and usable Charger slots set the width with an allowance for existing Swarm Tiles. A slot can support the Frontline when a Defender can reach it, wait for admission, and receive its first recharge pulse within its remaining Charge time.

The controller holds the Frontline through brief support losses. A sustained shortfall with no credible recovery prompts a gradual withdrawal toward reachable support. As it retires rear Defend paint, it retains a reachable safe fallback where one exists and the entire Building Footprint of each Charger it intends to build or use. A Charger the swarm still relies on keeps its footprint until a stocked replacement can take over and active rotations finish.

A credible attack on an Owned Resource Deposit pauses the Frontline's advance. The controller temporarily reinforces the threatened deposit within its paint budget while the Frontline and its Charger support stay painted.

Charger planning forecasts low Charge for every swarm using a shared lead time for construction and mineral delivery. The planner ranks a bounded set of buildable, supplyable sites by how many Defenders can receive a first recharge pulse by depletion, then by how soon minerals can arrive. Sites that can recover a Defender after depletion are also eligible.

Charger planning shares 24,576 work units per review across swarms. Ordinary site probes have 4,096 units for delivery and service forecasts; the preferred site can use the remaining review allowance. Rotate that preference after a completed probe or 2,048 units of work so a partial review still gives another site its turn.

A planned or empty Charger reserves future service only when it can plausibly admit a Defender before lethal empty-Charge damage and deliver the first pulse within the recovery window. Admission pauses empty-Charge damage as described in [ADR 0025](0025-defender-engagement.md). The planner checks viability before applying the cap of currently open swarm rotation slots. Those reservations persist while the Charger has a plausible path to construction and supply within the progress grace window. A stalled commitment can earn one replacement for the same demand when a viable site offers better service. Defenders enter rotation at the configured low-Charge threshold.

When the route work limit leaves Charger service unresolved, defer the dependent decision and apply the progress grace rules to existing reservations. A forecast can return as soon as it establishes the result its caller needs. AI Battle reports service coverage as unavailable when the forecast is incomplete.

This decision replaces the advance rules in [ADR 0030](0030-fixed-staging-points.md) and [ADR 0039](0039-count-assigned-defenders-at-staging-points.md) and revises the Charger construction trigger and site selection in [ADR 0025](0025-defender-engagement.md).

## Verification

Exercise one free rotation slot with an unreachable priority Defender and a reachable lower-priority Defender. With two slots, verify an unresolved search holds one while a reachable Defender can use the other. For delayed Charger supply, compare a Defender that would die before admission with one that can be admitted and receive a pulse. Verify lethal damage prevents same-tick admission and an earlier valid assignment protects a Defender until a later pulse. Check that exhausting forecast work defers an unresolved decision and that a result established within the allowance remains usable.

Verify that the controller finishes an exposed target in a scripted case. Compare Charge-expiry deaths, Charger availability, and Defend erasures over equal simulated intervals in matched Standard and Flanks self-play with pinned balance settings.
