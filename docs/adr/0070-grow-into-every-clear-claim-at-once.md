---
status: superseded in part by ADR-0072
---

# Grow into every clear claim at once

The held-ground spec (#166, [ADR 0063](0063-hold-ground-with-filaments-from-a-root.md)) grew a swarm's ground into one cell at a time, its Objective, and left "more than one Objective at a time" out of scope. Measured, that gave three to six cells a minute whatever the swarm's size: a plan claiming a band three cells wide toward the enemy held 141 cells after 30 simulated minutes and never arrived, and a claim painted in one stroke filled one cell after another in a fixed order. The maintainer wanted held ground to spread "like mold expanding", and on 2026-12-15 decided that every uncontested claimed cell beside a swarm's ground grows at the same time, while a single contested Objective stays.

Grow paths also ended on the navigation cell nearest each cell's centre, so a swarm's ground became a neat lattice of centre-to-centre lines. Looking at the game, the maintainer wrote: "the filaments - i saw it as wires (like originally, straight ones) getting built almost chaotically to connect buildings, not always at the center of a cell or going to the center".

## Decision

- **Candidates** are unchanged: the swarm's pending cells that share an edge with its live ground and that its Filaments could reach.
- **Growing Cells** are the candidates no other swarm holds, a cell a hostile Defender stands in included. Every review the swarm plans a path into each of them, nearest the Root first, by the Grow path rule of ADR 0063. New Filaments stand only in cells the swarm has claimed and either holds or is growing into. The paths come from one shortest-path tree, built before any path of the review is planned: they share its branches and no navigation cell is planned twice, but a later path does not count the Filaments an earlier path of the same review just planned as free, so it may take a route of its own where branching off them would be cheaper. A Growing Cell the swarm's own built or planned Filaments already reach from its live ground costs nothing.
- **The growth point.** A Grow path into a cell ends on the cell's growth point: one of its navigation cells at least one navigation cell inside its edge, where it has such cells, picked by a fixed hash of the cell's coordinates and the swarm's id. It is the same every time in a match and in every run of a seed, and differs from cell to cell and swarm to swarm. When it is blocked or unreachable, the path ends on the reachable free navigation cell standing in the cell nearest it, so a cell with any reachable free navigation cell still gets its path. Wires stay straight runs with square turns and branch off one another, with their ends scattered over their cells. Rejoin and the starting Filaments, which run to the centres of the link and home deposit cells, are unchanged.
- **Building room.** A Filament is an obstacle to placing a building, and a Grow path crosses held Build cells on its way to a growth point anywhere inside a cell. A wire may therefore run across a site a building would otherwise take; the planner then picks another site, and a cell with no room left gets no building. On the Standard start the wire into the home flank leaves no room for a second Production Facility in the home cell until the flank is held.
- **The Objective** is chosen only among contested candidates, those another swarm holds or a living hostile Defender stands in, by the order of ADR 0063: a cell the swarm held and lost first, then nearest the Root, ties by lower row and then lower column. A swarm with no Objective and no contested candidate has none. A cell a broken Wave left cannot become the Objective for `objective_retry_ticks`, but keeps growing if no other swarm holds it. Once chosen it is what it was: one at a time, with its Muster Cell, Reserve and Wave, ending as before, and staying the Objective while it is clear, so the Reserve keeps what it has. A clear Objective grows like any Growing Cell.
- **With no Objective** the Reserve stages evenly over the swarm's Held Cells, as it does without one ([ADR 0066](0066-garrisons-the-reserve-and-waves.md)); it does not follow the growth.
- **Markers and the status panel** follow the Objective: uncontested growth shows no Objective or Muster marker, since the hatch of a pending claim and the growth's spreading front already show it, and an Objective that turned clear keeps its clear marker until it ends.
- **Agent control** reports each swarm's `ground.growing_cells`; `ground.objective` is null while only uncontested growth goes on.
- **The observation** is not changed: `OwnObjective` keeps meaning the Objective, and no input is added, because what is growing follows from claims and held ground.

What stays single: the Objective, its Muster Cell, the Reserve gathered there, and the Wave sent to it.

## Measured

In real headless Standard matches:

- A swarm playing the Front plan, which claims a band toward the enemy, held 11 cells at minute 1 and 143 at minute 7, about 20 cells a minute against 4.7 when it grew one cell at a time; it then held 146 from minute 8.
- A claim of 30 cells painted in one stroke beside the home was held by minute 3, where growing one cell at a time held it by minute 5. It cost Workers and income: Worker demand rose to 21 at minute 1 against 5, the swarm built Workers up to 12 and kept them against 6, and its income was 0 and 0.3 in the first two minutes against 2.4 and 2.7, back to about 3 from minute 3.
- The claim filled outward from the home ring by ring: the cells held in the first, second and third minutes stood one to three, two to four and three to five cells from it.
- In those matches and in Standard matches against the Expand plan, followed to minute 8 under both rules, every swarm kept one Production Facility and one Power Station and never searched for a second facility site, so they show nothing about the building room wires take.

## Cost of planning

Searching one path per Growing Cell cost about 1.5 ms a search in a release build, so a review with 60 Growing Cells beside a held block of 225 cells took 15 ms on average and 32 ms at worst, even with at most four new searches a review. One shortest-path tree a review serves every Growing Cell instead, with no bound: 5.8 ms on average and 9.5 ms at worst with 1 Growing Cell, 6.3 and 10.1 ms with 10, and 6.4 and 13.1 ms with 60. The rest of the review, mostly finding candidates over the held block, is the 5.8 ms of the single cell. These numbers come from the build with the single tree and paths ending at cell centres, before growth points, which add one hash per Growing Cell.

## Considered Options

- **Bound the searches a review, nearest the Root first.** Rejected: one tree costs less than four separate searches, and a large claim spreads no slower than a small one.
- **Count the Filaments a review just planned as free for its later paths**, by relaxing the tree from each new path. Deferred: it would save Filaments, Worker time and building room where Growing Cells lie side by side.
- **End each path at the cell's centre.** Rejected: every cell got a wire to its middle, the lattice the maintainer did not want.
- **Draw growth points from a random source.** Rejected: the simulation must stay reproducible, and two runs of one seed must lay the same wires.
