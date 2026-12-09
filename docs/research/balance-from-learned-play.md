# Balance lessons from learned play

The learned brush policy trains by self-play only to win, so the strategy it settles on shows what the balance rewards. This note records how the brush policies trained for #152 and #156 play under the balance of #151, explains which rules make massing Defenders the winning plan, and suggests changes that would reward more varied play.

## Measurements

- **Policies.** The *start* is the #152 release adapted to the current observation ([ADR 0057](../adr/0057-let-the-brush-policy-choose-its-edit-count.md)), trained under the balance before #151. The *release* is update 100 of the #156 retrain under the #151 balance, the strongest snapshot of that run.
- **AI Battles.** Both swarms play the same policy, on seeds 101 to 103 on Standard and Flanks, cut off at 108,000 ticks (30 minutes). Battle statistics are sampled every second. Every 30 seconds each swarm's painted cells by intent kind, its Population Demand and centroid, and its base structures are recorded. `scripts/ai_battle_sweep.py --policy` runs such battles; the rest comes from `state.get` with details.
- **Positions.** A position along the line from a swarm's starting Production Facility (0) to the enemy's (1) shows where its Defend paint and its Nanobots are.
- **Training matches.** Every self-play match logs its length, births, deaths, edits and structures in `training/.work/retrain-156/selfplay/matches.jsonl`.

## How the policies play

### Start policy: Defend paint everywhere

| Measure | Start policy, 6 battles |
| --- | --- |
| Median battle length | 241 s; 5 of 6 under 6 minutes |
| Painted tiles carrying Defend, mean over snapshots | 67% |
| Painted tiles carrying Gather | 1% (1 to 3 cells) |
| Population that is Defenders, mean over samples | 62% |
| Workers per swarm | 4, the starting count, until the swarm collapses |
| Seconds with an unpowered Production Facility | 0 to 87 for winners (mean 27), 40 to 167 for losers (mean 101) |

The start policy paints Defend over 60 to 470 cells by two minutes, and up to 584 later, while it keeps four Workers and two to four Haulers, so nearly all production is Defenders. Every battle ended by Swarm Elimination, and the loser had usually spent much longer with an unpowered Production Facility. In the longest battle (Standard, seed 103, 19 minutes) both swarms produced 430 to 520 Nanobots and lost nearly as many.

### Released policy: a home rally point inside Corridor territory

| Measure | Start | Release |
| --- | --- | --- |
| Median battle length | 241 s | 919 s (425 to 1,768) |
| Painted tiles carrying Defend / Corridor / Build / Gather | 67% / 37% / 7% / 1% | 8% / 89% / 4% / 2% |
| Defend cells from the first minute on, median of winners / losers | 279 / 157 | 6 / 29 |
| Defend paint's position, median of winners / losers | not measured | 0.20 / 0.64 |
| Population that is Defenders | 62% | 68% |
| Peak Defenders per swarm, median | 23 | 90 |
| Births per swarm, mean | 119 | 428 |

The release claims territory with Corridor paint and keeps Defend paint on a few cells, where its free Defenders gather. Every battle is an attrition war between two single Production Facilities. All 12 swarms kept one facility, painted Build on 2 to 7 cells and Gather on one, and most produced at 80 to 96% of a facility's limit of one Nanobot every 2 seconds. Six of the start policy's 12 swarms reached a second facility.

Winners usually defend at home: they kept their Defend paint at a median position of 0.20 and losers at 0.64, and the timelines show that the push came before the collapse. On Standard, seed 103, swarm 0 moved its rally point to 0.80 at 247 seconds and fell from 64 Defenders to 36, while the defender kept 62. It never recovered. On Flanks, seed 103, the attacker held its Defend paint near 0.8 for nine minutes without breaking in, while the defender, with one Defend cell at home, grew from 53 to 105 Defenders and then won. Births differed by about 15%, so the winner was mostly the swarm whose Defenders survived: it fought under its Chargers and pulsed them more often in five of six battles. Losers' Defender demand was a median 1.2 to 15 times their Defenders, raised by territory they could no longer hold.

### Later updates: a faster attack that loses to the slow plan

After update 180 the retrain drifted to a faster game. Against itself it ended matches in a median of 26,000 ticks instead of 52,000, with 150 births per swarm instead of 343 and 1,306 minerals gathered instead of 2,760. It beat its most recent versions but lost 81 of 107 decided training matches against the snapshots of updates 80 to 179. In training, the slower play beat the fast attack, and the fast attack won mainly against copies of itself. That is why the release is update 100 and not the last update.

## Why the balance rewards massing Defenders

- **Paint raises an army.** Defender demand is the greater of half the swarm's Swarm Tiles, rounded up, and its active Threats (`defender_population_demand`, `src/nanobot/allocation/territory.rs`). Every painted cell counts, whatever its kind, painting is free, and the board has 841 cells, so a swarm that paints widely demands hundreds of Defenders. Production served the largest relative shortage, and against a demand of hundreds that was usually the Defender shortfall, until [ADR 0061](../adr/0061-build-workers-and-haulers-before-defenders.md) put Worker and Hauler shortages first.
- **Defend paint only picks where the army waits.** While a swarm has any Defend cell, its free Defenders stage on its Defend cells at equal density; without Defend paint they stage across all its Swarm Tiles (`src/nanobot/allocation/defender_staging.rs`). One Defend cell therefore gathers the whole army in one place. Corridor paint meanwhile claims the ground that raises Defender demand and makes hostiles on it Threats, and it also cheapens paths, so it does Defend paint's territorial work at no cost.
- **Every Nanobot costs the same.** Workers, Haulers and Defenders all cost 5 minerals, 120 ticks and 1 power, so a Defender gives up nothing in price for its combat value.
- **Facility time, not minerals, limits production.** A Production Facility spends 2.5 minerals per second. No facility of the release ever waited for minerals (`mineral_starved_facility_seconds` stayed 0), and no swarm got a second facility. Expansion needs spare mineral delivery capacity and a free Build-painted site, and the release painted Build on 2 to 7 cells and Gather on one. More Workers or Gather paint would buy nothing, so the economy stays at its minimum.
- **Charge decides even fights.** Damage is divided by 1 + defense / 10. A charged Defender inside a friendly Charger's radius has 1.5 times the base attack and twice the base defense: 2.25 times the fighting strength of an uncharged Defender, against 1.875 times for a charged one away from Chargers (`defender_strength_multiplier`, `src/nanobot/charge.rs`). With equal production, this favours the swarm that fights at home under its Chargers, which fits the release's battles: their winners usually held their rally point at home, and the attacks above lost the army.
- **One combat unit.** Defenders are the only Nanobots that fight, so composition offers no choice. The only military decisions are how many Defenders to make, where they wait, and how well they are charged.

## Suggestions

In order of expected effect on variety for the effort. Each can be tested by retraining from the current release under the changed balance, then comparing the measures above and, across seeds, whether winners differ in unit mix, paint mix and facility count, or all converge on one plan.

1. **Separate territory from army size.** Count only Defend cells toward Defender demand, or let Defend paint set an army target directly. Claiming ground and raising an army then become separate choices. An army spread over a large Defend area thins out, so concentration against coverage becomes a real decision, and the one-cell rally point stops paying.
2. **Make attacking pay.** In the release's battles, attacks into the enemy's Charger coverage lost the army, so waiting paid. To make timing and position decide fights, make the Charge buff and the Charger defense bonus not stack, or lower them so a home fight under Chargers is a modest edge. Another lever is to make raids that stop short of the base worthwhile, so that harassing Haulers and Power Lines weakens a defence before a push. Keep the stacking if a slow siege behind a powered front is the intended core.
3. **Price units by role.** Make Defenders cost more minerals and production time than Workers and Haulers, for example 10 minerals and 180 ticks against 4 minerals and 120 ticks. Minerals, not facility time, then limit army size, so gathering more, expanding, and when to attack become decisions with a cost.
4. **Let a larger economy produce faster.** Make a second Production Facility reachable through investment. One way is to let Production Pressure plan one whenever stock stays above the Reserve Target, with its Build Cost as the real price. More Gather paint and Workers would then buy production capacity, so an economic opening could beat early aggression, and the reverse.
5. **Add a second combat role with counters.** A unit that beats massed Defenders, for example a slow unit with area damage, and one that beats it in turn, such as fast raiders against Workers, Haulers and Power Lines, would make the mix a decision and reward scouting. This is the deepest change; the tuning changes above are cheaper to test first.

Self-play testing needs care, because a retrain can drift. Compare snapshots head-to-head and against the start, not only the last update against itself, as the #156 retrain showed ([run log](../verification/learned-brush-policy.md)).

## Other findings

- **A swarm can eliminate itself by erasing paint.** A structure stops being eligible for Maintenance once its Building Footprint loses its swarm's matching intent. An unmaintained structure collapses after `maintenance.buffer_ticks` (3,600) plus the time to lose its health (600 ticks). In one start-policy battle (Standard, seed 102), a swarm erased the paint under its base, never gathered, and lost its last structures at exactly 70 seconds without taking damage. A player who erases the wrong cells would lose the same way.
