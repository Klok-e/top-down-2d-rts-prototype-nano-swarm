---
status: superseded in part by ADR-0071
---

# Replace the scripted Strategic Controller with a learned brush policy

[ADR 0057](0057-let-the-brush-policy-choose-its-edit-count.md) removes the limit of four edits per decision, leaves enemy paint out of the observation, and adds the power network to it.

The scripted Strategic Controller encodes strategy as rules that need hand-tuning whenever economy or combat balance changes. The goal is an opponent that is credible for a novice, plays through the player's brush, and adapts to new balance by playing itself instead of having its rules rewritten. It plays Standard's Opponent Swarm and both sides of AI Battle.

## Decision

A learned policy chooses Paint, Erase, or wait under the player's intent write rules. Brush semantics, Nanobot autonomy, and victory conditions stay the same. Self-play is the main training method and, through a manual retraining command, the response to balance changes. Copying recorded matches of the scripted controller only gives the policy a functioning start.

The network has at most one million parameters and runs on the CPU during an ordinary match. A match keeps the weights it started with. When gameplay balance differs from the model's, the game warns and plays on.

The scripted controller is deleted, so the game keeps one controller. The maintainer accepted the first released policy after playing it in Standard. The release bars in the starting recipe are not conditions for that release; the [run log](../verification/learned-brush-policy.md) records how it compares with them.

The released model is compiled into the game from `assets/policy/` and can be overridden with `--policy`.

## Starting recipe

These choices are starting points. Evidence from training may change them without a new decision.

- Each swarm makes up to four single-cell edits every 30 ticks and may stop early. The scripted controller recorded for the start used the same limit.
- A plain convolutional network of about 168,000 parameters reads the current state and a short history, and grows if training plateaus. Actions are sampled with a seeded generator.
- Masked PPO in PyTorch plays the latest policy and past checkpoints. The reward is win, loss, or Draw, and a training cutoff is a truncation. A pull toward the copied policy fades out early. A shaped reward is added only if training plateaus.
- Once the policy can play, a small penalty per accepted edit discourages needless actions. Its total over a match stays well below the value of a win.
- Headless Rust workers run the real simulation and exchange binary frames with the trainer over stdio. The first PPO run may take about four days and can resume; retraining is limited to twelve hours.
- The game runs the model exported to ONNX through `tract`. Inference moves off the main thread only if it causes hitches. The released model is committed to Git; recordings and checkpoints stay local.
- A candidate qualifies at 50% on each layout over 100 side-swapped matches against the scripted controller, counting a Draw or cutoff as half, with a better score than the copied policy and 90% of its self-play matches finished within 108,000 ticks.

This decision supersedes the scripted decision rules in ADRs [0022](0022-strategic-controller-objective.md), [0023](0023-one-strategic-controller-policy.md), [0030](0030-fixed-staging-points.md), [0037](0037-retain-build-paint-under-supported-structures.md), [0044](0044-advance-a-bounded-frontline.md), and [0047](0047-stage-at-the-supply-edge-and-strike-within-charge.md), where they still apply. The novice-opponent objective, single shipped controller, and shared gameplay rules remain.

## Considered Options

- **Tune the scripted rules automatically.** Rejected: it may recover from balance changes more cheaply, but strategy stays limited to the hand-written rules.
- **Retrain on every balance save.** Rejected: tuning involves many saves, and a queue would serve long runs the designer can start deliberately.
- **Use a recurrent network or a transformer.** Rejected: the state is fully visible on a small fixed grid, and simulated matches are the bottleneck.
- **Drive training through the agent control interface or PyO3.** Rejected: the first takes several JSON round trips per decision, and the second couples the Python build to Bevy's dynamic linking.
- **Keep the scripted controller after release.** Rejected: it would be maintained only for recordings and comparisons, which retraining does not need.
