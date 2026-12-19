---
status: accepted
---

# A cut must be held two minutes to count

Decided from the playtests of 18 December 2026 and confirmed by the maintainer.

A Filament outside its swarm's live network withers and is removed after `wither_ticks` consecutive ticks ([ADR 0072](0072-live-ground-is-the-largest-group-of-cells.md)); until then the cut can be mended. The value was 3600, one minute.

## Decision

`wither_ticks` is 7200 in `config/balance.ron`: a cut must be held for two minutes before the cut-off Filaments are removed. Everything else of ADR 0072 is unchanged.

## Evidence

The playtest build of round 3 carried 7200 as a trial, nothing else about withering changed. Two players judged two minutes "a fair answer window" and "holding a cut is tense".

## Consequences

- Ground cut off for less than two minutes is not lost: the defender has two minutes to mend the cut, and an attacker has to hold it that long.
- ADRs 0063 and 0072 record the first value (3600) as the decision of their day.
