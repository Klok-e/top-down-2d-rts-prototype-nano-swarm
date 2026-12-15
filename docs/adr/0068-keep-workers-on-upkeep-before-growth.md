---
status: superseded in part by ADR-0073
---

# Keep Workers on upkeep before growth

A player who claims a line of 25 cells from home with the four starting Workers saw every Worker leave for the Filament plans. In a headless Standard run, gatherers stayed below the Gather Quota in 59 of 69 samples taken every 5 s, for up to 135 s at a time, income averaged 0.22 minerals per second, and the Production Facility went past `buffer_ticks` without Maintenance and fell to 73 of 100 health. In an earlier run it collapsed while every Worker was alive and building.

Three rules of the allocation sent them there. Each region's idle Workers had their first slots handed out in the fixed order Planned Build, Maintenance, Gather. Planned Build pressure counted every remaining work tick of every plan, 120 for a Filament, where a Maintenance job counted 1 and gathering was capped at a full load per open quota slot. Jobs at the same distance went to Planned Build first. The category weights could not outvote this: `gather_weight` at 100 changed nothing.

## Decision

- **Upkeep before growth.** A Worker goes to a Planned Structure only while its swarm has no structure due for Maintenance that lacks a Worker, and no gathering it could take up to its Gather Quota. While either is waiting, the swarm's Planned Build work is neither offered to its idle Workers nor counted in their regions' pressure.
- **Work that cannot be taken holds no Worker back.** Maintenance counts only where the swarm's Workers can reach it. Gathering counts only where a free Work Position stands beside a Source Stockpile with room, which is when the Gather Quota sees income headroom. A swarm with no Source Stockpile yet, or with every Work Position taken, builds.
- **A plan asks for the Workers it can use**: one for each plan a Worker can work on now, however much work it has left.
- Hauling, Haulers and Defenders are unchanged, and so are the order among gathering jobs and among plans, the distance-first choice among the jobs a Worker is offered, and how Population Demand sizes the Work Backlog.

## Consequences

With this change, in the same run, gatherers stayed below the quota in 4 of 81 samples, none of them twice in a row, the facility never went more than 2,282 ticks without Maintenance, income averaged 0.93 minerals per second, and the line completed in 407 s instead of 352 s, because Workers that gather or maintain do not build. In runs after the Held Ground buff of [ADR 0065](0065-held-ground-buff-without-charge.md) replaced Charge, the Standard opponent destroyed the swarm on that line with or without this change. Before it, the facility collapsed at 221 s and 253 s on two seeds while all four Workers lived; with it, the facility kept its Maintenance until the last Worker died, and gatherers fell below the quota for at most 10 s at a time as the quota rose, except while the swarm was being destroyed. The decision is checked once per allocation pass, so a Worker that becomes free in a pass after upkeep was staffed waits until the next pass, 100 ms, to build.

This changes [ADR 0009](0009-regional-intent-allocation.md)'s Minimum Category Activation and its Build pressure from useful unclaimed work for Workers: Planned Build is activated only when the swarm has no upkeep waiting, and its pressure is one per open plan. It replaces the job-type order of [ADR 0060](0060-rank-worker-jobs-by-distance-before-job-type.md) between construction and the other Worker jobs; Maintenance still comes before Gather at equal distance.

## Work Backlog horizon

Population Demand asks for the Workers that clear the Work Backlog within `production.backlog_horizon_seconds` ([ADR 0058](0058-size-the-work-backlog-by-time.md)). With Workers kept on upkeep first, those Workers are what a swarm grows with, so the horizon sets the pace of growth. The shipped value is 10 s. In real Standard matches at 30 s, a swarm far from home grew about two cells a minute, first contact came at minute 18, and both swarms sat on full Garrisons with 400 minerals idle; at 10 s, growth was about four cells a minute, contact came at minute 8, and minerals stayed in use.
