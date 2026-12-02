"""Export a checkpoint as the ONNX model and manifest the game loads."""

import argparse
import json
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
        output_names=["edits", "stops", "value"],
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
        "schema": hello["schema"],
        "balance": hello["balance"],
        "code_revision": hello["code_revision"],
        "dirty_worktree": hello["dirty_worktree"],
        "observation": {"planes": hello["planes"], "scalars": hello["scalars"]},
        "actions": {key: hello[key] for key in ("kinds", "cells", "edits_per_decision", "decision_period_ticks")},
        "network": {**model.config, "parameters": sum(p.numel() for p in model.parameters())},
        "training": {key: data[key] for key in data if key not in ("config", "state", "hello")},
        "outcomes": outcomes or {},
    }
    output.with_suffix(".json").write_text(json.dumps(manifest, indent=1) + "\n")


def load_release(path, device="cpu"):
    """Rebuild the trainable network, its value layers included, from a released model."""
    manifest = json.loads(path.with_suffix(".json").read_text())
    network = {key: manifest["network"][key] for key in ("planes", "scalars", "widths", "blocks")}
    model = BrushPolicy(**network)
    stored = {i.name: torch.from_numpy(numpy_helper.to_array(i).copy()) for i in onnx.load(str(path)).graph.initializer}
    model.load_state_dict({name: stored[name] for name in model.state_dict()})
    return model.to(device), manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output", type=Path, help="ONNX path")
    parser.add_argument("--outcomes", type=Path, help="JSON evaluation summaries to record")
    args = parser.parse_args()
    release(args.checkpoint, args.output, json.loads(args.outcomes.read_text()) if args.outcomes else None)


if __name__ == "__main__":
    main()
