"""The brush policy network and its action distribution."""

import os
from pathlib import Path

import torch
from torch import nn
import torch.nn.functional as F

# MIOpen keeps its compiled kernels and tuning here; its default directories may be read-only.
MIOPEN = Path(__file__).parent / ".work/miopen"
for variable in ("MIOPEN_USER_DB_PATH", "MIOPEN_CUSTOM_CACHE_DIR"):
    os.environ.setdefault(variable, str(MIOPEN))
MIOPEN.mkdir(parents=True, exist_ok=True)

SIDE = 29
CELLS = SIDE * SIDE
KINDS = 4
CELL_ACTIONS = KINDS * CELLS
STOP = CELL_ACTIONS
PAD = 32


class Block(nn.Module):
    def __init__(self, channels):
        super().__init__()
        self.first = nn.Conv2d(channels, channels, 3, padding=1)
        self.second = nn.Conv2d(channels, channels, 3, padding=1)
        nn.init.zeros_(self.second.weight)
        nn.init.zeros_(self.second.bias)

    def forward(self, x):
        return x + self.second(F.relu(self.first(F.relu(x))))


class BrushPolicy(nn.Module):
    """A convolutional pyramid: full-resolution detail around a coarse map-wide view."""

    def __init__(self, planes, scalars, widths=(32, 64, 96), blocks=(1, 1, 2)):
        super().__init__()
        self.config = dict(planes=planes, scalars=scalars, widths=tuple(widths), blocks=tuple(blocks))
        a, b, c = widths
        self.planes = planes
        self.stem = nn.Conv2d(planes, a, 3, padding=1)
        self.stem_scalars = nn.Linear(scalars, a)
        self.down_a = nn.Sequential(*[Block(a) for _ in range(blocks[0])])
        self.to_b = nn.Conv2d(a, b, 2, stride=2)
        self.down_b = nn.Sequential(*[Block(b) for _ in range(blocks[1])])
        self.to_c = nn.Conv2d(b, c, 2, stride=2)
        self.core_scalars = nn.Linear(scalars, c)
        self.core = nn.Sequential(*[Block(c) for _ in range(blocks[2])])
        self.context = nn.Linear(c, c)
        self.up_b = nn.ConvTranspose2d(c, b, 2, stride=2)
        self.blend_b = nn.Sequential(*[Block(b) for _ in range(blocks[1])])
        self.up_a = nn.ConvTranspose2d(b, a, 2, stride=2)
        self.blend_a = nn.Sequential(*[Block(a) for _ in range(blocks[0])])
        self.edit = nn.Conv2d(a, KINDS, 1)
        self.stop = nn.Linear(c, 1)
        self.value = nn.Sequential(nn.Linear(c, 64), nn.ReLU(), nn.Linear(64, 1))
        for layer in (self.edit, self.stop):
            nn.init.normal_(layer.weight, std=0.01)
            nn.init.zeros_(layer.bias)

    def features(self, planes, scalars):
        x = F.pad(planes, (0, PAD - SIDE, 0, PAD - SIDE))
        x = self.stem(x) + self.stem_scalars(scalars)[:, :, None, None]
        a = self.down_a(x)
        b = self.down_b(self.to_b(F.relu(a)))
        c = self.to_c(F.relu(b)) + self.core_scalars(scalars)[:, :, None, None]
        c = self.core(c)
        pooled = F.relu(self.context(F.relu(c).mean((2, 3))))
        c = c + pooled[:, :, None, None]
        b = self.blend_b(b + self.up_b(F.relu(c)))
        a = self.blend_a(a + self.up_a(F.relu(b)))
        return F.relu(a), pooled

    def forward(self, planes, scalars):
        """Edit logits by kind and cell, the decision's stop logit, and the expected outcome."""
        a, pooled = self.features(planes, scalars)
        edits = self.edit(a)[:, :, :SIDE, :SIDE].flatten(1)
        return edits, self.stop(pooled).squeeze(1), self.value(pooled).squeeze(1)


def full_batches(order, size):
    """Equal batches only: each new batch size costs half a minute of GPU kernel compilation."""
    return [batch for batch in order.split(size) if len(batch) == size]


def split_input(raw, planes):
    """Network inputs from encoded observation bytes `[batch, INPUT_BYTES]`."""
    board = raw[:, : planes * CELLS].view(-1, planes, SIDE, SIDE).float() / 255
    return board, raw[:, planes * CELLS :].float() / 255


def legal_edits(raw):
    """Which edits the write rules accept: the first four planes are own paint, the fifth reachable ground."""
    own = raw[:, : KINDS * CELLS] > 0
    reachable = raw[:, KINDS * CELLS : (KINDS + 1) * CELLS] > 0
    return own | reachable.repeat(1, KINDS)


def masked(edits, legal):
    return edits.float().masked_fill(~legal, -torch.inf)


def remaining_edits(edits, actions):
    """Per draw of `actions`, its action and the log-probabilities of the legal edits not yet chosen.

    `actions` is `[batch, draws]` holding edits, then STOP unless the legal edits
    ran out, then -1.
    """
    rows = torch.arange(edits.shape[0], device=edits.device)
    for draw in range(actions.shape[1]):
        action = actions[:, draw]
        # A row with no legal edit left has no draw here; keep its softmax finite.
        open_ = torch.isfinite(edits).any(1, keepdim=True)
        yield action, F.log_softmax(torch.where(open_, edits, 0.0), 1)
        blank = torch.zeros_like(edits, dtype=torch.bool)
        blank[rows, action.clamp(0, CELL_ACTIONS - 1)] = (action >= 0) & (action != STOP)
        edits = edits.masked_fill(blank, -torch.inf)


def sequence_log_probs(edits, stop, actions):
    """Per-draw log-probabilities and entropies of edit sequences, zero where unused.

    Every draw stops with probability sigmoid(stop) and otherwise takes one of the
    legal edits not yet chosen, so a decision's edit count is geometric.
    """
    stop = stop.float()
    log_stop, log_go = F.logsigmoid(stop), F.logsigmoid(-stop)
    stop_entropy = -(log_stop.exp() * log_stop + log_go.exp() * log_go)
    log_probs, entropies = [], []
    for action, log in remaining_edits(edits, actions):
        live = action >= 0
        picked = log.gather(1, action.clamp(0, CELL_ACTIONS - 1)[:, None]).squeeze(1)
        log_probs.append(torch.where(live, torch.where(action == STOP, log_stop, log_go + picked), 0.0))
        edit_entropy = -(log.exp() * log.masked_fill(log == -torch.inf, 0)).sum(1)
        entropies.append(torch.where(live, stop_entropy + log_go.exp() * edit_entropy, 0.0))
    return torch.stack(log_probs, 1), torch.stack(entropies, 1)


@torch.no_grad()
def sample(edits, stop, generator=None):
    """Draw edit sequences in `sequence_log_probs` form, the edits by the Gumbel trick."""
    batch = edits.shape[0]
    rows = torch.arange(batch, device=edits.device)
    stop_chance = torch.sigmoid(stop.float())
    logits = edits.clone()
    live = torch.isfinite(logits).any(1)
    draws = []
    while live.any():
        uniform = torch.rand(edits.shape, device=edits.device, generator=generator)
        pick = (logits - torch.log(-torch.log(uniform.clamp(1e-9, 1 - 1e-7)))).argmax(1)
        stops = torch.rand(batch, device=edits.device, generator=generator) < stop_chance
        draws.append(torch.where(live, torch.where(stops, STOP, pick), -1))
        chosen = live & ~stops
        logits[rows[chosen], pick[chosen]] = -torch.inf
        live = chosen & torch.isfinite(logits).any(1)
    if not draws:
        return torch.full((batch, 1), -1, dtype=torch.long, device=edits.device)
    return torch.stack(draws, 1)
