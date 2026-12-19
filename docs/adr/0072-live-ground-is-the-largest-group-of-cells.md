---
status: superseded in part by ADR-0075
---

# Live ground is a swarm's largest group of cells; no Root and no power

[ADR 0063](0063-hold-ground-with-filaments-from-a-root.md) made a Filament live while it belonged to the Power Network of its swarm's Root, the Power Station it started with. Everything about a swarm's ground then hung on one structure and the power network around it, which a player can neither see nor steer, and the Root was also the start and reference of Rejoin and Grow, the reference of the Objective's order, the Muster Cell and the order of growth, the only Power Station at the start, and an input of the observation. The maintainer, asked about it, wrote: "also rm roots, the bigger separate connected cell thing is the main one - all others are cut off". They had also asked that work be allowed only on captured tiles, that work already under way may finish on ground that is cut off, that nothing new be planned there, and that a structure on a cell no longer held be suspended and decay and resume when the cell is held again (#166).

## Decision

### No Root and no power

- The Root, Power Stations and Power Networks are removed, with the power cost of Production Facilities, the deliveries to stations and the shortfall rule for a further station. A Filament holds ground and carries nothing. Unit costs stay.
- A match starts with the Production Facility, starting Filaments, seed Workers and Defenders and the home deposit. The Root's stock paid only for power and is not credited. Starting Filaments are laid from the home cell into the link cell and from there into the home deposit's cell, as the Grow rule would lay them, so the swarm starts holding three cells. The starting claims are the home cell, the link cell, the home deposit's cell and the home flank cell, which starts pending.
- Nothing orders cells by distance to a Root. Growth, the Objective and the Muster Cell use the claim order and the room described below.

### Ground by cells

- **Any completed Filament holds its cell**, live or not. A cell has one holder: the swarm that came to hold it first keeps it while it qualifies, and of swarms that first qualify on the same tick the lower id holds it and the other's Filaments there are removed.
- **Live ground** is the largest group of cells a swarm both claims and holds, joined through shared edges. Diagonal neighbours do not join. A cell that is held but unclaimed, or claimed and held but in a smaller group, is **cut off**.
- **The incumbent rule.** The live ground stays live until another group is strictly larger. Equal sizes switch nothing. When it splits, the larger part stays live; on an exact tie the part with more completed structures other than Filaments stays live, then the part with the lowest row and then the lowest column. Withering costs nothing until removal and its count restarts when a Filament is live again, so the cheapest stable rule is an incumbent.
- **A released claim cuts at once**: only cells both claimed and held join live ground. Claiming the cell again joins it to its group at once.
- **Withering.** A Filament is live while it is operational and stands in live ground. A completed Filament that is not live withers, receives no Maintenance, and is removed after `wither_ticks` (3600) consecutive ticks; the count restarts whenever it is live. A cell that loses its last Filament is no longer held. A live Filament never ages and Workers repair it when it is damaged.
- **Cut-off ground.** Work in progress on a held cell continues: a Planned Structure under way is finished and cancelled only when a cell under its footprint stops being held. Nothing new is planned on cut-off ground: Planned Structures other than Filaments are planned only where every cell under their footprint is live ground, and the Grow rule starts from live ground.
- **Suspended structures.** A completed structure other than a Filament receives Maintenance only while every cell under its footprint is held, cut off or not. A structure whose cells are no longer held is **suspended**: it stands and does no work, receives no Maintenance, ages until it collapses, and resumes when its swarm holds those cells again.
- **The Held Ground buff** is unchanged: a Defender has it on every tick it stands on live ground.

### Elimination by ground

A swarm that holds no cell is eliminated. Its structures and surviving Nanobots do not keep it in the match. The first elimination ends the match and simultaneous elimination is a Draw, as before.

### Oldest claim first

Claims are served in the order they were made, within the classes of [ADR 0081](0081-attacks-keep-what-they-take-and-a-swarm-that-cannot-recover-is-eliminated.md), for growth and for the Objective. Growing Cells are planned oldest claim first. The Objective is the oldest contested candidate, so a cell a swarm held and lost, whose claim is older, comes before a newer claim, and another contested candidate replaces the Objective only if it was claimed earlier and no Wave has set out. The Muster Cell is the roomiest cell of live ground beside the Objective, ties by lower row and then lower column.

This replaces in part ADR 0063 (the Root, the Power Network as the test of live, a Held Cell held by a Filament that was ever live, Rejoin, the order of the Objective and of growth, the Maintenance rule under which a structure works on until it collapses), ADR 0055 (every Power Station and Power Network; a Filament's health, traversability and freedom from ageing stand), ADR 0045 (the structures Swarm Elimination counts), ADR 0035 (the footprint's need of paint becomes a need of ground), ADR 0065 (its elimination and Rejoin bullets), ADR 0066 and ADR 0070 (the Objective and the Muster Cell by distance to the Root), and the Root inputs of ADR 0067's observation.

## Considered Options

- **Wires joined as the test of connection.** Rejected: a cell is cut off while it touches live cells, so ground a player sees as one piece is cut by a gap between wires.
- **A margin of two cells before the live group changes.** Rejected: the larger group would not always be live.
- **Keep power with an ordinary starting station.** Rejected: where a station goes and what it reaches need new rules, and the player can neither see nor steer it.
- **Eliminate a swarm when its last completed structure is gone.** Rejected: a swarm without ground lingers until its suspended structures collapse.
- **Remove a structure at once when its cell is lost.** Rejected: the loss of a cell becomes a total loss and nothing is left to retake in the minute that withering gives.
- **Let a structure work on when its cell is lost.** Rejected: a swarm would keep producing from ground it no longer holds.

## Consequences

Live ground is recomputed every fixed tick by a union of the swarm's claimed and held cells, in place of a union over power networks, and published in one place. `power.rs` (601 lines), most of `power_planning.rs` (1,177 lines; the planning of Filament growth stays) and the Root's code in `held_ground.rs` are removed or reduced. 43 test files that mention power and 27 that mention a Root are rewritten, as are 12 that mention elimination.

## Measured

A headless Standard match, with the Expand plan playing the Opponent Swarm through `--outside-opponent` and the player's swarm left idle, run unbounded to ten simulated minutes in 160 s of wall-clock time on the debug build, with the statistics recorder switched on for the run. Swarm 0 is the idle player, swarm 1 the Opponent Swarm. Minerals gathered per second are the average of the minute before the mark.

| Swarm | Minute | Held Cells | Live cells | Workers / Haulers / Defenders | Production Facilities | Minerals gathered per second |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 5 | 4 | 4 | 4 / 3 / 16 | 1 | 2.00 |
| 1 | 5 | 41 | 41 | 13 / 6 / 50 | 1 | 2.27 |
| 0 | 10 | 4 | 4 | 4 / 3 / 16 | 1 | 0.00 |
| 1 | 10 | 50 | 50 | 14 / 9 / 85 | 1 | 1.13 |

Nobody was eliminated, and no ground was cut off or withered. The idle player stops gathering after minute 4 with 520 minerals unspent and its demand met. The Expand plan holds 41 cells with 339 Filaments at minute 5 and 50 cells with 415 at minute 10 and builds no second Production Facility.
