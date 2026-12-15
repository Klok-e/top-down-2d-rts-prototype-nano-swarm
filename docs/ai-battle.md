# AI Battle

Select **AI Battle** in the scenario menu to watch two automatically controlled swarms. Each swarm starts with the same Strategic Controller and owns its own intent layer, so painting and erasing are disabled. Camera controls, state inspection, screenshots, menu controls, and clean shutdown remain available through the [agent control interface](agents/agent-control.md).

## Run a battle

```bash
cargo run --release -- --headless --scenario ai-battle --seed 42
```

Every launch opens the agent control interface. No AI Battle writes files or exits by itself. Read results over it with [`battle.stats`](agents/agent-control.md#battle-statistics) and stop the process with `shutdown`.

AI Battle is an ordinary symmetric self-play scenario. Both swarms use the same live [balance configuration](../config/balance.ron), shared with Standard and Sandbox. `--tuning-file PATH` selects a separate configuration for an experiment; accepted live edits save to that file.

Headless runs use normal pacing by default. Add `--unbounded` to advance one 60 Hz simulation tick per application update without frame sleeping; this startup option applies to Standard and Sandbox as well:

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

For verification, apply the [test duration and interactive control guidance](agents/testing.md#commands). Use rendered self-play to verify outcomes in the player runtime. Runs with the same seed can follow different trajectories across modes.

## Sweep layouts and seeds

Run AI Battles for every combination of layout and seed and summarise their outcomes:

```bash
mkdir -p .tmp &&
  run_dir=$(mktemp -d .tmp/sweep.XXXXXX) &&
  python3 scripts/ai_battle_sweep.py --layouts standard,flanks --seeds 11,42 --max-ticks 7200 --jobs 4 --output "$run_dir/results"
```

`--seeds` accepts seeds and inclusive ranges, such as `11,42` or `1-6`. Every run gets its own copy of the balance configuration as it was when the sweep started; `--tuning-file PATH` selects another one. `--policy PATH` gives both swarms that ONNX policy instead of the released one. `--output` must not exist yet. The script uses a release build and runs each battle simulation-only, with private runtime and configuration directories.

The output directory holds `summary.csv` and `summary.md`, updated as runs finish, and a directory per run with its `stats.json`, `process.log`, and tuning copy. Each row has the termination reason, outcome, and each swarm's Swarm Elimination time, Chargers built, Power Stations built, Filaments built, Charger pulses, and Build Cost minerals spent. `stats.json` is the final `battle.stats` result with samples, hitches, and mineral starvation onsets collected throughout the run. A run that fails becomes a `failed` row with its error and log path; the remaining runs continue, and the script exits with status 1.

## Recorded results

Each AI Battle keeps its samples, summary, hitch summaries, and mineral starvation onsets in memory. A crash or killed process loses the recording. Samples use simulated time and include population, births, deaths, resources, structures, damage, controller telemetry, and timing. The summary distinguishes a completed elimination, a tick limit, and an in-progress recording. See [the battle statistics reference](agents/agent-control.md#battle-statistics) and [ADR-0031](adr/0031-in-memory-battle-statistics.md).

`battle.stats` lists one compact summary for each [hitch episode](performance/hitch-recorder.md) that closes while the run is in progress. Its `start_frame` and `end_frame` include the pre-roll and recovery frames, and `start_fixed_tick` is the number of fixed ticks completed before the first frame in that range. `hitch_count`, `worst_frame_ns`, and `catch_up_ticks` describe the episode's hitch frames. Catch-up counts each fixed tick after the first in a hitch frame. `top_phases` ranks three phases by total nanoseconds across all hitch frames, including those omitted from retained detail. Fixed phases rank separately, and `RunFixedMainLoop` contributes its remaining time. `nanobots` is the Nanobot count at the end of the earliest worst frame.

Fetch per-frame detail from the agent control interface with [`perf.hitches`](agents/agent-control.md#hitch-episodes).

Frame timing uses the hitch recorder's frame durations while the battle is in progress and virtual time is running. It is omitted in headless unbounded runs. Tick timing continues to measure each fixed tick.

The economy fields are recorded separately for each swarm. Window totals cover the simulated ticks since the previous sample, including a partial window at the end of a run.

| Field | Measurement |
| --- | --- |
| `owned_deposits` | Distinct Resource Deposits that yielded minerals to the swarm while covered by its Gather paint during the window. |
| `deposit_extraction` | JSON array of minerals actually extracted by the swarm from each deposit since battle start, including zeroes. Each entry contains the grid `cell`, deposit `owner` (`null` for neutral deposits), and `minerals_extracted`. |
| `mineral_income` | Minerals the swarm extracted during the window. |
| `mineral_starved_facility_seconds` | Simulated seconds summed across operational Production Facilities that had unmet Population Demand and too few minerals in their input buffer to start production. Two such facilities idle for one second contribute two facility-seconds. |
| `unspent_minerals` | Minerals held by the swarm at sample time in surviving Stockpiles, Production Facilities, Power Stations, planned structures, and Nanobot cargo. |
| `spending_capacity` | Minerals per second the swarm would spend at sample time: Production Facilities producing or waiting to produce for Population Demand, each at its current or needed Nanobot Type's continuous rate including production power, plus what its Power Stations spent on Charge over the trailing Charge cycle. Full Charge upkeep for its Defenders replaces the measurement until a full cycle has passed since the first pulse, and for a cycle after a previously powered Charger was last unpowered or the swarm last had no powered Charger. |
| `reserve_target` | Reserve Target at sample time: `reserve_seconds` of Spending Capacity, in minerals. |
| `reserve_stock` | Minerals in the swarm's operational Source and Sink Stockpiles at sample time, each counted by how soon it could reach the nearest Production Facility or Power Station (in full within `reserve_seconds`). |
| `gather_quota` | Gather Quota at sample time: the number of Workers required for gathering. |
| `gathering_workers` | Workers travelling to, working at, or returning from a deposit, or holding gathered cargo, at sample time. Includes Spare Gathering. |
| `gather_rate` | Minerals per second one productive gatherer brought in over the trailing 20 s, or `gather_rate_fallback` when that window measured nothing. |
| `haul_target_flow` | Minerals per second the last 20 s Haul Quota window found to deliver: income plus stock above `reserve_target` spread over `reserve_seconds`, at most the mean `spending_capacity` over that window. |
| `delivered_rate` | Minerals per second the swarm's Production Facilities and Power Stations consumed over that window. |
| `haul_rate` | Minerals consumed per busy-Hauler-second over that window. |
| `haul_quota` | Haulers the swarm wants for `haul_target_flow` at `haul_rate`, limited by the growth guard; 0 before the first window. |
| `haul_growing` | Whether the growth guard lets Hauler demand exceed the Haulers it counts as needed: those whose addition raised delivery, and every Hauler present when added Haulers failed in a window in which the swarm's Production Facilities lost a production cycle waiting for minerals in their hoppers and its stock ended above `reserve_target`. In each run of such windows, only the first failure is judged once more. False from any other failure of added Haulers to raise delivery on average until added Haulers raise it, a failure is judged once more, or `haul_growth_retry_ticks` pass without another failure. |

Each `mineral_starvation_onsets` entry records the first fixed tick of a continuous stall. Production captures it when an operational facility with unmet Population Demand checks its hopper and cannot fund a cycle, before allocation or delivery on that tick. Recovery followed by another shortage produces a new entry. The per-second `mineral_starved_facility_seconds` field still includes every tick of each stall.

- `facility` is the entity ID shown in agent-control state. `swarm` is the owning swarm ID. `fixed_tick` starts at 1 for each battle, while `index` starts at 0 for the first onset.
- `hopper_minerals` and `cycle_cost` describe the failed start.
- `pickup_stock` gives `physical` and `unreserved` mineral totals separately for `sources` and `sinks`. It sums the swarm's operational Stockpiles that match the hopper's resource kind and subtracts outstanding pickup reservations per Stockpile. The totals describe stock before route choice or delivery capacity limits.
- `inbound_haulers` counts each matching assigned Hauler once across `to_pickup`, `loading`, `carrying`, and `at_facility`. The pickup phases require an operational pickup with stock. Already-carried cargo still counts if its former pickup disappears. An assigned Hauler with cargo counts as `at_facility` when it is inside the facility's exterior unloading region.

See the [battle statistics reference](agents/agent-control.md#battle-statistics) for onset retention and polling.

Power and Charge fields are recorded for each swarm.

| Field | Measurement |
| --- | --- |
| `defend_erased` | Cumulative Defend cells successfully erased by the swarm's Strategic Controller. |
| `charger_plans_started`, `chargers_built` | Cumulative Charger plans created and Chargers completed. |
| `charger_plans_paint_cancelled`, `charger_plans_access_cancelled` | Cumulative Charger plans cancelled after losing required Build paint or failing final construction access validation. |
| `charger_pulses` | Cumulative Charger pulses that restored Charge to at least one Defender. |
| `power_stations_built`, `filaments_built` | Cumulative Power Stations and Filaments completed through construction, excluding scenario starting structures. |
| `filaments_lost` | Cumulative Filaments destroyed. Filaments are excluded from `structures_built` and `structures_lost`. |
| `power_minerals_spent_on_charge`, `power_minerals_spent_on_production` | Cumulative whole minerals withdrawn from Power Stations for Charge and production respectively. Fractional credit is counted when withdrawn, not again when used; the direct cost paid from a Production Facility's hopper is separate. Both totals are included in `minerals_consumed`. |
| `construction_minerals_spent` | Cumulative Build Cost minerals used up by structures completed through construction. Minerals lost with cancelled or destroyed Planned Structures are not counted. The total is included in `minerals_consumed`. |
| `powered_chargers`, `unpowered_chargers` | Counts of standing, completed Chargers by power state at sample time. |
| `powered_production_facilities`, `unpowered_production_facilities` | Counts of standing, completed Production Facilities by power state at sample time. |
| `held_cells`, `cut_off_cells` | The swarm's Held Cells at sample time, and how many of them are cut off. |
| `filaments`, `withering_filaments` | The swarm's standing, completed Filaments at sample time, and how many of them are withering. |
| `claimed_cells`, `pending_cells` | The swarm's claimed cells, its cells under Defend paint, at sample time, and how many of them it does not hold. |
| `objective`, `objective_contested` | The swarm's Objective as `[x, y]`, or null without one, and whether it is contested at sample time. |
| `muster_cell` | The swarm's Muster Cell as `[x, y]`, or null without an Objective, at sample time. |
| `garrison_defenders`, `reserve_defenders`, `gathered_defenders` | The swarm's living Defenders posted to Garrisons, in its Reserve, and of the Reserve gathered in the Muster Cell, at sample time. |
| `unpowered_facility_seconds` | Cumulative simulated time summed across standing, completed Production Facilities without power, regardless of production demand. Two unpowered facilities for one second contribute two facility-seconds. |
| `defenders_within_charger_radius` | Living Defenders receiving the defense bonus from an operational, powered friendly Charger at sample time. Each Defender counts once. |
| `charged_defenders` | Living Defenders with any Charge remaining at sample time. |

Strategic Controller fields are recorded for each swarm.

| Field | Measurement |
| --- | --- |
| `controller_reviews`, `controller_intent_edits` | Cumulative decisions and the paint and erase edits they applied. |
| `controller_planning_micros` | Cumulative wall-clock microseconds spent deciding. It varies with the machine and its load, so compare it only between runs on the same host. |

The `battle.stats` summary uses schema version 17. `tuning` contains the full native-unit configuration at battle start. `tuning_edits` records accepted changes with `revision`, `key`, `old_value`, `value`, and `fixed_tick`. Edit values use the editor's display units; ticks are relative to the current battle's start. Earlier-session edits are excluded, and a fresh battle snapshots the current configuration. Unchanged assignments and rejected edits add no revision.

Compare the initial configuration and edit history as well as the seed when comparing runs. The seed improves repeatability but does not guarantee identical outcomes. Inspect economy, sustained attacks, recovery, and finishing behavior when evaluating a run.
