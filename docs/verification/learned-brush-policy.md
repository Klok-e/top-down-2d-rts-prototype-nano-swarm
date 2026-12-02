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
