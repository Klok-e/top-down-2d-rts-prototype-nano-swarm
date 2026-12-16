# Learned brush policy run log

The game ships no learned policy since [ADR 0071](../adr/0071-the-claim-is-the-only-paint.md): its Strategic Controller is the scripted Expand plan, and `--policy` plays a candidate only. The policy released below was trained on an earlier observation and action space, and its files are removed.

The released policy was update 100 of the [#156 retrain](#retrain-for-the-151-balance-workretrain-156), in `assets/policy/`: the strongest snapshot of that run, trained for the #151 balance. The maintainer accepted it after playing it in Standard. Its manifest's `balance` was later re-pinned without retraining, at the maintainer's choice, to the balance that sizes the Work Backlog by time (#163) and spends Spare Production on Defenders and expansion (#164), so the policy plays those rules untrained. It also plays untrained the production order that builds Workers and Haulers before Defenders ([ADR 0061](../adr/0061-build-workers-and-haulers-before-defenders.md)), which changed no balance value. It replaces the #152 release, self-play update 260, which the maintainer accepted the same way, with the 90% finishing bar unmet and the fresh-seed comparison not run. The scripted controller and the recording and cloning tools behind the starting policy are in Git at `717e344`.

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
| One stop logit per decision replaces the per-slot stop logits and the limit of four edits ([ADR 0057](../adr/0057-let-the-brush-policy-choose-its-edit-count.md)). | With the cap, edits sat at 3.9 per decision, so the edit count barely varied and the penalty was a near-constant cost the value function absorbed. A geometric count varies, which lets the penalty select decisions with fewer edits. |
| The observation drops enemy paint and adds the power network; retraining adapts the release by input name. | Issue #157, and Power Stations and Lines from ADR 0055. |
| The edit penalty is 1e-4 from the start of retraining, ramping over 40 updates. | 2e-5 had no visible effect with the cap. At 1e-4, a policy making 3.9 edits per decision gives up about 0.45 of discounted return over a typical match of 1,400 decisions, against an outcome of plus or minus one. |

## Commands

Run from `training/` with `.venv/bin/python`. GPU work runs inside the agent sandbox when `/dev/kfd` is available. `POLICY_WORKER` selects a pinned worker in `.work/bin/`; without it the scripts build and pin one, which takes about 11 minutes after a source change or commit.

| Step | Command |
| --- | --- |
| Self-play | `selfplay.py .work/ppo --start .work/clone.pt --workers 9 --lr 5e-5 --max-hours <total>`; rerun with a larger total to resume from `.work/ppo/state.pt`, written after every update |
| Evaluate | `play.py <checkpoint> <checkpoint> --matches 100 --output .work/eval/<name>.jsonl`; rerun to continue |
| Export | `export.py <checkpoint> <path>.onnx` |
| Retrain | `retrain.py .work/retrain-156`; rerun to continue. `--edit-penalty` defaults to 1e-4 |
| Pipeline check | `check_pipeline.py` |

## Pipeline check

`check_pipeline.py` passes: from a small untrained policy it self-plays, is killed with SIGKILL after two updates, resumes, exports, reloads identical weights from ONNX and retrains them, and the game loads and plays both models. It also checks that a Draw ends an episode with zero return while a cutoff bootstraps from the next value, and that a release adapted to another observation layout plays as before while the inputs it lacks are empty.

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
| Retrain update 170, 4.2M decisions, held-out seeds from 800000 | Start of the retrain | Standard | 20 | 0.875 | 16, 1, 3 |
| Retrain update 170 | Start of the retrain | Flanks | 20 | 0.850 | 17, 3, 0 |
| Retrain update 100, 2.5M decisions, held-out seeds from 900000 | Retrain update 170 | Standard | 20 | 0.500 | 9, 9, 2 |
| Retrain update 100 | Retrain update 170 | Flanks | 20 | 0.625 | 12, 7, 1 |
| Retrain update 100, held-out seeds from 700000 | Start of the retrain | Standard | 100 | 0.925 | 89, 4, 7 |
| Retrain update 100 | Start of the retrain | Flanks | 100 | 0.925 | 90, 5, 5 |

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

### Retrain for the #151 balance, `.work/retrain-156`

`retrain.py .work/retrain-156 --edit-penalty 1e-4` starts from the #152 release, update 260, adapted to the schema-2 observation. Inputs match by name, new inputs start at zero, and one stop logit's bias keeps 3.9 edits per decision. The run pins `config/balance.ron` from `4c4dc1b` and the worker `policy-worker-c298e7bc025dfcb0`, built at `a3bad48`. Trainer settings are the defaults recorded in `selfplay/settings.json`: 15 workers, a learning rate of 1e-4, and the penalty ramping to 1e-4 over the first 40 updates.

| Updates | Training hours | Edits per decision | Self-play finished | Median ticks | Score against past snapshots (mean age in updates) | Elo against updates 1 to 40 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 to 40 | 0.5 | 3.58 | 100% | 23,192 | 0.58 (11) | 0 |
| 41 to 80 | 1.0 | 2.51 | 99% | 34,647 | 0.65 (28) | 122 |
| 81 to 120 | 1.7 | 1.33 | 90% | 48,034 | 0.77 (59) | 261 |
| 121 to 160 | 2.3 | 1.58 | 98% | 54,629 | 0.65 (72) | 190 |
| 161 to 200 | 2.9 | 1.29 | 100% | 36,072 | 0.54 (89) | 170 |
| 201 to 240 | 3.5 | 1.40 | 100% | 25,644 | 0.37 (108) | −9 |
| 241 to 283 | 4.2 | 1.17 | 98% | 28,611 | 0.39 (123) | 27 |

The penalty took effect where 2e-5 had none: edits fell below two per decision by update 80, and matches grew longer as the policy changed how it claims ground ([balance notes](../research/balance-from-learned-play.md)).

Strength peaked at updates 81 to 120 and fell back to the level of the first 40 updates after update 200. The Elo column is a Bradley–Terry fit over the training matches between the current policy and past snapshots, with each window as one player; with 20-update windows, updates 100 to 119 rate highest, 328 Elo above updates 0 to 19. After update 180 the current policy scored 0.26 against the snapshots of updates 80 to 119. Mirror matches are 70% of training matches and both seats learn in them, so 77 to 82% of training decisions came from mirror play, and each past snapshot contributed about 1%. The policy drifted toward play that beats its current self: mirror matches shortened from a median of 47,600 ticks to 28,200. The #152 run halved the learning rate to 5e-5 for a similar instability, but `retrain.py` starts at the trainer's default of 1e-4.

A power cut hibernated the machine during update 179, after 2.5 training hours, and the hibernation image was lost. Rerunning the command resumed from `state.pt`; `POLICY_WORKER` kept the run's worker, since a resumed run otherwise builds one from the current worktree. The run was then restarted with `--hours 6`, and the maintainer stopped it at update 283, after 4.16 training hours, so `retrain.py` wrote no candidate.

The release is update 100: its 20-update window rates highest, and it scored 0.56 against update 170 head to head. It was evaluated against the start like a `retrain.py` candidate, with 100 matches per layout on seeds from 700000, and scored 0.925 on both layouts while making 0.82 edits per decision on Standard and 0.80 on Flanks, where the start made 3.90 and 3.91. It was exported from `selfplay/past/update00100.pt` with the run's worker hello, so its manifest carries the pinned balance, which matches `config/balance.ron` and leaves the game without a balance-mismatch warning. The manifest records the update and settings under `training` and the evaluations under `outcomes`.

The interim check of update 170 against the start used seeds outside training and outside the final evaluation. Update 170 made 0.43 and 0.63 edits per decision on Standard and Flanks, where the start made 3.89.

## State

- The #156 retrain stopped at update 283, with 6,955,754 decisions and 4.16 training hours, in `training/.work/retrain-156/selfplay/state.pt`. Its snapshots are in `selfplay/past/` every 10 updates; the release is `update00100.pt`.
- The #152 run stopped at update 260 in `training/.work/ppo/state.pt`, with snapshots `.work/clone.pt`, `.work/update137.pt`, `.work/prepenalty.pt` (update 170), `.work/update260.pt` and `.work/ppo/past/`. They take the schema-1 observation, so only `retrain.py`, which adapts a released model, can continue from them.
- `.work/` is ignored by Git, so removing the worktree removes all of these.
- Workers pinned before `a3bad48` speak older frame formats. The #156 retrain's worker is `.work/bin/policy-worker-c298e7bc025dfcb0`; a resumed run builds a new worker unless `POLICY_WORKER` names the one it started with.
- `penalty_from` in a run directory holds the update from which the penalty ramp counts. A penalty started on a later resume continues from there unless the file is removed.
- Self-play and retraining apply an edit penalty of 1e-4 by default; `--edit-penalty` changes it. In the #156 retrain it cut edits from 3.9 to about 1.3 per decision within 100 updates.
- After a balance change, retrain with `retrain.py --lr 5e-5` and release the strongest snapshot by head-to-head play rather than the last update. At 1e-4 the #156 retrain peaked by update 120 and then drifted.

## Open findings

- A decision takes 2.7 to 2.9 ms per swarm in simulation-only AI Battles with the #152 release and no training, so two decisions on one tick take about 6 ms of a 16.7 ms frame. The slowest whole tick was 11.8 ms over 7,200 ticks on Standard and 17.6 ms over 3,600 on Flanks, on a machine with other work running. With 12 training workers a decision takes 5 to 7 ms. Frame hitches in the rendered windowed game are unmeasured.
- The exported model is 2.5 MB.
- Candidate selection used seeds 700000 and up, so update 137's scores there are not an independent test. Update 260 has no evaluation outside training.

- The reachability cache of every board cell took 1.3 s to fill at the first decision, so it is filled while the scenario loads; decisions then take 1 to 2.4 ms. The first tick takes 13 to 17 ms with a trained policy against 9 ms with the scripted controller; an untrained test model takes 110 to 190 ms because its random paint triggers much more simulation work.
- PPO collects about 125 decisions per second with 9 workers beside other load, and a 24,576-decision update takes 3.4 minutes, of which learning takes 9 s. Simulation is the bottleneck.
