---
status: accepted
---

# Stop required gathering when idle

A swarm that had met its Population Demand and stopped spending kept one required gatherer per deposit. Each full Source Stockpile prompted another, so an unplayed Standard swarm accumulated six Sources and 470 banked minerals by minute 15.

## Decision

When Spending Capacity is zero and the swarm has reserve stock, the Gather Quota has no per-deposit floor, unless a Production Facility is planned or the Defender Target exceeds the living Defenders. With no reserve stock, the floor remains, so a swarm can start gathering and build its first Source. The target check restores the floor on the next quota review after a target increase or a Defender's death, before the facility has picked its next target. When a facility serves demand again or a facility is planned, the floor returns on the next quota review too.

An already assigned gatherer does not request another Source while its quota is zero. Spare Gathering can still fill available storage but cannot demand a new Source. When spending resumes, a full Source can again trigger expansion.

This amends the per-deposit floor of [ADR 0071](0071-the-claim-is-the-only-paint.md) and the quota in [ADR 0033](0033-economy-driven-gathering.md).

## Considered options

- **Only prevent Source expansion when spending stops.** Rejected: it leaves a Worker assigned to required gathering when no income is needed.
