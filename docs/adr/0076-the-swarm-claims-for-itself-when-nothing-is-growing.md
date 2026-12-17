---
status: accepted
---

# The swarm claims for itself when nothing is growing

[ADR 0071](0071-the-claim-is-the-only-paint.md) made the claim the only paint and the controller the only one who claims, so a swarm whose controller claimed nothing stood still on its starting cells. The maintainer asked: "make planned capture expand automatically if nothing is planned rn, at the rate of available workers". Asked which cell it should take, they answered: "the cell that would reduce perimeter length the most" (#166).

## Decision

- **When and how many.** At each Filament planning review, a swarm that has no Growing Cell makes one Automatic Claim for each of its idle Workers. A claimed cell the swarm cannot grow into now, because another swarm holds it or no free navigation cell is within reach of its live ground, is not a Growing Cell and does not stop this. Every swarm does it, always: there is no setting, and the army's size is no brake.
- **Idle.** A Worker is idle when allocation could give it work and has none: no lease and not on a task, which is how the allocator itself lists the Workers it can assign, or gathering beyond the Gather Quota with nothing in its hands, a trip that any other job preempts. Gathering under the quota, upkeep and wire jobs all make a Worker busy.
- **Which cell.** Candidates are cells that no swarm holds, that the swarm does not claim, that lie in its Swarm-Reachable Map, that share an edge with its live ground and that are not refused to it. The swarm claims the candidate with the most edges touching its own ground: a cell it claims, a cell outside its Swarm-Reachable Map (rock it cannot reach) or the outside of the map. Ties go to the lowest row, then the lowest column. Claims of one review are chosen one after another, each counting for the next. A claim fills a notch before it extends a side, so the ground keeps a short perimeter.
- **Before Grow.** The claims are made in the review, before the Grow plans, and the review then runs with them: a cell claimed in a review gets its Filament plan in that review. The claims reach the Claim Grid at the end of the tick's systems.
- **Released cells stay released.** A cell whose claim a swarm's controller releases is refused to that swarm's Automatic Claims until its controller claims it again or another swarm comes to hold it. The refusal belongs to the Claim Grid, whose release is the one write path that the player's paint, agent control and the Strategic Controller all use, so no controller is missed. A swarm never releases for itself.
- **An ordinary claim.** An Automatic Claim has no marker and looks like any claim, takes its place in the claim order by the time it was made, and can be released. The scripted plans keep making their own claims; Automatic Claims fill in when a plan has nothing growing.
- **Reports.** AI Battle statistics (schema version 21) and agent control's state count Automatic Claims per swarm; statistics also give the idle Workers at the latest review.

## Considered Options

- **The cell nearest a deposit.** Rejected: it pulls the ground toward ore and leaves ragged edges to defend, and the maintainer asked for the cell that shortens the perimeter.
- **Ring by ring around the start.** Rejected: it ignores rock and the map's edge, and grows a swarm evenly where it has nothing to gain.
- **Toward the enemy.** Rejected: it makes the claim a march, and the army and the claims of a controller already decide where a swarm meets another.
- **A separate kind of claim that is drawn differently.** Rejected: one claim stands, a player cannot tell one that took it from one that it made, and a second kind needs its own rules for releasing and serving.
- **A switch.** Rejected: every swarm expands, so a test or controller that wants a still swarm gives it no idle Worker or no clear candidate.
- **A brake by the army's size.** Rejected: the maintainer tied the rate to available Workers alone.

## Measured

One headless Standard match with the default opponent to 15 simulated minutes (459 s of wall-clock, against about 300 s before this change). Swarm 0 is the scenario's player, whom nobody played: it expanded by Automatic Claims alone. Each row is the sample at that minute.

| Minute | Swarm | Held Cells | Pending claims | Automatic Claims made | Workers | Idle Workers |
| --- | --- | --- | --- | --- | --- | --- |
| 5 | 0 | 28 | 2 | 26 | 8 | 0 |
| 5 | 1 | 22 | 13 | 7 | 13 | 1 |
| 10 | 0 | 50 | 3 | 49 | 8 | 0 |
| 10 | 1 | 39 | 27 | 14 | 17 | 0 |
| 15 | 0 | 66 | 1 | 63 | 8 | 1 |
| 15 | 1 | 73 | 22 | 43 | 21 | 6 |

- **The swarms did not meet.** At minute 15 the player held the cells from column -2 to 11 and rows -2 to 4, the opponent those from column 0 to 25 and rows 9 to 25, and the nearest two Held Cells were five cells apart. No Wave set out, no Defender died and no Filament was lost.
- **Workers were the rate.** The player's eight Workers were idle at none of the three samples but the last (one), and its claims kept pace with the wire they could build: one claim about every 14 seconds. The opponent's Workers were idle more often late (6 at minute 15) as its pending claims waited behind wire.
- **Tick time.** The p95 of the fixed tick, over the match so far, was 9.5 ms at minute 5, 12.4 ms at minute 10 and 17.9 ms at minute 15 (maximum 20.9 ms), against a frame budget of 16.7 ms. The grounds had grown to 139 Held Cells and about 800 Filaments. It was not tuned.
