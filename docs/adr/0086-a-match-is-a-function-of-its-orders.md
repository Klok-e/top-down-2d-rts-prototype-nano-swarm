---
status: accepted
---

# A match is a function of its orders

Decided for the replay of #166 (T34). A recorded match is played again by the game from its scenario, seed, tuning and orders, so the same orders at the same fixed ticks must give the same match. They did not: three runs of one scripted Standard match gave 39, 37 and 35 Held Cells at minute 5, and two runs of one mode of one short scene differed at tick 40.

## Decision

1. **Ties go by simulation identity.** Every Nanobot, structure, Planned Structure, Resource Deposit, Rock Formation and Swarm carries a `SimId`, a counter the simulation assigns when its own systems spawn it. Every tie the simulation breaks, every sort whose order decides something, every seed (the roaming waypoint of a Defender, for one) and the order of every loop whose visits change what the next one sees (asking navigation for a route, taking from a Stockpile, spending from the ledger, placing a structure beside the last) goes by it, through `SimIds::key`, `SimIds::ordered` or `sim_key`. Never by an `Entity` value (entity indices are recycled, so their order depends on whatever else the app spawned: the HUD, sprites, effects, a screenshot), never by the iteration order of a `HashMap` or `HashSet` (the standard ones are seeded per run), and never by the position of an entity in a query (archetype order changes when presentation adds a component). A Local or resource keyed by `Entity` may be looked up, not iterated for a decision.
2. **Presentation does not write simulation state, and adds components to simulation entities only at spawn.** It adds components and children to simulation entities (sprites, `Visibility`, markers) when they spawn, in an observer, so every run sees the same archetype history up to the order of whatever the observer adds; later, between ticks, it changes no archetype of a simulation entity. What presentation learns about a simulation entity later, such as the flash of a structure that was hit, it keeps in a table of its own. The playtest `presentation_leaves_the_archetype_of_every_simulation_entity_alone` watches this on frames too short to hold a fixed tick, in a quiet match and with a structure under fire in a close view. Where code still visits entities in query order, the cosmetic-component mode of the short comparison finds it.
3. **Orders apply between fixed ticks.** An order takes effect at a tick boundary, so the tick number names the moment it applies.
4. **The fixed schedule stays on one thread**, as `run_fixed_schedules_on_one_thread` has it: a multithreaded executor would start unordered systems in an order that depends on timing.
5. **The fixed schedule has one possible order.** Two systems the dependencies leave unordered run in whichever order the schedule graph gives, and anything an app adds to the schedule, such as the hitch recorder of a drawn app, can turn it round, and with it which tick a structure first ages in, or which of two commands spawns first and so gets the lower `SimId`. Every system added to a fixed schedule therefore says where it runs against its neighbours; where that order should not add a flush of commands, it says so with `after_ignore_deferred`. `tests/behavior/schedule_order.rs` fails, naming the systems, when an order is left open.

## The harness

`tests/common/same_match.rs` plays one match in several modes and compares `state.checksum` every few ticks, reporting the first tick and category that differ, with the Nanobot fields or the route requests that differ, and the first route request (tick, purpose, start, goal) the two runs made differently. A mode varies how the ticks fall into frames (one to four a frame, and frames of a fifth of a tick to nearly four), cosmetic entities that are spawned and despawned between frames, cosmetic components added to and removed from Nanobots and structures, whether the app is the simulation alone or the full game drawn offscreen, and screenshot requests. The short comparison (`tests/behavior/same_match.rs`) runs in the suite; the long ones play 25 minutes of Standard with the 58 orders of `push_orders` and are ignored tests ([testing](../agents/testing.md#the-same-match-twice)).

## What the checksum covers and does not

`state.checksum` (computed on request only) hashes, by category: Nanobots (identity, type, swarm, position, velocity, health, Commitment, cargo, movement order, progress of material work, assignments and their targets, the clocks of an attack, response, rout, Stronghold, Wave and party membership, markers), structures with a facility's measured lead time and restart cycles, Planned Structures, Filaments and how long each has withered, Held Cells, claims with class and age, Stockpile and facility contents, Resource Deposits, Strongholds, Attacks and Skirmish Parties, Defender Targets, upkeep accounts and the ledger, the Match Outcome, what periodic decisions remember (the allocation clock and waiting ages, Gather and Haul Quotas with their windows, Population Demand, production pressure, Source income, the controllers' last decisions and the next simulation identity), and the navigation scheduler (its counters and live route requests with their goals). Floats go in as their bits, no `Entity` value goes in, and entities are visited by identity. It does not cover presentation and statistics, the progress and caches of route searches, the routes and approaches Nanobots follow, a trained policy's encoder and sampling, the reviews of garrisons, Defender staging and ways to blocked claims, or the private scratch state of individual systems: a difference there that matters shows soon after in a covered category.

## Modes proven to agree

Proven over the 58-order Standard match of 25 simulated minutes (90,000 ticks), checked every 30 ticks:

| Mode | Result |
|---|---|
| reference: the simulation alone, one tick a frame | the reference |
| the reference again | agrees at every mark |
| simulation only, four ticks a frame, cosmetic entities coming and going | agrees at every mark |
| simulation only, irregular frames of a fifth of a tick to nearly four, cosmetic entities | agrees at every mark |
| rendered offscreen, one tick a frame, a frame drawn in 30 | agrees at every mark, compared with the simulation alone for 10 minutes |
| rendered, irregular frames, cosmetic entities, a frame drawn in 7 | agrees with the rendered run above at every mark |
| rendered, two ticks a frame, cosmetic entities, a screenshot every 90 frames | agrees with that rendered run at every mark |
| rendered, irregular frames, the camera jumping between the whole map and a close view every 30 frames | agrees at every mark |
| simulation only, cosmetic components added to and removed from Nanobots and structures between frames, which changes the order queries visit them in | agrees at every mark |

The simulation alone and a drawn match agree with each other too, so a replay is exact whichever kind of app plays it. The short comparison (two armies in contact, 1,500 ticks, a mark every tick when run with `SAME_MATCH_MARK_EVERY=1`) agrees in every mode too.

## Consequences

- A replay is tied to the code revision and the tuning it was made with: a changed rule is a different function.
- New simulation code follows the rule. The short test and the long runs are the guard; when one fails, its message names the tick and category.
- The checksum is computed on request only, never every tick. A 25-minute match of the reference mode took 3.30 ms a tick before the sorts and 3.2 to 3.4 ms after (three runs); the cost per tick was measured once only.
