# Nano Swarm

Nano Swarm is a top-down RTS prototype about steering a population of autonomous nanobots by claiming ground rather than managing fixed unit groups.

## Language

**Scenario**:
A complete starting setup defining terrain, Resource Deposits, starting swarms, controller behavior, and match outcome rules. Standard pairs the player with an advancing Opponent Swarm, Sandbox omits the opponent and match outcomes, and AI Battle pairs two automatically controlled swarms.
_Avoid_: Saved game, map only

**AI Battle**:
A spectator scenario in which two swarms governed by the Strategic Controller battle from balanced Standard or Flanks starts, exercising shared nanobot autonomy without a player's claims. It reveals economy, combat, finishing, geographic sensitivity, and regressions without comparing controller policies; the first Swarm Elimination ends the battle and its statistics collection, even if the simulation continues afterward.
_Avoid_: Controller comparison, scripted-policy benchmark, player-versus-AI match

**Watched Session**:
A session nobody plays, an AI Battle or a replay, which its viewer can pause or run at 2, 4, 8 or 16 times the speed of a played match. The speed decides when fixed ticks run, never what they do, so the match is the same at every speed. Where the machine cannot keep up, the match slows evenly and the Match Clock shows the speed it reaches.
_Avoid_: Spectator mode, fast-forward

**Match Clock**:
The simulated time of the current match in minutes and seconds, shown at the top right in every session, with the speed beside it in a Watched Session.
_Avoid_: Timer, wall-clock time

**Swarm**:
The full population of nanobots belonging to one side, steered by a player or an automatic controller. It has no fixed subgroups; its claims create work that eligible nanobots assign themselves to.
_Avoid_: Group, squad, unit group

**Strategic Controller**:
The game's automatic controller, a scripted plan or a learned policy: it observes the current game state except enemy claims, which players cannot see either, and claims and releases cells for its own swarm under the player's rules. Nanobots act on its claims through the same autonomy and gameplay rules as the player swarm.
_Avoid_: AI variant, Nanobot autonomy, direct unit control

**Nanobot**:
An individual autonomous agent within the swarm. It may choose tasks its swarm's claims create, but is not a persistent command target.
_Avoid_: Unit, soldier, worker

**Simulation Identity**:
The counter the simulation gives each Nanobot, structure, Planned Structure, Resource Deposit, Rock Formation and Swarm when its own systems spawn it, in the order they spawn it. Every tie the simulation breaks, every sort whose order decides something and every seed goes by it, never by an entity's value, a hash container's order or a query's order, so a match plays the same whatever else the app spawns around it: a rendered match, a screenshot or a replay.
_Avoid_: Entity ID, combat key, spawn order

**Simulation Checksum**:
A 64-bit value, with one for each category of state (Nanobots, structures, Held Cells, claims, Strongholds and Attacks and so on), that agent control computes on request as `state.checksum`. Two runs of one match with the same orders have the same checksum at every tick; the first category that differs says where they diverged.
_Avoid_: State hash, save file

**Threat**:
A hostile nanobot or structure physically present in one of a swarm's Held Cells, cut off or not. A claim alone makes no Threat. The Defender answering a Threat acts on it wherever it goes, so a pursuit carries the fight into the Pursuit Halo; a hostile beyond the swarm's border is no Threat, and its Defenders ignore it unless it is out in a Wave or a Skirmish Party. A hostile Defender can attract multiple responders: a Skirmish Party in a Held Cell is a Threat of that kind. Other Threats attract one. Danger and proximity determine pursuit priority. Only Defenders whose post (the Border Cell of their Garrison, or the cell of the Stronghold that has called them) lies within `threat_response_reach_cells` (3, a key of `config/balance.ron` and the live tuning panel) Claim Grid cells of a Threat, by the larger of the row and column distance, are sent to it; a Defender already answering it finishes the response, and the swarm's Defender Demand counts every Threat whether or not anyone is in reach ([ADR 0082](docs/adr/0082-threats-are-answered-from-nearby.md)). The hostiles in an Attack's target cell are Threats to its Wave only, each hostile structure there accepts every Wave member, and a Wave that has set out answers no other Threat. The hostiles in the cell a Skirmish Party is out in are Threats to that party likewise, and a party member answers no other Threat.
_Avoid_: Defend-zone intruder, recent attacker, hostile nanobot only

**Pursuit Halo**:
The one-cell-wide band surrounding a swarm's Held Cells, including cells that touch only at a corner. It permits an existing defense response to continue briefly outside held ground but does not make nearby hostile entities Threats by itself or constrain Defender travel routes.
_Avoid_: Swarm territory, detection range, unlimited pursuit

**Resource Deposit**:
A physical map object containing extractable resources for gather work, distinct from the resource kind it contains. It blocks Nanobot movement while the object exists, including when depleted; gathering happens from reachable space outside its footprint.
_Avoid_: Mineral node, mineral patch, resource pile

**Rock Formation**:
Permanent, impassable terrain that shapes base entrances, travel routes, and mineral pockets. Rock Formations cannot be destroyed or harvested and enclose the default map's playable area.
_Avoid_: Destructible rock, Resource Deposit

**Swarm-Reachable Map**:
The connected, traversable area that a swarm can access from its home through permanent Rock Formation geometry. It is fixed when the Scenario starts. A Claim Grid cell belongs to it if any ground inside the cell is reachable with normal body clearance. Within a partially reachable cell, work still requires a reachable position where the nanobot can perform its task.
_Avoid_: Available map, grid bounds, map edge

**Unreachable Target**:
A resource or hostile for which the swarm has no suitable approach on its Swarm-Reachable Map.
_Avoid_: Deferred target, exterior objective, blocked target

**Claim**:
A swarm's standing request for a Claim Grid cell of its Swarm-Reachable Map, and the only thing a player paints. Its controller makes claims, and so does the swarm itself when nothing is growing (Automatic Claim): the swarm grows its Filaments into each Claimed cell and keeps it, serving its claims by class (an Attack's claim on its won target, then its controller's, then Automatic Claims) and oldest first within each class ([ADR 0081](docs/adr/0081-attacks-keep-what-they-take-and-a-swarm-that-cannot-recover-is-eliminated.md)). A claim is its swarm's alone: claiming and releasing touch no other swarm's claim on the cell, combat never captures or releases one, and a cell outside the Swarm-Reachable Map cannot be claimed. A claim is withdrawn, whatever its class, when another swarm comes to hold its cell. A pending claim of the controller's that is no Growing Cell is a Waiting Claim or a Blocked Claim.
_Avoid_: Defend Zone, Defend paint, Intent Zone, order, zone

**Waiting Claim**:
A pending claim of the controller's that wire can come to from live ground through cells the swarm holds or has claimed, once the claims before it are held: it will be reached by itself.
_Avoid_: Queued claim, reachable claim

**Blocked Claim**:
A pending claim of the controller's to which no way for wire leads from live ground through the cells the swarm holds or has claimed: it touches them only by a corner, lies apart from them, or rock, a deposit, a structure or another swarm's ground closes the edge between. The swarm's Automatic Claims open a way to it first. It stays blocked while no way exists (it is walled in) or every way leads through a cell whose claim the controller released. It is edged in the warning colour and counted in the status panel.
_Avoid_: Unreachable claim, stuck claim, stalled claim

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
A shared stockpile on its swarm's Held Cells that stages minerals near Terminal Consumers: it receives minerals from Source Stockpiles and supplies Production Facilities through physical Hauler transport. Terminals may also draw directly from Source Stockpiles, so a sink is planned only where it would shorten deliveries enough to repay its Maintenance. A sink that no longer does receives neither Maintenance nor new material and may decay. Its capacity is tuned apart from Source Stockpiles. It is not a terminal buffer.
_Avoid_: Global storage, base inventory, production facility hopper

**Logistics Leg**:
A Hauler trip that moves minerals from a Source Stockpile to a Sink Stockpile or from either kind of Stockpile to a Terminal Consumer.
_Avoid_: Transport step, conveyor segment

**Logistics Reservation**:
A carrying nanobot's temporary claim on source minerals and destination capacity for one resource movement. A reservation prevents competing assignments but never changes mineral custody, location, or quantity.
_Avoid_: Resource transfer, inventory deduction, delivery

**Filament**:
A one-navigation-cell structure that, once completed, holds the Claim Grid cell it stands in. A swarm's Filaments that stand in cells it claims are joined into a network wherever two stand in navigation cells that share an edge. A swarm grows its Filaments into a cell along the cheapest path to the cell's growth point, a navigation cell inside its edge fixed by its coordinates and the swarm, so wires branch off one another and end scattered over their cells rather than at their centres. Where wire is broken or built out of order, the swarm joins it again with the cheapest path of new Filaments, and Workers build those first. A live Filament never ages, and Workers repair it when damaged. A withering one receives no Maintenance and is removed after `wither_ticks` (7200, two minutes) consecutive ticks of withering. The swarm plans Filaments itself and they cost only Worker time; they never block movement.
_Avoid_: Power Line, cable, wire, conduit

**Live**:
A Filament is live while it is operational and belongs to its swarm's live network: the network of its Filaments that stands in the most cells. A completed Filament that is not live is withering.
_Avoid_: Powered, connected

**Held Cell**:
A Claim Grid cell in which one of a swarm's completed Filaments stands; a structure stands in the cell that contains its centre. A cell has at most one holder: the swarm that came to hold it first keeps it while it qualifies, and of swarms that first qualify on the same tick, the one with the lower id holds it. A claim never holds a cell.
_Avoid_: Territory, owned cell, Swarm Tile

**Cut off**:
A Held Cell in which no live Filament stands: its Filaments belong to a smaller network, or their wire is broken, or its holder has released its claim. A cut-off cell is still held, and its Filaments wither and are removed after two minutes unless the cut is mended.
_Avoid_: Lost, disconnected

**Live ground**:
The cells in which a swarm's live Filaments stand. Its wire decides connection: the network of its Filaments that stands in the most cells is live, it stays live until another network is strictly larger, and when it splits the larger part stays live.
_Avoid_: Supplied ground, connected ground, main group, home ground

**Held Ground buff**:
The attack and defense bonus a Defender has while it stands on its swarm's live ground, set by `held_attack_bonus` and `held_defense_bonus`. It applies on every tick the Defender stands there, and nothing carries over: it ends when the Defender leaves live ground or the ground under it is cut off.
_Avoid_: Charge, aura, ground power

**Automatic Claim**:
A claim a swarm makes for itself. A swarm with no Growing Cell makes one for each of its idle Workers: first the next cell on the way to each of its controller's Blocked Claims, nearest claim first, then the clear cell beside its live ground that touches its own ground on most edges, where rock it cannot reach and the map's edge count as its own ground. A cell whose claim its controller released is not claimed this way until the controller claims it again or another swarm has held it. It is a claim like any other: it has no marker, is served after the claims of the controller and of Attacks, oldest first among Automatic Claims, and can be released; claimed by hand, it becomes the controller's.
_Avoid_: Auto-expand, expansion order

**Claimed cell**:
A cell a swarm has claimed: the swarm is asked to grow into it and keep it. A cell another swarm holds cannot be claimed; a swarm takes it with an Attack, and a claim whose cell another swarm later takes is withdrawn. A claimed cell is pending until the swarm holds it. Releasing a claim gives its Filaments up: they wither and are removed unless the cell is claimed again in time.
_Avoid_: Owned cell, Swarm Tile

**Garrison**:
The Defenders posted to one Border Cell. Every Defender that no Stronghold has called and that is not out in a Wave holds a post, and the Defenders alive are divided among the Border Cells, however many the swarm has. `front_share` of the posted Defenders is divided evenly among the Front Cells and the rest evenly among the other Border Cells; with no Front Cell, all of them are divided among the Border Cells. A posted Defender roams inside its cell, keeps its post through Threat responses and Routs, and returns to it afterwards; a member of a Skirmish Party still counts as posted on its Front Cell when the Defenders are divided. Posts change only at a review, every `garrison_review_ticks`, which moves the fewest Defenders that restores these rules. A player cannot select, address or move a Garrison.
_Avoid_: Squad, guard post, defend group

**Defender Target**:
The number of Defenders a swarm's controller asks for: a whole number, never below 0, that starts at `defender_target_start` (16) and that the player raises and lowers by 10 with `=` and `-`, or by 50 with Shift held. A scripted plan sets its swarm's target at each decision to the smaller of four for each cell it claims and holds and the Defenders whose Upkeep is at most 60 percent of its Income Capacity, never below 16 (four for each cell alone while Defenders cost no Upkeep), and a Strategic Controller that sets none is given that rule, a swarm left to an outside driver until the driver first sets its target; agent control sets any swarm's. A target the swarm's Income cannot keep is not held: Upkeep disbands the surplus. Defender Population Demand is the target, or the swarm's active Threat count if that is greater. Lowering the target removes no Defender: the surplus stays posted and is not replaced as it dies. A match that starts, or restarts, gives each swarm the starting value.
_Avoid_: Garrison size, army cap, Defender quota

**Border Cell**:
A Held Cell with an edge-neighbour in its holder's Swarm-Reachable Map that the holder does not hold. Rock and the map's edge make no border, and a diagonal neighbour does not count.
_Avoid_: Frontier cell, edge cell, perimeter

**Front Cell**:
A Border Cell with an edge-neighbour that a hostile swarm holds. Each Front Cell on its swarm's live ground keeps a Skirmish Party out.
_Avoid_: Front line, contact cell, contested border

**Stronghold**:
A Held Cell its swarm's controller has given a share of the swarm's Defenders: 5, 10, 20 or 50 percent of all its living Defenders, rounded up, recomputed at each review. A swarm's shares sum to at most 100 percent, and a share that would pass it is refused. The Defenders a Stronghold calls stand in its cell, the nearest posts giving first; a Stronghold that is a Border Cell keeps its ordinary posts beside its share, which are divided among the Defenders it has not called. A Wave counts toward its Stronghold's share while it is out, so the Stronghold calls replacements only for those that die. The player makes one with the radial menu a held left press opens, and clears it with that menu's Reset icon or the button above it; agent control and the scripted plans make and clear them by the same operations. A Stronghold whose cell the swarm no longer holds loses its share.
_Avoid_: Muster, rally point, gather cell

**Attack**:
An order from a Stronghold at a cell another swarm holds, however deep: its called Defenders standing in its cell at that moment set out as the Attack's Wave, and its ordinary posts stay. A Stronghold has one Attack at a time, and a second order from it sends the Defenders now standing there to join the first, whoever holds the target by then; a swarm has as many Attacks as Strongholds. The Attack never gives up by itself. When no other swarm holds the target the swarm claims it, and the Wave stays in it until the swarm holds it; then the Attack ends and its members go back to the Stronghold, reported as returning until they stand there. An Attack that ends with the target not held releases the claim it made. A target the swarm's wire cannot reach is held by the Wave until the Attack is cancelled. The Attack also ends when all its members are dead. Cancelling it, from the button above the attacked cell or by agent control or a plan, sends the Wave back to the Stronghold, where it waits; clearing the Stronghold's share or losing its cell cancels it and returns its Defenders to the ordinary division.
_Avoid_: Objective, push, retreat order

**Wave**:
The Defenders an Attack has sent out. A Wave walks to the target and acts on every hostile Nanobot, and on a hostile structure in the target cell. A member stays out in the Wave, for every rule, until it has arrived back at its Stronghold, or at live ground if the Stronghold is gone. A Wave that loses most of its members fights on.
_Avoid_: Attack group, assault, Muster

**Skirmish Party**:
The Defenders a Front Cell keeps out in the hostile cell beside it: `skirmish_share` (0.1, a key of `config/balance.ron` and the live tuning panel) of the Defenders belonging to the cell, posted or called by a Stronghold there, rounded up, always leaving one in the cell; a Wave that has set out is not counted. Each review tops the party up from the cell, so the dead are replaced. The party goes into the edge-neighbour of the Front Cell that another swarm holds with the fewest hostile Defenders, ties by the lowest row and then the lowest column, and keeps that cell until it is no longer hostile-held or the Front Cell is lost. A party does not walk into a stack: it sets out into an enemy cell only while the hostile Defenders standing there number at most `skirmish_max_odds` (2, a key of `config/balance.ron` and the live tuning panel) for each of its members, and it is called home once they pass that number by more than a quarter. Its members act on every hostile Nanobot and structure in that cell at the ordinary rate of fire, move, engage and Rout as any Defender, answer the Threats in that cell and no other, and are a Threat to the swarm that holds it. It is not an Attack: no button and no entry among Attacks. When no swarm holds the cell any more, the swarm claims it, unless the cell is refused to its Automatic Claims, and the party stays until the swarm holds it; then it goes back. Releasing the claim sends it home. Every swarm skirmishes by this rule.
_Avoid_: Raid, patrol, picket, Wave

**Skirmish**:
The fight along a border that Skirmish Parties keep up between two swarms whose ground touches, apart from any Attack.
_Avoid_: Border war, harassment

**Growing Cell**:
A candidate that no other swarm holds: the swarm grows into every one at once, contested by a hostile Defender or not, the earliest claim first, each path ending on the cell's growth point.
_Avoid_: Expansion target, frontier cell

**Growth**:
How held ground is drawn, in its holder's colour for every viewer, from Held Cells and Filaments alone and never from claims. Fine threads cover a held cell. A newly held cell fills in, and a cut-off cell loses its colour and draws back toward its Filaments as its time runs down, both slowly and dimly; nothing moves on ground that is not changing, so that Nanobots read first. It is decoration: only Filaments exist in the simulation.
_Avoid_: Tint, creep, territory overlay

**Terminal Consumer**:
An end-of-chain structure that receives minerals and never serves as a Hauler pickup. Production Facilities and Planned Structures awaiting their Build Cost are Terminal Consumers. Stockpiles feed later deliveries.
_Avoid_: Sink, consumer building, final destination

**Opponent Swarm**:
A non-player swarm governed by the same claim, production, logistics, maintenance, and Held Ground rules as the player swarm. When automatically controlled, it uses the Strategic Controller to edit only its own claims while shared simulation executes the resulting work.
_Avoid_: Enemy AI faction, scripted attackers

**Swarm Elimination**:
A swarm's loss of its last Held Cell, or its loss of its last Worker when no operational Production Facility is making one, holds the minerals for one in its input, or can be brought them by a Hauler from a Stockpile of the swarm; a swarm with a Worker is never eliminated by that rule. Its structures and surviving Nanobots do not prevent the first.
_Avoid_: Production Collapse, population wipeout, king unit death

**Match Outcome**:
The permanent result established by the first Swarm Elimination: the surviving side wins, or simultaneous elimination is a Draw. Standard presents the result as player Victory, Defeat, or Draw; AI Battle identifies the winning swarm or Draw, and Sandbox has no Match Outcome.
_Avoid_: Production status, recoverability warning

**Automatic Construction**:
The swarm creates needed structures on its live ground, and finishes the ones already planned on Held Cells that are cut off. Production Facilities and Stockpiles respond to capacity and logistics demand, and Filaments to claims: they grow into every Growing Cell and join cut-off wire that stands in or beside live ground to the live network. Live ground makes a site eligible; demand triggers construction.
_Avoid_: Manual building placement, blueprint palette

**Planned Structure**:
A stable, owner-scoped commitment to build one support structure at one location, persisting when its triggering demand recedes. It remains traversable until clearing for completion and resolves by completion, destruction, or cancellation. Other than a Filament, it is planned only where every Claim Grid cell under its Building Footprint is the swarm's live ground. A cell under its Building Footprint ceasing to be held by the swarm cancels it, as does a failed final access check. A planned Filament is cancelled when its swarm releases the claim on the cell it stands in or another swarm comes to hold that cell.
_Avoid_: Blueprint, ghost building, construction order

**Build Cost**:
The minerals a Planned Structure must receive before Workers start building it, used up on completion and lost if the plan is cancelled or destroyed. Haulers deliver it, and Workers gathering beside a planned Source Stockpile pay its cost with what they gather.
_Avoid_: Price, construction materials, refund

**Building Footprint**:
The visible world area reserved to a Planned Structure or its completed form, excluding other structures and Resource Deposits. It must lie on the swarm's Held Cells, except a Filament's, which needs only the swarm's claim on the cell the Filament stands in. Footprints block Nanobot movement from clearing onward; Filaments stay traversable at every stage.
_Avoid_: Generic sprite size, unit collision

**Structure Clearing**:
The phase after a Planned Structure's construction work in which it bars new entrants while existing occupants leave its Building Footprint. Blocking structures must pass the final access check and clear their footprint to complete. Filaments do not require clearing.
_Avoid_: Forced eviction, instant completion

**Maintenance**:
Worker time that repairs damage and prevents aging structures from collapsing. A structure other than a Filament receives it only while every cell under its Building Footprint is held by its swarm, cut off or not. A structure off held ground is suspended: it stands and does no work, ages until it collapses, and resumes when its swarm holds those cells again. Filaments need Maintenance only when damaged.
_Avoid_: Permanent buildings, fire-and-forget construction

**Claim Placement**:
The moment-to-moment act of steering the swarm by choosing which cells to claim and which to release, while the swarm fills in the cells beside its ground by itself when nothing is growing; players do not prioritize individual tasks or control population composition directly. Autonomous allocation weighs useful work, distance, type fit, crowding, and commitments, making Claim Placement the primary player skill rather than individual nanobot management.
_Avoid_: Intent Allocation, unit micro, direct control

**Soft Work Slot**:
A limited amount of useful work available at a resource, build site, or threat. Extra nanobots are less useful and may wait, crowd, or choose other work, but are not strictly forbidden from being nearby.
_Avoid_: Hard assignment slot, infinite work stack

**Work Position**:
The exterior space one Nanobot occupies while performing work. Friendly Nanobots may pass through that space during ordinary travel. A Resource Deposit offers a fixed number of Work Positions around its work ring; both assignment and arrival respect that limit. A swarm's Workers use them, and its Gather Quota counts them, only while the swarm holds the cell the deposit stands in.

**Dumb Autonomy**:
Nanobots know every claim of their swarm, but act on it through simple scoring rather than optimal assignment. Their limitations create player-facing pressure through congestion, travel time, carrying capacity, production ordering, and over- or under-claiming rather than through failing to notice a claim.
_Avoid_: Perfect allocator, smart commander AI

**Commitment**:
A nanobot's tendency to finish its current short task before reconsidering its swarm's claims. Carrying nanobots complete a valid delivery, carry any remainder on to the nearest destination with room, reroute when a destination becomes invalid, or physically return cargo to a compatible stockpile when no destination can receive it.
_Avoid_: Instant retargeting, hard lock-in

**Nanobot Type**:
A specialization of nanobot with different capabilities or efficiency. The player does not assign individual nanobots to types manually.
_Avoid_: Class, role, group role

**Worker**:
A nanobot type that performs direct work at resource deposits and construction sites, and can carry small resource amounts when needed. Upkeep comes before growth: a Worker goes to a Planned Structure only while its swarm has no structure due for Maintenance that lacks a Worker and no gathering it could take up to the smaller of its Gather Quota and all its Workers but one, so with a plan to work on, one Worker always builds. Work no Worker can take holds none back, so a swarm with no Source Stockpile yet, or with every Work Position taken, builds. Each Planned Structure a Worker can work on now asks for one Worker, however much work it has left. A Worker is idle when allocation could give it work and has none, or when it gathers beyond the Gather Quota with nothing in its hands; each idle Worker lets its swarm make an Automatic Claim.
_Avoid_: Harvester, builder, gatherer

**Hauler**:
A nanobot type specialized for transporting resources between places where resources are produced, needed, stored, or processed. Haulers carry much more than Workers, and take a full load from any pickup that holds one, unloading it at the nearest destinations with room.
_Avoid_: Carrier, transporter

**Resource Logistics**:
Resources move physically through nanobots carrying them. Minerals remain swarm-owned while in cargo, so transport changes custody and location but not total quantity; consumption or destruction of a loaded nanobot removes minerals from the swarm.
_Avoid_: Global stockpile, teleporting resources

**Transit Overlap**:
Shared space between Nanobots of the same swarm during ordinary travel or departure from Structure Clearing, including when a traveller passes an idle or working friend.

**Traffic Penalty**:
A soft route cost based on paths other Nanobots in the same swarm are currently following. A busy route remains usable.

**Defender**:
A nanobot that protects its swarm by pursuing Threats in its swarm's Held Cells and their Pursuit Halo. It acts on a hostile, that is fires at it, engages it and counts it toward a Rout, only when the hostile stands in one of its swarm's Held Cells, is the Threat it is answering, or is a Defender out in a Wave or a Skirmish Party; a Defender out in a Wave acts on every hostile Nanobot, and on a hostile structure only in its Wave's target cell, and one out in a Skirmish Party acts on every hostile, Nanobot or structure, in its party's cell. It ignores every other hostile, so Workers are safe beside a Garrison and two Garrisons fight only where a Skirmish Party or a Wave has crossed their border. It holds a fighting distance from nearby hostile Defenders it acts on and otherwise, when free, roams in its Garrison's cell, stands in its Stronghold's cell or walks with its Wave. It has the Held Ground buff while it stands on its swarm's live ground.
_Avoid_: Fighter, soldier, combat unit

**Rout**:
A Defender's sustained retreat from a locally stronger hostile force to the nearest safe Held Cell of its swarm, or with no Held Cell to the nearest safe cell with one of its swarm's completed structures. It releases its pursuit response but keeps its Garrison post, and rejoins defense once its minimum retreat time and clearance conditions are met.
_Avoid_: elimination

**Work Backlog**:
One-off work a swarm has queued: Planned Structures to build, structures to maintain, minerals owed to Terminal Consumers, and stock short of the Reserve Target. Population Demand sizes it by the time it takes to clear, unlike the steady flows that the Gather and Haul Quotas cover.
_Avoid_: Temporary demand, transient demand, work queue

**Population Demand**:
The per-Nanobot-Type capacity justified by actionable workload: Workers cover the Gather Quota and the Work Backlog's construction and Maintenance, Haulers cover the Haul Quota or the Work Backlog's owed minerals, whichever needs more, and Defender demand is the swarm's Defender Target, or its active Threat count if that is greater. A facility starts production only for a shortage. Every swarm serves the greatest relative shortage among Workers and Haulers before any Defender shortage, breaking equal ratios by the larger missing count and then stable type order; existing and committed capacity counts only for its own type, excess nanobots remain, and a pending Production Facility may increase Worker demand.
_Avoid_: Population cap, unit quota

**Income**:
The minerals per second a swarm's Workers gather from Resource Deposits.
_Avoid_: Mineral production, mining rate

**Income Capacity**:
The minerals per second a swarm's ground could yield: for each Resource Deposit with minerals left on one of its live Held Cells, its Work Positions times what one Worker delivers a second. Income follows spending; capacity does not, so it is what the status panel's `Deposits keep ~N Defenders` and the scripted plans' Defender Target are read from.
_Avoid_: Potential income, mineral rate

**Upkeep**:
The minerals a swarm's living Defenders cost to keep: `defender_upkeep_per_minute` (3 by default; 0 turns the rule off) for each, paid once a second from the minerals standing in the swarm's completed Source and Sink Stockpiles, the fullest first. Minerals in facility inputs, in cargo and held for Planned Structures are not touched. The Upkeep it cannot pay accumulates as debt, and each time the debt reaches a Defender's Build Cost one Defender is disbanded: the newest that is not out in a Wave or a Skirmish Party and not answering a Threat, else the newest. A disbanded Defender leaves as a death of its own kind, counted apart from combat deaths. Upkeep is Spending Capacity, so Workers gather for it and the Reserve Target holds seconds of it, and it is paid first: the swarm keeps `upkeep_reserve_seconds` (10) of it in its Stockpiles, where Haulers do not take it for a facility. For 30 seconds after a Defender is disbanded none is built. The status panel shows it under the Income line, warns while debt is accumulating, says `Production: army held, upkeep unpaid` while the hold keeps the army below its target, and says under the Defenders line how many Defenders the deposits could keep (`Deposits: up to ~150 Defenders`, or `Deposits keep none`; a ceiling, since a swarm sustained about 45 percent of it in play) while Defenders cost Upkeep.
_Avoid_: Maintenance (a structure's), tax, army cap

**Spending Capacity**:
The mineral rate a swarm would spend if its operational Production Facilities with demand to serve produced their current or needed Nanobot Types continuously, plus the Upkeep of its Defenders.
_Avoid_: Expenditure, consumption rate, burn rate

**Reserve Target**:
The stockpiled minerals a swarm aims to hold: a tuned number of seconds of its Spending Capacity. Only Source and Sink Stockpiles count toward it, each by how soon its minerals could reach the nearest Production Facility: in full within the reserve horizon, in part beyond it. Minerals in Terminal Consumers or cargo are already committed.
_Avoid_: Mineral reserve, bank, buffer target

**Gather Quota**:
The number of Workers a swarm needs for gathering to cover its Spending Capacity and close the gap to its Reserve Target. It includes one Worker per Resource Deposit on the swarm's Held Cells, with additional quota limited by Work Positions and Source Stockpile room. A swarm with nothing to spend keeps that floor until its Source Stockpiles are full, then the quota is zero: its bank is the storage it already built, and it builds no Stockpile for minerals it has no use for.
_Avoid_: Gather demand, worker cap

**Spare Gathering**:
Gathering done by existing Workers available after the swarm has staffed quota gathering, construction, and Maintenance.

**Haul Quota**:
The number of Haulers a swarm wants so they can deliver the minerals it has to its terminals. The flow is its income (less the shortfall to its Reserve Target) plus a flow that moves the stock above the Reserve Target over the backlog horizon, at most its Spending Capacity; Haulers beyond what income needs are worth at most a tuned share of that excess stock. Each terminal's share is carried over the routes from its nearest stocked Stockpiles (those Haulers draw from), each in proportion to its stock, plus the filling leg from the nearest stocked Source for minerals taken from a Sink Stockpile; with no stock, from the nearest Source Stockpile: each flow's rate times its estimated round trip, divided by a Hauler's load, with a tuned slack. The Work Backlog's owed minerals still demand Haulers when they need more than the quota.
_Avoid_: Hauler cap, haul demand

**Production Pressure**:
Evidence that another Production Facility is worth its Build Cost: beside a Resource Deposit on the swarm's Held Cells it would save more in Haulers than it costs, or the swarm's Income has outrun its Spending Capacity, or no facility is operational and the swarm must recover.
_Avoid_: Instantaneous deficit, saturation

**Production Facility**:
A swarm-owned terminal support structure that consumes delivered resources and automatically fills its swarm's typed Population Demand. Defenders have their own mineral cost and production time. A facility finishes funded work and idles when there is no further demand. While producing or waiting to produce, it accepts Logistics Reservations beyond its input buffer, covering what it consumes while a delivery is under way, as recent deliveries took, and at least one production cycle. Those Haulers wait for room to unload. Production Pressure may create one unfinished expansion commitment per swarm; capacity is reassessed after that commitment completes or is lost.
_Avoid_: Barracks, factory queue, manual spawner
