---
status: proposed
---

# Attacks keep what they take, and a swarm that cannot recover is eliminated

**Awaiting the maintainer's confirmation.** The playtests of Dec 18 showed three problems, and the rules below were decided from them while the maintainer was away.

## Context

Six 25-minute playtests on the Stronghold and Attack code showed:

- A Wave that took a cell claimed it, but the claim stood behind the swarm's older Automatic Claims, so the taken cell stayed a pending claim for minutes while the swarm grew elsewhere.
- Once the claim cleared the target, a second order from the Stronghold was refused as "not hostile", so a Wave that held a cleared cell could not be reinforced.
- A Wave that lost or was cancelled left its claim behind, which the swarm then grew into as if its controller had made it.
- A swarm with no Nanobot and no way to make one stayed in the match while it held ground, though it could only lose.

## Decision

- **Claims are served by class, oldest first within each class**: first the claims an Attack made on winning its target, then the claims the swarm's controller made, then Automatic Claims. A claim keeps the class it was made with. An Automatic Claim the controller then claims by hand becomes the controller's, and an Attack's claim on a cell the controller or the swarm itself already claimed changes nothing, though on an Automatic Claim it makes it the Attack's. Skirmish Party claims are Automatic Claims. This amends "oldest claim first" of [ADR 0071](0071-the-claim-is-the-only-paint.md), [ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md) and [ADR 0076](0076-the-swarm-claims-for-itself-when-nothing-is-growing.md).
- **Reinforcing works while an Attack is under way.** An order from a Stronghold whose Attack is under way, at that Attack's target, sends the called Defenders standing there to join it, whoever holds the target at that moment. An order from a Stronghold with no Attack at a cell nobody holds is refused as before. This reverses an acceptance of the review of [ADR 0078](0078-strongholds-and-attacks.md).
- **An Attack's claim ends with the Attack.** When an Attack ends without its swarm holding the target (all members dead, or cancelled), the claim it made is released, unless the controller has claimed the cell itself or another Attack of the swarm is still at the target. The release leaves no refusal, so the swarm may claim the cell again by itself.
- **After a won Attack the members go back to the Stronghold** and are reported as returning, in the agent state (`defenders.returning`) and the status panel, until they stand there. "Out in Waves" counts only the members of Attacks that are under way.
- **A swarm that cannot recover is eliminated.** Besides holding no Held Cell, a swarm is eliminated when it has had a living Worker and has none, and has no operational Production Facility that is making a Worker, holds a Worker's cost in its input, or could be brought it (minerals in a Stockpile of the swarm and a living Hauler). A swarm with a Worker is never eliminated by this rule: it can still build. The line is drawn at "has had a Worker" so a fixture that starts a swarm with structures or Defenders only, and the first tick of a match, are not eliminations. A suspended or collapsing facility, and another swarm's facility, do not count. The first version of the rule (no living Nanobot at all) was widened after round-2 playtests in which three matches were kept alive for five to ten minutes by Haulers alone.
- **A claim whose cell another swarm comes to hold is withdrawn**, whatever its class, at the moment the other swarm holds the cell, and the cell is not refused to the swarm's Automatic Claims: it may want it back. Four playtest players met claims that sat pending and drawn for the rest of the match on cells the enemy had taken. This reverses the detail of [ADR 0078](0078-strongholds-and-attacks.md) that such a claim stays pending and sends nobody. A cell an Attack's Wave holds after a win is held by nobody else, so its claim stands.

## Considered options

- **Eliminate a swarm at its last Nanobot.** Rejected: a facility that is building one, or holds the minerals, will make the swarm again.
- **Count a minimum balance or income as recovery.** Rejected: only minerals in a facility's own input start a Worker without a Hauler.
- **Keep one claim order and mark Attacks' claims.** Rejected: a claim already has its time; a class is what service needs.

## Consequences

- A taken cell becomes a Held Cell as soon as the grown wire reaches it, ahead of the Automatic Claims.
- A swarm that loses its last Nanobot with an empty facility ends the match at once, instead of an unplayed or a defeated swarm lingering on its ground.
