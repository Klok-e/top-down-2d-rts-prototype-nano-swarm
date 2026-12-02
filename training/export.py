"""Export a policy to ONNX for the game."""

import torch

from model import SIDE


def export(model, path):
    model = model.cpu().eval()
    planes = torch.zeros(1, model.config["planes"], SIDE, SIDE)
    scalars = torch.zeros(1, model.config["scalars"])
    torch.onnx.export(
        model,
        (planes, scalars),
        str(path),
        input_names=["planes", "scalars"],
        output_names=["edits", "stops"],
        opset_version=17,
        dynamo=False,
    )
