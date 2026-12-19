# Plan table

The plan table plays scripted plans against each other in the headless match workers of the [learned brush policy](learned-brush-policy.md) and tabulates who beats whom. It measures the held-ground rules of issue #166 as a whole. It runs outside `cargo test`, and no Strategic Controller plays in it.

## Plans

A plan is a set of plain claim rules in `training/plans.py`. It takes a trained model's place in `worker.play_matches`, reads the observation the model reads, and makes only the claim edits a player can make, at most four per decision. Plans add claims and never release them. `src/brush_policy/plan.rs` plays `expand` the same way inside the game, where it is the default Strategic Controller; the Python plans play through `--outside-opponent`.

Every plan but Idle claims its home cells, the three cells it holds at the start of a match: its home cell, its home deposit's cell and the link cell between them. Since plans never release, the claims a match starts with stay, the home flank cell's included.

| Plan | Claims |
| --- | --- |
| `idle` | Nothing; it never edits. |
| `turtle` | The block of nine cells around its home. |
| `expand` | A one-cell-wide line to the nearest neutral Resource Deposit; once it holds that deposit's cell, a line from there to the next nearest; once it holds both, a line to the enemy home from whichever of its home and the two deposits is nearest the enemy home. |
| `lance` | A one-cell-wide line from its home to the enemy home, from the start. |
| `front` | The `lance` line three cells wide. |
| `cutter` | What `expand` claims, and every enemy Held Cell beside its live ground that at most two enemy Held Cells share an edge with. |

A line is the cheapest four-connected path over cells the swarm may claim, where a cell costs more the more rock it holds.

`decode` reads the observation, by input name, into what the rules need:

| Rules read | From the planes |
| --- | --- |
| Where the swarm may claim, and how rocky each cell is | `Reachable`, `OpenGround` |
| The swarm's own claims | `OwnClaim` |
| The swarm's ground: its Held Cells | `OwnHeld` |
| Its live ground: its Held Cells that are not cut off | `OwnHeld` without `OwnCutOff` |
| The enemy's ground: its Held Cells, cut off or not | `HostileHeld` |
| Both homes | `OwnHome`, `HostileHome` |
| Resource Deposits with minerals left, the swarm's home deposit and the neutral ones | `Deposit`, `OwnDeposit`, `HostileDeposit` |

The home cells follow from these: the home cell, the home deposit's cell, and of the two cells that share an edge with both, the one the swarm holds. A plan sees only the present, so it takes both when it holds both or neither.

## Running

Run from `training/` with a Python that has NumPy, such as the system `python3` or `training/.venv`.

```sh
python3 plan_table.py .work/plan-table/<run> [--plans idle,turtle,expand,lance,front,cutter] \
  [--layouts standard,flanks] [--seats 0,1] [--seeds 4] [--first-seed 600000] [--max-ticks 216000] \
  [--workers 4] [--tuning <balance.ron>]
```

- Every pair of distinct plans plays on each layout, seat order and seed. Seat order `0` puts the earlier-listed plan in swarm 0, `1` swaps the seats. The defaults give the full table: 15 pairs and 240 matches.
- Plans, layouts and seat orders must each be listed once; a repeated or unknown value stops the run before any match.
- Each finished match appends one line to `<run>/matches.jsonl`. Starting the same command again plays only the matches the file lacks, so a stopped run resumes without replaying finished matches. A match's identity is its layout, seed, plans by seat and tick limit.
- The first start records the worker's hello, with the balance, code revision and dirty-worktree flag it plays, in `<run>/hello.json`. A later start whose worker differs in any of them stops and names what differs, so one run never mixes two games. Use a new run directory, or add `--discard-results` to drop the recorded matches and start the run afresh.
- The table goes to `<run>/table.md` and standard output.
- `install_worker` builds and pins the match worker on first use, which takes about 11 minutes after a source change. `POLICY_WORKER=<pinned worker>` reuses one.

## The table

- **Wins:** for each ordered pair, the row plan's wins against the column plan out of their decided matches. A plan **beats** another when it wins at least 60% of the decided matches between them.
- **Pairs:** matches, decided and undecided matches, and the median length of decided matches in simulated minutes. A match is decided when it has a winner. A tick limit or a Draw leaves it undecided.
- **Targets**, each met or missed:
  - Idle loses to every plan: every other plan beats Idle.
  - No plan beats every other plan.
  - Three plans beat each other in a cycle.
  - The median decided match between plans other than Idle lasts 20 to 40 simulated minutes.
  A target the run cannot show, such as the first without Idle or the second without a decided match, counts as missed and says why.
- **Edits:** per plan, the edits it chose, those the game applied, and those the write rules rejected.
- **Ground at the end:** per plan, the median Held Cells and cut-off cells at the end of its matches, and the matches in which it no longer held a cell it started holding. Of the matches in which it gathered nothing over the last simulated minute, *needed nothing* counts those in which its Population Demand was met, and *stalled* those in which it was not.

## Checks

| Check | Command, from `training/` | Expected |
| --- | --- | --- |
| Table arithmetic, resume logic and plan rules, without workers | `python3 check_plan_table.py` | `plan table check passed` in about a second |
| Smoke run: two plans, one seed, 5 simulated minutes, both layouts and seats | `rm -rf .work/plan-table/smoke && python3 plan_table.py .work/plan-table/smoke --plans idle,lance --seeds 1 --max-ticks 18000` | Four matches and a rendered table in under five minutes once the worker is built |
| A plan driving the Opponent Swarm over agent control sees and does what it does in the table | `python3 check_opponent_driver.py` | `opponent driver check passed: 3 Held Cells at tick 1 where agent control reports them, and the same view and edits as the worker at tick 1801 …` once the game and worker are built |

## Playing against a plan

`python3 play_against_plan.py [plan] [-- game options]` starts the game in Standard with `--outside-opponent` and runs `opponent_driver.py` beside it, which plays the plan for the Opponent Swarm at the table's pace, one decision every 30 ticks with at most four edits, in every match the game starts, until the game closes. `front`, the default, beat every plan it decided a match against in the smoke table of #166, kept its starting ground in 19 of 20 matches and was still gathering in 19 of 20. `opponent_driver.py <plan>` alone plays for a game started with `--outside-opponent`. [Agent control](../agents/agent-control.md#outside-driver) describes what the driver reads and paints.

## Recorded tables

Record each full table below with its date, the code revision from `hello.json`, the command and any missed target. A missed target is reported to the maintainer and does not block later slices.

### 2026-12-15: baseline on the rules before held ground

- **Revision:** `6657d7e294b684334039d1d38f671c3d96223fd4` (dirty worktree: false), the plan table tool on the rules as they stood before slice 2 of #166.
- **Command:** `python3 plan_table.py .work/plan-table/baseline --seeds 2 --max-ticks 144000 --workers 4`, run in `training/`. Two seeds and a limit of 40 simulated minutes, to bound the run at two and a half hours; a full table uses four seeds.
- **Missed targets:** Idle loses to every plan (only Expand and Cutter beat it; Turtle, Lance and Front never decided a match against it); three plans beat each other in a cycle (none: Front beats every plan it decided matches with, except Idle); the median decided match without Idle lasts 20 to 40 minutes (10.2).
- **Reading:** 70 of 120 matches reached the limit undecided. Decided matches are either rushes (Front and Lance against Turtle, Expand and Cutter in 7 to 14 minutes) or late wins by a wider economy.

#### Wins

Each cell gives the row plan's wins against the column plan out of their decided matches. Bold marks a plan that beats the other: at least 60% of the decided matches.

| Wins | idle | turtle | expand | lance | front | cutter |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| idle |  | 0/0 | 0/6 | 0/0 | 0/0 | 0/3 |
| turtle | 0/0 |  | 0/4 | 0/4 | 0/5 | 0/4 |
| expand | **6/6** | **4/4** |  | 1/3 | 1/5 | 2/4 |
| lance | 0/0 | **4/4** | **2/3** |  | 1/4 | 2/4 |
| front | 0/0 | **5/5** | **4/5** | **3/4** |  | **4/4** |
| cutter | **3/3** | **4/4** | 2/4 | 2/4 | 0/4 |  |

#### Pairs

| Pair | Matches | Decided | Undecided | Median decided minutes |
| --- | ---: | ---: | ---: | ---: |
| idle – turtle | 8 | 0 | 8 |  |
| idle – expand | 8 | 6 | 2 | 31.5 |
| idle – lance | 8 | 0 | 8 |  |
| idle – front | 8 | 0 | 8 |  |
| idle – cutter | 8 | 3 | 5 | 25.7 |
| turtle – expand | 8 | 4 | 4 | 27.1 |
| turtle – lance | 8 | 4 | 4 | 7.9 |
| turtle – front | 8 | 5 | 3 | 6.8 |
| turtle – cutter | 8 | 4 | 4 | 30.7 |
| expand – lance | 8 | 3 | 5 | 21.9 |
| expand – front | 8 | 5 | 3 | 9.5 |
| expand – cutter | 8 | 4 | 4 | 17.5 |
| lance – front | 8 | 4 | 4 | 13.6 |
| lance – cutter | 8 | 4 | 4 | 16.1 |
| front – cutter | 8 | 4 | 4 | 6.9 |

All pairs: 120 matches, 50 decided, 70 undecided.

#### Targets

| Target | Result | Evidence |
| --- | --- | --- |
| Idle loses to every plan | missed | 2 of 5 plans beat Idle |
| No plan beats every other plan | met | beats every other plan: none |
| Three plans beat each other in a cycle | missed | no cycle |
| The median decided match without Idle lasts 20 to 40 simulated minutes | missed | 10.2 minutes |

#### Edits

| Plan | Chosen | Applied | Rejected |
| --- | ---: | ---: | ---: |
| idle | 0 | 0 | 0 |
| turtle | 320 | 320 | 0 |
| expand | 1962 | 1962 | 0 |
| lance | 1900 | 1900 | 0 |
| front | 5840 | 5840 | 0 |
| cutter | 1943 | 1943 | 0 |
