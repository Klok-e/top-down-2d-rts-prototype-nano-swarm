---
status: accepted
---

# Hold ground with Filaments that grow from a Root

A Standard match gave the player few decisions that mattered: paint was free, a swarm could run several Production Facilities from one painted cell, and the neutral Resource Deposits played no part. Ground becomes something a swarm grows over, pays for and can lose: a swarm holds the Intent Grid cells its Filaments stand in, as long as they lead back to the Power Station it started with (#166).

## Decision

### The Root

A swarm's **Root** is the Power Station it starts with. A swarm has one Root and never gains another. Paint does not touch the Root: it stays operational and keeps receiving Maintenance whatever its swarm paints under it. It has `root_health` (3000) in place of a structure's ordinary health, so a dozen Defenders need about half a minute to destroy it where an ordinary structure lasts a second.

### Held Cells

A structure **stands in** the Intent Grid cell that contains its centre.

- A Filament is **live** while it is operational and belongs to the same Power Network as its swarm's operational Root. A completed Filament that is not live is **withering**.
- A swarm **holds** a cell in which its Root stands, or one of its Filaments that is live or has been live. A Filament that has never been live holds nothing.
- A Held Cell is **cut off** while neither a live Filament nor the operational Root of its holder stands in it. A cut-off cell is still held. A swarm's **live ground** is its Held Cells that are not cut off.
- A cell has at most one holder. The swarm that came to hold it first keeps it while it qualifies; of swarms that first qualify on the same tick, the one with the lower id holds it.

Held ground is computed once per fixed tick, right after the Power Networks, and published in one place that every reader uses. AI Battle statistics and the agent control state report each swarm's Held Cells and cut-off cells. The paint overlay tints each Held Cell in its holder's colour at every zoom, for every viewer and both swarms, from held ground alone and never from paint, so a player sees the Opponent Swarm's ground without seeing its paint.

Held ground is reported and drawn before any rule depends on it: withering Filaments stay, Filaments keep their Build paint, and planning, building, Defenders and the start of a match are unchanged.

### Filaments stand on claims

Defend paint is a claim: grow into this cell and keep it. A cell under a swarm's Defend paint is **claimed**, and **pending** until the swarm holds it.

- A Filament needs its swarm's Defend paint on the cell it stands in, in place of Build paint under its whole Building Footprint; Power Stations stay on Build paint. A Filament without that paint stops operating at once, so it and every Filament that reached the Root only through it wither. Repainting makes it operational again.
- A Filament that has withered for `wither_ticks` (3600) consecutive ticks is removed; the count starts again whenever it is live. A withering Filament receives no Maintenance.
- A cell has one holder. A swarm plans no Filament in a cell another swarm holds; a planned Filament in a cell another swarm holds is cancelled, and a Filament there that has never been live is removed.

Held ground is published at the end of each fixed tick, after the tick's construction, combat and collapses, from Power Networks recomputed at that point; the Power Networks that combat and production read mid-tick stay where they are. A new session publishes its ground as it is populated, so no reader sees the previous match's ground or a new match without ground.

### Filament planning

Every 100 milliseconds the swarm plans Filaments by two rules, both with the existing path search: the cheapest four-connected path over free navigation cells, own built and planned Filaments free to reuse, built and planned members counting as connected, and all new Filaments of a path planned at once.

- **Rejoin.** Every connected group of the swarm's Filaments, Power Stations, Production Facilities and Chargers outside the Root's Power Network is joined to it. New Filaments of the path stand only in cells the swarm claims and holds, cut off or not. A Production Facility or Charger on live ground that no path can join, in a group without a Power Station, gets a Power Station beside it.
- **Grow.** While no other swarm holds the Objective, the swarm plans the path from its live Filaments or its Root to the navigation cell standing in the Objective that is nearest the Objective's centre among those a path reaches. New Filaments stand only in claimed cells the swarm holds or the Objective. A cell the swarm's own Filament already occupies counts as free, so a path already planned is not extended.
- A planned Filament is cancelled when its swarm's Defend paint leaves its cell, not when a hostile Defender enters the Objective or another cell becomes the Objective.
- A further Power Station follows a network that was full and then short within `power_shortfall_ticks` (5400), which replaces the Charge cycle as that window.
- Filaments cost no minerals: `filament_cost` is 0.

### Claims and the Objective

A pending cell is a **candidate** while it shares an edge with the swarm's live ground and the Grow rule could reach a free navigation cell standing in it if the cell were clear. The **Objective** is chosen among candidates: first a cell the swarm held and lost, then the cell whose centre is nearest the Root, ties by lower row and then lower column. It ends when the swarm holds it or it stops being a candidate. A later candidate does not replace it, except that a lost cell replaces an Objective that is not one. The Objective is **contested** while a living hostile Defender stands in it or another swarm holds it. A contested Objective that another swarm holds waits: the swarm grows into it only once that swarm's Filaments there are gone.

### Start of a match

Each swarm starts holding three cells: its home cell, where its starting Production Facility stands; its home deposit's cell; and the **link cell** between them, the one of the two cells sharing an edge with both that needs fewer starting Filaments, ties by lower row and then lower column. The starting Filaments are laid as the Grow rule would lay them, from the Root into the link cell and from there into the home deposit's cell, and are free like the other starting structures. The swarm claims those three cells and the home flank cell, the second cell with Build paint; Build covers the home and flank cells and Gather the home deposit's cell. The flank cell starts pending, so the first growth of a match needs no input. Sandbox and both AI Battle layouts start the same way.

AI Battle statistics and the agent control state report each swarm's claimed and pending cells, and its Objective and whether it is contested.

Considered options:

- **Any Power Station makes Filaments live.** A station planned beside a distant Stockpile would let that ground survive every cut, and thin ground would be as safe as wide ground.
- **A Held Cell is lost the moment it is cut off.** A cut is then a loss rather than a disadvantage, and ground one cell wide could never be saved by rejoining it.
- **A Filament needs paint under its whole footprint.** A cell is 512 units wide and a navigation cell 72, so most cell edges cut through navigation cells, and erasing one claim would wither the Filaments of the cell beside it.
- **Filaments cost minerals.** Each Planned Structure takes its own delivery, and ground that needs seven or eight Filaments a cell would starve production.

### Drawing held ground

Held ground is drawn as a growth under the paint, in place of the tint above: threads spread from a swarm's Filaments over each Held Cell, light travels outward from the Root along live Filaments, and a cut-off cell pales and draws back toward its Filaments over `wither_ticks`. The picture follows the simulation clock and the tick at which each cell was last held, cut off or rejoined, so a paused, fast or headless game draws the same growth for the same state. Its data covers the scenario's map and is rebuilt only when held ground or a Power Network member changes. Paint is drawn against its own swarm's ground so that it never tints the growth: on held ground a claim all but disappears and Gather and Build keep only an outline and a mark of their kind, a pending claim is hatched, and Gather and Build where the swarm holds nothing are grey and dashed.
