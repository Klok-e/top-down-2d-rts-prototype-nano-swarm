---
status: proposed
---

# The opponent pushes cell by cell

**Awaiting the maintainer's confirmation.** The rules below were decided from the playtests of Dec 18 and the measurements of T28, while the maintainer was away.

## Context

The scripted Expand plan that plays the Opponent Swarm ([ADR 0074](0074-post-defenders-on-the-border-and-muster-by-claims.md), [ADR 0078](0078-strongholds-and-attacks.md)) attacked the first enemy cell on its claim line, at "three quarters of its share or twice the hostile Defenders within two cells". Six playtests found it feeding Defenders into live ground at 2.5 to 1, never ordering an Attack, or leaving a Wave idle beside undefended ground. The T28 matches ([ADR 0082](0082-threats-are-answered-from-nearby.md)) show why: a Wave that walks into enemy ground arrives strung out and dies (69 and 66 against 27 and 13 Defenders near the target were down to 10 and 4 in 30 seconds, and gone within 60), while round-2 players won Attacks at the cell next to their own Front Cell from a Stronghold on that Front Cell for none to six losses.

## Decision

The plan pushes cell by cell, because deep Waves lose. `src/brush_policy/plan.rs` `Plan::army`:

- **Odds.** The Attack is ordered when the Defenders standing in the Stronghold reach three quarters of its share or `odds` times the hostile Defenders within `threat_response_reach_cells` of the target (3 by default; the Defenders that will come), whichever is greater. `odds` is what the Held Ground buff makes a Defender on its own live ground worth in a fight, read from the tuning: attack multiplier times what its defence adds to the damage divisor, 1.5 × (1 + 1.5 × 10 / 10) / (1 + 10 / 10) = 1.875 at the shipped values, times a margin of 1.25: 2.34. The playtests saw 2 to 2.5 attackers lost for each defender. The Stronghold's share also grows to ask for the odds once the plan can read how many Defenders it has. The cancel rule (below half alive) is unchanged.
- **The target.** The enemy cells that touch the plan's own Held Cells, and a cell one further in only when its loss cuts off more than 3 enemy cells and no more than 4 hostile Defenders stand near it. Each scores 4 Defenders (the plans' own value of a held cell) for each enemy cell its loss cuts off from the enemy's largest connected part (the part the game keeps live, ties to the part holding the lowest cell; the part holding the enemy's home may be a smaller one), counted by edge adjacency of the cells the plan can see, less the hostile Defenders near it; ties go to the lowest board cell. A lightly held neck is taken before a strongly held one and before a cell that cuts nothing. The Stronghold stands on the plan's own live cell nearest the target, an existing Stronghold first; a cell cut off from the live ground is neither a site nor counts as touching an enemy cell. The hostile Defenders it counts are the game's list, not the observation's planes (which stop at 64 a cell): those the Threat response would send to the target, plus those standing in it.
- **Keep going and finish.** After a win the next decision picks the next target and moves the Stronghold with the ground. Against a target with 4 or fewer hostile Defenders near it the plan attacks as soon as 8 stand in its Stronghold (or all of a smaller one), without waiting for three quarters of its share, but never with fewer than the odds against those few (4 hostile Defenders ask for 10).
- **A long front** (6 or more of its cells touching the enemy's) caps the share at 20 percent so that the Defenders left can keep its Front Cells manned. This approximates, and does not guarantee, that no Front Cell is left empty.

`training/plans.py` mirrors the multiple only; the rest is Rust-only (maintenance log). Guarding its own neck and keeping the Stronghold off cells enemy parties stand in are not built.

## Measured

Standard, the plan as the Opponent Swarm against an unplayed player at Defender Target 150, debug build, one game at a time:

| | before | after |
|---|---|---|
| length | 15 min | 15 min / 23.5 min (the player eliminated) |
| first Attack | minute 9 | minute 13 to 14 |
| targets | the player's home ground (0,4), then one more | the cell touching its ground each time: (-1,4), (-1,3), (-2,3), (4,4), (5,4), (5,3), (5,2), (3,2), (7,1) |
| Attacks ordered / won / lost / cancelled | 2 / 0 / 0 / 2 | 14 / 13 / 0 / 1 (at 23.5 min) |
| Defenders lost, player / opponent | 172 / 218 | 282 / 260 |
| cells the player lost to cutting | 1 or 0 at a time | one cut of 35 cells at minute 18 and 10 to 16 afterwards |
| how it ended | in progress at 15 min | player eliminated at 23.5 min; the opponent held 177 cells |

At 15 minutes the new plan had ordered nothing: the grounds had not touched, so it had no cell to push into; the earlier plan attacked a deep cell it could not hold. The new plan's first Attack came at the first contact.

## Consequences

- An opponent waits for contact before it attacks; a player who keeps clear of its ground is not attacked.
- A player's Waves meet an opponent that attacks at good odds and finishes.
- When part of the plan's own ground is cut off, it rejoins the parts first: it claims the unheld cells of the cheapest line from its live ground to the cut-off cells, ahead of its outward claims, and when an enemy cell holds the line apart it attacks that cell, which counts for each cut-off cell as an enemy cell's loss does. An unheld detour counts as the cheapest line, so an enemy cell is attacked only when it is the way. Widening an enemy's neck stays as the plan's choice of a cell one further in.
