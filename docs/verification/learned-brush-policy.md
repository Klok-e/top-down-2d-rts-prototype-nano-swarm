# Learned brush policy run log

Results, recipe changes and commands for training the [learned brush policy](../adr/0053-learned-brush-policy.md). Training files live in `training/`; the ignored `training/.work/` holds recordings, checkpoints, logs and pinned worker executables.

## Environment

- GPU: AMD Navi 32 (gfx1101) through `/dev/kfd`. PyTorch 2.14.1 with ROCm 7.2 runs in `training/.venv` without system changes.
- Create the environment with `uv venv --python 3.13 training/.venv`, then `uv pip install --python training/.venv/bin/python torch==2.14.1+rocm7.2 numpy --index-url https://download.pytorch.org/whl/rocm7.2` and `uv pip install --python training/.venv/bin/python onnx onnxscript`.
- MIOpen compiles each new kernel once, about 40 seconds in total for the network, and caches it in `training/.work/miopen`.
- Training uses fp16 autocast. A 32-channel residual block at full resolution takes 42 ms per 1,024 samples in fp16, 106 ms in fp32 and 225 ms in bf16 for a forward and backward pass. A full-network fp32 backward pass crashed inside the driver stack twice.
- Training throughput is about 5,600 samples per second.

## Checks before training

| Check | Result |
| --- | --- |
| PyTorch on the local GPU | Forward and backward passes work |
| ONNX export and `tract` round trip | Largest output difference 4e-7 |
| `tract` inference, one core of an i5-13600KF under load | 2.5 ms best, 3.4 ms mean for the 617k-parameter pyramid; 2.6 ms and 3.0 ms for a flat 178k-parameter network |

## Paced scripted baseline

Starting revision `9d87c1b` plus the match worker, which leaves simulation and controller rules unchanged. Seeds 900000 to 900009 with swapped sides, 20 matches per layout and pairing, cut off at 108,000 ticks. The paced controller makes its first four planned edits every 30 ticks.

| Pairing | Layout | Finished | Median ticks | Both sides deliver and damage | Edits per decision |
| --- | --- | ---: | ---: | ---: | ---: |
| Paced against paced | Standard | 18 of 20 | 59,679 | 20 | 1.78 |
| Paced against paced | Flanks | 19 of 20 | 32,058 | 20 | 1.69 |
| Paced against unpaced | Standard | 18 of 20 | 51,960 | 20 | 2.17 |
| Paced against unpaced | Flanks | 20 of 20 | 38,094 | 20 | 2.12 |

Pacing costs the scripted controller nothing: it scored 14 of 20 on Standard and 13 of 20 on Flanks against the unpaced one, counting a cutoff as half. Swarm 0 won 14 of 20 mirror matches on Standard and 19 of 20 on Flanks; the scripted edit order is not mirrored, so under the limit swarm 1 paints the cells nearest the enemy first.

A match costs 1.5 to 1.7 ms per tick on an idle core and 2.7 to 3.0 ms with more workers than cores. A stack-sampling profile shows no dominant hot spot: route searches take about 17% of simulation time and Charger planning about 19%.

## Recipe changes

| Change from the starting recipe | Evidence |
| --- | --- |
| A three-scale convolutional pyramid of 617k parameters replaces the plain 168k-parameter network. | The same `tract` latency, with a map-wide receptive field; the flat network sees 11 cells and its only map-wide input is the scalars. |
| One network evaluation per decision. The four edits are drawn without replacement from its logits, with a stop logit per edit. | One inference per decision keeps it within a frame. |
| The observation includes whether the swarm acts first. | Side bias in the baseline. |
| The PPO learning rate drops from 1e-4 to 5e-5 at update 137. | From update 65, after the pull toward the clone ended, every update reached the KL limit (0.025) with a clip fraction near 0.3; entropy rose from 6.8 to 12.5 and edits from 2.7 to the cap of 4. |
| The edit penalty of 2e-5 starts at update 170, ramping over 40 updates. | Held-out matches met the strength bar at update 137. Edits sit at the cap (3.9 per decision) and 13 of 100 self-play matches reach the tick limit. |

## Commands

Run from `training/` with `.venv/bin/python`. GPU work runs inside the agent sandbox when `/dev/kfd` is available. `POLICY_WORKER` selects a pinned worker in `.work/bin/`; without it the scripts build and pin one, which takes about 11 minutes after a source change or commit.

| Step | Command |
| --- | --- |
| Record | `record.py --matches 100 --workers 9 --output .work/recordings`; rerun to continue |
| Clone | `clone.py --output .work/clone.pt --epochs 8 --holdout 6` |
| Self-play | `selfplay.py .work/ppo --start .work/clone.pt --workers 9 --max-hours <total>`; rerun with a larger total to resume from `.work/ppo/state.pt`, written after every update |
| Evaluate | `play.py <checkpoint> paced --matches 100 --output .work/eval/<name>.jsonl`; rerun to continue |
| Export | `export.py <checkpoint> <path>.onnx` |
| Retrain | `retrain.py .work/retrain`; rerun to continue |
| Pipeline check | `check_pipeline.py` |

## Pipeline check

`check_pipeline.py` passed: it recorded, cloned, self-played, was killed with SIGKILL after two updates, resumed, exported, reloaded identical weights from ONNX, retrained them without scripted opponents, and the game loaded and played both models. It also checks that a Draw ends an episode with zero return while a cutoff bootstraps from the next value.

## Results

| Candidate | Opponent | Layout | Matches | Score | Wins, losses, cutoffs |
| --- | --- | --- | ---: | ---: | --- |
| Pilot clone, 89 recorded matches, 4 epochs, seeds from 700000 | Paced scripted | Standard | 8 | 0.75 | 6, 2, 0 |
| Pilot clone | Paced scripted | Flanks | 8 | 0.88 | 7, 1, 0 |
| Clone, 168 recorded matches, 8 epochs, seeds from 700000 | Paced scripted | Standard | 100 | 0.645 | 63, 34, 3 |
| Clone | Paced scripted | Flanks | 100 | 0.690 | 67, 29, 4 |
| Update 137, 3.4M decisions, held-out seeds from 700000 | Paced scripted | Standard | 100 | 0.940 | 94, 6, 0 |
| Update 137 | Paced scripted | Flanks | 100 | 0.910 | 90, 8, 2 |
| Update 137 | Itself | Standard | 50 | 44 finished | |
| Update 137 | Itself | Flanks | 50 | 43 finished | |
| Pilot clone | Itself | Standard | 8 | 7 finished | |
| Pilot clone | Itself | Flanks | 8 | 6 finished | |

The final clone trains on 168 matches for 8 epochs (held-out negative log-likelihood 3.32, down from 5.40 for the pilot on a different held-out set). Its first self-play rollout makes 2.6 edits per decision.

The pilot makes about 3.8 edits per decision where its teacher makes 1.5 to 1.8, and once stopped editing almost entirely and lost. The scripted opponent keeps its baseline edit rate and economy in these matches, so it is not weakened by sharing a match with a policy.

### Self-play PPO, `.work/ppo`, from the final clone

In-training matches, so the paced samples are small and the opponent seeds are not held out. "Past" is the score against earlier snapshots.

| Updates | Self-play finished | Paced score (matches) | Past score |
| --- | ---: | ---: | ---: |
| 0 to 39 | 75% | 0.78 (25) | 0.45 |
| 40 to 79 | 79% | 0.84 (19) | 0.49 |
| 80 to 119 | 91% | 1.00 (17) | 0.53 |
| 120 to 137 | 87% | 0.90 (10) | 0.69 |

The run reached 3.4 million decisions in 5.0 hours. Update 137 is kept as `.work/update137.pt`.

### Edit penalty, updates 170 to 260

The penalty reached its full 2e-5 at update 209. Over the next 51 updates edits stayed at 3.86 to 3.96 per decision and self-play finishing at 78% to 92%, so the penalty had no visible effect. The in-training score against the paced controller was 1.00 on Standard (34 matches) and 0.97 on Flanks (46), on training seeds.

## State and next step

- Last saved update: 260, with 6,389,338 decisions and 9.27 training hours in `training/.work/ppo/state.pt`. The state loads, its weights are finite and they match `ppo/latest.pt`. Matches in progress at the stop are lost.
- Snapshots: `.work/clone.pt`, `.work/update137.pt`, `.work/prepenalty.pt` (update 170) and `.work/ppo/past/` every 10 updates.
- `ppo/penalty_from` holds 169, the update from which the penalty ramp counts. A penalty started on a later resume continues from there unless the file is removed.
- Resume unchanged, from `training/`, raising `--max-hours` as the total allowed training time:

  ```bash
  POLICY_WORKER=$PWD/.work/bin/policy-worker-bae6b2221d2ce922 .venv/bin/python selfplay.py .work/ppo --start .work/clone.pt --workers 12 --lr 5e-5 --edit-penalty 2e-5 --edit-penalty-ramp 40 --max-hours 13
  ```

- Next step: diagnose before extending the run unchanged. Find which self-play matches reach the tick limit and why, and whether the penalty is too small against the advantage noise to register, then change the recipe with that evidence.
- After that: evaluate the candidate and the clone on fresh seeds, 100 matches per layout and opponent, then check hitches in the rendered runtime.

## Open findings

- With update 137 and 12 training workers running, a decision takes 5 to 7 ms per swarm, so an AI Battle tick with two decisions takes about 13 ms of a 16.7 ms frame. Measure hitches in the rendered runtime on an idle machine before release; staggering the two swarms or running inference off the main thread are the remedies.
- The exported model is 2.5 MB.
- Candidate selection used seeds 700000 and up. The final candidate and the clone need a comparison on fresh seeds.

- The reachability cache of every board cell took 1.3 s to fill at the first decision, so it is filled while the scenario loads; decisions then take 1 to 2.4 ms. The first tick takes 13 to 17 ms with a trained policy against 9 ms with the scripted controller; an untrained test model takes 110 to 190 ms because its random paint triggers much more simulation work.
- PPO collects about 125 decisions per second with 9 workers beside other load, and a 24,576-decision update takes 3.4 minutes, of which learning takes 9 s. Simulation is the bottleneck.
