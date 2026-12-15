---
status: accepted
---

# Plan a Production Facility where it pays, and size Hauler and Worker demand from estimates

In matches of the held-ground build two swarms that met bled without a decision: a deposit let two Nanobots gather, so a swarm earned 1 to 2.5 minerals a second where one Production Facility making Defenders spends about 3.7, and a second facility came only after a minute of uninterrupted funded production, which never came. One experiment with six Work Positions a deposit lifted income from 3 to 8.5 a second, planned a second facility at minute 11 and moved the front; but the opponent then collapsed on Haulers, 17 to 32 to 67 while its Defenders fell from 48 to 15, because its long line to far deposits asked for ever more Haulers at the higher rate. Counts of Workers bloated too: each Filament plan asked for 0.4 Worker, so 50 plans asked for 20, though a Worker already takes job after job. The maintainer wrote: "build a new facility if its calculated to be optimal to build somewhere instead of moving minerals to a specific place", "allow a single worker to complete multiple jobs sequentially to prevent worker counts from bloating", and, asked how to brake growth, "if a single worker can complete several tasks sequentially fast, then theres no need to create worker demand for them" (#166).

## Decision

### Facilities by pay-off

Haulers for a flow are its rate times `(2L/5 + 240) / 60 / 10`: `L` is the route's length in units, a Hauler moves 5 units a tick, loading takes 240 ticks and a load is 10 minerals. 3.6 minerals a second need 4 Haulers over 2 cells, 14 over 10 and 27 over 20. A Worker or Hauler costs 5 minerals and a Production Facility 60, so a facility repays itself when it saves 12 Haulers.

A Production Facility is planned on live ground at the free site nearest a held deposit's Source Stockpile in any of these cases:

- **Pay-off.** The Haulers it saves repay its Build Cost: the minerals those Haulers cost reach `facility_margin` (1.0) times its Build Cost. A Sink Stockpile is judged the same way, by the path to the facility plus `sink_break_even_margin` against the nearest Source's path; Sink Stockpiles keep their rule.
- **Capacity.** Income has exceeded Spending Capacity over two measuring windows of 20 seconds. The signal is already measured.
- **Recovery.** No facility is operational.

Of several qualifying deposits the one with the larger saving is used, ties by lower row and then lower column. A swarm has at most one unfinished expansion commitment, and capacity is reassessed after it completes or is lost. The 60-second funded streak and the placement of a facility at the first accepted hashed site are gone.

### Hauler demand from an estimate

Hauler demand is the sum over the swarm's flows of the flow's rate times its estimated round trip, divided by a Hauler's load, times `haul_slack` (starting at 1.2). A flow runs from a Source Stockpile to a terminal. The round trip is twice the route's length at a Hauler's speed plus the time to load and unload. The Work Backlog's owed minerals still demand Haulers when they need more. The measured loop of the Haul Quota (`haul_rate`, `haul_target_flow`, the growth guard) is removed: it fell on long trips and on Source-to-Sink legs and kept passing while a facility starved with stock above the Reserve Target. The estimate is bounded, but it loses the loop's correction for queues, traffic and waits, and the slack stands in for them. Slice 15 measures Hauler counts against it.

### Worker demand and the horizon

Worker demand is the Gather Quota plus the Workers that clear the Work Backlog within `backlog_horizon_seconds`, which becomes 60 from 10, each job counting `backlog_travel_seconds` of walking. A Worker takes job after job, so a longer horizon asks for fewer Workers for the same backlog, and no fixed crew is needed. The value is a starting point that slice 15 measures against the pace of growth.

### Deposits

`deposit_work_positions` becomes 6 from 2. Every Resource Deposit on a swarm's Held Cells is gathered. Workers keep unloading into Source Stockpiles, and Haulers carry from there; Workers do not unload straight into a facility.

This replaces in part ADR 0041 (expansion on a streak of funded cycles and spare delivery), ADR 0059 (saturation as Production Pressure), ADR 0064 (two Work Positions; the expansion rule), ADR 0050 and ADR 0058 (Hauler demand from the measured Haul Quota and the growth guard; the backlog horizon of 30 seconds), and ADR 0068 (a horizon of 10 seconds; upkeep before growth stands).

## Considered Options

- **A facility beside every held deposit, without an estimate.** Rejected: a facility costs 60 minerals and a deposit beside a short route saves no Haulers.
- **The 60-second funded streak with nearest-site ranking.** Rejected: a starved swarm never reaches the trigger.
- **Distance alone.** Rejected: it ignores how much flows.
- **Saved Haulers without the capacity trigger.** Rejected: a rich deposit beside a full facility would build nothing, though its income goes unspent.
- **The measured Haul Quota capped by the estimate.** Rejected: two mechanisms to explain and tune, where one estimate with slack serves.
- **A fixed builder crew, or one scaled by ground.** Rejected: the maintainer's point is that a Worker that completes several jobs in time needs no demand of its own.
- **Workers unloading straight into a facility.** Deferred until Hauler counts are measured: it would remove Haulers on short routes but needs its own rules for room and queues.
