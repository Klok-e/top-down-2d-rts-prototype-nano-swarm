---
status: accepted
---

# Deliver each structure's Build Cost before building it

Construction cost only Worker time, so a swarm could build Power Lines, Chargers and Power Stations anywhere for free. Every Planned Structure now has a Build Cost in minerals, tuned per kind. Haulers deliver it to the site, and Workers start building only once all of it has arrived, so minerals still move only in carrying Nanobots.

## Decision

- Haulers treat a Planned Structure awaiting its Build Cost as a Terminal Consumer. The load that completes the cost is as urgent as a production restart, and earlier loads rank as an ordinary refill.
- Workers gathering beside a planned Source Stockpile unload into it until its cost is paid. Haulers pick up only from Stockpiles, so a swarm without a stocked Stockpile, as every swarm starts, could otherwise never build one.
- A completed structure uses up its delivered minerals, which count as terminal consumption for the Haul Quota. Minerals delivered to a plan that is cancelled or destroyed are lost.
- Scenario starting structures are free. Costs default to zero, so balance files without them keep free construction. The shipped balance charges 20 for a Production Facility, 10 for a Charger or Power Station, 5 for a Source or Sink Stockpile, and 1 for a Power Line.
- A live cost edit reprices only unpaid plans that no mineral has reached or been promised to. A load on its way keeps the room it claimed, so a lowered cost cannot leave a Worker holding minerals that no drop-off takes, and construction already under way never waits for more.

## Considered Options

- **Take the cost from the nearest stocked Stockpile when construction starts.** Rejected: minerals would teleport, against Resource Logistics.
- **Refund a cancelled plan's minerals to the nearest Stockpile.** Rejected for the same reason. Erasing paint under a paid site now has a price.
- **Add unpaid Build Costs to the Reserve Target.** Rejected: the Haul Quota delivers stock above the Reserve Target, so it would shrink while sites wait for deliveries. Deliveries to sites already lower the stock, which raises the Gather Quota.

## Consequences

Cancellation still refunds nothing under [ADR 0017](0017-construction-preserves-friendly-access.md), now because delivered minerals are lost. A plan waiting for its cost keeps its footprint reserved but offers Workers no work and adds nothing to their Population Demand.
