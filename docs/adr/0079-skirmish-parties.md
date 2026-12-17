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
- **Every swarm skirmishes by this rule.** `skirmish_share` is the only setting, and the scripted opponent needs no plan change.
- **Reports.** The status panel shows the Defenders out in parties (a `Skirmishing` line while there are any). `battle.stats` (schema version 25) reports `party_defenders` at sample time and `party_deaths` and `party_cells_taken` since the match began.

## Considered Options

- **Fire across the border from the posts.** Rejected: it needs a second mechanism beside the Threat response, nobody moves, and the maintainer wants it to "look like an attack, with moves and stuff".
- **A slow rate of fire in place of a small party.** Rejected: the ordinary rate stays the rule everywhere, and a party is a small number of ordinary Defenders that the holder answers with the ordinary Threat machinery.
- **Parties sent in pulses.** Rejected: the review already tops a party up, so a pulse would be a second clock and a second kind of order.
- **Defenders as the only targets.** Rejected: a party that cannot fire on the wire could never empty the cell, and the cell is where "if no enemy defenders remain, it may capture" gets its meaning.
- **A cell left empty until an Attack.** Rejected: the maintainer said to "try to hold ground", and a cell nobody holds that the swarm does not claim is ground the next skirmish loses.

## Measured

Pending: the figures of the match below the acceptance scenarios.
