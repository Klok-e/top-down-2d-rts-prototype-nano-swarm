---
status: superseded in part by ADR-0071 and ADR-0074
---

# Regional intent allocation

[ADR 0060](0060-rank-worker-jobs-by-distance-before-job-type.md) ranks a Worker's open jobs by distance in intent cells before job type.

Nanobot work allocation uses dirty-region projection from persistent Intent Zones into actionable opportunities, deterministic fixed spatial buckets, and regional category-capacity leases. General acquisition runs at 10 Hz with same-tick invalidation of changed work; regional pull budgets provide Global Intent Awareness, while nanobots make bounded local choices and claim exact Soft Work Slots only when committing to a target. Defender staging and Threat response use the same regional authority but react on the next fixed simulation step as defined by [ADR 0025](./0025-defender-engagement.md). This deliberately replaces per-nanobot global intent scans: approximate local decisions preserve Dumb Autonomy while making 5,000 nanobots feasible.

## Consequences

- Intent remains authoritative and persistent. Derived actionable opportunities are recomputed for dirty regions from intent and ECS state; lifecycle systems only invalidate regions and do not own the projection.
- Valid distant work attracts capacity through regional pull budgets. Minimum Category Activation is satisfied before remaining capacity is distributed by weighted pressure.
- Binary intent determines eligibility. Gather and Build pressure comes from useful unclaimed work, so fully claimed work cannot hold an idle bot's only category slot. The [Gather Quota](0033-economy-driven-gathering.md) bounds required gathering. [ADR-0043](0043-use-spare-workers-for-gathering.md) defines when spare Workers can gather. Defend cells contribute equal staging area while hostile entities on Swarm Tiles create Defender response work. Players shape allocation through zone geometry.
- Projected work creates typed Population Demand: the Gather Quota ([ADR-0033](0033-economy-driven-gathering.md)), Planned Build, and Maintenance require Workers; Haul requires Haulers; unique Swarm Tile area and active Threats require Defenders according to ADR 0025. Defend paint positions Defenders without creating population demand. Physical unowned opportunities contribute to every swarm allowed to act on them; [ADR-0018](0018-independent-swarm-intent.md) requires explicit swarm ownership for all paint.
- Regional leases renew while progress is measurable, expire after no progress, and are revoked immediately only when supporting work becomes invalid. Defender response stability and staging rebalancing instead follow ADR 0025.
- General reassignment bursts are bounded by a per-region percentage with a small floor. Defend-paint changes reconsider the whole unengaged Defender cohort while minimizing the travel needed to restore equal staging density.
- Independent regions may be processed in parallel, but allocation order, bot identity tie-breakers, and merged results remain deterministic.
- Fixed spatial indexing is shared as an abstraction, not as one coupled index or bucket size. Work allocation and local separation keep distinct typed contents and resolutions.
- Acceptance uses two repeatable 5,000-nanobot scenarios on the recorded development machine: mixed steady work and simultaneous Resource Deposit exhaustion with persistent Gather Zones. Target p95 frame time is 16.7 ms, allocation ticks at most 2 ms, local separation at most 3 ms, and depletion frames below 33 ms.
- Migration replaces allocation for all work categories together rather than maintaining legacy and regional authorities side by side. The codebase is small enough that one coherent cutover has lower conceptual cost than staged coexistence, despite higher short-term regression risk.
- Regional allocation owns Gather, Planned Build, Maintenance, Defender staging and Threat response, and Haul job acquisition. Production decisions, structure creation, movement, and combat remain separate. Emergency Charge releases a Defender response for immediate replacement; the recharged Defender re-enters allocation without reclaiming prior work.
- Haul opportunities are anchored in source regions because job acquisition requires available pickup material. Destination pressure, downstream priority, and full Logistics Leg route cost still contribute to opportunity ranking.
- Legacy allocators are deleted after replacement behavior and performance tests pass; version control provides rollback rather than dormant feature-flagged architecture.
