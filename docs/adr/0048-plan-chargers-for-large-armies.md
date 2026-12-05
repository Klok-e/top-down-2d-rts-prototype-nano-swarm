---
status: superseded by ADR-0055
---

# Plan Chargers for large armies

[ADR 0055](0055-power-network-and-radius-charging.md) replaces the service forecast and rotation with radius coverage, and moves the refill tier to Power Stations. An access-accepted Charger site can still win while a higher-ranked site waits.

Once an army grew past a few dozen Defenders, Charger planning stopped. The forecast of existing Charger service simulates the whole army's rotations and never finished within the review's work, so every review skipped the swarm while each swarm kept two to four Chargers for up to a hundred Defenders. Past that gate, site scoring weighed Defenders that would die before any new Charger could serve them, delivery estimates probed the Haulers nearest the stock even when all of them were busy with long trips, and a pending construction access check on the best site blocked a runner-up whose access was already accepted. An empty Charger also refilled at ordinary priority: it cannot admit the Defenders whose need would make its refill urgent.

Planning keeps the full forecast while it fits a quarter of the review's 49,152 work units for each swarm. Past that share, a straight-line estimate decides from current stock and the Defenders' departure at the rotation threshold. Site scoring considers at most twice a Charger's admission capacity of uncovered candidates, keeping those with the most Charge left. Delivery estimates probe the Haulers that can reach the pickup soonest. The best site whose access is already accepted wins while better sites wait for their checks. A Charger holding less than half its capacity, counting incoming loads, refills at the urgency of a production restart.

This revises the work allowance and site ranking in [ADR 0044](0044-advance-a-bounded-frontline.md) and the haul ranking tiers in [ADR 0033](0033-economy-driven-gathering.md).

## Consequences

The straight-line estimate ignores detours and refills in transit, so large armies can get a Charger slightly early; small armies, whose forecasts finish, plan exactly as before.
