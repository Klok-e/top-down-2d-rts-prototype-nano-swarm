---
status: proposed
---

# Threats are answered from nearby

**Awaiting the maintainer's confirmation.** The default of the key below was chosen from the playtests of Dec 18, while the maintainer was away.

## Context

The spec names the lever: "The first lever, if defended ground proves too hard to take, is to draw Threat responders only from Garrisons near the Threat."

Before this decision a Threat was answered by any Defender of its swarm that was not out in a Wave or a Skirmish Party. The pairing took the nearest regions first (`src/nanobot/allocation/defender_response.rs` `ResponseWorkIndex::bounded`) and the Defender nearest the Threat (`ResponseGroup::best_pair`), with no distance limit, so the whole army answered a Wave anywhere on its ground.

The Attacks of Dec 18 lost: a Wave of 105 at the nearest enemy cell fell to 3, a Wave of 92 at a thin cell died in 90 seconds, and six playtests saw attackers die about 2.5 to 1 against Defenders on their own live ground.

## Decision

- A new Threat is answered only by Defenders whose post lies within `threat_response_reach_cells` Claim Grid cells of the Threat's cell, by the larger of the row and column distance. A post is the Border Cell of the Defender's Garrison or, for a Defender a Stronghold has called, the Stronghold's cell; a Defender with neither counts the cell it stands in. The key is `combat.threat_response_reach_cells` of `config/balance.ron` and the live tuning panel; its default is 3; a large value restores the earlier rule.
- A Defender already answering a Threat finishes the response when the Threat leaves its reach. Defenders further away keep their posts.
- A Wave or a Skirmish Party answers only the Threats of its target cell, as before, and has no reach.
- Defender Demand counts every Threat, answered or not.

## Measured

Scripted Standard matches with the play kit (both swarms at a Defender Target of 150, the player's 50 percent Stronghold ordering an Attack at the nearest enemy-held cell once 60 stood in it) are in the gameplay observations. At the default, at 2 and at 1000 the Wave of 75 reached the target and died within one to six minutes, killing 30 to 77 Defenders: the target was always the cell of the opponent's own 50 percent Stronghold, with 61 to 78 of its Defenders standing in it, so a Threat there was answered by Defenders that were already in the cell. Two more matches aimed at a cell beyond the reach of the opponent's Stronghold (4 to 5 cells past it) lost the Wave of 66 to 69 down to 4 to 10 in 30 seconds with the reach at 3 and at 1000 alike.

## Consequences

- Concentration at one place can beat an army spread along a border; it does not beat an army that is concentrated at that place as well, which an Attack at the nearest enemy cell meets.
- A swarm that is attacked at a cell far from its Garrisons and Strongholds answers it late or not at all, and its Defender Demand rises meanwhile.
