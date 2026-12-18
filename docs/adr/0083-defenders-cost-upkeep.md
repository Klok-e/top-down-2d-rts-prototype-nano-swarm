---
status: proposed
---

# Defenders cost upkeep

Decided from the playtests of Dec 18, while the maintainer was away, for them to confirm. Setting `defender_upkeep_per_minute` to 0 turns the rule off and leaves the game as it was.

Nothing bounded an army but time. Income of 5 to 8 minerals a second became 30 to 48 Defenders a minute for ever; the scripted opponent reached 440 to 640 Defenders by minute 25, and the only sensible Defender Target was "as high as possible". Ten playtests said so in different words:

- "Keeping target at or below the army idles all production: Workers/Haulers build only while Defender Target is unmet ... A snowball trap, not a choice." "Defender Target reached 640 with no visible upkeep." (`r2-economy`)
- "Defender-target spamming is uncapped and cheap"; "A 19-cell, 2-deposit, 3-facility ground reached 581 Defenders, matching the 96-cell enemy; small ground bought safety, not poverty." (`r1-turtle`)
- "More ground/deposits did not make me richer: 54 cells/3 deposits, income 5.7/s; enemy 91 cells/4 deposits, income 5.2/s." (`r2-economy`)

The spec's own first problem statement was "Nothing I ask for costs anything", and its aim is "Defenders cost more than Workers and Haulers, so the army competes with growth". Upkeep is that cost, continuing.

## Decision

Each living Defender costs `defender_upkeep_per_minute` minerals a minute (default 3.0; 0 is off). The swarm pays once a second from the minerals standing in its completed Source and Sink Stockpiles, the fullest first and the lowest identity among equals. This is a ledger payment: no Nanobot carries it, and minerals in facility inputs, in cargo and held for Planned Structures are not touched. A fraction of a mineral is carried to the next second.

What a swarm cannot pay accumulates as debt. Each time the debt reaches a Defender's Build Cost, one Defender is disbanded and the debt falls by that cost. The Defender disbanded is one that is not out in a Wave or a Skirmish Party and is not answering a Threat, if any such exists, else any; among those, the newest. It leaves through the death path with its own cause: every cleanup that follows a death runs, and it is counted as `defenders_disbanded`, not as a death. An army the economy cannot keep therefore shrinks one Defender at a time to what it can keep, and holds.

Upkeep is spending. It is summed with the Production Facilities' spending where the Gather Quota sizes itself (`gather_quota_system`, `src/nanobot/gather_quota.rs`), so Workers gather for it, up to what the swarm's deposits and Work Positions allow, and the Reserve Target holds ten seconds of it like any other spending. A swarm at its target with upkeep to pay is not idle: it gathers, and the storage-full rule of [ADR 0080](0080-stop-required-gathering-when-idle.md), which needs nothing to spend, does not stop it. The Haul Quota's flow to facilities is still capped by the facilities' own spending, since no Hauler carries upkeep.

The status panel's income line reads `Income: 5.8/s in, 5.5/s spent` with `(upkeep 2.1/s)` under it, the spent figure including upkeep, and `Upkeep unpaid: Defenders are disbanding` while debt stands. Agent control's economy object and the AI Battle statistics report `upkeep`, `upkeep_paid`, `upkeep_debt` and `defenders_disbanded` (first shipped with agent protocol version 8 and battle statistics schema version 23; the current versions are in `docs/agents/agent-control.md` and `docs/ai-battle.md`).

The scripted plans would otherwise build an army their swarm cannot keep. A plan's Defender Target is now the smaller of four for each cell it claims and holds and the number of Defenders whose upkeep is at most 60 percent of its **income capacity**, never below 16. Capacity is what its ground can yield a second: for each Resource Deposit with minerals left on a live Held Cell, its six Work Positions times what one gatherer delivers (`gatherer_yield`, `src/nanobot/gather_quota.rs`: a load of four extracted at 24 ticks a unit, then carried a deposit's radius plus half the 384 drop-off radius each way at 5 a tick, the same loading-plus-round-trip estimate `estimated_lead_ticks` makes for a Hauler, with the deposit radius plus half the drop-off radius as the distance), which is 7.76 a second for one deposit at shipped tuning. Present income was the first rule and spiralled down: income follows spending (the Gather Quota follows demand), so a swarm that lost its army spent little, gathered little, read a small income and set a small target. The plans read capacity as the `OwnCapacity` scalar beside `OwnIncome` (observation schema version 3): the Rust plans read it exactly, the Python plans read it as a log-scale byte accurate to about 5 percent. Agent control reports it as `income_capacity` (added with protocol version 10) and the status panel says `Deposits: up to ~150 Defenders` (or `Deposits keep none`) under the Defenders line while upkeep is above 0. With upkeep at 0 the plans keep four for each cell, as before. `src/brush_policy/plan.rs` and `training/plans.py` play the same rule.

## Upkeep is paid first

Facilities and upkeep draw on the same Stockpiles, and Haulers empty them into facility inputs, so upkeep lost seconds it could have paid and Defenders were disbanded while income was steady. The swarm therefore keeps `upkeep_reserve_seconds` (10) of its upkeep in its Stockpiles, held over them in total, fullest first: the Haulers' pickup planning counts that stock as promised (`regional_allocation_acquisition_system`, `src/nanobot/allocation/runtime.rs`, through `DefenderUpkeep::reserves`). Production gets what is left, so an army grows until upkeep is about the income and then stops growing, its facilities short of minerals; Defenders are disbanded only when income falls. Upkeep takes only minerals no Hauler has promised, and while a swarm that has had a Worker has none, only what stands above a Worker's cost, so it can rebuild one. Setting the key to 0 clears debt and the hold.

## The default

One deposit worked by its full ring (six Work Positions, six gatherers) yields about 7.5 minerals a second: in an unplayed Standard match with the Defender Target set to 400 at the start, the home deposit held 5 to 6 gatherers from minute 5 on and the income read 7.4 to 8.4 a second to minute 20 (a gatherer brings 0.9 to 1.4 a second once the ring is crowded, against 1.7 alone). At 3.0 a minute a Defender costs 0.05 a second, so one deposit keeps 7.5 / 0.05 = 150 Defenders. The measured army settled at 143 to 146 from minute 10 and held there: upkeep 7.2 to 7.3 a second against an income of 7.4 to 8.4.

Measured in play, a swarm with three deposits sustained about 45 percent of its capacity (176 to 200 Defenders against the 440 the panel line first promised, with income of 12 to 18 a second against a capacity of about 22, because Workers, Haulers and wire take their share and rings are not full), which is why the plans' 60 percent factor still overshoots a little and why the panel line says `up to`. That sits at the upper edge of the 60 to 150 a deposit this rule is meant to keep, and a swarm that keeps 150 on one deposit has nothing left over, which is why the plans keep only 60 percent of their capacity in upkeep. 3.0 is kept. A higher key (4.0 keeps about 110) would leave the surplus a swarm needs to grow ground; that is for the maintainer to judge from playing it.

A Defender Target above what the income keeps would be built toward and disbanded again: a first measurement disbanded 20, 68 and 116 Defenders by minutes 10, 15 and 20, about 10 a minute, about 13 percent of the yield spent on Defenders thrown away. So for 30 seconds after one of a swarm's Defenders was last disbanded, its demand for Defenders is capped at its living Defenders (`population_demand_system`, `src/nanobot/population.rs`), and nothing new is built for the army. The debt alone is not the trigger: a match's first Defenders owe upkeep before any Source holds a mineral, and a hold set by debt froze the opening (4 Defenders at 60 s against 11); only a disbanding starts the hold. With the cap the same match disbanded 1 and 16 Defenders by minutes 10 and 15 and held 113 to 121 Defenders; a 60-second hold froze the army near 63, because with nothing in production the Gather Quota, which is sized from spending, fell to the upkeep alone. The cap leaves a residue of churn, about 3 Defenders disbanded a minute. The status panel says `Army costs 7.2 of 7.4/s income` once upkeep takes more than 80 percent of income: an army larger than the economy keeps is paid for with growth, which is the choice the rule gives the player.

An army costs 0.8 minerals a second at the starting target of 16. The opening is not slowed in any way a player would see: 16 Defenders at 90 seconds as before, one Hauler more and one Defender fewer at 60 seconds.

## Considered options

- **A hard cap on the Defender Target.** Rejected: it fixes a number the economy does not know. A swarm with more ground and deposits should be able to hold more, and one that loses them should hold less; a cap holds the same army whatever the swarm earns, and the player still has no reason to lower the target.
- **A Build Cost that rises with the size of the army.** Rejected: it taxes growth and nothing else. A swarm at its target pays nothing more, so an army already built is free to keep and the snowball stays; upkeep prices the army that stands, which is what the playtests found free.
- **Upkeep carried by Haulers.** Rejected: a Hauler's trip would pay for a Defender, which ties the army's cost to routes and Hauler count, makes the bill invisible to the Gather Quota, and adds Nanobot behaviour for a payment that is only a ledger entry.

## Consequences

- A larger Defender Target is a decision: past what the income keeps, the surplus is paid for by disbanding, and the minerals spent building it are lost.
- Ground with deposits is worth holding: income raises the army a swarm keeps.
- The opening pays upkeep for the first Defenders before the first Source holds minerals; the debt only disbands a Defender once it reaches a Defender's Build Cost.
- This is a balance change decided without the maintainer; `defender_upkeep_per_minute` in `config/balance.ron` and the live tuning panel moves it, and 0 removes it.
