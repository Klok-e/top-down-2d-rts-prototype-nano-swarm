---
status: accepted
---

# Fill the storage an idle swarm has, and stop

A swarm that had met its Population Demand and stopped spending kept one required gatherer per deposit, and each full Source Stockpile prompted another: an unplayed Standard swarm accumulated six Sources and 470 banked minerals by minute 15. The first remedy, a Gather Quota of zero whenever nothing is spent and reserve stock exists, left an idle swarm with about 40 minerals and an income of 0.0 a second: players saw an economy that "froze" and paid every raised Defender Target from income alone.

## Decision

With nothing to spend, the swarm gathers at its ordinary Gather Quota, one Worker per deposit, until the Source Stockpiles beside its gathered deposits are full, and then the quota is zero. Nothing to spend means Spending Capacity is zero, reserve stock is above zero, no Production Facility is planned, and the Defender Target does not exceed the living Defenders. The bank is therefore the storage the swarm built while it was spending: it builds no further Stockpile for minerals it has no use for, because an assigned gatherer does not request another Source while the quota is zero. With no reserve stock, or with no Source yet, the floor remains, so a swarm can start gathering and build its first Source.

A raised Defender Target or a lost Defender restores the floor on the next quota review, and the bank is carried to the facility at once: Defenders begin once the delivery and one production cycle have passed, not after a gathering trip. When a facility serves demand again or a facility is planned, the floor returns on the next review too. Spending a part of the bank makes room, and gathering refills it. When spending resumes, a full Source can again trigger expansion.

A deposit that turned a Worker away has as many Work Positions as it held then, so a gatherer that leaves frees its own and is not replaced by wire at once; before, such a deposit counted none free for twenty seconds and every idle Worker went to wire together. A swarm with nothing to spend and full storage puts every Worker on wire: gathering holds Workers back from Planned Structures only while gatherers are fewer than the quota and a free Work Position beside a Source with room could take another.

The Gather Quota reports why gathering is stopped, and the status panel says so under its income line: `Income: 3.7/s in, 3.3/s spent`, then `Gathering stopped:` with `storage full, nothing to build`, `no deposit on held ground` or `no free Worker (wire, maintenance)`. The last is reported only after five seconds in which the quota asked for gatherers and none gathered, so the first seconds of a match and a restart do not show it. The panel's counts read `Workers: 5 (want 3)` and `Defenders 16 (want 16) [-] [=]`, and a facility that is not building says `idle, demand met`, `waiting for delivery, N minerals standing` (when the stock covers the cost of what it is trying to build) or `no minerals`.

This amends the per-deposit floor of [ADR 0033](0033-economy-driven-gathering.md).

## Considered options

- **Only prevent Source expansion when spending stops.** Rejected: it leaves a Worker assigned to required gathering when no income is needed.
- **A quota of zero as soon as any reserve stock exists.** Rejected: it kept the swarm at about 40 minerals with no bank to spend on a raised target.
- **A fixed bank above storage.** Rejected: the storage the swarm built while spending is the bank; a larger one would need Sources nothing uses.
