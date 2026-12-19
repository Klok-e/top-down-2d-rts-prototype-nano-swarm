---
status: accepted
---

# A replay is the orders of a match

Decided for the replay of #166 (T38). [A match is a function of its orders](0086-a-match-is-a-function-of-its-orders.md), so a recorded match is kept as what it started from and the orders it was given, and watched by simulating it again in the game.

## Decision

1. **The file is one JSON document**, `*.nsreplay.json`, with a line for each field, order, checksum and tuning group: `format` (1), `code_revision` and `dirty_worktree` as battle statistics report them, `scenario`, `layout`, `seed`, `controllers` (what drives each swarm), `end_tick`, `outcome`, `orders`, `checksums` and the whole `tuning` at tick 0. A file of another format version is refused.
2. **What is logged** is every accepted order of the player (brush, Stronghold gesture, buttons, keys, tuning panel) and of agent control, an outside driver's included, with its swarm and source. A scripted plan's orders are not: the plan is a function of the world and gives them again. A match played by a trained policy or an in-process driver cannot be saved, since their orders are not recorded.
3. **The tick invariant.** Orders fall between fixed ticks. An order logged at a count of N completed ticks is in effect for tick N + 1, and playback applies it before any other system of that tick, in log order, through `apply_order`, the function agent control gives it by.
4. **A replay checks itself.** The recorded match takes the total of `state.checksum` every 600 ticks and at its end (a quarter of a millisecond at minute 10 of a Standard match), at the end of the tick and before any order given after it. Every file's last checksum is at its `end_tick` and follows the orders given there, which playback applies before it compares, so nothing a file holds goes unchecked. Playback compares each and keeps the first mismatch on screen, in the log and in `replay.status`, and plays on. The result always gives how many of the file's checksums were compared; orders that are now refused and modified builds are on screen too.
5. **A replay session has no player swarm.** It has the rules of a spectated match, so every control of the player is off by the rule that already turns it off in AI Battle, and agent control refuses orders. Its tuning is the file's and is written nowhere. It is a watched session of a known length: the match clock shows where it is, and the watch speed changes when ticks run, never what they do, so orders and checksums keep their exact ticks at 16x.
6. **Recording ends with the match**: nothing after the outcome is in the file. A match of at least a minute whose session ends without an outcome is saved as it stands, since few matches reach one.
7. **A session starts as the first one of a process does**, since a recorded match may follow others and its replay does not. What a system keeps between ticks starts again with the session (`SessionLocal`), and what is ordered or counted from the start of the process is counted from the session's.

## Consequences

- A replay is tied to the code revision that recorded it: a changed rule is a different function. Another revision plays the file with the fact shown, and the checksums tell whether it still agrees.
- It holds whichever kind of run recorded the match, drawn or the simulation alone, at any watch speed and wherever the viewer's camera goes ([ADR 0086](0086-a-match-is-a-function-of-its-orders.md) lists what was compared).
- A new way to give an order must log it, or replays of matches that use it diverge. Claims have a trap: claiming a cell the swarm already claims by itself returns "unchanged", yet makes the claim the controller's.
