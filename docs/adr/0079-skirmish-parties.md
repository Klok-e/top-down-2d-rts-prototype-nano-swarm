---
status: accepted
---

# Skirmish Parties

[ADR 0078](0078-strongholds-and-attacks.md) made an Attack the only way to cross a border: two Garrisons ignored each other, a Worker was safe beside a hostile Garrison, and two swarms whose ground touched sat in silence until somebody ordered a Wave. The maintainer asked for more: "defenders should always skirmish (but not too much) if two enemy swarms border each other"; "it has to look like an attack, with moves and stuff. also if no enemy defenders remain, it may capture the defeated cell"; and of the capture, "not an ordinary attack, 'attacks' are only for manual orders. but yes, try to hold ground".

## Decision

- **A Front Cell keeps a Skirmish Party out.** `skirmish_share` (0.1, a key of `config/balance.ron` and the live tuning panel) of the Defenders belonging to each Front Cell on its swarm's live ground, rounded up, always leaving at least one in the cell: 20 Defenders keep 2 out, 4 keep 1, 1 keeps none. A Defender belongs to the cell it is posted to, or that the Stronghold in it has called; a Wave that has set out belongs to neither. Each review tops the party up, the Defenders nearest the target first, so the dead are replaced. A party member still counts as posted on its Front Cell when Defenders are divided: the review sees it standing there. A cut-off Front Cell sends none.
- **Where it goes.** Into the edge-neighbour of the Front Cell that another swarm holds and that has the fewest hostile Defenders, ties by the lowest row and then the lowest column. It keeps that cell until nobody hostile holds it or the Front Cell is lost, whatever the hostile counts become.
- **What it does.** A member acts on every hostile Nanobot and every hostile structure in that cell, at the ordinary rate of fire; it moves, engages and Routs as under [ADR 0025](0025-defender-engagement.md); and it answers the Threats in that cell, as a Wave answers those at its target, and no others, which is how it walks up to the wire. `acts_on(Actor, Hostile)` stays the one rule: a party case is added for the actor, and any Defender acts on a hostile Defender out in a party as it does on one out in a Wave. A member is marked out (`SkirmishMember`), and staging looks at the party before the post.
- **The holder answers as to any Threat.** A hostile Defender in a Held Cell is a Threat, so two responders each; there is no second mechanism and no fire across the border from posts.
- **Taking the cell.** When no swarm holds the target any more, the swarm makes an Automatic Claim on it, unless the cell is refused to its Automatic Claims, at the moment nobody holds it, as an Attack's winning claim is made; the party stays until the swarm holds it, then goes back. Releasing the claim sends the party home. It is not an Attack: no button above the cell and no entry among Attacks, and a called Defender out in a party is not standing in its Stronghold, so an Attack ordered meanwhile does not take it.
- **A party avoids a stack.** A party sets out into an enemy cell only while the hostile Defenders standing there (the holder's Defenders, not those out in a Wave or a party; a Stronghold's called Defenders standing there count) number at most `skirmish_max_odds` for each of its members: 2 as shipped, so a party of 4 goes in against up to 8. Otherwise the Front Cell keeps those Defenders posted. A party already out is called home, as a released claim calls it, once the cell's Defenders pass that number by more than a quarter; the quarter keeps a wavering count from sending it out and home at every review. An undefended or thinly held cell is still taken, and a Stronghold on a Front Cell shields that Front. Before this rule the code lost 51, 39 and 44 Defenders in three minutes to a Front Cell beside a stack of 45 to 46, and a 180-strong army in six. At even odds (a key of 1) the bleeding stopped but parties rarely set out at all, a party being a tenth of its cell: cells holding 4 Defenders were never taken. A very large key restores parties that go in whatever stands there.
- **Every swarm skirmishes by this rule.** `skirmish_share` is the only setting, and the scripted opponent needs no plan change.
- **Reports.** The status panel shows the Defenders out in parties (a `Skirmishing` line while there are any). `battle.stats` (schema version 25) reports `party_defenders` at sample time and `party_deaths` and `party_cells_taken` since the match began.

## Considered Options

- **Fire across the border from the posts.** Rejected: it needs a second mechanism beside the Threat response, nobody moves, and the maintainer wants it to "look like an attack, with moves and stuff".
- **A slow rate of fire in place of a small party.** Rejected: the ordinary rate stays the rule everywhere, and a party is a small number of ordinary Defenders that the holder answers with the ordinary Threat machinery.
- **Parties sent in pulses.** Rejected: the review already tops a party up, so a pulse would be a second clock and a second kind of order.
- **Defenders as the only targets.** Rejected: a party that cannot fire on the wire could never empty the cell, and the cell is where "if no enemy defenders remain, it may capture" gets its meaning.
- **A cell left empty until an Attack.** Rejected: the maintainer said to "try to hold ground", and a cell nobody holds that the swarm does not claim is ground the next skirmish loses.

## Measured

One headless Standard match with the default opponent, to 25 simulated minutes (594 s of wall-clock), nobody playing. Swarm 0 is the scenario's player, whom nobody played: it kept the starting Defender Target of 16 and expanded by Automatic Claims alone. Swarm 1 is the Opponent Swarm, playing the Expand plan, whose Defender Target is four for each cell it holds. The match had not ended when the run stopped. Each row is the sample nearest the minute; the last four columns are changes since the previous row.

| Minute | Swarm | Held Cells | Defenders / Target | Out in parties | Lost in parties | Cells taken by parties | Minerals gathered per second | Defenders lost |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 5 | 0 | 39 | 16 / 16 | 0 | 0 | 0 | 0.9 | 0 |
| 5 | 1 | 21 | 81 / 84 | 0 | 0 | 0 | 4.3 | 0 |
| 10 | 0 | 67 | 16 / 16 | 0 | 0 | 0 | 0.1 | 0 |
| 10 | 1 | 40 | 157 / 160 | 0 | 0 | 0 | 2.6 | 0 |
| 15 | 0 | 71 | 12 / 16 | 0 | 0 | 0 | 2.0 | 58 |
| 15 | 1 | 84 | 187 / 336 | 0 | 0 | 0 | 4.4 | 79 |
| 20 | 0 | 44 | 0 / 16 | 0 | 7 | 0 | 2.6 | 78 |
| 20 | 1 | 109 | 236 / 436 | 7 | 17 | 6 | 4.0 | 76 |
| 25 | 0 | 34 | 0 / 16 | 0 | 0 | 0 | 0.0 | 0 |
| 25 | 1 | 144 | 380 / 576 | 20 | 0 | 12 | 5.3 | 0 |

The first Defenders died at 11.2 minutes, in Waves the opponent sent into the player's ground before the two grounds touched. The grounds first touched at 16.6 minutes (the first Front Cells' posts at 996 s for the player and 1001 s for the opponent), and the first party was out at 16.7 minutes. From minute 17 to 19 the front cost the player 61 Defenders (20 a minute, 6 of them in parties) and the opponent 53 (18 a minute, 16 of them in parties, 14 in minute 18 alone). The player had no Defender left from minute 20 and its ground fell from 73 to 34 Held Cells; the opponent's parties took 12 cells, six by the time the player had none and six after it. Over the whole match parties cost 24 of the 291 Defenders that died, 17 of the opponent's and 7 of the player's.

Is that "not too much"? For the opponent, yes: its parties out numbered 16 to 20 of its 200 to 380 Defenders, and in its worst minute they lost 14 while its Defender count rose. For the unplayed swarm the front was too much, but the parties were not why: it lost 18 a minute from minute 13 to 19 against a replacement of about 15 (11 to 22), almost all of it to Waves and to the Threats they raised, and it had a single member out at a time. `skirmish_share` stays at 0.1.

Acceptance scenarios on the final code (`NANO_SWARM_ACCEPTANCE_PROOF_ONLY=1 cargo bench --bench swarm_acceptance`, p95 against the budgets of ADR 0009, at a machine load of 5 to 7 on 20 cores): the whole frame 13.35 ms with the steady Threat response workload and 13.72 ms on the default rock map (budget 16.7); the allocation pass 0.89 and 0.73 ms (budget 2.0); a review of 5,000 Defenders that retargets half of them 1.78 ms of allocation and 9.08 ms of frame. The review that forms parties costs 0.3 ms more than before. Earlier runs at a load of 12 to 16 measured 24 to 26 ms for the whole frame, and the branch without parties measured 26 ms in the same conditions: the frame figures move with the machine.
