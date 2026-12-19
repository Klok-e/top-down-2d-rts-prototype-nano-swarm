---
status: superseded in part by ADR-0077 and ADR-0078
---

# Post Defenders on the border and muster by claims

In the held-ground build every Garrison had `garrison_size` Defenders on each Held Cell and the rest stood in a Reserve spread evenly over all of them, so the border where a fight happens was no stronger than the home, the Reserve gathered nowhere in particular, and an attack drew its Defenders from posts by a Wave target clamped between `wave_min` and `wave_cap`. Asked whether the army's posture should be split into Garrisons and a Reserve, the maintainer wrote: "im not sure about the distinction between garrisons and reserve. maybe controlling the ratio would make sense?", and about where units should stand: "units shouldnt be positioned in relation to enemy root. just station units in cells bordering our cells, with more units if our cells border enemy cells". Asked how a player should control it: "player control, but not a slider. something smart and related to clicking in on cells in the world" (#166).

## Decision

### Posts on the border

- A **Border Cell** is a Held Cell with an edge-neighbour in its holder's Swarm-Reachable Map that the holder does not hold. Rock and the map's edge make no border, and a diagonal neighbour does not count. A **Front Cell** is a Border Cell with an edge-neighbour that a hostile swarm holds.
- Every Defender that is not in the Muster or out in a Wave holds a post on a Border Cell. There is no standing Reserve. `front_share` (0.5) of the posted Defenders is divided evenly among the Front Cells, and the rest evenly among the other Border Cells. With no Front Cell, all of them are divided among the Border Cells; with no other Border Cell, all go to the Front Cells.
- A posted Defender roams inside its cell and keeps its post through Threat responses and Routs. Posts and the Muster are reviewed every `garrison_review_ticks` (300): a review moves the fewest Defenders that restores these rules, ties by lower row, then lower column, then the Defender's simulation identity. Claim edits and changes of ground reach posts only at a review. A player cannot select, address or move a Garrison.
- `garrison_floor`, `wave_min` and `wave_cap` are removed.

### Defender demand

The swarm is owed `garrison_size` (4) Defenders for each cell it claims and holds, cut off or not, or its active Threat count if that is greater. A pending cell asks for none. Nothing adds Defenders for an attack: Wave members count among the swarm's Defenders, and an attack is paid for by a thinner border.

### The Muster

- Each cell a swarm claims that another swarm holds calls `muster_share_per_claim` (0.1) of its Defenders to the Muster, rounded up, up to all of them. The nearest posts give first, nearest the Muster Cell. Releasing such a claim sends its share back to posts. With no Objective, no one is called.
- The Muster gathers in the Muster Cell: the roomiest cell of live ground beside the Objective, ties by lower row and then lower column. A Defender of the Muster, not in a Rout, is gathered when it stands in the Muster Cell or outside the Objective within a quarter of a cell (128 units) of the Muster Cell's edge. A Defender of the Muster also acts on a hostile Defender in a Muster, so two Musters gathering for each other fight when they meet.
- The Muster sets out as a Wave when the gathered count reaches the ready count: `wave_ready_fraction` (0.75) of its full size, or `wave_odds` (2.0) times the hostile Defenders within two cells of the Objective, diagonals included, counted every tick, whichever is greater. A Muster too small for the odds waits. Later groups that reach the ready count join the Wave. The status panel shows the share the claims call and what the Wave lacks to set out.
- A Wave is committed, and broken once fewer than half of the Defenders that set out in it are alive and not in a Rout. When its Objective ends, its members return to posts and stay out in the Wave, for every rule, until they arrive. After a Wave takes a cell, the next review posts them, the new cell included.

The player's control of an attack is therefore how many enemy-held cells they claim and which: each is a tenth of the army, and releasing it sends the Defenders back.

This replaces in part ADR 0066: the Reserve and its target, the Wave target, `garrison_floor`, `wave_min` and `wave_cap`, a Garrison on every claimed and held cell, Wave members posted where they stand, and the Reserve staging over Held Cells. What stands: reviews, the odds, committed Waves, the Threat rules and which hostiles a Defender acts on. It also replaces the observation inputs of the Reserve in ADR 0067 and Defender staging by Defend paint in ADR 0009.

## Considered Options

- **One body at the cell nearest the enemy Root.** Rejected: the maintainer asked that units not be positioned in relation to the enemy Root, and a single body does not hold a border.
- **A standing Reserve as a fixed share.** Rejected: it is the distinction the maintainer was unsure of, and it keeps Defenders away from the border all the time to serve an attack that may never come.
- **Weighted or fixed-size front posts in place of `front_share`.** Rejected: one share is one tuning value, and weights or sizes would need a rule for each case.
- **Diagonal neighbours, rock or the map's edge counting as border.** Rejected: Filaments run only between cells that share an edge, and a cell no enemy can enter needs no post.
- **Four Defenders per pending cell.** Rejected: a cell the swarm is still waiting for holds nothing to defend, and a large claim would stop the economy.
- **A slider from hold to attack.** Rejected: the maintainer asked for control that is "not a slider. something smart and related to clicking in on cells in the world".
- **A second click that raises a cell's stake.** Rejected: it is a second level through the grid, input, drawing, agent control, plans and the opponent.
- **A rally flag.** Rejected: it moves the army by hand, which the game's premise rules out.
- **Production adding Defenders for an attack.** Rejected: a rich swarm would attack without weakening its border.
- **Ordering by distance to the middle of live ground instead of by claim age.** Rejected: the claim order serves growth and the Objective alike, and a middle of ground moves with every cell.

## Measured

One headless Standard match to 15 simulated minutes (240 s of wall-clock): swarm 0 is the scenario's player, whom nobody plays, and swarm 1 is the Opponent Swarm, played by the Cutter plan through `--outside-opponent`. Each row is the sample at that minute.

| Minute | Swarm | Held Cells | Defenders | Posted on Front Cells | Posted on other Border Cells | In the Muster | Out in a Wave | Waves set out / broken / completed |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 5 | 0 | 4 | 16 | 0 | 16 | 0 | 0 | 0 / 0 / 0 |
| 5 | 1 | 20 | 78 | 0 | 76 | 0 | 0 | 0 / 0 / 0 |
| 10 | 0 | 4 | 16 | 0 | 16 | 0 | 0 | 0 / 0 / 0 |
| 10 | 1 | 37 | 144 | 0 | 144 | 0 | 0 | 0 / 0 / 0 |
| 15 | 0 | 3 | 5 | 2 | 1 | 1 | 0 | 0 / 0 / 0 |
| 15 | 1 | 51 | 200 | 77 | 76 | 3 | 42 | 2 / 0 / 1 |

- **No front before contact.** Neither swarm held ground beside the other's before minute 10, so every posted Defender stood on a Border Cell with no hostile neighbour.
- **Demand follows the held line.** Swarm 1 asked for `garrison_size` Defenders for each claimed and held cell and had 200 at 50 cells.
- **Claims called the Muster.** At minute 14.5 swarm 1's claims on swarm 0's cells called its first Wave of 32, which set out against the odds of swarm 0's 16 Defenders; a second group joined it, 42 were out at minute 15 and one Wave had taken its cell.
- **Counts before the first review.** At minute 15, 2 of swarm 1's 155 non-Muster Defenders had no post yet and are counted with the posted.

