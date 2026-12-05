---
status: accepted
---

# Keep access checks while Workers move

A construction access check asked both whether a Worker can reach the site and whether every friendly passage stays open, and was tied to the Workers' positions when it started. Whenever a Worker moved out of a clear line from its old position, the whole check was discarded. In six thirty-minute AI Battles, 6,573 of 9,627 new checks were discarded before they finished because a Worker moved or the number of Workers changed. Charger planning also deferred every later site behind one waiting for access, so the settled runner-up of [ADR 0048](0048-plan-chargers-for-large-armies.md) could never win.

The check is now two searches. The passage search depends only on the layout and the site, so Workers do not affect it. The reach search runs to completion from the Worker positions it started with; a Worker's reach holds for current Workers in clear line with it, a failure holds only when every current Worker is in clear line with one that failed, and otherwise the search starts again. A site is accepted only when both agree, so the protections of [ADR 0017](0017-construction-preserves-friendly-access.md) are unchanged.

While the best Charger site waits for access, a lower-ranked site whose access is already accepted is built. No check starts for the lower sites.

## Considered Options

Having each swarm pursue one Charger site until its access was decided produced more answers, but most came when the site did not rank and went unused. About 97% of the planning reviews that reached site ranking ranked no site, mostly because the planner ran out of work, so faster answers alone do not place Chargers promptly. Pursuit was left out because its benefit could not be measured reliably.
