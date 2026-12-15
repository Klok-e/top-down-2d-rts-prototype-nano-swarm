---
status: accepted
---

# Garrisons, the Reserve and Waves

Defend paint used to be a move order: free Defenders spread over whatever Defend cells existed, at once and for free, so repainting relocated the army and the faster painter gained. Defender demand followed every painted cell of any kind, and any painted cell made the hostiles in it Threats. Defend paint is now a claim on ground (ADR 0063), so the army follows the ground a swarm is asked to hold, and changes reach it only at a periodic review (#166).

## Decision

### Garrisons

Every cell that a swarm both claims and holds is owed a **Garrison** of `garrison_size` (4) Defenders, cut off or not. The swarm's other Defenders are its **Reserve**.

- Garrisons fill before the Reserve and evenly: no cell gets a second Defender while another has none.
- Posts are reviewed every `garrison_review_ticks` (300 ticks, five seconds). A review moves the fewest Defenders that restore those rules. A post to a cell that is no longer claimed and held is released, and so are a Garrison's Defenders beyond `garrison_size`, farthest from its centre first. Then each vacancy, in the emptiest Garrison first with ties by lower row and then lower column, takes the Reserve Defender nearest its centre. With no Reserve left, an empty Garrison takes the nearest Defender of the Garrisons that hold the most, while those hold at least two. Equal distances break by the lower row and then lower column of the Defender's post, or of the cell it stands in for the Reserve, then by simulation identity.
- Paint edits and changes of held ground reach posts only at a review. A new Defender joins the Reserve and is posted at the next review.
- A posted Defender roams inside its cell. It keeps its post through Threat responses and Routs, and returns to it afterwards.
- A Garrison is an assignment the swarm makes; a player cannot select, address or move it.

### The Reserve and the Muster Cell

The **Muster Cell** is the cell of the swarm's live ground that shares an edge with its Objective and whose centre is nearest the Root, ties by lower row and then lower column. It is chosen with the Objective at every Filament planning review and published with it. While the swarm has an Objective, its Reserve travels to the Muster Cell and waits there, and a Reserve Defender standing in it counts as gathered. With no Objective, the Reserve stages evenly over the swarm's Held Cells, cut off or not, with the same balanced layout Defend cells used to get. With no Held Cell either, each Reserve Defender stays in its current cell.

### Defender demand

Defender Population Demand is the Garrisons owed plus the Reserve target, or the swarm's active Threat count if that is greater. The Reserve target is `garrison_size` times the swarm's pending cells. Paint of other kinds raises no Defender demand. Workers and Haulers are still served first (ADR 0061).

Until Waves exist, no Wave target or Wave member counts toward demand.

### Threats and Routs

A **Threat** is a hostile Nanobot or structure in one of the swarm's Held Cells, cut off or not, and the Pursuit Halo surrounds Held Cells. Paint alone makes no Threat. A Rout heads for the nearest safe Held Cell, or with no Held Cell for the nearest safe cell that holds one of the swarm's completed structures.

The Threat projection, Reserve staging and Rout destinations all read the published held ground, so what Defenders protect is defined in one place. The Swarm Tile, a cell under any of a swarm's paint, is no longer used.

Until Waves exist, a contested Objective waits, as ADR 0063 describes, and Defenders still fire at every hostile in range.

AI Battle statistics and the agent control state report each swarm's Muster Cell and its living Defenders in Garrisons, in the Reserve and gathered in the Muster Cell.

Considered options:

- **Rebalance posts whenever paint or held ground changes.** Repainting would move Defenders at once, so the faster painter would again gain; a five-second review lets changes of plan through without rewarding speed.
- **Level Garrisons to within one Defender.** Moving Defenders between Garrisons that both have one already would cost more moves than the rule needs; without a Reserve, a review moves only the Defenders that fill an empty Garrison.
