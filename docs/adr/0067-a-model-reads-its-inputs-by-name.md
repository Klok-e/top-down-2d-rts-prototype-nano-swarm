---
status: accepted
---

# A model reads its inputs by name

The observation must grow to show held ground (ADR 0063) before the Strategic Controller is retrained on it, and the scripted plans of the plan table read that observation. A model refused to load when its schema version differed from the game's, and its network had a fixed input shape, so any new input stopped the released policy from loading until a retrained one replaced it.

## Decision

- A model's manifest names the planes and scalars its network reads, in the network's order. The game feeds it exactly those inputs in that order, whatever order it encodes them in, and does not feed it inputs it does not name.
- The game lists the inputs it no longer encodes as retired. A retired input a model names reads as zeros. A model naming an input that the game neither encodes nor retires refuses to load, and the error names the input.
- The schema version is gone: the game no longer compares it, and the worker hello and new manifests no longer carry it. The training tools adapt a release or start from it as before; whether a release must be adapted is decided by comparing its input names with the worker's.
- The planes the legality mask reads stay first, in their order, because the mask reads the game's observation, not a model's.
- The observation gains each swarm's Held Cells, the observing swarm's cut-off cells and its Objective as planes, and each swarm's Held Cell count and Root health as a share of `root_health` as scalars. A model trained before them reads none of them.
- The headless match worker's result reports each swarm's Held Cells, cut-off cells, starting cells lost and minerals gathered over the last simulated minute, so the plan table can show whether a plan keeps its ground and keeps gathering.

## Considered Options

- **Bump the schema version for each change and ship the observation with the retrained policy.** Rejected: the released policy would stop loading at the first new input, and the scripted plans need the new inputs before retraining.
- **Encode the new facts into existing planes.** Rejected: it changes what a trained model reads under names it already knows.

## Consequences

The released policy keeps loading and playing while the observation grows, untrained on what the new inputs show. Retraining from it adapts its weights by name, so new inputs start at zero weight. A plane or scalar that is removed must be listed as retired for as long as a model in use names it.

## A scripted plan as the Opponent Swarm

So that the maintainer can play Standard against a scripted plan before the Strategic Controller is retrained, the game can leave the Opponent Swarm to a driver outside it.

- The launch option `--outside-opponent` gives every Standard match's Opponent Swarm an outside controller. It decides on the Strategic Controller's cadence but makes no edits: it encodes the swarm's observation and keeps the latest one. Other scenarios and swarms are unchanged.
- Agent control serves that observation, the bytes a trained model would read, with the board's mapping to Intent Grid cells. A plan's `decode`, `claims`, `wanted` and `edits` therefore run on it unmodified, as in the plan table.
- Agent control's paint edits name the swarm they apply to. An edit for the outside-driven swarm obeys the write rules of the Strategic Controller's edits and is noted in that swarm's next observation as its own recent edit. An edit for any other swarm but the player's is refused, and the player's swarm keeps the Player Equivalence rules.
- The driver polls for each new decision, applies the plan's edits at most four per decision, and starts over when the match changes.

Considered: building the plan's `View` from the agent control state snapshot. Rejected: the snapshot lacks reachable and open ground, home and deposit planes and the board rotation, so a second decoder would have to reproduce the encoder and could drift from what the plans see in the table.

## The Charger and Charge inputs are retired

With Chargers and Charge removed ([ADR 0065](0065-held-ground-buff-without-charge.md)), the game no longer encodes the planes `OwnCharger`, `HostileCharger`, `OwnCharge` and `HostileCharge` or the scalars `OwnCharge`, `OwnChargers`, `HostileCharge` and `HostileChargers`. It lists them as retired, so the released policy, which names them, reads zeros there and keeps playing. A model trained on the observation from now on does not name them; retraining from the released policy drops their weights.
