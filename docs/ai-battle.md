# AI Battle

Select **AI Battle** in the scenario menu to watch two automatically controlled swarms. Each swarm starts with the same Strategic Controller, the scripted Expand plan, and owns its own claims, so claiming and releasing are disabled. Camera controls, state inspection, screenshots, menu controls, and clean shutdown remain available through the [agent control interface](agents/agent-control.md).

## Run a battle

```bash
cargo run --release -- --headless --scenario ai-battle --seed 42
```

Every launch opens the agent control interface. No AI Battle writes files or exits by itself. Read results over it with [`battle.stats`](agents/agent-control.md#battle-statistics) and stop the process with `shutdown`.

AI Battle is an ordinary symmetric self-play scenario. Both swarms use the same live [balance configuration](../config/balance.ron), shared with Standard and Sandbox. `--tuning-file PATH` selects a separate configuration for an experiment; accepted live edits save to that file.

Headless runs use normal pacing by default. Add `--unbounded` to advance one 60 Hz simulation tick per application update without frame sleeping (an AI Battle set to 16x with `watch.speed` advances sixteen); this startup option applies to Standard and Sandbox as well:

```bash
cargo run --release -- --headless --unbounded --scenario ai-battle --seed 42
```

Choose one of the two balanced layouts with `--layout standard` or `--layout flanks`:

```bash
cargo run --release -- --headless --scenario ai-battle --layout flanks --seed 11
```

`--layout` and `--max-ticks` require `--scenario ai-battle`. The `--unbounded` option requires `--headless`. A battle ends when Swarm Elimination resolves it. Use `--max-ticks N` to end it after N fixed ticks; without it, only Swarm Elimination ends a battle.

At the end, a headless or simulation-only battle freezes its simulation. Statistics stop changing, and the process keeps serving the agent control interface until `shutdown`, with no idle timeout. The frozen loop of any headless or simulation-only battle, including `--unbounded`, runs at about 60 iterations per second, so it does not occupy a core. A windowed battle keeps its world running with statistics frozen, and stays open until the player quits or `shutdown` arrives. The statistics distinguish a tick limit from elimination.

For fast gameplay diagnostics, run AI Battle without graphics or frame pacing. For example, this runs Standard for up to 7,200 fixed ticks (120 simulated seconds):

```bash
cargo run --release -- --simulation-only --scenario ai-battle --layout standard --seed 11 --max-ticks 7200
```

For verification, apply the [test duration and interactive control guidance](agents/testing.md#commands). Use rendered self-play to verify outcomes in the player runtime. Runs with the same seed, tuning and orders play the same match in every mode: simulation-only or rendered, at any frame pace, with or without screenshots ([ADR 0086](adr/0086-a-match-is-a-function-of-its-orders.md)).

## Sweep layouts and seeds

Run AI Battles for every combination of layout and seed and summarise their outcomes:

```bash
mkdir -p .tmp &&
  run_dir=$(mktemp -d .tmp/sweep.XXXXXX) &&
  python3 scripts/ai_battle_sweep.py --layouts standard,flanks --seeds 11,42 --max-ticks 7200 --jobs 4 --output "$run_dir/results"
```

`--seeds` accepts seeds and inclusive ranges, such as `11,42` or `1-6`. Every run gets its own copy of the balance configuration as it was when the sweep started; `--tuning-file PATH` selects another one. `--policy PATH` gives both swarms that ONNX policy instead of the released one. `--output` must not exist yet. The script uses a release build and runs each battle simulation-only, with private runtime and configuration directories.

The output directory holds `summary.csv` and `summary.md`, updated as runs finish, and a directory per run with its `stats.json`, `process.log`, and tuning copy. Each row has the termination reason, outcome, and each swarm's Swarm Elimination time, Filaments built, and Build Cost minerals spent. `stats.json` is the final `battle.stats` result with samples, hitches, and mineral starvation onsets collected throughout the run. A run that fails becomes a `failed` row with its error and log path; the remaining runs continue, and the script exits with status 1.

## Recorded results

Each AI Battle keeps its samples, summary, hitch summaries, and mineral starvation onsets in memory. A crash or killed process loses the recording. Samples use simulated time and include population, births, deaths (in total and by Nanobot Type), resources, structures, damage, controller telemetry, and timing. The summary distinguishes a completed elimination, a tick limit, and an in-progress recording. See [the battle statistics reference](agents/agent-control.md#battle-statistics) and [ADR-0031](adr/0031-in-memory-battle-statistics.md).

`battle.stats` lists one compact summary for each [hitch episode](performance/hitch-recorder.md) that closes while the run is in progress. Its `start_frame` and `end_frame` include the pre-roll and recovery frames, and `start_fixed_tick` is the number of fixed ticks completed before the first frame in that range. `hitch_count`, `worst_frame_ns`, and `catch_up_ticks` describe the episode's hitch frames. Catch-up counts each fixed tick after the first in a hitch frame. `top_phases` ranks three phases by total nanoseconds across all hitch frames, including those omitted from retained detail. Fixed phases rank separately, and `RunFixedMainLoop` contributes its remaining time. `nanobots` is the Nanobot count at the end of the earliest worst frame.

Fetch per-frame detail from the agent control interface with [`perf.hitches`](agents/agent-control.md#hitch-episodes).

Frame timing uses the hitch recorder's frame durations while the battle is in progress and virtual time is running. It is omitted in headless unbounded runs. Tick timing continues to measure each fixed tick.

The economy fields are recorded separately for each swarm. Window totals cover the simulated ticks since the previous sample, including a partial window at the end of a run.

| Field | Measurement |
| --- | --- |
| `owned_deposits` | Distinct Resource Deposits that yielded minerals to the swarm while on a cell it held during the window. |
| `deposit_extraction` | JSON array of minerals actually extracted by the swarm from each deposit since battle start, including zeroes. Each entry contains the grid `cell`, deposit `owner` (`null` for neutral deposits), and `minerals_extracted`. |
| `mineral_income` | Minerals the swarm extracted during the window. |
| `mineral_starved_facility_seconds` | Simulated seconds summed across operational Production Facilities that had unmet Population Demand and too few minerals in their input buffer to start production. Two such facilities idle for one second contribute two facility-seconds. |
| `unspent_minerals` | Minerals held by the swarm at sample time in surviving Stockpiles, Production Facilities, planned structures, and Nanobot cargo. |
| `spending_capacity` | Minerals per second the swarm would spend at sample time: Production Facilities producing or waiting to produce for Population Demand, each at its current or needed Nanobot Type's continuous rate, plus its Defenders' `upkeep`. |
| `upkeep` | Minerals per second the swarm's living Defenders cost to keep at sample time: `defender_upkeep_per_minute` for each, over 60. |
| `upkeep_paid` | Minerals the swarm has paid as upkeep since battle start. |
| `upkeep_debt` | Upkeep minerals owed and not yet paid at sample time; each time it reaches a Defender's Build Cost a Defender is disbanded and the debt falls by that cost. |
| `defenders_disbanded` | Defenders disbanded for want of upkeep since battle start. Not counted in `deaths` or `defender_deaths`. |
| `reserve_target` | Reserve Target at sample time: `reserve_seconds` of Spending Capacity, in minerals. |
| `reserve_stock` | Minerals in the swarm's operational Source and Sink Stockpiles at sample time, each counted by how soon it could reach the nearest Production Facility (in full within `reserve_seconds`). |
| `gather_quota` | Gather Quota at sample time: the number of Workers required for gathering. |
| `gathering_workers` | Workers travelling to, working at, or returning from a deposit, or holding gathered cargo, at sample time. Includes Spare Gathering. |
| `gather_rate` | Minerals per second one productive gatherer brought in over the trailing 20 s, or `gather_rate_fallback` when that window measured nothing. |
| `haul_target_flow` | Minerals per second the last 20 s Haul Quota window found to deliver: income plus stock above `reserve_target` spread over `reserve_seconds`, at most the mean `spending_capacity` over that window. |
| `delivered_rate` | Minerals per second the swarm's Production Facilities consumed over that window. |
| `haul_quota` | Haulers the swarm's flows need, refreshed every few ticks from `haul_target_flow` split over its producing facilities by what each can spend, each share over the routes from its nearest stocked Stockpiles: rate times the round trip, over a Hauler's load, times `haul_slack`, with the Haulers beyond income's need bounded by a share of the excess stock (`haul_stock_cost_share`); 0 before the first window. |

Each `mineral_starvation_onsets` entry records the first fixed tick of a continuous stall. Production captures it when an operational facility with unmet Population Demand checks its hopper and cannot fund a cycle, before allocation or delivery on that tick. Recovery followed by another shortage produces a new entry. The per-second `mineral_starved_facility_seconds` field still includes every tick of each stall.

- `facility` is the entity ID shown in agent-control state. `swarm` is the owning swarm ID. `fixed_tick` starts at 1 for each battle, while `index` starts at 0 for the first onset.
- `hopper_minerals` and `cycle_cost` describe the failed start.
- `pickup_stock` gives `physical` and `unreserved` mineral totals separately for `sources` and `sinks`. It sums the swarm's operational Stockpiles that match the hopper's resource kind and subtracts outstanding pickup reservations per Stockpile. The totals describe stock before route choice or delivery capacity limits.
- `inbound_haulers` counts each matching assigned Hauler once across `to_pickup`, `loading`, `carrying`, and `at_facility`. The pickup phases require an operational pickup with stock. Already-carried cargo still counts if its former pickup disappears. An assigned Hauler with cargo counts as `at_facility` when it is inside the facility's exterior unloading region.

See the [battle statistics reference](agents/agent-control.md#battle-statistics) for onset retention and polling.

| Field | Measurement |
| --- | --- |
| `claims_released` | Cumulative claims successfully released by the swarm's Strategic Controller. |
| `filaments_built` | Cumulative Filaments completed through construction, excluding scenario starting structures. |
| `filaments_lost` | Cumulative Filaments destroyed. Filaments are excluded from `structures_built` and `structures_lost`. |
| `construction_minerals_spent` | Cumulative Build Cost minerals used up by structures completed through construction. Minerals lost with cancelled or destroyed Planned Structures are not counted. The total is included in `minerals_consumed`. |
| `production_facilities` | Count of standing, completed Production Facilities at sample time. |
| `held_cells`, `cut_off_cells` | The swarm's Held Cells at sample time, and how many of them are cut off. |
| `filaments`, `withering_filaments` | The swarm's standing, completed Filaments at sample time, and how many of them are withering. |
| `claimed_cells`, `pending_cells` | The swarm's claimed cells at sample time, and how many of them it does not hold. |
| `waiting_claims`, `blocked_claims` | Of the pending claims the swarm's controller made and the swarm is not growing into, at its latest Filament planning review: those that wait for the claims before them, and those no way for wire leads to through the swarm's held and claimed cells. |
| `automatic_claims`, `idle_workers` | The claims the swarm has made for itself since the match began, and its idle Workers at its latest Filament planning review, counted only while it has no Growing Cell (zero otherwise). |
| `defender_target` | The swarm's Defender Target at sample time. |
| `garrison_defenders`, `stronghold_defenders`, `wave_defenders`, `returning_defenders` | The swarm's living Defenders posted on Border Cells or awaiting a post, called by a Stronghold and not out in a Wave, out in the Wave of an Attack that is under way, and members of a Wave whose Attack has ended, on their way back to their Stronghold, at sample time. |
| `party_defenders`, `party_deaths`, `party_cells_taken` | The swarm's living Defenders out in a Skirmish Party at sample time (each is also counted in its role above), the Defenders that died out in one, and the cells its parties have taken, since the match began. |
| `front_posted_defenders`, `border_posted_defenders` | Of the posted Defenders, those posted to a Front Cell and to any other cell, at sample time. |
| `strongholds`, `stronghold_standing_defenders` | The swarm's Strongholds, and the called Defenders standing in them (not in a Rout), at sample time. |
| `attacks_out` | The Attacks that are out at sample time. |
| `attacks_ordered`, `attacks_cancelled`, `attacks_won`, `attacks_lost` | The Attacks the swarm has ordered, cancelled, won (the target held) and lost (all members dead) since the match began. A reinforcement of an Attack is no new one. |

Strategic Controller fields are recorded for each swarm.

| Field | Measurement |
| --- | --- |
| `controller_reviews`, `controller_claim_edits` | Cumulative decisions and the claim and release edits they applied. |
| `controller_planning_micros` | Cumulative wall-clock microseconds spent deciding. It varies with the machine and its load, so compare it only between runs on the same host. |

The `battle.stats` summary uses schema version 28. `tuning` contains the full native-unit configuration at battle start. `tuning_edits` records accepted changes with `revision`, `key`, `old_value`, `value`, and `fixed_tick`. Edit values use the editor's display units; ticks are relative to the current battle's start. Earlier-session edits are excluded, and a fresh battle snapshots the current configuration. Unchanged assignments and rejected edits add no revision.

Compare the initial configuration and edit history as well as the seed when comparing runs. The seed, the tuning and the orders (an AI Battle has none beyond its controllers') decide the match: two runs of one build agree at every tick, which `state.checksum` shows. A different build is a different function, so compare revisions by their statistics, not tick by tick. Inspect economy, sustained attacks, recovery, and finishing behavior when evaluating a run.
