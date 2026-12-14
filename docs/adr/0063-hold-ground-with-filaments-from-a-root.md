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

### Building and gathering on held ground

Building and gathering follow held ground (#166).

- A Planned Structure other than a Filament is created only where every Intent Grid cell under its Building Footprint is live ground of its swarm. This is added to the paint, demand and construction access conditions of Production Facilities, Source and Sink Stockpiles, Chargers and Power Stations, each planner applying it to the cells it chooses sites from.
- Such a plan is cancelled when a cell under its footprint stops being held by its swarm, and its delivered Build Cost is lost, as on paint loss. A cut-off cell is still held, so a cut cancels nothing; a plan stands on live ground when it is planned and on held ground after.
- A completed structure other than a Filament receives Maintenance only while every cell under its footprint is held by its swarm, cut off or not. A visit under way ends when the ground is lost. The structure keeps operating until it collapses, about seventy seconds after its last Maintenance with the shipped values. The Root keeps its Maintenance whatever its footprint touches.
- A swarm's Workers extract from a Resource Deposit, and its Gather paint counts the deposit's Work Positions, only while the swarm holds the cell the deposit stands in. A Worker on its way or extracting when the cell is lost stops and delivers what it carries.
- A swarm's existing Sinks keep being judged against its Build paint in held cells, cut off or not; only a new Sink needs live ground.
- Where held ground is not simulated, which is an app without the Power Plugin, these rules admit everything, as power rules do without Power Networks.
- Until slice 3 removes Chargers, a Charger follows the same rules as the other structures.

Considered options:

- **Cancel a plan when its cell is cut off.** A cut then costs the plans of its cell as well as its strength, and a plan could not wait out a gap that rejoins within seconds.
- **Require live ground for Maintenance.** A cut would stop Maintenance at once, so a structure would collapse about a minute after a cut that Filaments can still repair, and the minute the spec gives to retake a lost cell would shrink to the cut's duration.

