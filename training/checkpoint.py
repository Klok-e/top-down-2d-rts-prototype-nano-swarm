"""Policy checkpoints on disk."""

import os

import torch

from model import BrushPolicy


def save(path, model, **extra):
    partial = f"{path}.partial"
    state = {name: value.cpu() for name, value in model.state_dict().items()}
    torch.save({"config": model.config, "state": state, **extra}, partial)
    os.replace(partial, path)


def load(path, device="cpu"):
    """The model and everything saved beside it."""
    data = torch.load(path, map_location="cpu", weights_only=False)
    model = BrushPolicy(**data["config"])
    model.load_state_dict(data["state"])
    return model.to(device), data
