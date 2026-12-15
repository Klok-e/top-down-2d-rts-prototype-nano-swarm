"""Write the small untrained model the game's behaviour tests load, sized for the worker's observation.

Beside it goes the part of its manifest the tests keep: the inputs it reads.
"""

import json
import math

import torch

from export import export
from model import BrushPolicy
from worker import ROOT, Pool

FIXTURE = ROOT / "tests/fixtures/brush_policy.onnx"
# An untrained stop is even, which leaves half of all decisions without an edit;
# the tests need edits to see where they land and how they follow the seed.
EDITS_PER_DECISION = 3


def main():
    with Pool(1) as pool:
        hello = pool.hello
    torch.manual_seed(0)
    model = BrushPolicy(len(hello["planes"]), len(hello["scalars"]), widths=(2, 2, 2), blocks=(1, 1, 1))
    with torch.no_grad():
        model.stop.bias.fill_(-math.log(EDITS_PER_DECISION))
    export(model, FIXTURE)
    observation = {kind: hello[kind] for kind in ("planes", "scalars")}
    FIXTURE.with_suffix(".json").write_text(json.dumps({"observation": observation}, indent=1) + "\n")


if __name__ == "__main__":
    main()
