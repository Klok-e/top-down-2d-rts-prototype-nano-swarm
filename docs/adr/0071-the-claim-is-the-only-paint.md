---
status: superseded in part by ADR-0076
---

# The Claim is the only paint

A swarm's ground was steered by four kinds of paint: Gather, Build, Defend (the claim of ADR 0063) and Corridor. Playing the held-ground build, the maintainer wrote: "allow build/gather only on captured tiles" and "rm gather/build/corridor paints". Once a swarm builds and gathers only on ground it holds, those three paints say nothing the ground does not already say, and a player who must pick a layer before every click has a control that costs attention and gains nothing (#166).

## Decision

- **The Claim is the only paint.** A left click claims the cell under the cursor, a right click releases it, a drag covers every crossed cell, and a click on a claimed cell does nothing. A claim is binary per swarm and cell, is its swarm's alone ([ADR 0018](0018-independent-swarm-intent.md)), and cannot be placed outside the Swarm-Reachable Map. The Intent Grid is renamed the Claim Grid. Intent Allocation is renamed Claim Placement.
- **A claim records when it was made.** Claims made in one tick keep the order of the edits, and a claim made again after a release is new. Claims are served oldest first ([ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md)), within the classes of [ADR 0081](0081-attacks-keep-what-they-take-and-a-swarm-that-cannot-recover-is-eliminated.md).
- **The layer machinery is gone**, not reduced to one value: the intent kind and its enumeration, the layer panel and its hotkeys, the brush's layer, the layer field of agent control's protocol and of `scripts/nano_swarm_control.py`, the start paint of a scenario's home (starting claims replace it), the per-kind planes and masks of the observation and the policy's action space, and the per-kind storage of a swarm's paint. Agent control, the scripted plans and every other controller edit claims by claiming and releasing a cell, and each edit names the swarm it applies to.
- **Everything that read the other paints reads ground.**
  - Source Stockpiles, Production Facilities and Sink Stockpiles are planned on live ground. A Source Stockpile is planned beside a deposit on a Held Cell, and stays off the work ring ([ADR 0062](0062-keep-source-stockpiles-off-the-work-ring.md)).
  - A swarm's Workers extract from every Resource Deposit on its Held Cells, cut off or not, and its Gather Quota counts one Worker per such deposit and the deposit's Work Positions.
  - Maintenance, planned-structure cancellation and the judging of existing Sink Stockpiles read held cells.
  - Corridor ends without replacement. The route-cost discount of an owned Corridor and the spreading of idle Haulers over Corridor cells go with it.
  - A structure's footprint needs no paint of any kind; it needs ground ([ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md)).
- **The released policy is retired and a scripted opponent replaces it.** The policy outputs edits for all four layers (`BrushAction::COUNT` is the number of layers times the cells), reads inputs for them, and the trainer hard-codes four kinds, so a one-layer action space cannot run it: its inference would fail at the first decision. Its file and the test that pins it as the default (`the_released_policy_plays_by_default`) are removed. No retraining is part of this work.
  - The Strategic Controller stays the game's one automatic controller, now a scripted plan or a learned policy. Its default is the **Expand plan, written in Rust**: it claims toward the nearest Resource Deposits, then toward the enemy. It plays the Opponent Swarm of Standard and both sides of AI Battle.
  - The training tools move to a one-layer action space. The plans written in Python stay in the plan table and act through claim and release edits; `--outside-opponent` still lets an outside driver play any of them.
- **Tests.** About 105 test files read paint kinds (20 in `src`, 45 behaviour, 15 playtest, 11 screenshot and 14 training); they are rewritten to claims, not kept beside the new rule.

This replaces in part ADR 0010 (paint kinds), ADR 0018 (every kind establishing a Swarm Tile; independent ownership stands), ADR 0033 (a Gather Quota counting Gather-painted deposits), ADR 0035 (the paint a footprint needs; the ground it needs is in ADR 0072), ADR 0009 (Minimum Category Activation and Global Intent Awareness, which go with the layers, and the paint kinds), ADR 0053 and ADR 0057 (the learned policy as the one controller, its action space and edit count), and the per-kind and Root inputs of ADR 0067's observation.

## Considered Options

- **Keep the layer kind with a single value.** Rejected: a dimension with one value stays in the grid, the protocol, the observation and the tests, and every reader keeps asking which layer it is on.
- **Skip deposits that touch hostile ground.** Rejected: it is a second rule that flips as the front moves. Every deposit on a swarm's Held Cells is gathered.
- **A Hauler route preference in place of Corridor paint.** Rejected: Corridor ends without replacement, and the route estimate of [ADR 0073](0073-plan-a-production-facility-where-it-pays.md) needs no preference.
- **A policy-only opponent that claims nothing until a retrain.** Rejected: Standard would have an opponent that claims nothing for as long as the retrain takes.
- **Porting all six plans to Rust.** Rejected: one plan plays Standard, and the others only measure; they stay in the training tools, where they plug into the plan table.

## Consequences

The released policy is gone until a retrain. A model trained later reads one claim plane and one action head. The plan table's plans paint nothing but claims, so its measurements stay comparable between plans.

## Measured

A headless Standard match with the default Strategic Controller, the Expand plan written in Rust, playing the Opponent Swarm, and no input for the player's swarm, run unbounded to ten simulated minutes in 173 s of wall-clock time on the debug build, with the statistics recorder switched on for the run. Swarm 0 is the idle player, swarm 1 the Opponent Swarm. Minerals gathered per second are the average of the minute before the mark.

| Swarm | Minute | Held Cells | Workers / Haulers / Defenders | Production Facilities | Minerals gathered per second |
| --- | --- | --- | --- | --- | --- |
| 0 | 5 | 4 | 4 / 4 / 16 | 1 | 0.92 |
| 1 | 5 | 41 | 13 / 8 / 44 | 1 | 3.03 |
| 0 | 10 | 4 | 4 / 4 / 16 | 1 | 0.00 |
| 1 | 10 | 50 | 14 / 12 / 88 | 1 | 1.13 |

Nobody was eliminated, and no ground was cut off. The Expand plan holds 41 cells at minute 5 and 50 at minute 10, the figures the Python plan reached through `--outside-opponent` in [ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md); it still builds no second Production Facility, and no Wave sets out. The idle player stops gathering after minute 4 with 520 minerals unspent and its demand met.
