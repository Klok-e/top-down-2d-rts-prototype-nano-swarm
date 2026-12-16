---
status: accepted
---

# Wires decide connection

[ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md) made live ground the largest group of claimed Held Cells joined through shared edges, so a cell touching live ground was live whether or not any wire reached it. The maintainer sent a screenshot of a column of their ground: built wire, then a stretch of planned wire that Workers had not laid yet, then built wire beyond it, all of it live. They wrote: "not connected but still live". Asked whether wires should decide connection after all, they answered: yes, and "rejoining broken wires shouldnt be too complex, its in range of one cell after all?" (#166).

## Decision

- **Wires connect.** A swarm's completed Filaments that stand in cells it claims form networks: two Filaments are joined when their navigation cells share an edge. The live network is the one whose Filaments stand in the most Claim Grid cells. The incumbent, split and tie rules of ADR 0072 stay, applied to networks: the live network stays live until another is strictly larger; when it splits the larger part stays live; on an exact tie the part with more completed structures other than Filaments in its cells stays live, then the one with the lowest row and then the lowest column.
- **Live and cut off.** A Filament is live while it is operational and belongs to the live network; otherwise it withers, with the counts and removal of ADR 0072. Any completed Filament still holds its cell. Live ground is the cells in which a live Filament stands, and a Held Cell with no live Filament is cut off. Everything that reads live ground or cut-off cells reads them as before. A released claim cuts at once: Filaments in cells the swarm no longer claims join nothing.
- **Rejoin.** Where a group of the swarm's Filaments outside the live network stands in a cell of live ground, or in a cell sharing an edge with one, the swarm plans the cheapest path of Filaments from that group to live wire, over navigation cells of claimed cells it holds. Rejoin plans come before Grow plans in the planner, and Workers take them before other planned Filaments. Wire broken in a fight inside held cells is joined again by the same rule.
- **Growth is unchanged**: Grow paths start from live Filaments. A far piece built before the pieces that join it stands cut off until the wire reaches it.

## Considered Options

- **Wire pieces workable only when they touch built wire, with connection left to cells.** Rejected: it keeps a rule the player cannot see, since a cell counts as live whatever its wire does, and the screenshot's stretch of unbuilt wire would still show as live ground. It also leaves broken wire with nothing to repair it.

## Why Rejoin is cheap

A group that Rejoin plans for stands in or beside live ground, so it is at most a cell away from live wire, and the path crosses only navigation cells of claimed cells the swarm holds. The search is the one Grow already runs, over a few navigation cells, and a group with no such path simply waits.

## Measured

One headless Standard match with the default opponent to 10 simulated minutes (198 s of wall-clock; no one played swarm 0, which held its start). Rejoin plans were counted by a temporary log line at each plan, since removed.

| Minute | Swarm | Held Cells | Cut-off cells | Filaments | Rejoin plans laid (cumulative) |
| --- | --- | --- | --- | --- | --- |
| 5 | 0 | 4 | 0 | 25 | 0 |
| 5 | 1 | 19 | 0 | 154 | 0 |
| 10 | 0 | 4 | 0 | 25 | 0 |
| 10 | 1 | 39 | 0 | 317 | 0 |

- **Growth kept every cell connected.** Neither swarm was ever cut off and no Rejoin plan was laid, because no wire was broken: the swarms did not fight within ten minutes, and each Grow path starts from live wire. Rejoin is covered by the behaviour tests, not by this match.

