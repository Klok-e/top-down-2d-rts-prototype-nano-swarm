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
- **Capacity.** Income has exceeded Spending Capacity over two measuring windows of 20 seconds while Population Demand goes unmet. The signal is already measured. Without the second condition a swarm whose facilities idle on met demand, spending nothing, would plan facilities for as long as it gathered.
- **Recovery.** No facility is operational.

Of several qualifying deposits the one with the larger saving is used, ties by lower row and then lower column. A swarm has at most one unfinished expansion commitment, and capacity is reassessed after it completes or is lost. The 60-second funded streak and the placement of a facility at the first accepted hashed site are gone.

### Hauler demand from an estimate

Hauler demand is the sum over the swarm's flows of the flow's rate times its estimated round trip, divided by a Hauler's load, times `haul_slack` (starting at 1.2). A flow runs from the Stockpiles that hold minerals to a terminal. The round trip is twice the route's length at a Hauler's speed plus the time to load and unload.

The estimate is priced from where the minerals are, and sized for what the facilities can spend:

- **Routes.** A terminal's flow is carried from its nearest stocked Stockpiles, the ones Haulers draw from: allocation skips a pickup more than two cells farther from the terminal than the nearest one that holds stock, and the estimate shares that rule. The flow splits over them in proportion to their stock, each by its own route. Minerals taken from a Sink Stockpile also travel the leg that filled it, from the nearest stocked Source Stockpile. A swarm with no stocked Stockpile prices the route from its nearest Source Stockpile, where Workers drop what they gather. A far Source that holds the stock is priced by its own route, not by the empty Source nearer the facility, and far stock is not priced while a nearer one can be drawn.
- **Flow.** The flow is what income and the refilling of the reserve ask for (income less the shortfall to the Reserve Target spread over `reserve_seconds`, between 0 and Spending Capacity), plus a flow that moves the stock above the target: that excess over the backlog horizon of 60 seconds, at most what Spending Capacity leaves over. The stock is the mean of the measuring window, so a sample above the target orders nothing. Spending Capacity counts only facilities serving Population Demand, so met demand asks for no flow.
- **Bound.** The Haulers beyond what income needs are worth at most `haul_stock_cost_share` (0.25) of the excess stock in Build Cost: a Hauler costs as much as a Worker, so the extra Haulers number at most a quarter of the excess over that cost. The minerals facilities are owed from stock above the reserve ask for no more Haulers than the quota and that bound (and one); Planned Structures' Build Costs ask in full. Carrying Spending Capacity for ever would have ordered 61 Haulers for 270 minerals of stock ten cells away, which four facilities spend in 10 seconds while one trip takes 38; the bound orders 6.
- **Cost.** The estimate is refreshed every six ticks from the navigation's cached physical routes, one per terminal and nearest stocked Stockpile (one more per stocked Sink Stockpile). No Hauler searches a path for it.
- **Overshoot.** Surplus Haulers are not replaced as they die and nothing retires them, so the count stays at the largest quota the swarm has had. That quota is bounded by the stock it has held above the reserve in one window, so a swarm spends at most a quarter of it on Haulers beyond income, once per rise of the stock; it does not fall back with the stock.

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

## Measured

A headless Standard match with the Expand plan of `training/plans.py` playing the Opponent Swarm through `--outside-opponent` and no input for the player's swarm, run unbounded to fifteen simulated minutes in 296 s of wall-clock time on the debug build, with the statistics recorder switched on for the run. Swarm 0 is the idle player, swarm 1 the Opponent Swarm. Minerals gathered per second are the average of the minute before the mark.

| Swarm | Minute | Held Cells | Workers / Haulers / Defenders | Production Facilities | Minerals gathered per second |
| --- | --- | --- | --- | --- | --- |
| 0 | 5 | 4 | 5 / 4 / 16 | 2 | 0.00 |
| 1 | 5 | 19 | 14 / 6 / 82 | 2 | 5.30 |
| 0 | 10 | 4 | 5 / 4 / 16 | 2 | 0.00 |
| 1 | 10 | 39 | 19 / 13 / 208 | 4 | 6.45 |
| 0 | 15 | 4 | 4 / 5 / 16 | 2 | 3.47 |
| 1 | 15 | 50 | 19 / 23 / 232 | 5 | 3.52 |

Nobody was eliminated. The Opponent Swarm's Haulers grew with its flows and its facilities: 6 at minute 5, 13 at minute 10 and 23 at minute 15, against a target flow of 6 to 10 minerals a second, where the measured loop had run to 67 Haulers by minute 22 of an earlier match while the Defenders fell from 46 to 15. Its Defenders rose from 27 at minute 2 to 232 at minute 15, and its facilities spent minerals the whole match (`mineral_starved_facility_seconds` reached 3.6 seconds in all) while the stock above the Reserve Target went unspent, 1,186 minerals at minute 15. Haulers stayed in step with the flows: the quota asked for 5 to 7 whenever a flow was running and the swarm held 6 to 13, so the count was never the limit, and it stepped up when a new facility or deposit lengthened the routes. The Opponent Swarm held 50 cells with five facilities at minute 15, where one facility held 50 cells at minute 10 before (ADR 0071). The player's idle swarm planned its second facility in the first two minutes and no third: with demand met, income above Spending Capacity no longer plans one. Its gathering ended after minute 4 and resumed at minute 14.

### Haulers sized from the stock

Standard matches on seed 1 with the unplayed player (swarm 0) and the Expand plan as swarm 1, headless and unbounded, before and after the change above. The first three minutes of swarm 0 are identical: Workers / Haulers / Defenders of 4 / 2 / 3 at 30 s, 4 / 3 / 12 at 60 s and 4 / 3 / 16 at 90, 120 and 180 s.

Swarm 0 with its Defender Target set to 200 at the start, in minutes 3, 6, 9 and 12 (Defenders; Haulers / Hauler demand; minerals; reserve stock; delivered / Spending Capacity):

| Minute | Before | After |
| --- | --- | --- |
| 3 | 54; 3 / 1; 47; 26; 5.0 / 6.7 | 54; 3 / 1; 47; 26; 5.0 / 6.7 |
| 6 | 161; 5 / 3; 81; 34; 6.0 / 6.7 | 161; 5 / 2; 81; 42; 6.5 / 6.7 |
| 9 | 200; 5 / 0; 109; 88; 0 / 0 | 200; 5 / 0; 94; 74; 0 / 0 |
| 12 | 200; 5 / 0; 124; 104; 0 / 0 | 200; 5 / 0; 102; 82; 0 / 0 |

Swarm 0 never stood far from its stock, and both runs reach the target at minute 8. In the same match continued to 24 minutes, with the target raised to 500 at minute 12, swarm 0 reached 500 Defenders at minute 23 before and 21 after, holding five Haulers either way. The Expand plan, whose stock stood far from its facilities, in minute 24 had 495 Defenders against a target of 608 with 10 Haulers and 331 reserve stock before (delivered 7.0 of 10.0 a second, one facility of three producing), and 639 against 660 with 80 Haulers and 308 reserve stock after (delivered 6.0 of 13.3, two of four producing; 12.5 of 13.3 in minute 21 with 506 against 516). Its Haulers cost 350 more minerals and did not retire once the stock was drawn down (48 Haulers at minute 15 with a Hauler demand of 0).
