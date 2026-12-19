# Agent Control

The agent control interface drives a real nano-swarm process without OS input automation. Every launch opens it, including a game the user starts themselves, with either the normal window or GPU-backed offscreen presentation. There is no flag to disable it ([ADR-0032](../adr/0032-agent-socket-always-on.md)). It communicates through FIFOs rather than sockets or network ports, so it works between separately sandboxed commands ([ADR-0051](../adr/0051-agent-control-over-fifos.md)).

Agents may extend the agent-control interface as they see fit.

## Launch

```bash
cargo run
cargo run -- --headless
cargo run -- --headless --width 1280 --height 720
cargo run -- --replay match.nsreplay.json
```

The interface requires `XDG_RUNTIME_DIR` and reads connection requests from its control FIFO:

```txt
$XDG_RUNTIME_DIR/nano-swarm/control.fifo
```

Startup fails if the control FIFO cannot be created, including when another nano-swarm process holds it. Launch your own processes with a private runtime directory so they never contend with the user's game at the standard path:

```bash
mkdir -p .tmp && rt=$(mktemp -d "$PWD/.tmp/ns.XXXXXX")
XDG_RUNTIME_DIR="$rt" cargo run -- --headless
python scripts/nano_swarm_control.py --control "$rt/nano-swarm/control.fifo" state
```

The game can run in one command, including a background one, while the client runs in later commands; both may run inside the agent sandbox. Remove the directory after `shutdown`. Without `--control`, the client connects to the standard path, which is normally the user's own running game.

Headless mode disables Winit and creates no desktop window. UI layout, fixed simulation, and GPU screenshots remain active, but the offscreen target is drawn only for the frames asked for: each frame of a `frame.wait` with `frames`, and the frames of a `screenshot.capture` until its readback is done. A `frame.wait` with only `fixed_ticks` draws nothing, so an unwatched headless run spends no GPU time. The runner handles `AppExit` and Ctrl-C; its default pacing is 60 application frames per second. `--headless --unbounded` advances one fixed simulation tick per application update without frame sleeping for any scenario. A watched session set to a higher speed with `watch.speed` runs that many ticks per update instead. See [AI Battle](../ai-battle.md) for launch options and statistics.

A built executable links the Rust standard library and Bevy dynamically. When launching without Cargo, add their directories to the library path and tell Bevy where to find the checkout's `assets/`:

```bash
host=$(rustc -vV | sed -n 's/^host: //p')
export LD_LIBRARY_PATH="$(rustc --print sysroot)/lib/rustlib/$host/lib:$PWD/target/release:$LD_LIBRARY_PATH"
export BEVY_ASSET_ROOT="$PWD"
```

The executable must load the Bevy library from its own build. A later build of the same profile replaces `target/<profile>/libbevy_dylib.so`, and an older executable then fails with an undefined symbol. To compare executables from different revisions, copy each executable together with its `libbevy_dylib.so` into its own directory and put that directory on the library path, or build them in separate target directories.

Headless width and height are each capped at 8,192 pixels, with a total budget of 16,777,216 pixels, so invalid CLI input fails before allocating the render image.

## Verify scenario restarts and AI Battle statistics

Run the verifiers from the repository root and give each a fresh artifact directory. The verifiers obtain the executable and its runtime library path from the same Cargo build. Set `CARGO_TARGET_DIR` to select a build cache. Each verifier uses a private runtime directory.

```bash
mkdir -p .tmp &&
  run_dir=$(mktemp -d .tmp/live-checks.XXXXXX) &&
  python3 scripts/verify_session_restart.py --artifacts "$run_dir/restart" &&
  python3 scripts/verify_ai_battle.py --artifacts "$run_dir/battle"
```

The restart check verifies that switching scenarios and restarting Standard both open an in-progress match at the starting zoom within the same process. The battle check verifies that spectator claiming is rejected, that `battle.stats` serves an in-progress summary with no winner and at least two samples, and that Ctrl+C exits without writing files. Both check control FIFO cleanup and save screenshots and a process log in their artifact directory.

## Client

The client uses only Python's standard library:

```bash
python scripts/nano_swarm_control.py hello
python scripts/nano_swarm_control.py state
python scripts/nano_swarm_control.py state --details --cell-limit 1
python scripts/nano_swarm_control.py state --cell-offset 10000 --cell-limit 10000 --map-revision 42
python scripts/nano_swarm_control.py menu
python scripts/nano_swarm_control.py button menu.sandbox
python scripts/nano_swarm_control.py button menu.start
python scripts/nano_swarm_control.py claim 2 0 --swarm 0
python scripts/nano_swarm_control.py release 2 0 --swarm 0
python scripts/nano_swarm_control.py camera 1024 256 2
python scripts/nano_swarm_control.py pan 128 -64
python scripts/nano_swarm_control.py wait --fixed-ticks 60
python scripts/nano_swarm_control.py screenshot --name assault
python scripts/nano_swarm_control.py replay-save match.nsreplay.json
python scripts/nano_swarm_control.py replay-status
python scripts/nano_swarm_control.py shutdown
```

Use `--control PATH` to target a non-default control FIFO and `--timeout SECONDS` to override the 320-second client timeout.

## Wire Format

To connect, a client creates two FIFOs it owns and writes one connection request line to the control FIFO:

```json
{"connect": {"requests": "/tmp/claude/nano-swarm-client-x/requests", "responses": "/tmp/claude/nano-swarm-client-x/responses"}}
```

The line must fit in 4,096 bytes so concurrent clients' requests cannot interleave. The client then opens its request FIFO for writing and its response FIFO for reading, in that order; the game opens the other ends once it reaches the connection request. Paths that are not FIFOs owned by the game's user are ignored. A client that does not open its response FIFO within five seconds is dropped. Closing the request FIFO after the last request still lets the client receive its responses; closing the response FIFO disconnects it, and so does leaving a response unread for 30 seconds. `scripts/nano_swarm_control.py` implements this handshake.

The game serves one client at a time; later connection requests wait in the control FIFO. Requests are processed sequentially as newline-delimited JSON. One line may contain at most 65,536 bytes, excluding its newline, and must complete within 30 seconds.

```json
{"id": 7, "method": "claim", "params": {"x": 2, "y": 0, "swarm": 0}}
```

Request IDs may be unsigned integers or strings. Successful responses have this shape:

```json
{"id": 7, "ok": true, "frame": 120, "fixed_tick": 121, "result": {"changed": true}}
```

Errors use the same completion clocks:

```json
{"id": 7, "ok": false, "frame": 120, "fixed_tick": 121, "error": {"code": "match_finished", "message": "the match is already complete"}}
```

The response ID is `null` only when an invalid or oversized request does not contain a recoverable ID.

## Synchronization

`frame` is the number of main-world frames completed in `Last`, immediately before render submission. `fixed_tick` is the number of completed 60 Hz simulation ticks. Immediate command responses contain the last completed clocks observed when the command enters `PreUpdate`; the command contributes to the following frame. Use `frame.wait` when a command must complete a subsequent frame before inspection. A subsequent command from the same client enters on a later frame.

`frame.wait` accepts `frames`, `fixed_ticks`, or both. It responds only after both requested deltas have completed. Each delta is limited to 18,000, or five minutes at 60 Hz. The server adds ten seconds of response-deadline grace for scheduling overhead. The response comes at the end of an update, so in a watched session at 16x a `fixed_ticks` wait can end up to 15 ticks past its target. Waiting does not pause simulation; in headless mode the frames of a `frames` wait are drawn and a `fixed_ticks` wait draws none. A finished headless or simulation-only AI Battle stops advancing fixed ticks, so a wait that cannot reach its `fixed_ticks` target completes once its `frames` target is met, and its result adds `halted` with the battle's termination reason (`tick_limit` or `swarm_elimination`).

```json
{"id": 8, "method": "frame.wait", "params": {"frames": 30, "fixed_ticks": 60}}
```

Screenshot capture is asynchronous. A request received before any render submission is deferred to the first submitted frame so an immediate startup capture cannot read the offscreen target's unrendered clear state. Simulation continues while GPU readback is pending. Its response is sent only after PNG encoding, file creation, and owner-only permissions complete. `capture_frame` and `capture_fixed_tick` are stamped immediately before the target frame is submitted to the renderer; the response envelope clocks identify later readback completion when applicable.

## Methods

| Method | Parameters | Result |
| --- | --- | --- |
| `session.hello` | none | Protocol version and supported methods |
| `perf.hitches` | optional `after_id` | Closed hitch episodes with full frame detail and a count of evicted episodes |
| `battle.stats` | optional `after_sample`, `after_hitch`, `after_mineral_starvation_onset` | AI Battle summary, per-second samples, compact hitch summaries, and mineral starvation onsets |
| `state.get` | optional `cell_offset`, optional `cell_limit`, optional `map_revision`, optional boolean `details` | Sparse game-state snapshot page |
| `state.checksum` | none | The simulation's checksum at the current fixed tick: `tick`, `total` and one `value` and `records` count for each of `nanobots`, `structures`, `planned_structures`, `filaments`, `held_ground`, `claims`, `stockpiles`, `deposits`, `army`, `defender_targets`, `upkeep`, `outcome`, `planning` and `navigation`, values as 16 hexadecimal digits |
| `button.press` | `button` | Activates a stable real UI button |
| `watch.speed` | optional `speed` (1, 2, 4, 8, 16, or 0 to pause) | Sets the speed of a watched session (an AI Battle or a replay) when given, and returns `speed`, `paused` and `reached`, the simulated seconds for each real one over the last second (null until a second has passed at this speed). Refused with `session_not_watched` or `invalid_speed`. A paused session runs no fixed tick, so a `frame.wait` with `fixed_ticks` does not complete |
| `menu.toggle` | none | Opens or closes the scenario menu, like Escape |
| `tuning.get` | none | Revision, field metadata and values, editor state |
| `tuning.set` | `key`, numeric `value` | Applied key, value, and revision |
| `tuning.toggle` | optional `group` | Editor `open` state |
| `claim`, `release` | `x`, `y`, `swarm` | Whether the named swarm's claim changed |
| `observation.get` | `swarm` | The observation a trained model reads for a swarm left to an outside driver |
| `army.target` | `swarm`, `count` | Sets the swarm's Defender Target to `count` and returns it; `unknown_swarm` when no such swarm is in the match |
| `stronghold.set` | `swarm`, `cell` (`[x, y]`), `share` | Gives the Held Cell `share` percent (5, 10, 20 or 50) of the swarm's Defenders as a Stronghold; refused with `invalid_share`, `cell_not_held` or `shares_over_100` |
| `stronghold.clear` | `swarm`, `cell` | Takes the cell's share away, which cancels its Attack; `not_a_stronghold` when it has none |
| `attack.order` | `swarm`, `from`, `target` | Sends the called Defenders standing in the Stronghold `from` as a Wave to the cell `target`, which another swarm holds, or at which the Stronghold's Attack is already under way, whoever holds it, so that the Defenders now standing there join it; refused with `not_a_stronghold`, `target_not_hostile`, `nobody_standing` or `attack_under_way` |
| `attack.odds` | `swarm`, `from`, `target` | Read-only: what an Attack ordered now from the Stronghold `from` at `target` would set out and meet, as the player's targeting line and the scripted plans count it. `set_out` (called Defenders standing in the Stronghold now), `walking` (called ones still on their way), `hostile_nearby` (the hostile Defenders an Attack at `target` would meet: those that may answer a new Threat there, posted (Garrison post, else Stronghold cell, else where they stand) within `reach`, the `threat_response_reach_cells` key, of it, plus any that stands in it; Defenders in a Rout, committed or returning, and members of a Wave or Skirmish Party elsewhere, do not count; the plan's own count is the same), `needed` (attackers an even fight against them takes: their number times what the Held Ground buff makes a Defender worth, rounded up), `verdict` (`good` at 1.25 times that, `even` at it, otherwise `poor`) and `refusal` (what `attack.order` would be refused with, or null). `set_out` counts the Defenders an order would send, by the rule the order uses |
| `attack.cancel` | `swarm`, `target` | Cancels the swarm's Attack at `target`, which sends its Wave back to the Stronghold; `no_attack` when none is out |
| `replay.save` | optional `path` | Saves the match so far as a [replay](#replays): its absolute `path`, `bytes`, the number of `orders` and `checksums`, and `end_tick` |
| `replay.status` | none | How the [replay](#replays) being played goes, or the match being recorded |
| `camera.set` | `x`, `y`, optional `zoom` | Applied camera view |
| `camera.pan` | `dx`, `dy` | Applied camera view |
| `frame.wait` | optional `frames`, optional `fixed_ticks` | Actual elapsed clocks, plus `halted` when a finished battle cut the wait short |
| `screenshot.capture` | optional `name` | Absolute path, dimensions, and capture clocks |
| `process.shutdown` | none | Requests a clean successful `AppExit` |

Each swarm in a `state.get` result holds an `economy` object with its Income, Spending Capacity (its Defenders' upkeep included, which `upkeep` gives alone, with `upkeep_paid`, the unpaid `upkeep_debt` and the Defenders disbanded for want of it as `defenders_disbanded`), Reserve Target and reserve stock, `income_capacity` (what its Resource Deposits on live Held Cells could yield a second, as the scripted plans read it), completed Source Stockpile count (`source_stockpiles`), and its Gather and Haul Quota figures. The Haul Quota's figures, `income` included, are null until its first 20-second window ends. Its `ground` object lists its Held Cells as `held_cells`, the cut-off ones among them as `cut_off_cells`, its claimed cells as `claimed_cells`, the claimed cells it does not hold as `pending_cells` and the cells it is growing into as `growing_cells`, each as `[x, y]` Claim Grid cells ordered by row, then column. Of the pending claims its controller made, those it is not growing into are its `waiting_claims` (`[x, y]` cells: wire comes to them once the claims before them are held) and its `blocked_claims` (no way for wire leads to them from its live ground through the cells it holds or has claimed), each an object with its `cell` and what the swarm's latest search for a way found as `reason`: `no_way` (no way yet; the swarm claims the cells that open one when it has nothing growing and a Worker idle), `way_released` (every way leads through a cell whose claim the controller released, which the swarm does not claim for itself) or `walled_in` (terrain, structures or another swarm's ground close the claim off). `automatic_claims` counts the claims the swarm has made for itself since the match began. Its `strongholds` lists each Stronghold as `cell`, `share` (percent), `called` (the Defenders it has called, those out in its Wave included) and `standing` (called Defenders standing in its cell, not in a Rout), and its `attacks` each Attack as `from` (the Stronghold), `target`, `alive` (living members of the Wave) and `set_out` (members that have set out, those that joined later included). Its `defenders` object counts the living Defenders posted on Border Cells or awaiting a post as `garrison`, those called by a Stronghold and not out as `stronghold`, those out in the Wave of an Attack that is under way as `wave`, and the members of a Wave whose Attack has ended, on their way back, as `returning`; Defenders out in a Skirmish Party are counted in their other role as well and listed as `party`. Its `attack_counts` object counts the Attacks the swarm has `ordered`, `cancelled`, `won` (the target held) and `lost` (all members dead).

The Source Stockpile count includes damaged and suspended completed mineral Sources, but not plans or unmarked Stockpiles.

A `claim` or `release` names the swarm it edits: the player's swarm as the mouse does, or a swarm left to an outside driver. It touches no other swarm's claims.

Player-action commands are rejected after Victory, Defeat, or Draw. State, camera, screenshot, wait, hello, and shutdown remain available for terminal-state inspection. With the scenario menu closed, `button match.dismiss` hides the visible result banner so you can inspect the completed match. It returns `button_unavailable` when the banner is hidden or the menu is open.

## Replays

Every match is recorded as it is played: what it started from, each accepted order of the player and of agent control with its tick, and the simulation checksum every 600 ticks ([ADR 0087](../adr/0087-a-replay-is-the-orders-of-a-match.md)). `replay.save` writes the match so far. Without a `path` the file is `<date>-<time>-<scenario>.nsreplay.json` in `replays/` under the game's configuration directory (`$XDG_CONFIG_HOME/nano-swarm`, else `~/.config/nano-swarm`), where a match is also saved by itself, except under `--simulation-only`: at its outcome or, once it has run for a minute of simulated time, when another scenario starts or the process quits (`process.shutdown`, Ctrl-C, the closed window; SIGTERM and SIGKILL end it without saving). It fails with `replay_incomplete` in a match played by `--policy`, whose orders are not recorded, with `replay_playing` during a replay, with `replay_unavailable` before the match's first tick and with `replay_failed` when the file cannot be written.

`--replay PATH` simulates the recorded match again and compares the checksums. The file gives the scenario, layout, seed, controllers and tuning, so the flag cannot be combined with theirs. The viewer has a spectator's view, the camera and the watch speed (`watch.speed`, or the keys), which changes nothing in the match; `claim`, `release`, `army.target`, `stronghold.*`, `attack.order`, `attack.cancel` and `tuning.set` are refused with `replay_playing`. At the file's last tick the match pauses, the line at the top says how many checksums were compared and whether all matched, and a `frame.wait` for further `fixed_ticks` completes with `halted` set to `replay_end`. Starting a scenario from the menu leaves the replay, and the process goes back to the seed, layout, controllers, outside driver and tuning it had before the replay.

In the menu, `menu.watch_replay` lists the files of the replay directory and of `--replay-dir DIR`, newest first by the time they were written, with scenario, length, players, outcome and a mark for another or a modified build. Choosing a row leaves the session, saving its match as any start of a scenario does, and plays the file as `--replay` does. `menu.watch_again` restarts the replay in view. `menu.save_replay` is `replay.save` without a path; the menu shows the path or the error.

During a replay `replay.status` returns `state` (`playing` or `ended`), `tick` and `end_tick`, the watch `speed` (0 when paused), `orders_applied`, `orders_total` and `orders_refused` (accepted when recorded, refused now), `checksums_compared` and `checksums_total`, `first_mismatch` (the tick of the first checksum that differed, or null), `outcome` and `recorded_outcome`, and the code revisions `recorded_revision` and `running_revision`, each with its `dirty_worktree` flag. Otherwise `state` is `recording` with the `tick` and the number of `orders` and `checksums`. A replay agrees only with the revision that recorded it.

## Hitch episodes

```bash
python scripts/nano_swarm_control.py perf-hitches
python scripts/nano_swarm_control.py perf-hitches --after-id 27
```

`perf.hitches` responds immediately and returns a result with `episodes` in ascending ID order and `dropped`, the cumulative count of episodes evicted from memory. The optional unsigned `after_id` selects episodes with strictly greater IDs. Pass the largest ID from the previous response to fetch new episodes. With no cursor, the result includes all retained episodes. The [recorder reference](../performance/hitch-recorder.md) describes the per-frame fields, episode boundaries, and retention.

## Battle statistics

```bash
python scripts/nano_swarm_control.py battle-stats
python scripts/nano_swarm_control.py battle-stats --after-sample 41 --after-hitch 2
python scripts/nano_swarm_control.py battle-stats --after-mineral-starvation-onset 13
```

`battle.stats` serves the in-memory statistics of the running AI Battle. It returns `battle_unavailable` outside an AI Battle recording.

- `summary` holds the run's metadata, tuning, `status`, `outcome`, `termination_reason`, and `samples` (the sample count). `status` is `in_progress` with a null `termination_reason` while the run continues. Swarm Elimination gives `completed` with `swarm_elimination`. The tick limit gives `interrupted` with `tick_limit`. Statistics stop changing after the end. A headless or simulation-only battle then freezes its simulation and serves `battle.stats` until `process.shutdown`, with no idle timeout.
- `samples` holds one sample per simulated second plus a final partial sample on the tick the run ends. Each sample is an object whose `swarms` array has one object per swarm, holding the sample's fields. Numbers are numbers, `deposit_extraction` is a nested array, and fields without a value, such as frame timing in unbounded runs, are null. Sample-level columns repeat in each swarm object.
- `hitches` holds compact hitch summaries with `start_frame`, `end_frame`, `start_fixed_tick`, `hitch_count`, `worst_frame_ns`, `catch_up_ticks`, `top_phases`, and `nanobots`. The first 1,000 are kept; `summary.hitch_episodes_suppressed` counts later ones.
- The optional unsigned cursors `after_sample` and `after_hitch` select entries whose zero-based recording-order indices are greater than the cursor. An omitted cursor returns the whole list, and a cursor at or above the highest index returns an empty list. `last_sample` and `last_hitch` are the highest index so far, or null while the list is empty, and `summary.samples` equals `last_sample` + 1. Pass the previous `last_*` values as cursors to poll for new entries.
- `mineral_starvation_onsets` holds the newest 1,000 onsets in ascending `index` order. `after_mineral_starvation_onset` is an optional unsigned cursor that selects strictly greater indices independently of the other cursors. `last_mineral_starvation_onset` is the latest index, or null before the first onset. `mineral_starvation_onsets_evicted` is the cumulative count of evicted onsets. `mineral_starvation_onsets_omitted` counts evicted onsets after the supplied cursor, or all evicted onsets when the cursor is omitted. See [the onset fields](../ai-battle.md#recorded-results).

## Live tuning

Use `tuning.get` to discover exact field keys, groups, display units, steps, and bounds. Each field includes `key`, `group`, `label`, `unit`, `step`, `scale`, `min`, `max`, and `value`; `scale` is display units per native unit. The response also includes the process revision and editor `open`, `focused`, `expanded`, and per-field `errors` state.

```bash
python scripts/nano_swarm_control.py tuning-get
python scripts/nano_swarm_control.py tuning-set combat.attack_interval_ticks 0.75
python scripts/nano_swarm_control.py tuning-toggle --group combat
python scripts/nano_swarm_control.py tuning-toggle
```

`tuning.set` accepts display units, so the example sets a 0.75-second attack interval despite the key's `_ticks` suffix. Validation checks finiteness, representable native values, bounds, and relationships between fields. A changed value is synchronously saved by atomic replacement before publication and reconciliation. Success reports the applied value and revision; an unchanged value retains the revision. A validation or save failure returns `invalid_tuning` and preserves the file, live values, and revision.

`tuning.toggle` without a group toggles panel visibility; with a group it toggles that group's expansion and opens the panel. Unknown groups return `invalid_tuning`. Tuning commands remain available with the scenario menu open and after a match finishes. Tuning applies to both swarms and survives scenario replacement.

For an isolated tuning experiment, copy the tracked `config/balance.ron` and launch with `--tuning-file` pointing to the copy. The runtime strictly loads this complete file before scenario creation, and all accepted edits write back to the selected path. The default is the project-root `config/balance.ron`, independent of the working directory.

## State Snapshot

`session.hello` reports protocol version 16.

`state.get` returns:

- Map dimensions, sparse active cells, each with the swarms that claim it.
- Main-camera position and zoom.
- Match outcome (`in_progress`, `victory`, `defeat`, or `draw`) and `player_eliminated` / `opponent_eliminated` flags. AI Battle uses `swarm_0_wins` / `swarm_1_wins` instead of `victory` / `defeat`; its elimination flags refer to Swarm 0 / Swarm 1 respectively.
- Per-swarm `eliminated` flag, population, demand, `defender_target` (the swarm's Defender Target), aggregate health, centroid, minerals, and facility counts.

Empty map cells are omitted. Active cells use deterministic row-major ordering. Each response includes at most 10,000 active cells with the swarms that claim each, `active_cell_total`, `next_cell_offset`, and `map_revision`. Pass both `next_cell_offset` and the unchanged `map_revision` into the next `state.get` call until the offset is `null`. Page zero contains the complete non-map snapshot; continuation pages contain only `map`, preventing live simulation changes from mixing newer swarm or match data into that snapshot. If the map changes between pages, the server returns `stale_state_page`; restart from offset zero. Each active cell is `{x, y, owners}`, where `owners` lists the swarm IDs that claim it in ascending order: `0` is the player and positive IDs are opponents. A cell claimed by several swarms appears once. There is no `defend_contests` field.

### Simulation checksum

`state.checksum` answers "is this the same simulation state as in another run?". It computes on request only, never in the game loop, and returns the number of completed fixed ticks of the match clock (`tick`), a `total` and the value of each category. A category's `records` counts the Nanobots, structures, cells or accounts that went into it, so two runs that differ show where: the first category that differs (in the order above) is where the simulation first diverged. Two calls on a paused or finished match, or in the same tick, return the same numbers.

The values hash the fields that decide what happens next, not the display: each Nanobot's simulation identity, type, swarm, position, velocity, health, Commitment, cargo, movement order and assignments, the contents and condition of structures, Planned Structures, Filaments and Stockpiles, Held Cells, every claim with its class and age, Strongholds, Attacks and Skirmish Parties, Defender Targets, upkeep accounts, the Match Outcome, the clocks, windows and quotas that periodic decisions remember, and the live route requests. Floats go in as their bits and no `Entity` value or entity order is used (entities are visited in order of their simulation identity, or of their position for Resource Deposits), so the checksum is the same for two runs that spawned different cosmetic entities, which is what it is for. It does not cover presentation, statistics or route caches ([ADR 0086](../adr/0086-a-match-is-a-function-of-its-orders.md) lists what it leaves out). `python scripts/nano_swarm_control.py checksum` prints it.

### Execution detail

For AI Battle execution diagnosis, request `state --details --cell-limit 1`. The optional `details: true` parameter adds an `execution` object only on page zero. It is omitted by default and on map continuation pages. Reading details does not issue commands or change gameplay state.

`execution` contains `nanobots`, `structures`, and `deposits` collections, each with `total`, `items`, and `truncated`. Each collection returns at most 256 items sorted by entity ID. Check `truncated` before drawing conclusions from absence. IDs are entity bits, not stable identities across fresh matches; task references can name entities outside the returned collection or entities that no longer exist.

Nanobot records expose `id`, `owner`, `type`, `position`, `health`, `movement`, `velocity`, `work_blocked`, and `commitment`. Optional component facts are `defender_response`, `defender_attack_cooldown`, `cargo`, `gather_assignment`, `extract_progress`, `returning_to_stockpile`, `planned_structure_claim`, `planned_structure_progress`, `maintenance_assignment`, `maintenance_progress`, `hauler_assignment`, and `logistics_reservation`; `hauler_loading` is a boolean marker. Cooldown reports `ticks_remaining`.

Structure records expose `id`, `owner` (resolved swarm ID), `owner_entity_id`, `position`, `kind`, `health`, and `maintenance_age_ticks`, plus optional `stockpile`, `production_facility`, and `planned_structure` buffer/progress facts. Kinds include `filament`, and planned kinds include the same name. `planned_structure` reports `completed_work`, `total_work`, the Build Cost as `mineral_cost`, the `minerals` delivered toward it, and `active_worker_id`. Deposit records expose `id`, `position`, `kind`, `amount`, and `capacity`. Absent optional components are `null`.

These are observed component facts, which may coexist, rather than a guessed exclusive status. Compare snapshots using their response clocks: a single unassigned, empty, or pending observation does not establish a sustained stall.

## Outside driver

`--outside-opponent` leaves the Opponent Swarm of every Standard match the process starts, from the command line or the menu, to a driver outside the game. Its Strategic Controller then makes no edits: at each decision, every 30 fixed ticks, it only encodes the swarm's observation. Other scenarios are unaffected. `training/opponent_driver.py` is such a driver; it plays a scripted plan of the [plan table](../verification/plan-table.md).

- `claim` and `release` with `swarm` naming the Opponent Swarm claim or release that swarm's own cell under the Strategic Controller's write rules: claiming needs ground the swarm can reach (`unreachable_claim_cell` otherwise) that no other swarm holds (`cell_held_by_another` otherwise), releasing removes only that swarm's claim, and other swarms' claims are never touched. An edit the grid accepts shows in the swarm's next observation as its own recent edit. Without `--outside-opponent`, or for any other swarm, the edit returns `swarm_not_driven`. A `swarm` naming the player's swarm keeps the Player Equivalence rules below. Edits are refused like the player's while the menu is open or after the match.
- `stronghold.set`, `stronghold.clear`, `attack.order` and `attack.cancel` are the player's Stronghold menu and Attack clicks, and the scripted plans' orders, through the same write functions. They take the player's swarm, or a swarm left to an outside driver (`swarm_not_driven` for another, `spectator_only` in a spectated match), and are refused while the menu is open and after the match. A refusal fails with its reason as the `code`. An order that is accepted takes effect at the next fixed tick.
- `army.target` sets any swarm's Defender Target, as the player's keys set the player's. A swarm left to an outside driver is given the plans' rule (four Defenders for each cell it claims and holds) at each decision until its driver first sends `army.target`; from then on the game never writes that swarm's target again in that match, and a restart forgets it. `training/opponent_driver.py` sends the rule's value after each decision. A scripted or policy swarm's plan owns its target, so `army.target` on it is overwritten at the swarm's next decision. Like the edits above, it is refused while the menu is open and after the match.
- `observation.get` returns the swarm's observation as of its latest decision: `tick`, the decision's tick in the current match; `session`, which changes when a new match starts; `planes` and `scalars`, the input names in storage order; `input`, the encoded bytes as lowercase hex; and `board`, which maps board index `i` to the Claim Grid cell `first_cell + step * (i % side, i / side)`. It returns `swarm_not_driven` for a swarm no outside driver plays and `observation_unavailable` before the swarm's first decision.

## Player Equivalence

Claim edits from the agent control interface call the same semantic path as the mouse's left and right buttons:

- A claim adds the player's own claim, including over an enemy claim, but not on a cell another swarm holds: that returns `cell_held_by_another` and creates no claim. Take such a cell with an Attack.
- A release removes only the player's claim and preserves all enemy claims.
- Claiming a cell separated from the player's home by permanent terrain returns
  `unreachable_claim_cell`; it does not create a claim.
- Out-of-bounds edits and post-match player actions return errors.

`button.press` sets the real button's `Interaction::Pressed`, lets the existing UI click system process it, and releases it on the next frame. Camera commands return the applied center and zoom after clamping the center to the map boundary and zoom to 1 through 30. They preserve camera depth, synchronize projection and zoom state, and clear pan velocity.

## Screenshots

Windowed capture targets the primary window. Headless capture targets the main camera's offscreen image. No compositor capture or fallback exists.

Files are written below:

```txt
$XDG_RUNTIME_DIR/nano-swarm/screenshots/
```

Generated names are process- and sequence-scoped. An optional name may contain only ASCII letters, digits, `-`, and `_`. The FIFO transport processes one request at a time, so external screenshot requests are serialized. The core rejects another capture if one is already pending through a non-serial transport.

## Security And Cleanup

The server creates `$XDG_RUNTIME_DIR/nano-swarm` with mode `0700` and the control FIFO and lifecycle lock with mode `0600`, so only the current user can connect. A pre-existing parent must already be a real directory owned by the current user with no group or world access; the server rejects it unchanged otherwise. It retains an exclusive lifecycle lock, refuses to replace a path that is not a FIFO or to start beside an active server, and replaces a FIFO left by an ended process while holding that lock. All Bevy world access remains on the main thread behind a bounded request queue.

The control worker polls the control FIFO and performs client I/O in bounded polls. It detects clients that closed their response FIFO without rejecting clients that only closed their request FIFO, cancels pending waits or captures by request instance, and enforces a five-minute response deadline plus ten seconds of grace. `process.shutdown`, Ctrl-C, and normal app teardown stop the worker, join it, and remove only the control FIFO created by that process.

## Troubleshooting

`XDG_RUNTIME_DIR is required`: launch from a desktop/session environment that defines it, or set it to a private runtime directory owned by the current user.

`another nano-swarm control server is active`: the standard path is usually the user's own game. Launch your process with a private `XDG_RUNTIME_DIR` instead of shutting that game down.

`no nano-swarm game is reading`: the control FIFO exists but no process is serving it, usually because the game exited without cleanup. Start the game again; it replaces the leftover FIFO.

`the game did not accept the connection`: the game is busy serving another client for longer than the client `--timeout`. Wait for that client or raise the timeout.

`control response did not complete`: verify the game process is still running and increase the client `--timeout` for long fixed-tick waits or GPU capture.

`screenshot_failed`: inspect GPU adapter diagnostics in the game log. Headless mode requires a working Bevy/wgpu adapter but never falls back to a desktop window.

`spectator_only`: AI Battle rejects a `claim` or `release` for the player's swarm because both swarms own their control. Use camera, state, screenshots, and menu controls to observe the run. For headless self-play execution and its statistics, read [AI Battle](../ai-battle.md).

`match_finished`: use `state`, `camera`, or `screenshot` to inspect the terminal state, or open the menu and start a fresh scenario.

Menu buttons are `menu.start`, `menu.standard`, `menu.sandbox`, `menu.ai_battle`, `menu.save_replay`, `menu.watch_again`, `menu.watch_replay`, and `menu.quit`; `menu.watch_replay` opens the list of [replays](#replays), whose buttons are `menu.replay.1` to `menu.replay.10` (the rows in view), `menu.newer_replays`, `menu.older_replays` and `menu.back`. A button the page in view does not offer, such as `menu.save_replay` during a replay or the row of a broken file, returns `button_unavailable`. Use `menu.toggle` to open or close the menu through the same transition as Escape. Menu actions use the real UI buttons and remain available after a match finishes; buttons inside the menu require it to be open. `menu.start` immediately replaces the current match with the selected scenario. While the menu is open, world input commands (including camera commands) return `menu_open`. Use frame waits rather than fixed-tick waits while paused. `state.get` includes `scenario` with `current`, `next_launch`, `save_error`, and `menu_open`. The runtime reads the persisted preference from `$XDG_CONFIG_HOME/nano-swarm/scenario.json`, or `$HOME/.config/nano-swarm/scenario.json` when XDG_CONFIG_HOME is unavailable; automated runtime checks should use an isolated configuration directory.
