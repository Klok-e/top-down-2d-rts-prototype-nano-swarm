"""Masked PPO self-play from a starting policy, resumable from its run directory."""

import argparse
from collections import defaultdict, deque
from dataclasses import asdict, dataclass, fields
import json
from pathlib import Path
import random
import signal
import time

import numpy as np
import torch

import checkpoint
from model import STOP, full_batches, legal_edits, masked, sequence_log_probs, split_input
from play import Brain, MAX_TICKS, choices, score
from worker import DRIVEN, LAYOUTS, PACED, Match, Pool

LATEST, TEACHER = "latest", "paced"


@dataclass
class Settings:
    workers: int = 15
    rollout: int = 24_576  # learner decisions per update
    minibatch: int = 1024
    epochs: int = 3
    lr: float = 1e-4
    gamma: float = 0.9997
    lam: float = 0.99
    clip: float = 0.2
    value_weight: float = 0.5
    entropy: float = 0.0
    max_kl: float = 0.03  # stop an update's epochs early beyond this
    hold_updates: int = 4  # value-only updates before the policy moves
    clone_pull: float = 0.5  # weight of KL(policy || start), fading to zero
    clone_pull_updates: int = 60
    edit_penalty: float = 0.0  # per accepted edit
    edit_penalty_ramp: int = 40  # updates over which the penalty reaches full size
    latest_share: float = 0.7  # of training matches; the rest face past policies
    eval_share: float = 0.08  # of matches, against the paced scripted controller
    snapshot_every: int = 10  # updates between additions to the past policies
    max_ticks: int = MAX_TICKS
    seed: int = 1


class Track:
    """One learner seat's steps since the last update."""

    def __init__(self):
        self.steps = []

    def add(self, raw, action, log_prob, value):
        self.steps.append((raw, action, log_prob, value, int(((action >= 0) & (action < STOP)).sum())))


def finish(track, settings, penalty, final_reward):
    """GAE over a track. An unfinished or cut-off track bootstraps from its last step."""
    steps = track.steps
    count = len(steps) if final_reward is not None else len(steps) - 1
    if count < 1:
        return None
    values = np.array([s[3] for s in steps], np.float32)
    rewards = np.array([-penalty * s[4] for s in steps[:count]], np.float32)
    following = np.zeros(count, np.float32)
    following[: count - 1] = values[1:count]
    if final_reward is None:
        following[-1] = values[count]
    else:
        rewards[-1] += final_reward
    advantages = np.zeros(count, np.float32)
    running = 0.0
    for t in range(count - 1, -1, -1):
        delta = rewards[t] + settings.gamma * following[t] - values[t]
        running = delta + settings.gamma * settings.lam * running
        advantages[t] = running
    return steps[:count], advantages, advantages + values[:count]


class Trainer:
    def __init__(self, run, settings, start, tuning):
        self.run, self.settings, self.tuning = run, settings, tuning
        run.mkdir(parents=True, exist_ok=True)
        (run / "past").mkdir(exist_ok=True)
        self.model, data = checkpoint.load(start, "cuda")
        self.start_path = start
        self.start_model, _ = checkpoint.load(start, "cuda")
        self.start_model.eval()
        self.optimizer = torch.optim.AdamW(self.model.parameters(), settings.lr, weight_decay=0.0, eps=1e-5)
        self.scaler = torch.amp.GradScaler("cuda", init_scale=2.0**12)
        self.update, self.decisions, self.seconds, self.matches_started = 0, 0, 0.0, 0
        self.past = []
        self.evaluations = deque(maxlen=160)
        self.self_matches = deque(maxlen=60)
        state_path = run / "state.pt"
        if state_path.exists():
            state = torch.load(state_path, map_location="cpu", weights_only=False)
            self.model.load_state_dict(state["model"])
            self.optimizer.load_state_dict(state["optimizer"])
            for group in self.optimizer.param_groups:
                group["lr"] = settings.lr
            self.scaler.load_state_dict(state["scaler"])
            for name in ("update", "decisions", "seconds", "matches_started", "past"):
                setattr(self, name, state[name])
            # Matches started after the last save must not repeat.
            self.matches_started += 1_000
            self.evaluations.extend(state["evaluations"])
            self.self_matches.extend(state["self_matches"])
        else:
            self.add_past()
        self.brains = {LATEST: Brain(self.model)}
        # Seeding from the update keeps a resumed run from repeating earlier draws.
        self.random = random.Random(settings.seed * 1_000_003 + self.update)
        torch.manual_seed(settings.seed * 1_000_003 + self.update)
        self.log = (run / "log.jsonl").open("a")
        self.match_log = (run / "matches.jsonl").open("a")
        self.stopping = False

    def add_past(self):
        name = f"update{self.update:05d}"
        checkpoint.save(self.run / "past" / f"{name}.pt", self.model)
        self.past.append(name)

    def brain(self, name):
        if name not in self.brains:
            self.brains[name] = Brain(checkpoint.load(self.run / "past" / f"{name}.pt")[0])
            for old in list(self.brains)[1:-24]:  # bounded GPU memory; reloaded on demand
                del self.brains[old]
        return self.brains[name]

    def next_match(self):
        s = self.settings
        layout = self.matches_started % 2
        seed = s.seed * 10_000_000 + self.matches_started
        self.matches_started += 1
        draw = self.random.random()
        if draw < s.eval_share:
            names = (LATEST, TEACHER)
        elif self.random.random() < s.latest_share:
            names = (LATEST, LATEST)
        else:
            names = (LATEST, self.random.choice(self.past))
        if self.random.random() < 0.5:
            names = names[::-1]
        seats = tuple(PACED if name == TEACHER else DRIVEN for name in names)
        return Match(layout, seats, seed, s.max_ticks), names

    def start(self, worker):
        match, names = self.next_match()
        learners = {
            side: Track() for side, name in enumerate(names) if name == LATEST and TEACHER not in names
        }
        worker.start(match, (names, learners, self.update))

    def collect(self, pool):
        """Play until the learner has a rollout of decisions."""
        waiting = []
        steps = 0
        while steps < self.settings.rollout and not self.stopping:
            for worker, (kind, *rest) in pool.poll(1.0):
                if kind == "end":
                    self.end(worker, rest[0])
                    self.start(worker)
                else:
                    waiting.append((worker, rest[1]))
            groups = defaultdict(list)
            for entry, (worker, seats) in enumerate(waiting):
                for slot, seat in enumerate(seats):
                    groups[worker.context[0][seat.swarm]].append((entry, slot, worker, seat))
            replies = [[None] * len(seats) for _, seats in waiting]
            for name, group in groups.items():
                raw = np.stack([seat.input for *_, seat in group])
                actions, log_probs, values = self.brain(name).act(raw, with_values=name == LATEST)
                for index, (entry, slot, worker, seat) in enumerate(group):
                    replies[entry][slot] = choices(actions[index])
                    track = worker.context[1].get(seat.swarm) if name == LATEST else None
                    if track is not None:
                        track.add(raw[index], actions[index], log_probs[index], values[index])
                        steps += 1
            for (worker, _), reply in zip(waiting, replies):
                worker.reply(reply)
            waiting = []

    def end(self, worker, result):
        names, learners, update = worker.context
        result.update(names=list(names), update=self.update, started_update=update)
        self.match_log.write(json.dumps(result) + "\n")
        self.match_log.flush()
        finished = result["termination"] != "tick_limit"
        for side, track in learners.items():
            reward = None
            if finished:
                reward = 0.0 if result["draw"] else (1.0 if result["winner"] == side else -1.0)
            self.done.append(finish(track, self.settings, self.penalty(), reward))
        if TEACHER in names:
            self.evaluations.append(result)
        elif names == (LATEST, LATEST):
            self.self_matches.append(result)

    def penalty(self):
        s = self.settings
        return s.edit_penalty * min(1.0, (self.update - self.penalty_from) / max(1, s.edit_penalty_ramp))

    def learn(self, parts):
        s = self.settings
        raw = torch.from_numpy(np.stack([step[0] for part in parts for step in part[0]]))
        actions = torch.from_numpy(np.stack([step[1] for part in parts for step in part[0]]))
        old_log = torch.tensor(np.array([step[2] for part in parts for step in part[0]]))
        old_values = np.array([step[3] for part in parts for step in part[0]])
        advantages = torch.from_numpy(np.concatenate([part[1] for part in parts]))
        returns = torch.from_numpy(np.concatenate([part[2] for part in parts]))
        advantages = (advantages - advantages.mean()) / (advantages.std() + 1e-8)
        hold = self.update < s.hold_updates
        pull = 0.0 if hold else s.clone_pull * max(0.0, 1 - (self.update - s.hold_updates) / max(1, s.clone_pull_updates))
        stats = defaultdict(list)
        self.model.train()
        stopped = False
        for epoch in range(s.epochs):
            for index in full_batches(torch.randperm(len(raw)), s.minibatch):
                batch = raw[index].cuda(non_blocking=True)
                act = actions[index].cuda()
                board, scalars = split_input(batch, self.model.planes)
                with torch.autocast("cuda", torch.float16):
                    edits, stops, values = self.model(board, scalars)
                legal = legal_edits(batch)
                log_probs, entropy, _ = sequence_log_probs(masked(edits, legal), stops, act)
                log_ratio = log_probs.sum(1) - old_log[index].cuda()
                ratio = log_ratio.exp()
                advantage = advantages[index].cuda()
                policy_loss = -torch.min(ratio * advantage, ratio.clamp(1 - s.clip, 1 + s.clip) * advantage).mean()
                value_loss = (values.float() - returns[index].cuda()).square().mean()
                entropy = entropy.sum(1).mean()
                loss = s.value_weight * value_loss
                if not hold:
                    loss = loss + policy_loss - s.entropy * entropy
                if pull > 0:
                    with torch.no_grad(), torch.autocast("cuda", torch.float16):
                        start_edits, start_stops, _ = self.start_model(board, scalars)
                    divergence = sequence_divergence(masked(edits, legal), stops, masked(start_edits, legal), start_stops, act)
                    loss = loss + pull * divergence
                    stats["start_kl"].append(divergence.item())
                with torch.no_grad():
                    kl = ((ratio - 1) - log_ratio).mean().item()
                if not hold and kl > 2 * s.max_kl:
                    stopped = True
                    break
                self.optimizer.zero_grad()
                self.scaler.scale(loss).backward()
                self.scaler.unscale_(self.optimizer)
                if hold:
                    # Only the value layers move, so the policy stays the starting one.
                    for name, parameter in self.model.named_parameters():
                        if not name.startswith("value"):
                            parameter.grad = None
                torch.nn.utils.clip_grad_norm_(self.model.parameters(), 0.5)
                self.scaler.step(self.optimizer)
                self.scaler.update()
                stats["kl"].append(kl)
                stats["clip"].append(((ratio - 1).abs() > s.clip).float().mean().item())
                stats["policy_loss"].append(policy_loss.item())
                stats["value_loss"].append(value_loss.item())
                stats["entropy"].append(entropy.item())
            stats["epochs"].append(1)
            if stopped or (not hold and np.mean(stats["kl"][-8:]) > s.max_kl):
                break
        self.model.eval()
        out = {name: float(np.mean(values)) for name, values in stats.items()}
        out["epochs"] = len(stats["epochs"])
        variance = returns.var().item()
        out["explained_variance"] = 1 - float(np.var(returns.numpy() - old_values)) / max(variance, 1e-8)
        out["return_mean"] = returns.mean().item()
        out["pull"] = pull
        return out

    def save(self):
        partial = self.run / "state.pt.partial"
        torch.save(
            dict(
                model=self.model.state_dict(),
                optimizer=self.optimizer.state_dict(),
                scaler=self.scaler.state_dict(),
                update=self.update,
                decisions=self.decisions,
                seconds=self.seconds,
                matches_started=self.matches_started,
                past=self.past,
                evaluations=list(self.evaluations),
                self_matches=list(self.self_matches),
            ),
            partial,
        )
        partial.replace(self.run / "state.pt")
        checkpoint.save(self.run / "latest.pt", self.model, hello=self.hello, stage="selfplay", update=self.update, settings=asdict(self.settings))

    def report(self, losses, collect_seconds, learn_seconds, steps, edits):
        finished = [m["termination"] != "tick_limit" for m in self.self_matches]
        row = dict(
            update=self.update,
            decisions=self.decisions,
            hours=self.seconds / 3600,
            collect_seconds=collect_seconds,
            learn_seconds=learn_seconds,
            decisions_per_second=steps / collect_seconds,
            edits_per_decision=edits / max(steps, 1),
            penalty=self.penalty(),
            self_finished=float(np.mean(finished)) if finished else None,
            self_median_ticks=float(np.median([m["ticks"] for m in self.self_matches])) if finished else None,
            **losses,
        )
        for layout in LAYOUTS:
            rows = [m for m in list(self.evaluations)[-80:] if m["layout"] == layout]
            if rows:
                row[f"teacher_{layout}"] = score(rows, LATEST)
        self.log.write(json.dumps(row) + "\n")
        self.log.flush()
        brief = {k: (round(v, 4) if isinstance(v, float) else v) for k, v in row.items() if not k.startswith("teacher")}
        teacher = {k[8:]: f"{v['score']:.2f}/{v['matches']}" for k, v in row.items() if k.startswith("teacher")}
        print(json.dumps(brief), teacher, flush=True)

    def train(self, max_updates, max_hours):
        (self.run / "settings.json").write_text(
            json.dumps(dict(asdict(self.settings), start=str(self.start_path), tuning=str(self.tuning)), indent=1)
        )
        s = self.settings
        marker = self.run / "penalty_from"
        if s.edit_penalty > 0 and not marker.exists():
            marker.write_text(str(self.update))
        self.penalty_from = int(marker.read_text()) if marker.exists() else 0
        with Pool(s.workers, tuning=self.tuning, niceness=15) as pool:
            self.hello = pool.hello
            (self.run / "hello.json").write_text(json.dumps(pool.hello))
            self.done = []
            for worker in pool.workers:
                self.start(worker)
            while not self.stopping and self.update < max_updates and self.seconds < 3600 * max_hours:
                began = time.monotonic()
                self.collect(pool)
                if self.stopping:
                    break
                parts = list(self.done)
                self.done = []
                for worker in pool.workers:
                    for track in worker.context[1].values():
                        parts.append(finish(track, s, self.penalty(), None))
                        track.steps = track.steps[-1:]
                parts = [part for part in parts if part is not None]
                steps = sum(len(part[0]) for part in parts)
                edits = sum(step[4] for part in parts for step in part[0])
                collected = time.monotonic()
                losses = self.learn(parts)
                learned = time.monotonic()
                self.update += 1
                self.decisions += steps
                self.seconds += learned - began
                if self.update % s.snapshot_every == 0:
                    self.add_past()
                self.report(losses, collected - began, learned - collected, steps, edits)
                self.save()


def sequence_divergence(edits, stops, start_edits, start_stops, actions):
    """Mean KL from the policy to the starting policy over the visited slots."""
    total = 0.0
    batch = len(edits)
    for slot in range(actions.shape[1]):
        action = actions[:, slot]
        live = action >= 0
        ours = torch.log_softmax(torch.cat([edits, stops[:, slot : slot + 1].float()], 1), 1)
        theirs = torch.log_softmax(torch.cat([start_edits, start_stops[:, slot : slot + 1].float()], 1), 1)
        difference = torch.where(ours == -torch.inf, torch.zeros_like(ours), ours - theirs)
        kl = (ours.exp() * difference).sum(1)
        total = total + torch.where(live, kl, torch.zeros_like(kl)).sum() / batch
        blank = torch.zeros_like(edits, dtype=torch.bool)
        blank[torch.arange(batch, device=edits.device), action.clamp(0, STOP - 1)] = live & (action < STOP)
        edits = edits.masked_fill(blank, -torch.inf)
        start_edits = start_edits.masked_fill(blank, -torch.inf)
    return total


def add_settings_arguments(parser, **defaults):
    for field in fields(Settings):
        parser.add_argument(
            f"--{field.name.replace('_', '-')}",
            type=type(field.default),
            default=defaults.get(field.name, field.default),
        )


def settings_from(args):
    return [(field.name, getattr(args, field.name)) for field in fields(Settings)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="run directory; resumes when it has state")
    parser.add_argument("--start", type=Path, required=True, help="starting checkpoint")
    parser.add_argument("--tuning", type=Path, help="pinned balance file")
    parser.add_argument("--max-updates", type=int, default=1_000_000)
    parser.add_argument("--max-hours", type=float, default=96)
    add_settings_arguments(parser)
    args = parser.parse_args()
    settings = Settings(**dict(settings_from(args)))
    trainer = Trainer(args.run, settings, args.start, args.tuning)

    def stop(*_):
        trainer.stopping = True

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    trainer.train(args.max_updates, args.max_hours)


if __name__ == "__main__":
    main()
