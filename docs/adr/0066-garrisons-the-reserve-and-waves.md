---
status: accepted
---

# Garrisons, the Reserve and Waves

Defend paint used to be a move order: free Defenders spread over whatever Defend cells existed, at once and for free, so repainting relocated the army and the faster painter gained. Defender demand followed every painted cell of any kind, and any painted cell made the hostiles in it Threats. Defend paint is now a claim on ground (ADR 0063), so the army follows the ground a swarm is asked to hold, and changes reach it only at a periodic review. A claim on ground another swarm holds or defends is taken by a Wave: the gathered Reserve goes in together (#166).

## Decision

### Garrisons

Every cell that a swarm both claims and holds is owed a **Garrison** of `garrison_size` (4) Defenders, cut off or not. The swarm's Defenders that are neither posted nor out in a Wave are its **Reserve**.

- Garrisons fill evenly: no cell gets a second Defender while another has none. They fill before the Reserve, except while the Objective is contested (see Waves).
- A Defender out in a Wave is neither posted nor in the Reserve, so a review neither posts it nor counts it.
- Posts are reviewed every `garrison_review_ticks` (300 ticks, five seconds). A review moves the fewest Defenders that restore those rules. A post to a cell that is no longer claimed and held is released, and so are a Garrison's Defenders beyond `garrison_size`, farthest from its centre first. Then each vacancy, in the emptiest Garrison first with ties by lower row and then lower column, takes the Reserve Defender nearest its centre. With no Reserve left, an empty Garrison takes the nearest Defender of the Garrisons that hold the most, while those hold at least two. Equal distances break by the lower row and then lower column of the Defender's post, or of the cell it stands in for the Reserve, then by simulation identity.
- Paint edits and changes of held ground reach posts only at a review. A new Defender joins the Reserve and is posted at the next review.
- A posted Defender roams inside its cell. It keeps its post through Threat responses and Routs, and returns to it afterwards.
- A Garrison is an assignment the swarm makes; a player cannot select, address or move it.

### The Reserve and the Muster Cell

The **Muster Cell** is the cell of the swarm's live ground that shares an edge with its Objective and whose centre is nearest the Root, ties by lower row and then lower column. It is chosen with the Objective at every Filament planning review and published with it. While the swarm has an Objective, its Reserve travels to the Muster Cell and waits there, and a Reserve Defender standing in it, not in a Rout, counts as gathered. The Wave rules, agent control, battle statistics and the status panel all count gathered Defenders this one way. With no Objective, the Reserve stages evenly over the swarm's Held Cells, cut off or not, with the same balanced layout Defend cells used to get. With no Held Cell either, each Reserve Defender stays in its current cell.

### Defender demand

Defender Population Demand is the Garrisons owed, plus the Reserve target, plus the living members of the swarm's Waves, returning ones included; or the swarm's active Threat count if that is greater. The Reserve target is `garrison_size` times the swarm's pending cells, or while the Objective is contested what its Wave needs, whichever is greater: the Wave target, or the odds below if greater, however far past `wave_cap`. Paint of other kinds raises no Defender demand. Workers and Haulers are still served first (ADR 0061).

### Waves

A swarm still grows into a cell another swarm holds only once that swarm's Filaments there are gone (ADR 0063). It takes a contested Objective with a **Wave**, which clears the cell for its Filaments and guards the Workers that lay them.

- The **Wave target** is `garrison_size` times the swarm's pending cells that another swarm holds, at least `wave_min` (12) and at most `wave_cap` (48).
- While the Objective is contested, a Wave sets out when the Reserve gathered in the Muster Cell reaches the **ready count**: `wave_ready_fraction` (0.75) of the Wave target, rounded up, or the **odds**, `wave_odds` (1.5) times the living hostile Defenders standing in the Objective, rounded up, if greater. Every Reserve Defender gathered at that moment sets out, except one in a Rout. `wave_cap` does not limit the odds: a Wave sets out once that many have gathered, with every Defender gathered at that moment, even past `wave_cap`. A Reserve that has not gathered its ready count waits. The ready count is kept for the Wave. In the 22-minute Standard match against the Expand plan described under the considered options, the player's swarm no longer bled out: it had 92, 136, 112, 146 and 144 Defenders at minutes 8, 12, 16, 20 and 22, the opponent 74, 115, 99, 133 and 132. But in the rule's first form an attack whose odds needed more than `wave_cap` waited, and that froze two facing swarms: neither sent a Wave and no ground changed hands, because from minute 10 each swarm's Objective was the cell where the other gathered its Reserve, so each gathered Reserve of up to 48 stood in the other's Objective, the odds asked for about 70, and both Reserves waited at their Muster Cells to the end. With the odds uncapped, the swarm that gathers half again as many as the other attacks, and the faster economy decides it. While it is out, each time the gathered count reaches that number again, those Defenders set out and join it, unless it already has `wave_cap` living members, as a Wave that set out past `wave_cap` always has. A Reserve that cannot reach the number waits.
- **From the time the Objective is contested until it ends, the Reserve comes first, up to what the Wave can still take:** the Reserve target the Wave needs, less the swarm's living Defenders out in a Wave, returning ones included, never below zero. A Defender with no post stays in the Reserve while the Reserve is short of that, and a vacancy takes only Reserve Defenders beyond it. While the Objective is contested, a review also moves Defenders from Garrisons to the Reserve until it is not short: from the fullest Garrison first, among equally full ones the cell nearest the Muster Cell, then the lower row and column, never taking a Garrison below `garrison_floor` (1); within that Garrison, the Defender nearest the Muster Cell. While it is clear, the Reserve keeps what it has. Once the Objective ends, or the swarm comes to hold it, the next review sends the Reserve's surplus back to the emptiest Garrisons. So the Garrisons give Defenders only while the Wave is short of its target, and once it has the target's living members out, production fills the Garrisons first; a later group drawn from the Garrisons sets out only while the Wave is short of its target by at least the ready count. A swarm whose Garrisons are all at the floor attacks from production alone.
- A Wave is **broken** when fewer than half of all the Defenders that have set out in it are alive and not in a Rout. A broken Wave ends its Objective.
- A Wave that has set out is committed: its members roam in the Objective, it ends only when its Objective ends, and a cell the swarm lost does not replace its Objective. Erasing the claim under it keeps the cell the Objective until the cell is clear; the swarm lays no Filament there, because its Filaments grow only into claimed cells.
- If the Objective ends while a Wave is out and the swarm does not hold the cell, the cell is no candidate for `objective_retry_ticks` (3600 ticks, a minute).
- When the swarm comes to hold the Objective, the `garrison_size` Wave members nearest the cell's centre, ties by simulation identity, are posted to it where they stand. If fewer are alive, all of them are, and the next review fills the rest. The Wave has then completed.
- Every other member of an ended Wave returns to the Muster Cell it set out from, or, if the swarm no longer holds that cell, to the nearest cell of its live ground. It stays out in the Wave, for every rule, until it arrives, and then rejoins the Reserve; with no live ground it rejoins at once.

### Threats and Routs

A **Threat** is a hostile Nanobot or structure in one of the swarm's Held Cells, cut off or not, and the Pursuit Halo surrounds Held Cells. Paint alone makes no Threat. The hostile Nanobots and structures in a contested Objective are Threats to its Wave only, and each hostile structure there accepts every Wave member as a responder. A Wave answers no other Threat, a Wave member may keep answering a Threat that leaves the Objective for the one-cell band around it, and a member returning from an ended Wave answers none. A Rout heads for the nearest safe Held Cell, or with no Held Cell for the nearest safe cell that holds one of the swarm's completed structures.

The Threat projection, Reserve staging and Rout destinations all read the published held ground, so what Defenders protect is defined in one place. The Swarm Tile, a cell under any of a swarm's paint, is no longer used.

### Which hostiles a Defender acts on

A Defender **acts on** a hostile when it fires at it, engages it, counts it toward a Rout, or keeps a Rout going because of it. It acts on a hostile only in these cases and ignores every other, so two Garrisons do not fight across a border, and Workers are safe beside one:

- A Defender out in a Wave, returning members included, acts on every hostile Nanobot, and on a hostile structure only when it stands in the Wave's Objective.
- Any other Defender acts on a hostile that stands in one of its swarm's Held Cells, cut off or not, on the Threat it is answering, and on a hostile Defender out in a Wave.

Among the hostiles a Defender acts on, target priority, response capacity, danger tiers, preemption, cadence and engagement keep ADR 0025's rules. Rout strength sums only the hostile Defenders the Defender acts on; a Rout ends once none of those is within twice the rout radius; and a Rout heads for a cell with no hostile Defender within the rout radius that a posted Defender there would act on. Without published held ground, as in some test apps, every hostile is acted on.

This replaces ADR 0025's rules that a Defender in range fires at every hostile, engages every hostile Defender within twice its attack range, counts every living hostile Defender toward a Rout, and ends a Rout or judges a cell safe by every hostile Defender.

AI Battle statistics and the agent control state report each swarm's Muster Cell; its living Defenders in Garrisons, in the Reserve, gathered in the Muster Cell and out in a Wave, returning ones included; and the Waves it has sent out, and how many of them were broken or completed.

Considered options:

- **Rebalance posts whenever paint or held ground changes.** Repainting would move Defenders at once, so the faster painter would again gain; a five-second review lets changes of plan through without rewarding speed.
- **Level Garrisons to within one Defender.** Moving Defenders between Garrisons that both have one already would cost more moves than the rule needs; without a Reserve, a review moves only the Defenders that fill an empty Garrison.
- **Call a Wave back when its claim is erased.** A quick hand could then pull an attack out the moment before it broke and send it again.
- **Count Wave members against the Reserve target.** Production stops at demand, so no further group could gather behind a Wave that is out.
- **Send a Wave for a single enemy cell at its Garrison's size.** Three Defenders would set out against a Garrison of four with the Held Ground buff, and then three more; `wave_min` sends enough to win.
- **Act on every hostile in range, as ADR 0025 did.** Two swarms' Garrisons along a shared border would fight forever, both sides would keep losing Defenders and Workers to an exchange no one ordered, and attacking would need no Wave. Only a Wave takes the fight into another swarm's ground.
- **Leave Rout endings and safe cells to every hostile Defender.** A Garrison that routed near a border would stay in a Rout while the hostile Garrison across it stood, since the two would always be within twice the rout radius.
- **Set a Wave out at a fixed share of the Wave target, whatever stands in the Objective.** In a 22-minute Standard match against the Expand plan, the player's swarm claimed one or two enemy cells at a time, so its Wave target was `wave_min` and nine Defenders set out as soon as nine had gathered, into a cell where the enemy's own Reserve of 20 to 30 was gathering on its live ground. Six Waves set out and all six were broken; each barred the cell for a minute and the next was drawn from the Garrisons, and the swarm fell from 86 Defenders to 3 in ten minutes with nothing but a claim painted. The enemy, whose Wave target was 44 for its eleven claimed cells, set out once with 33 and took its cell.
- **Draw the Reserve up to the Wave target whatever the Wave's living count, and leave returning members out of it.** With a full Wave out, every review would move Defenders from the Garrisons into a Reserve that cannot set out, down to the floors; and after a failed Wave, a review during the walk back would draw a full target from the Garrisons and the next would send the returners' surplus back, moving up to a Wave target of Defenders twice.
- **Return the Reserve whenever the Objective turns clear.** One hostile Defender wandering in and out of the claimed cell between reviews would make each review pull a Wave target to the Muster Cell or hand it all back.
- **Count a Reserve Defender in a Rout in the Muster Cell as gathered in reports.** A swarm would report a readiness that sets no Wave out, and the status panel would show it to the player.
- **Fill every Garrison before the Reserve, contested Objective or not.** Headless Standard matches in which both swarms claimed a band between their starts found both Objectives contested from minute 6, yet no Wave ever set out: by minute 9 the player held 28 claimed cells, was owed 112 Defenders, had 65, and every one was posted. Filaments are free, so a growing swarm never finishes its Garrisons and would never gather a Reserve or attack.
