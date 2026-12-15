---
status: superseded in part by ADR-0071
---

# Let the brush policy choose how many edits to make, and observe what a player sees

The released brush policy made 3.9 of its four allowed edits per decision, and a per-edit penalty of 2e-5 left that unchanged, so the limit rather than the policy decided how much it painted. It also read the enemy's paint, which players cannot see, and saw none of the power network that powers Chargers and Production Facilities under [ADR 0055](0055-power-network-and-radius-charging.md).

## Decision

- A decision draws edits one at a time until it stops. One stop logit per decision is shared by every draw: each draw stops with its probability and otherwise takes one of the legal edits not yet chosen. The number of edits is geometric with a mean that depends on the state, and no limit caps it. Only the per-edit penalty during training discourages needless edits; retraining finds its size, and the [run log](../verification/learned-brush-policy.md) records it.
- The observation leaves out enemy paint, as a player's view does. It shows both swarms' Power Stations, built Power Lines, and Chargers and Production Facilities without power, with each swarm's station, line and stored-power totals. Planned Power Lines stay hidden until built, since a route's many plans would swamp the plan plane.
- Retraining adapts a release made for another layout. Inputs match by name: a removed input takes its weights along and a new one starts at zero. A release's per-slot stop logits become one stop logit whose bias keeps its average edit count.

## Considered Options

- **Keep per-slot stop logits with a larger limit.** Rejected: whenever the policy reaches the limit, the limit again decides how much it paints.
- **Let the stop compete with the remaining edits in one softmax, as the per-slot logits did.** Rejected: the chance to stop shrinks as more edits are legal, so without a limit a policy could paint much of the board in one decision.
- **A stop logit per draw.** Rejected: it needs an output for every draw of the longest decision, which brings a limit back.

## Consequences

Models made for the earlier layout no longer load in the game; `training/retrain.py` adapts the released one before training. A model that rarely stops can make many edits in one decision, so the per-edit penalty is what keeps a trained model's edits few.
