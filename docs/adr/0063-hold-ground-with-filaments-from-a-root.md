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

Considered options:

- **Any Power Station makes Filaments live.** A station planned beside a distant Stockpile would let that ground survive every cut, and thin ground would be as safe as wide ground.
- **A Held Cell is lost the moment it is cut off.** A cut is then a loss rather than a disadvantage, and ground one cell wide could never be saved by rejoining it.

### Drawing held ground

Held ground is drawn as a growth under the paint, in place of the tint above: threads spread from a swarm's Filaments over each Held Cell, light travels outward from the Root along live Filaments, and a cut-off cell pales and draws back toward its Filaments over the default `wither_ticks`. The picture follows the simulation clock and the tick at which each cell was last held, cut off or rejoined, so a paused, fast or headless game draws the same growth for the same state. Its data covers the scenario's map and is rebuilt only when held ground or a Power Network member changes.
