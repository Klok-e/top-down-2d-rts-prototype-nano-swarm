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
The game's single automatic controller: a learned policy that observes the current game state except enemy paint, which players cannot see either, and chooses paint and erase edits for its own swarm under the player's intent write rules. Nanobots execute its intent through the same autonomy and gameplay rules as the player swarm.
_Avoid_: AI variant, Nanobot autonomy, scripted assault, direct unit control

**Nanobot**:
An individual autonomous agent within the swarm. It may choose tasks from player intent, but is not a persistent command target.
_Avoid_: Unit, soldier, worker

**Intent Zone**:
A swarm-owned spatial region inside its Swarm-Reachable Map that expresses what kind of work should happen there. Intent is binary per swarm, kind, and location: painting adds only that swarm's orders, erasing removes only its orders, and combat never captures or erases them; unowned paint does not exist. Brushes skip unreachable cells, while programmatic attempts to create them are rejected.
_Avoid_: Group zone, activity zone, command area

**Threat**:
A hostile nanobot or structure physically present in one of a swarm's Held Cells, cut off or not. Paint alone makes no Threat. The Defender answering a Threat acts on it wherever it goes, so a pursuit carries the fight into the Pursuit Halo; a hostile beyond the swarm's border is no Threat, and its Defenders ignore it unless it is out in a Wave. A hostile Defender can attract multiple responders. Other Threats attract one. Danger and proximity determine pursuit priority. The hostiles in a contested Objective are Threats to the swarm's Wave only, each hostile structure there accepts every Wave member, and a Wave that has set out answers no other Threat.
_Avoid_: Defend-zone intruder, recent attacker, hostile nanobot only

**Pursuit Halo**:
The one-cell-wide band surrounding a swarm's Held Cells, including cells that touch only at a corner. It permits an existing defense response to continue briefly outside held ground but does not make nearby hostile entities Threats by itself or constrain Defender travel routes.
_Avoid_: Swarm territory, detection range, unlimited pursuit

**Gather Zone**:
A swarm's intent to extract resources from available deposits, each contributing work once per eligible swarm regardless of painted area; overlapping swarms extract from the same finite resource pool without exclusive ownership or reserved shares. Gather intent persists through depletion, with workers leaving when no useful work remains and returning if resources become available again.
_Avoid_: Mining zone, resource zone

**Resource Deposit**:
A physical map object containing extractable resources for gather work, distinct from the resource kind it contains. It blocks Nanobot movement while the object exists, including when depleted; gathering happens from reachable space outside its footprint.
_Avoid_: Mineral node, mineral patch, resource pile

**Rock Formation**:
Permanent, impassable terrain that shapes base entrances, travel routes, and mineral pockets. Rock Formations cannot be destroyed or harvested and enclose the default map's playable area.
_Avoid_: Destructible rock, Resource Deposit

**Swarm-Reachable Map**:
The connected, traversable area that a swarm can access from its home through permanent Rock Formation geometry. It is fixed when the Scenario starts. An Intent Grid cell belongs to it if any ground inside the cell is reachable with normal body clearance. Within a partially reachable cell, work still requires a reachable position where the nanobot can perform its task.
_Avoid_: Available map, grid bounds, map edge

**Unreachable Target**:
A resource or hostile for which the swarm has no suitable approach on its Swarm-Reachable Map.
_Avoid_: Deferred target, exterior objective, blocked target

**Build Zone**:
A swarm's intent marking space where automatic construction may place support structures, providing placement options without creating construction demand or reserving space. Overlapping swarms may each build in physically free space, subject to structures and construction reservations of every swarm; paint never transfers structure ownership.
_Avoid_: Construction group, builder assignment, manual building placement

**Defend Zone**:
An intent zone whose cells the swarm claims: it grows its Filaments into each claimed cell and keeps it. Each claimed cell asks for Defenders: a Garrison once held, a share of the Reserve while pending. The zone places no Defender itself; paint edits reach posts only at the next review of posts.
_Avoid_: Fighter group, combat squad, attack zone

**Stockpile**:
A local resource buffer automatically created where sustained material flow is needed. Source stockpiles stage gathered resources near deposits; sink stockpiles stage minerals for terminal consumers. Terminal buffers receive minerals only through physical delivery.
_Avoid_: Deposit zone, global storage

**Stockpile Capacity**:
The maximum material a stockpile can hold. It is a local buffer limit, not a global storage cap.
_Avoid_: Stockpile size, global cap

**Source Stockpile**:
A stockpile placed near a resource deposit to receive resources extracted by workers before haulers move them to sink stockpiles or directly to terminal consumers.
_Avoid_: Mining depot, deposit storage

**Sink Stockpile**:
A shared stockpile placed in a Build Zone that stages minerals near Terminal Consumers: it receives minerals from Source Stockpiles and supplies Production Facilities and Power Stations through physical Hauler transport. Terminals may also draw directly from Source Stockpiles, so a sink is planned only where it would shorten deliveries enough to repay its Maintenance. A sink that no longer does receives neither Maintenance nor new material and may decay. Its capacity is tuned apart from Source Stockpiles. It is not a terminal buffer.
_Avoid_: Global storage, base inventory, production facility hopper

**Logistics Leg**:
A Hauler trip that moves minerals from a Source Stockpile to a Sink Stockpile or from either kind of Stockpile to a Terminal Consumer.
_Avoid_: Transport step, conveyor segment

**Logistics Reservation**:
A carrying nanobot's temporary claim on source minerals and destination capacity for one resource movement. A reservation prevents competing assignments but never changes mineral custody, location, or quantity.
_Avoid_: Resource transfer, inventory deduction, delivery

**Power Station**:
A terminal consumer on Build paint that Haulers stock with minerals and that powers its Power Network while it holds them. Each payment for a produced Nanobot comes from the network's station holding the most minerals, and fractions of a mineral carry over on that station. A Power Station other than the Root holds nothing and makes no Filament live.
_Avoid_: Generator, battery

**Filament**:
A one-navigation-cell structure that connects Power Network members and, while live, holds the Intent Grid cell it stands in. A swarm grows its Filaments into a cell along the cheapest path to the cell's growth point, a navigation cell inside its edge fixed by its coordinates and the swarm, so wires branch off one another and end scattered over their cells rather than at their centres. It needs its swarm's Defend paint on that cell; without it, it stops operating and withers, and so does every Filament that reached the Root only through it. A live Filament never ages, and Workers repair it when damaged. A withering one receives no Maintenance and is removed after `wither_ticks` consecutive ticks of withering. The swarm plans Filaments itself and they cost only Worker time; they never block movement and do not count toward Swarm Elimination.
_Avoid_: Power Line, cable, wire, conduit

**Root**:
The Power Station a swarm starts with. A swarm has one Root and never gains another. The Root holds the cell it stands in and makes the Filaments of its Power Network live. Paint does not touch it: it stays operational and keeps receiving Maintenance whatever its swarm paints under it. Its health is `root_health` instead of a structure's ordinary health.
_Avoid_: Core, HQ, home station

**Live**:
A Filament is live while it is operational and belongs to the same Power Network as its swarm's operational Root. A completed Filament that is not live is withering.
_Avoid_: Powered, connected

**Held Cell**:
An Intent Grid cell in which a swarm's Root stands, or one of its Filaments that is live or has been live; a structure stands in the cell that contains its centre. A Filament that has never been live holds nothing. A cell has at most one holder: the swarm that came to hold it first keeps it while it qualifies, and of swarms that first qualify on the same tick, the one with the lower id holds it. Paint never holds a cell.
_Avoid_: Territory, owned cell, Swarm Tile

**Cut off**:
A Held Cell is cut off while neither a live Filament nor the operational Root of its holder stands in it. A cut-off cell is still held.
_Avoid_: Lost, disconnected

**Live ground**:
A swarm's Held Cells that are not cut off.
_Avoid_: Supplied ground, connected ground

**Held Ground buff**:
The attack and defense bonus a Defender has while it stands on its swarm's live ground, set by `held_attack_bonus` and `held_defense_bonus`. It applies on every tick the Defender stands there, and nothing carries over: it ends when the Defender leaves live ground or the ground under it is cut off.
_Avoid_: Charge, aura, ground power

**Claimed cell**:
A cell under a swarm's Defend paint: the swarm is asked to grow into it and keep it. A claimed cell is pending until the swarm holds it. Erasing a claim gives its Filaments up: they wither and are removed unless the claim is repainted in time.
_Avoid_: Owned cell, Swarm Tile

**Garrison**:
The Defenders posted to a cell that is both claimed and held; every such cell is owed `garrison_size` of them, cut off or not. Garrisons fill evenly: no cell gets a second Defender while another has none. They fill before the Reserve, except from the time the Objective is contested until it ends: then the Reserve comes first, up to what the Wave can still take, and while the Objective is contested Garrisons above `garrison_floor` give Defenders to it, the cell nearest the Muster Cell first and among equally near ones the fullest. A posted Defender roams inside its cell, keeps its post through Threat responses and Routs, and returns to it afterwards. Posts change only at a review, every `garrison_review_ticks`, which moves the fewest Defenders that restores these rules: a vacancy takes the nearest Reserve Defender, or with no Reserve the nearest Defender of the fullest Garrison. A player cannot select, address or move a Garrison.
_Avoid_: Squad, guard post, defend group

**Reserve**:
A swarm's Defenders neither posted to a Garrison nor out in a Wave. From the time the Objective is contested until it ends, the Reserve fills before the Garrisons, up to what the Wave can still take: the Wave target less the swarm's living Defenders out in a Wave, returning ones included. While the Objective is contested it draws on Garrisons above `garrison_floor`; while it is clear it keeps what it has; once the Objective ends, or the swarm holds it, the next review sends its surplus to the emptiest Garrisons. While the swarm has an Objective the Reserve travels to the Muster Cell and waits there; otherwise it stages evenly over the swarm's Held Cells, and with no Held Cell each Reserve Defender stays in its current cell.
_Avoid_: Reserve Target, spare Defenders, idle army

**Muster Cell**:
The cell of a swarm's live ground beside its Objective, sharing an edge with it, in which its Reserve gathers: of those with room, at least half their ground clear of rock, the one whose centre is nearest the Root; with none that has room, the roomiest. Ties go by lower row and then lower column. A Reserve Defender not in a Rout counts as gathered when it stands in the Muster Cell, or outside the Objective within a quarter of a cell of its edge: these are the Defenders that set a Wave out, and the count reported to players and agents.
_Avoid_: Rally point, staging cell

**Wave**:
The Defenders that have set out together for a contested Objective. While the Objective is contested, the Reserve gathered in the Muster Cell sets out once it reaches the ready count: `wave_ready_fraction` of the Wave target (`garrison_size` for each of the swarm's pending cells that another swarm holds, at least `wave_min` and at most `wave_cap`), or `wave_odds` times the hostile Defenders it weighs if greater: those standing within two cells of the Objective, counted every tick. `wave_cap` does not limit those odds: the Wave sets out once that many have gathered, however many that is. Later groups of the same size, drawn from production and from Garrisons above `garrison_floor`, join it while it has fewer than `wave_cap` living members. A Wave is committed: it stays in the Objective until the Objective ends, and it is broken once fewer than half of the Defenders that set out in it are alive and not in a Rout. When the swarm comes to hold the Objective, the `garrison_size` members nearest the cell's centre become its Garrison. The other members return to the Muster Cell they set out from, or to the nearest cell of live ground, and stay out in the Wave, for every rule, until they arrive.
_Avoid_: Attack group, assault, push

**Objective**:
The one contested candidate a swarm musters for and sends its Waves to. Its candidates are the pending cells that share an edge with its live ground and that its Filaments could reach. Among the contested candidates, a cell the swarm held and lost comes first, then the cell whose centre is nearest the Root, ties by lower row and then lower column. A swarm with no Objective and no contested candidate has none, and grows into its Growing Cells alone. A later candidate replaces it only if the later one is contested and a cell the swarm lost, the Objective is not, and no Wave has set out for it. An Objective that turns clear stays the Objective and grows like any Growing Cell, its Filaments ending on its growth point. It ends when the swarm holds it, when it stops being a candidate, or when its Wave is broken; erasing the claim under a Wave that has set out keeps the cell the Objective until it is clear. A cell that stopped being the Objective while a Wave was out, and that the swarm does not hold, cannot become the Objective for `objective_retry_ticks`, though it keeps growing if no other swarm holds it. It is contested while a living hostile Defender stands in it or another swarm holds it, and clear otherwise, as it stands each tick; the swarm lays no Filament in a cell another swarm holds, and takes a contested Objective with a Wave.
_Avoid_: Target, attack order

**Growing Cell**:
A candidate that no other swarm holds: the swarm grows into every one at once, contested by a hostile Defender or not, nearest the Root first, each path ending on the cell's growth point. A contested Growing Cell may also be the Objective.
_Avoid_: Expansion target, frontier cell

**Growth**:
How held ground is drawn, in its holder's colour for every viewer, from Held Cells, Filaments and Roots alone and never from paint. Fine threads spread from the Filaments over a newly held cell behind a bright front, light travels outward from the Root along live Filaments, and a cut-off cell loses its light and colour and draws back toward its Filaments as its time runs down. It is decoration: only Filaments and Power Stations exist in the simulation.
_Avoid_: Tint, creep, territory overlay

**Power Network**:
A swarm's completed, operational Power Stations, Filaments and Production Facilities joined through shared Building Footprint edges. A member is powered while its network has a Power Station holding minerals; Production Facilities work only while powered. Only the Filaments of the Root's network are live, so the swarm joins every other group of its members to the Root's network wherever a path over claimed cells it holds exists.
_Avoid_: Grid, power radius

**Terminal Consumer**:
An end-of-chain structure that receives minerals and never serves as a Hauler pickup. Production Facilities, Power Stations, and Planned Structures awaiting their Build Cost are Terminal Consumers. Stockpiles feed later deliveries.
_Avoid_: Sink, consumer building, final destination

**Opponent Swarm**:
A non-player swarm governed by the same intent, production, logistics, maintenance, and Held Ground rules as the player swarm. When automatically controlled, it uses the Strategic Controller to edit only its own intent while shared simulation executes the resulting work.
_Avoid_: Enemy AI faction, scripted attackers

**Swarm Elimination**:
A swarm's loss of its last completed Production Facility, Stockpile, or Power Station. Planned Structures, Filaments, and surviving Nanobots do not prevent elimination.
_Avoid_: Production Collapse, population wipeout, king unit death

**Match Outcome**:
The permanent result established by the first Swarm Elimination: the surviving side wins, or simultaneous elimination is a Draw. Standard presents the result as player Victory, Defeat, or Draw; AI Battle identifies the winning swarm or Draw, and Sandbox has no Match Outcome.
_Avoid_: Production status, recoverability warning

**Automatic Construction**:
The swarm creates needed structures in matching intent paint. Production Facilities and Stockpiles respond to capacity and logistics demand, Power Stations to Power Network demand, and Filaments to claims: they grow into the Objective and rejoin groups cut off from the Root's Power Network. Paint makes a site eligible; demand triggers construction.
_Avoid_: Manual building placement, blueprint palette

**Minimum Category Activation**:
When an intent category has valid work and available eligible nanobots, the swarm should keep at least some work active in that category before letting normal scoring optimize the rest. This makes newly drawn valid intent visibly receive workers quickly without requiring direct unit control. Planned Structures are the exception: they wait while their swarm has upkeep a Worker could take, as the Worker entry describes.
_Avoid_: Manual assignment, hard quota, perfect allocation

**Planned Structure**:
A stable, owner-scoped commitment to build one support structure at one location, persisting when its triggering demand recedes. It remains traversable until clearing for completion and resolves by completion, destruction, or cancellation. Other than a Filament, it is planned only where every Intent Grid cell under its Building Footprint is the swarm's live ground. Loss of the owning swarm's matching intent under any part of its Building Footprint cancels it, as does a cell under it ceasing to be held by the swarm, or a failed final access check. A planned Filament is cancelled when its swarm's Defend paint leaves the cell it stands in or another swarm comes to hold that cell.
_Avoid_: Blueprint, ghost building, construction order

**Build Cost**:
The minerals a Planned Structure must receive before Workers start building it, used up on completion and lost if the plan is cancelled or destroyed. Haulers deliver it, and Workers gathering beside a planned Source Stockpile pay its cost with what they gather.
_Avoid_: Price, construction materials, refund

**Building Footprint**:
The visible world area reserved to a Planned Structure or its completed form, excluding other structures and Resource Deposits. It must be covered by the swarm's matching intent, except a Filament's, which needs Defend paint only on the cell the Filament stands in. Power Network members connect through shared footprint edges. Footprints block Nanobot movement from clearing onward; Filaments stay traversable at every stage.
_Avoid_: Generic sprite size, unit collision

**Structure Clearing**:
The phase after a Planned Structure's construction work in which it bars new entrants while existing occupants leave its Building Footprint. Blocking structures must pass the final access check and clear their footprint to complete. Filaments do not require clearing.
_Avoid_: Forced eviction, instant completion

**Maintenance**:
Worker time that repairs damage and prevents aging structures from collapsing. A structure other than a Filament receives it only while every cell under its Building Footprint is held by its swarm, cut off or not, and loses eligibility if the footprint loses its swarm's matching intent. A structure off held ground keeps operating until it collapses. The Root keeps receiving it whatever its footprint touches. Filaments need Maintenance only when damaged.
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
The exterior space one Nanobot occupies while performing work. Friendly Nanobots may pass through that space during ordinary travel. A Resource Deposit offers a fixed number of Work Positions around its work ring; both assignment and arrival respect that limit. A swarm's Workers use them, and its Gather paint counts them, only while the swarm holds the cell the deposit stands in.

**Dumb Autonomy**:
Nanobots are aware of player-painted intent globally, but execute it through simple scoring rather than optimal assignment. Their limitations create player-facing pressure through congestion, travel time, carrying capacity, production ordering, and over/under-painting rather than through failing to notice commands.
_Avoid_: Perfect allocator, smart commander AI

**Global Intent Awareness**:
All valid player-painted intent can eventually attract eligible nanobots, even when no nanobot currently searches it directly. Awareness may be mediated through regional demand and bounded local decisions rather than every nanobot evaluating every intent cell. Response is weighted by useful work, distance, type fit, local crowding, and current commitments, so nearby or idle nanobots usually respond first.
_Avoid_: Local-only awareness, hidden command radius

**Commitment**:
A nanobot's tendency to finish its current short task before reconsidering player intent. Carrying nanobots complete a valid delivery, carry any remainder on to the nearest destination with room, reroute when a destination becomes invalid, or physically return cargo to a compatible stockpile when no destination can receive it.
_Avoid_: Instant retargeting, hard lock-in

**Nanobot Type**:
A specialization of nanobot with different capabilities or efficiency. The player does not assign individual nanobots to types manually.
_Avoid_: Class, role, group role

**Worker**:
A nanobot type that performs direct work at resource deposits and construction sites, and can carry small resource amounts when needed. Upkeep comes before growth: a Worker goes to a Planned Structure only while its swarm has no structure due for Maintenance that lacks a Worker and no gathering it could take up to the smaller of its Gather Quota and all its Workers but one, so with a plan to work on, one Worker always builds. Work no Worker can take holds none back, so a swarm with no Source Stockpile yet, or with every Work Position taken, builds. Each Planned Structure a Worker can work on now asks for one Worker, however much work it has left.
_Avoid_: Harvester, builder, gatherer

**Hauler**:
A nanobot type specialized for transporting resources between places where resources are produced, needed, stored, or processed. Haulers carry much more than Workers, and take a full load from any pickup that holds one, unloading it at the nearest destinations with room.
_Avoid_: Carrier, transporter

**Resource Logistics**:
Resources move physically through nanobots carrying them. Minerals remain swarm-owned while in cargo, so transport changes custody and location but not total quantity; consumption or destruction of a loaded nanobot removes minerals from the swarm.
_Avoid_: Global stockpile, teleporting resources

**Logistics Corridor**:
A player-painted movement intent for Haulers that encourages resource transport along a path between Stockpiles, Production Facilities, and Power Stations. Owned Corridor cells apply a fixed route bias; their shape defines the preferred path, while cells without that swarm's Corridor paint give no benefit. Corridors do not create resource tasks by themselves and are special Hauler guidance, not general direct movement commands.
_Avoid_: Road, waypoint chain, manual route

**Transit Overlap**:
Shared space between Nanobots of the same swarm during ordinary travel or departure from Structure Clearing, including when a traveller passes an idle or working friend.

**Traffic Penalty**:
A soft route cost based on paths other Nanobots in the same swarm are currently following. A busy route remains usable.

**Defender**:
A nanobot that protects its swarm by pursuing Threats in its swarm's Held Cells and their Pursuit Halo. It acts on a hostile, that is fires at it, engages it and counts it toward a Rout, only when the hostile stands in one of its swarm's Held Cells, is the Threat it is answering, or is a Defender out in a Wave; a Defender out in a Wave acts on every hostile Nanobot, and on a hostile structure only in its Wave's Objective. A Defender in the Reserve while its swarm's Objective is contested is mustering, and also acts on a hostile mustering Defender, so two Reserves gathering for each other fight when they meet. It ignores every other hostile, so two Garrisons do not fight across a border and Workers are safe beside one. It holds a fighting distance from nearby hostile Defenders it acts on and otherwise, when free, roams in its Garrison's cell or in its Wave's Objective, or moves with the Reserve. It has the Held Ground buff while it stands on its swarm's live ground.
_Avoid_: Fighter, soldier, combat unit

**Rout**:
A Defender's sustained retreat from a locally stronger hostile force to the nearest safe Held Cell of its swarm, or with no Held Cell to the nearest safe cell with one of its swarm's completed structures. It releases its pursuit response but keeps its Garrison post, and rejoins defense once its minimum retreat time and clearance conditions are met.
_Avoid_: elimination

**Work Backlog**:
One-off work a swarm has queued: Planned Structures to build, structures to maintain, minerals owed to Terminal Consumers, and stock short of the Reserve Target. Population Demand sizes it by the time it takes to clear, unlike the steady flows that the Gather and Haul Quotas cover.
_Avoid_: Temporary demand, transient demand, work queue

**Population Demand**:
The per-Nanobot-Type capacity justified by actionable workload: Workers cover the Gather Quota and the Work Backlog's construction and Maintenance, Haulers cover the Haul Quota or the Work Backlog's owed minerals, whichever needs more, and Defender demand is the Garrisons owed to the swarm's claimed and held cells, plus a Reserve target of `garrison_size` for each pending cell or while the Objective is contested what its Wave needs (the Wave target, or `wave_odds` times the hostile Defenders its Wave weighs if greater), whichever is greater, plus the living members of a Wave that is out; or its active Threat count if that is greater; paint of other kinds asks for no Defenders. A facility starts production only for a shortage. Every swarm serves the greatest relative shortage among Workers and Haulers before any Defender shortage, breaking equal ratios by the larger missing count and then stable type order; existing and committed capacity counts only for its own type, excess nanobots remain, and a pending Production Facility may increase Worker demand.
_Avoid_: Population cap, unit quota

**Income**:
The minerals per second a swarm's Workers gather from Resource Deposits.
_Avoid_: Mineral production, mining rate

**Spending Capacity**:
The mineral rate a swarm would spend if its operational Production Facilities with demand to serve produced their current or needed Nanobot Types continuously, including production power costs.
_Avoid_: Expenditure, consumption rate, burn rate

**Reserve Target**:
The stockpiled minerals a swarm aims to hold: a tuned number of seconds of its Spending Capacity. Only Source and Sink Stockpiles count toward it, each by how soon its minerals could reach the nearest Production Facility or Power Station: in full within the reserve horizon, in part beyond it. Minerals in Terminal Consumers or cargo are already committed.
_Avoid_: Mineral reserve, bank, buffer target

**Gather Quota**:
The number of Workers a swarm needs for gathering to cover its Spending Capacity and close the gap to its Reserve Target. It includes one Worker per eligible Gather-painted Resource Deposit, with additional quota limited by Work Positions and Source Stockpile room.
_Avoid_: Gather demand, worker cap

**Spare Gathering**:
Gathering done by existing Workers available after the swarm has staffed quota gathering, construction, and Maintenance.

**Haul Quota**:
The number of Haulers a swarm wants so they can deliver the minerals it has to its terminals: its income plus stock above its Reserve Target, at most its Spending Capacity, divided by what one busy Hauler has been delivering. It grows past the most Haulers whose addition raised delivery only in small steps, and only while further additions keep raising delivery on average. Added Haulers that fail while its Production Facilities wait for minerals in their hoppers, with its stock above the Reserve Target, are judged once more, once each time the facilities start waiting. The Work Backlog's owed minerals still demand Haulers when they need more than the quota.
_Avoid_: Hauler cap, haul demand

**Production Pressure**:
Evidence that a swarm can run another Production Facility: every operational facility has produced without a break for a tuned time while its Gather-painted Resource Deposits have room for the Workers one more facility needs, or no facility is operational and the swarm must recover.
_Avoid_: Build-zone size, instantaneous deficit

**Production Facility**:
A swarm-owned terminal support structure that consumes delivered resources and automatically fills its swarm's typed Population Demand. Defenders have their own mineral cost and production time. A facility finishes funded work and idles when there is no further demand. While powered and producing or waiting to produce, it accepts Logistics Reservations beyond its input buffer, covering what it consumes while a delivery is under way, as recent deliveries took, and at least one production cycle. Those Haulers wait for room to unload. Production Pressure may create one unfinished expansion commitment per swarm; capacity is reassessed after that commitment completes or is lost.
_Avoid_: Barracks, factory queue, manual spawner
