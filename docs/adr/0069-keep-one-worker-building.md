---
status: accepted
---

# Keep one Worker building

[ADR 0068](0068-keep-workers-on-upkeep-before-growth.md) kept a swarm's Workers off its Planned Structures while gathering it could take stayed below its Gather Quota. The quota never falls below one Worker per Gather-painted Resource Deposit, whatever the Workers alive, so a swarm with fewer Workers than its quota had takeable gathering for good and never built again. One that had lost its Production Facility could not rebuild it, and one whose quota ran ahead of its Workers stopped growing until production caught up.

## Decision

- Gathering holds Workers back from Planned Structures only while fewer of them gather than the smaller of the Gather Quota and all the swarm's Workers but one. With a plan a Worker can work on now, one Worker always builds: a lone Worker builds, and a swarm one Worker short of its quota gathers with the rest.
- Maintenance due on a structure a Worker can reach still holds every Worker back. A visit is short and restores the structure for `needs_threshold` ticks, so it delays building but cannot stop it, while a collapsed Production Facility would stop production for good.
- Which swarms keep their Workers on upkeep is decided once an allocation pass, and only for swarms with an idle Worker and a plan to hand out: one without a Worker, or whose Worker is still on its way.

## Considered Options

- **Cap the Gather Quota by the Workers alive.** Rejected: the quota also sizes Population Demand, which must keep asking for the Workers gathering needs.
- **Count Maintenance under the same cap.** Rejected: a lone Worker would then build while its facility decays.
