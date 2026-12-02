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
EDITS = 4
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
        self.stop = nn.Linear(c, EDITS)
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
        """Edit logits by kind and cell, one stop logit per edit slot, and the expected outcome."""
        a, pooled = self.features(planes, scalars)
        edits = self.edit(a)[:, :, :SIDE, :SIDE].flatten(1)
        return edits, self.stop(pooled), self.value(pooled).squeeze(1)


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


def sequence_log_probs(edits, stops, actions):
    """Log-probability and entropy of edit sequences.

    Each slot draws from the legal edits not yet chosen and that slot's stop
    logit. `actions` is `[batch, EDITS]` holding edits, then STOP and -1 after it.
    Returns per-slot log-probabilities (zero where unused), entropies and a used mask.
    """
    batch = edits.shape[0]
    base = edits
    total = torch.logsumexp(base, 1)
    log_probs, entropies, used = [], [], []
    logits = base
    for slot in range(EDITS):
        action = actions[:, slot]
        live = action >= 0
        stop = stops[:, slot].float()
        full = torch.cat([logits, stop[:, None]], 1)
        log = F.log_softmax(full, 1)
        picked = log.gather(1, action.clamp(min=0)[:, None]).squeeze(1)
        log_probs.append(torch.where(live, picked, 0))
        entropy = -(log.exp() * log.masked_fill(log == -torch.inf, 0)).sum(1)
        entropies.append(torch.where(live, entropy, 0))
        used.append(live)
        chosen = live & (action < STOP)
        blank = torch.zeros_like(logits, dtype=torch.bool)
        blank[torch.arange(batch, device=logits.device), action.clamp(0, CELL_ACTIONS - 1)] = chosen
        logits = logits.masked_fill(blank, -torch.inf)
    return torch.stack(log_probs, 1), torch.stack(entropies, 1), torch.stack(used, 1)


@torch.no_grad()
def sample(edits, stops, generator=None):
    """Draw edit sequences with the Gumbel trick; returns actions in `sequence_log_probs` form."""
    noise = -torch.log(-torch.log(torch.rand(edits.shape, device=edits.device, generator=generator).clamp(1e-9, 1 - 1e-7)))
    batch = edits.shape[0]
    actions = torch.full((batch, EDITS), -1, dtype=torch.long, device=edits.device)
    live = torch.ones(batch, dtype=torch.bool, device=edits.device)
    logits = edits.clone()
    for slot in range(EDITS):
        if slot:
            noise = -torch.log(-torch.log(torch.rand(edits.shape, device=edits.device, generator=generator).clamp(1e-9, 1 - 1e-7)))
        stop_noise = -torch.log(-torch.log(torch.rand(batch, 1, device=edits.device, generator=generator).clamp(1e-9, 1 - 1e-7)))
        full = torch.cat([logits + noise, stops[:, slot : slot + 1].float() + stop_noise], 1)
        action = full.argmax(1)
        actions[:, slot] = torch.where(live, action, -1)
        live = live & (action != STOP)
        chosen = action.clamp(max=CELL_ACTIONS - 1)
        logits[torch.arange(batch, device=edits.device), chosen] = -torch.inf
    return actions


def encode_edits(edits):
    """A recorded edit list as an action row."""
    row = list(edits[:EDITS])
    if len(row) < EDITS:
        row.append(STOP)
    return row + [-1] * (EDITS - len(row))
