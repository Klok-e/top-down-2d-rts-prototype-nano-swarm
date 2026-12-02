# Nano Swarm

Nano Swarm is a top-down RTS prototype about steering a population of autonomous nanobots through spatial intent rather than managing fixed unit groups.

## Language

**Scenario**:
A complete starting setup defining terrain, Resource Deposits, starting swarms, controller behavior, and match outcome rules. Standard pairs the player with an advancing Opponent Swarm, Sandbox omits the opponent and match outcomes, and AI Battle pairs two automatically controlled swarms.
_Avoid_: Saved game, map only

**AI Battle**:
A spectator scenario in which two swarms governed by the Strategic Controller battle from balanced Standard or Flanks starts, exercising shared nanobot autonomy without player-painted intervention. It reveals economy, combat, finishing, geographic sensitivity, and regressions without comparing controller policies; the first Swarm Elimination ends the battle and its statistics collection, even if the simulation continues afterward.
_Avoid_: Controller comparison, scripted-policy benchmark, player-versus-AI match

**Swarm**:
The full population of nanobots belonging to one side, steered by a player or an automatic controller. It has no fixed subgroups; intent is expressed through zones and tasks that eligible nanobots self-assign to.
_Avoid_: Group, squad, unit group

**Strategic Controller**:
The game's single automatic controller, with full knowledge of the current game state, that adapts its own swarm's Intent Allocation to maintain an economy, attack, and respond to changing conditions. Nanobots execute its intent through the same autonomy and gameplay rules as the player swarm.
_Avoid_: AI variant, opponent policy, Nanobot autonomy, scripted assault, direct unit control

**Intent Plan**:
A Strategic Controller's coordinated arrangement of Gather, Build, Defend, and Corridor intent across its Swarm-Reachable Map. It expresses intended economic, support, and combat work without assigning individual Nanobots; paint outside that map is removed at the next review.
_Avoid_: Build order, squad orders

**Frontline**:
The Strategic Controller's bounded block of Defend paint where its army gathers: at the Supply Edge toward its military objective, or on the target during a Strike.
_Avoid_: Staging Point, front width

**Supply Edge**:
The cell nearest a swarm's military objective among those within Charger reach, a tuned path distance, of its operational Chargers; before its first Charger, cells beside a stocked depot count instead. Defenders staged there keep their trips to recharge short.
_Avoid_: Front line, Charger range

**Strike**:
A Strategic Controller attack beyond its Supply Edge, sized to the Charge its army carries, that ends when that Charge is spent or the army is beaten.
_Avoid_: Raid, assault wave

**Nanobot**:
An individual autonomous agent within the swarm. It may choose tasks from player intent, but is not a persistent command target.
_Avoid_: Unit, soldier, worker

**Intent Zone**:
A swarm-owned spatial region inside its Swarm-Reachable Map that expresses what kind of work should happen there. Intent is binary per swarm, kind, and location: painting adds only that swarm's orders, erasing removes only its orders, and combat never captures or erases them; unowned paint does not exist. Brushes skip unreachable cells, while programmatic attempts to create them are rejected.
_Avoid_: Group zone, activity zone, command area

**Swarm Tile**:
A cell containing at least one intent layer owned by a swarm. Independent paint of the same or different kinds can make the cell territory for multiple swarms, counting once for each swarm.
_Avoid_: Visible intent cell, occupied cell, shared intent cell

**Threat**:
A hostile nanobot or structure physically present on a Swarm Tile. A hostile Defender can attract multiple responders. Other Threats attract one. Danger and proximity determine pursuit priority.
_Avoid_: Defend-zone intruder, recent attacker, hostile nanobot only

**Pursuit Halo**:
The one-cell-wide band surrounding Swarm Tiles, including cells that touch only at a corner. It permits an existing defense response to continue briefly outside swarm territory but does not make nearby hostile entities Threats by itself or constrain Defender travel routes.
_Avoid_: Swarm territory, detection range, unlimited pursuit

**Gather Zone**:
A swarm's intent to extract resources from available deposits, each contributing work once per eligible swarm regardless of painted area; overlapping swarms extract from the same finite resource pool without exclusive ownership or reserved shares. Gather intent persists through depletion, with workers leaving when no useful work remains and returning if resources become available again.
_Avoid_: Mining zone, resource zone

**Resource Deposit**:
A physical map object containing extractable resources for gather work, distinct from the resource kind it contains. It blocks Nanobot movement while the object exists, including when depleted; gathering happens from reachable space outside its footprint.
_Avoid_: Mineral node, mineral patch, resource pile

**Owned Resource Deposit**:
A Resource Deposit a Strategic Controller commits to mining and supporting across reviews. Ownership describes its swarm’s economic intent, and neutral deposits remain open to any swarm that can reach them.
_Avoid_: Captured territory, exclusive mining rights

**Mine Saturation**:
An Owned Resource Deposit is saturated when Workers use all the gathering capacity its Source Stockpiles can sustain, within the number of Workers who fit around the deposit.
_Avoid_: Full work ring, full Source Stockpile

**Rock Formation**:
Permanent, impassable terrain that shapes base entrances, travel routes, and mineral pockets. Rock Formations cannot be destroyed or harvested and enclose the default map's playable area.
_Avoid_: Destructible rock, Resource Deposit

**Swarm-Reachable Map**:
The connected, traversable area that a swarm can access from its home through permanent Rock Formation geometry. It is fixed when the Scenario starts. An Intent Grid cell belongs to it if any ground inside the cell is reachable with normal body clearance. Within a partially reachable cell, work still requires a reachable position where the nanobot can perform its task.
_Avoid_: Available map, grid bounds, map edge

**Unreachable Target**:
A resource or hostile for which the swarm has no suitable approach on its Swarm-Reachable Map. The Strategic Controller excludes it from objectives, including when another part of its cell is reachable.
_Avoid_: Deferred target, exterior objective, blocked target

**Build Zone**:
A swarm's intent marking space where automatic construction may place support structures, providing placement options without creating construction demand or reserving space. Overlapping swarms may each build in physically free space, subject to structures and construction reservations of every swarm; paint never transfers structure ownership.
_Avoid_: Construction group, builder assignment, manual building placement

**Defend Zone**:
An intent zone that distributes available Defenders at equal density and supports continuous density-driven, procedural roaming within and between its cells. It positions rather than bounds defense or creates population demand: Threats override staging, paint changes rebalance the cohort, and fallback staging uses Swarm Tiles or current cells.
_Avoid_: Fighter group, combat squad, attack zone

**Stockpile**:
A local resource buffer automatically created where sustained material flow is needed. Source stockpiles stage gathered resources near deposits; sink stockpiles stage minerals for terminal consumers. Terminal buffers receive minerals only through physical hauler delivery.
_Avoid_: Deposit zone, global storage

**Stockpile Capacity**:
The maximum material a stockpile can hold. It is a local buffer limit, not a global storage cap.
_Avoid_: Stockpile size, global cap

**Source Stockpile**:
A stockpile placed near a resource deposit to receive resources extracted by workers before haulers move them to sink stockpiles or directly to terminal consumers.
_Avoid_: Mining depot, deposit storage

**Sink Stockpile**:
A shared stockpile placed in a build zone that stages material near terminal consumers: it receives material from source stockpiles and may supply both production facilities and chargers through physical hauler transport. Terminals may also draw directly from source stockpiles, so a production facility gets a sink only where it would shorten deliveries enough to repay its Maintenance; a sink that no longer does receives neither Maintenance nor new material and may decay. Its capacity is tuned apart from Source Stockpiles. It is not a terminal buffer.
_Avoid_: Global storage, base inventory, production facility hopper

**Logistics Leg**:
A Hauler trip that moves minerals from a Source Stockpile to a Sink Stockpile or from either kind of Stockpile to a Terminal Consumer.
_Avoid_: Transport step, conveyor segment

**Logistics Reservation**:
A carrying nanobot's temporary claim on source minerals and destination capacity for one resource movement. A reservation prevents competing assignments but never changes mineral custody, location, or quantity.
_Avoid_: Resource transfer, inventory deduction, delivery

**Charge**:
A Defender sustain resource restored by an operational, supplied Charger in owned Defend paint. Admitted Defenders seek the earliest first recharge pulse by a navigable route. A reachable Charger can restore Charge after depletion. Admission is capacity-limited and releases any Threat response. Accepted rotations may finish after casualties reduce the cap. Weakened engaged Defenders disengage and hold outside the front while awaiting admission. Recharged Defenders re-enter current allocation.
_Avoid_: Ammo, mana, stamina

**Charger**:
A terminal consumer whose finite local mineral buffer restores Charge for its swarm while it is operational, supplied, and inside owned Defend paint. Unattended valid Chargers receive no Maintenance and may decay.
_Avoid_: Charge stockpile, instant resupply, resource sink

**Terminal Consumer**:
An end-of-chain structure that only receives material and never serves as a hauler source. Production facilities and chargers are terminals; stockpiles are not, even when a sink stockpile is the source for the next leg.
_Avoid_: Sink, consumer building, final destination

**Opponent Swarm**:
A non-player swarm governed by the same intent, production, logistics, maintenance, and Charge rules as the player swarm. When automatically controlled, it uses the Strategic Controller to edit only its own intent while shared simulation executes the resulting work.
_Avoid_: Enemy AI faction, scripted attackers

**Swarm Elimination**:
A swarm's loss of all its completed structures, excluding Planned Structures. Any surviving Production Facility, Stockpile, or Charger prevents elimination regardless of production or recovery potential; surviving Nanobots do not.
_Avoid_: Production Collapse, population wipeout, king unit death

**Match Outcome**:
The permanent result established by the first Swarm Elimination: the surviving side wins, or simultaneous elimination is a Draw. Standard presents the result as player Victory, Defeat, or Draw; AI Battle identifies the winning swarm or Draw, and Sandbox has no Match Outcome.
_Avoid_: Production status, recoverability warning

**Automatic Construction**:
The swarm creates needed structures from demand pressure rather than direct player placement. Production facilities, stockpiles, chargers, and similar support structures emerge inside or near matching intent paint when existing capacity is too busy for current intent. Painting a Build Zone alone does not create a structure; there must be active demand for the resulting support structure.
_Avoid_: Manual building placement, blueprint palette

**Minimum Category Activation**:
When an intent category has valid work and available eligible nanobots, the swarm should keep at least some work active in that category before letting normal scoring optimize the rest. This makes newly drawn valid intent visibly receive workers quickly without requiring direct unit control.
_Avoid_: Manual assignment, hard quota, perfect allocation

**Planned Structure**:
A stable, owner-scoped commitment to build one support structure at one location, persisting when its triggering demand recedes. It remains traversable until clearing for completion and resolves by completion, destruction, or cancellation. Loss of the owning swarm's matching intent under any part of its Building Footprint cancels it, as does a failed final access check.
_Avoid_: Blueprint, ghost building, construction order

**Building Footprint**:
The visible world area reserved by a planned or completed support structure, identical for both forms and excluding overlap with other structures or Resource Deposits. Completed footprints block Nanobot movement; Planned Structures allow passage until clearing, and transient Nanobot occupancy is handled by clearing rather than placement exclusion.
_Avoid_: Generic sprite size, unit collision

**Structure Clearing**:
The phase after construction work and access validation in which a Planned Structure bars new entrants while existing occupants leave its Building Footprint. It becomes operational only after the footprint is empty.
_Avoid_: Forced eviction, instant completion

**Maintenance**:
Ongoing worker time required to prevent structure collapse. A completed structure can operate and receive Maintenance while it has positive health and its Building Footprint is covered by its swarm's matching intent. Without that paint it remains standing and ages without Maintenance, and can resume operation and Maintenance if repainted before collapse.
_Avoid_: Permanent buildings, fire-and-forget construction

**Overlapping Intent**:
Independent intent zones covering the same space, including the same kind owned by different swarms. Each swarm acts on its own orders through autonomous allocation; overlap neither merges ownership nor creates a capture contest.
_Avoid_: Exclusive zones, Defend Contest, shared unowned paint

**Intent Allocation**:
The moment-to-moment act of steering the swarm by adjusting intent zone placement and size; players do not prioritize individual tasks or control population composition directly. Autonomous allocation weighs useful work, distance, type fit, crowding, and commitments, making Intent Allocation the primary player skill rather than individual nanobot management.
_Avoid_: Unit micro, direct control

**Soft Work Slot**:
A limited amount of useful work available at a resource, build site, or threat. Extra nanobots are less useful and may wait, crowd, or choose other work, but are not strictly forbidden from being nearby.
_Avoid_: Hard assignment slot, infinite work stack

**Work Position**:
The exterior space one Nanobot occupies while performing work. Friendly Nanobots may pass through that space during ordinary travel.

**Dumb Autonomy**:
Nanobots are aware of player-painted intent globally, but execute it through simple scoring rather than optimal assignment. Their limitations create player-facing pressure through congestion, travel time, carrying capacity, production ordering, and over/under-painting rather than through failing to notice commands.
_Avoid_: Perfect allocator, smart commander AI

**Global Intent Awareness**:
All valid player-painted intent can eventually attract eligible nanobots, even when no nanobot currently searches it directly. Awareness may be mediated through regional demand and bounded local decisions rather than every nanobot evaluating every intent cell. Response is weighted by useful work, distance, type fit, local crowding, and current commitments, so nearby or idle nanobots usually respond first.
_Avoid_: Local-only awareness, hidden command radius

**Commitment**:
A nanobot's tendency to finish its current short task before reconsidering player intent. Carrying nanobots complete a valid delivery, reroute when a destination becomes invalid, or physically return cargo to a compatible stockpile when no destination can receive it.
_Avoid_: Instant retargeting, hard lock-in

**Nanobot Type**:
A specialization of nanobot with different capabilities or efficiency. The player does not assign individual nanobots to types manually.
_Avoid_: Class, role, group role

**Worker**:
A nanobot type that performs direct work at resource deposits and construction sites, and can carry small resource amounts when needed.
_Avoid_: Harvester, builder, gatherer

**Hauler**:
A nanobot type specialized for transporting resources between places where resources are produced, needed, stored, or processed. Haulers carry much more than workers.
_Avoid_: Carrier, transporter

**Resource Logistics**:
Resources move physically through nanobots carrying them. Minerals remain swarm-owned while in cargo, so transport changes custody and location but not total quantity; consumption or destruction of a loaded nanobot removes minerals from the swarm.
_Avoid_: Global stockpile, teleporting resources

**Logistics Corridor**:
A player-painted movement intent for haulers that encourages resource transport along a path between stockpiles, facilities, chargers, or other resource needs. Owned Corridor cells apply a fixed route bias; their shape defines the preferred path, while cells without that swarm's Corridor paint give no benefit. Corridors do not create resource tasks by themselves and are special hauler guidance, not general direct movement commands.
_Avoid_: Road, waypoint chain, manual route

**Transit Overlap**:
Shared space between Nanobots of the same swarm during ordinary travel or departure from Structure Clearing, including when a traveller passes an idle or working friend.

**Traffic Penalty**:
A soft route cost based on paths other Nanobots in the same swarm are currently following. A busy route remains usable.

**Defender**:
A nanobot that protects its swarm by firing on nearby hostiles and pursuing Threats across Swarm Tiles and their Pursuit Halo. It holds a fighting distance from nearby hostile Defenders and otherwise stages and roams in Defend Zones when free.
_Avoid_: Fighter, soldier, combat unit

**Rout**:
A Defender's sustained retreat from a locally stronger hostile force to a safe Defend cell or Swarm Tile. It releases its pursuit response and rejoins defense once its minimum retreat time and clearance conditions are met.
_Avoid_: Charger rotation, elimination

**Population Demand**:
The per-Nanobot-Type capacity justified by actionable workload: the Gather Quota plus construction and maintenance require Workers, physical transport requires Haulers, and Defender demand is the greater of half the swarm's unique Swarm Tile count rounded up and its active Threat count. Every swarm serves its greatest relative shortage, breaking equal ratios by the larger missing count and then stable type order; existing and committed capacity counts only for its own type, excess nanobots remain, and a pending Production Facility may increase Worker demand but never justifies another facility.
_Avoid_: Population cap, unit quota

**Surplus Growth**:
The Strategic Controller's addition of Corridor territory on its own side of the map while minerals bank up and its Defenders keep pace with demand, which raises Defender Population Demand. The territory contracts when the bank runs low while production is busy.
_Avoid_: Frontline widening, facility expansion

**Spending Capacity**:
The mineral rate a swarm would spend if every Production Facility with unmet Population Demand produced continuously and its Defenders kept recharging at their recent rate. Until that rate is known, or when Charger supply limits it, every Defender's full charge upkeep counts instead.
_Avoid_: Expenditure, consumption rate, burn rate

**Reserve Target**:
The stockpiled minerals a swarm aims to hold: a tuned number of seconds of its Spending Capacity. Only Source and Sink Stockpiles count toward it, each by how soon its minerals could reach the swarm's nearest Production Facility or Charger: in full within the reserve horizon, in part beyond it. Minerals in Chargers, facility hoppers, or cargo are already committed.
_Avoid_: Mineral reserve, bank, buffer target

**Gather Quota**:
The number of Workers a swarm needs for gathering to cover its Spending Capacity and close the gap to its Reserve Target. It includes one Worker per eligible Gather-painted Resource Deposit, with additional quota limited by Work Positions and Source Stockpile room.
_Avoid_: Gather demand, worker cap

**Spare Gathering**:
Gathering done by existing Workers available after the swarm has staffed quota gathering, construction, and Maintenance.

**Haul Quota**:
The number of Haulers a swarm wants so they can deliver the minerals it has to its terminals: its income plus stock above its Reserve Target, at most its Spending Capacity, divided by what one busy Hauler has been delivering. It grows past the most Haulers whose addition raised delivery only in small steps, and only while further additions keep raising delivery on average. Pickup trips still demand Haulers when they need more than the quota.
_Avoid_: Hauler cap, haul demand

**Production Pressure**:
Evidence that unmet Population Demand warrants another Production Facility. It comes from sustained funded production and spare mineral delivery capacity, or from a swarm's need to recover when no Production Facility is operational.
_Avoid_: Build-zone size, instantaneous deficit

**Production Facility**:
A swarm-owned terminal support structure that consumes delivered resources and automatically fills its swarm's typed Population Demand. While producing or awaiting demand it accepts Logistics Reservations beyond its input buffer, covering what it consumes while a delivery is under way, as recent deliveries took, and at least one production cycle, and those Haulers wait for room to unload. Production Pressure may create one unfinished expansion commitment per swarm; capacity is reassessed after that commitment completes or is lost.
_Avoid_: Barracks, factory queue, manual spawner
