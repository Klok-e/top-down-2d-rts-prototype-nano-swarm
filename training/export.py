"""Export a checkpoint as the ONNX model and manifest the game loads."""

import argparse
import json
import math
from pathlib import Path

import onnx
from onnx import numpy_helper
import torch

import checkpoint
from model import SIDE, BrushPolicy


def export(model, path):
    model = model.cpu().eval()
    planes = torch.zeros(1, model.config["planes"], SIDE, SIDE)
    scalars = torch.zeros(1, model.config["scalars"])
    torch.onnx.export(
        model,
        (planes, scalars),
        str(path),
        input_names=["planes", "scalars"],
        output_names=["edits", "stop", "value"],
        opset_version=17,
        dynamo=False,
        do_constant_folding=False,
    )


def release(checkpoint_path, output, outcomes=None):
    """Write `output` (ONNX) and its manifest beside it."""
    model, data = checkpoint.load(checkpoint_path)
    hello = data["hello"]
    export(model, output)
    manifest = {
        "balance": hello["balance"],
        "code_revision": hello["code_revision"],
        "dirty_worktree": hello["dirty_worktree"],
        "observation": {"planes": hello["planes"], "scalars": hello["scalars"]},
        "actions": {key: hello[key] for key in ("schema_version", "cells", "decision_period_ticks")},
        "network": {**model.config, "parameters": sum(p.numel() for p in model.parameters())},
        "training": {key: data[key] for key in data if key not in ("config", "state", "hello")},
        "outcomes": outcomes or {},
    }
    output.with_suffix(".json").write_text(json.dumps(manifest, indent=1) + "\n")


def load_release(path, device="cpu", target=None):
    """Rebuild the trainable network, its value layers included, from a released model.

    With a worker hello as `target` whose inputs differ from those the release
    reads, the weights are adapted to it first.
    """
    manifest = json.loads(path.with_suffix(".json").read_text())
    if target is not None and manifest.get("actions", {}).get("schema_version") != target["schema_version"]:
        raise ValueError(f"{path} was released for another observation schema than the game's {target['schema_version']}")
    network = {key: manifest["network"][key] for key in ("planes", "scalars", "widths", "blocks")}
    stored = {i.name: torch.from_numpy(numpy_helper.to_array(i).copy()) for i in onnx.load(str(path)).graph.initializer}
    if target is not None and manifest["observation"] != {kind: target[kind] for kind in ("planes", "scalars")}:
        stored = adapt(stored, manifest, target)
        network.update(planes=len(target["planes"]), scalars=len(target["scalars"]))
    model = BrushPolicy(**network)
    model.load_state_dict({name: stored[name] for name in model.state_dict()})
    return model.to(device), manifest


def adapt(stored, manifest, target, edits_per_decision=3.9):
    """Weights for `target`'s layout from a release made for another, playing as it did at first.

    Inputs match by name: a removed plane or scalar takes its weights along and a
    new one starts at zero. Per-slot stop logits, from releases capped at four
    edits, give way to one stop logit whose bias makes the geometric edit count
    average `edits_per_decision`, the released update 260's rate.
    """
    stored = dict(stored)
    for name, kind in (("stem.weight", "planes"), ("stem_scalars.weight", "scalars"), ("core_scalars.weight", "scalars")):
        stored[name] = by_name(stored[name], manifest["observation"][kind], target[kind])
    if stored["stop.weight"].shape[0] != 1:
        stored["stop.weight"] = torch.zeros_like(stored["stop.weight"][:1])
        stored["stop.bias"] = torch.tensor([-math.log(edits_per_decision)])
    return stored


def by_name(weight, old, new):
    """`weight` with its input axis reordered from the `old` input names to `new`, zero for new names."""
    out = weight.new_zeros(weight.shape[0], len(new), *weight.shape[2:])
    for index, name in enumerate(new):
        if name in old:
            out[:, index] = weight[:, old.index(name)]
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output", type=Path, help="ONNX path")
    parser.add_argument("--outcomes", type=Path, help="JSON evaluation summaries to record")
    args = parser.parse_args()
    release(args.checkpoint, args.output, json.loads(args.outcomes.read_text()) if args.outcomes else None)


if __name__ == "__main__":
    main()
