---
status: accepted
---

# The player sets the Defender Target

[ADR 0074](0074-post-defenders-on-the-border-and-muster-by-claims.md) sized the army by the ground: every claimed and held cell asked for `garrison_size` Defenders. With every swarm now claiming for itself ([ADR 0076](0076-the-swarm-claims-for-itself-when-nothing-is-growing.md)) that rule grew armies of 264 and 292 Defenders in a 15-minute match in which the swarms never met, and gave the player no say over how much of the economy went to the army. The maintainer asked: "add a ui to allow player to select target defender count (not a slider) - has to be controllable from keyboard" (#166).

## Decision

- **One number.** Each swarm has a Defender Target, a whole number that starts at `defender_target_start` (16, a key of `config/balance.ron` and of the live tuning panel). Defender Population Demand is the target, or the swarm's active Threat count if that is greater, whatever ground the swarm holds. `garrison_size` is gone from the code, the balance file and the panel; a balance file that still has it loads, the key ignored.
- **A target belongs to a match.** A swarm is given the starting value when it appears (unless its scenario's setup has set a target), before the first tick, so a change of `defender_target_start` reaches a swarm at the start of its next match and not a running one, and a match that restarts gives every swarm the starting value again.
- **The player's keys.** `=` raises the player's target by 10 and `-` lowers it by 10, and with Shift held the step is 50; the numeric keypad's `+` and `-` do the same. The target never goes below 0. The keys do nothing while a field of the tuning panel has the keyboard, while the menu is open, or in a match with no player. The status panel shows the living Defenders against the target and the two keys beside it: `Defenders 12 / 16   [-] [=]`.
- **Lowering the target removes no Defender.** Posts divide the Defenders that are alive, so the surplus stays posted where it stands. Nothing counts it as a shortage or replaces it as it dies: facilities make Defenders again only once fewer are alive, or being made, than the target asks for.
- **Other controllers.** Agent control's `army.target { swarm, count }` sets any swarm's target through the write path the keys use, and its state and AI Battle statistics (schema version 22) report each swarm's `defender_target`. The scripted plans set their swarm's target to four for each cell it claims and holds at each decision. That arithmetic is a constant of the plans (`DEFENDERS_PER_HELD_CLAIM` in `src/brush_policy/plan.rs` and `training/plans.py`), not a setting of the game. A Strategic Controller that never sets a target, such as a learned policy or a driver of a match worker, is given the plans' rule by its wrapper at each decision. A swarm left to a driver outside the game is given it too until the driver first sends `army.target`; from then on the game never writes that swarm's target again in that match, and a restart forgets it. A scripted or policy swarm's plan owns its target, so `army.target` on it is overwritten at its next decision.
- **It replaces** the Defender demand part of ADR 0074: the posts, the Muster and the Waves stay as that ADR and ADR 0066 set them.

## Considered Options

- **A target for each held cell.** Rejected: it keeps the army tied to the ground, which is the problem; a player who wants a larger army would have to claim more, and one who wants less would have to give ground up.
- **The target as a ceiling on the ground rule.** Rejected: two numbers would decide the army, and the one the player cannot see would still set it whenever it was the smaller.
- **Expansion that waits for the army.** Rejected: the maintainer tied the rate of expansion to available Workers alone, and an army that gates the claims would make the target a second brake on it.

## Measured

One headless Standard match with the default opponent to 15 simulated minutes (288 s of wall-clock). Swarm 0 is the scenario's player, whom nobody played: it kept the starting target of 16 and expanded by Automatic Claims alone. Swarm 1 is the scripted opponent, whose plan sets its target to four for each cell it claims and holds at each decision. Each row is the sample at that minute.

| Minute | Swarm | Held Cells | Workers | Defenders | Defender Target |
| --- | --- | --- | --- | --- | --- |
| 5 | 0 | 38 | 5 | 16 | 16 |
| 5 | 1 | 21 | 14 | 84 | 84 |
| 10 | 0 | 62 | 5 | 16 | 16 |
| 10 | 1 | 40 | 18 | 155 | 160 |
| 15 | 0 | 83 | 5 | 16 | 16 |
| 15 | 1 | 65 | 23 | 251 | 260 |

- **The unplayed swarm stayed small.** It held 83 cells at minute 15, against 68 in the match of ADR 0076, with 16 Defenders where it had 272.
- **The scripted opponent still follows the ground.** Its plan asks for four Defenders for each cell it holds, so it had 251 Defenders at 65 cells, as before: the rule moved from the game to the plans, and a plan that wants a smaller army sets a smaller target.
- **No fighting.** No Defender had died and no Filament had been lost by minute 15. The fixed tick's p95 at minute 15 was 5.9 ms.
