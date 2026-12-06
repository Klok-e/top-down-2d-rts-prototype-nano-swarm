---
status: accepted
---

# Turn Mineral Surplus into Defenders and expansion

Production Facilities idled once every Nanobot Type's Population Demand was covered, while minerals banked in Stockpiles. In AI Battles, swarms banked 300 to 550 minerals, about ten times their Reserve Target. Their income of 3.3 to 3.8 minerals per second also outran their one facility's spending of about 3 per second, but none built a second: [ADR 0041](0041-require-funded-production-and-spare-delivery-for-expansion.md)'s expansion check needs recent gathering to supply every facility plus a whole new one, and banked stock never counts.

The Mineral Surplus is the reserve stock beyond the Reserve Target and what Terminal Consumers still await: unpaid Build Costs and the room at Production Facilities, delivery windows included, and Power Stations.

- **Surplus Defenders.** Once every type's demand is covered, a powered facility starts a Defender whenever the surplus covers one: `cost_per_bot` plus `power_per_bot` rounded up, 6 minerals with the shipped balance. There is no cap, so the surplus never drains stock below the Reserve Target plus what Terminal Consumers await. A cycle under way finishes when real demand returns, and the next cycle serves that demand. Between surplus cycles the facility keeps its delivery window and counts it toward its next Defender: the surplus already sets that window aside, and closing it after every cycle would turn away the Haulers bringing the next load.
- **Real demand stays real.** Surplus production stays out of Spending Capacity, so the Gather Quota, the Haul Quota and the Reserve Target stay sized by real demand. Only a facility that produces or waits for Population Demand counts its room among the Work Backlog's owed minerals, so neither surplus production nor an idle hopper asks for Haulers. Charging surplus Defenders is ordinary Charge spending.
- **Deliveries.** A surplus refill has the base rank of an ordinary refill, never of one that starts a cycle. Like every terminal's refill, it gains urgency while it waits.
- **Display and statistics.** The HUD shows "Production: 1 surplus Defender". A facility waiting for surplus minerals raises no delivery warning, does not count as mineral starvation in AI Battle statistics, and asks for no Power Station when it is unpowered.
- **Policy observation.** `ProductionIdle` counts a facility in surplus production as idle. The released brush policy learned that signal when covered demand left a full hopper idle, and it was not retrained for these rules.
- **Production Pressure.** A surplus that lasts `production.surplus_pressure_seconds`, 60 s by default, while every operational facility keeps producing is pressure, with or without unmet demand. An idle facility, a missed start or a power cut breaks a facility's funded streak and starts that time over. Under this pressure, ADR 0041's replenishment check becomes "the surplus did not shrink": the last quarter of that time averages at least the first. Stock in every owned Stockpile then stands in for recent Worker drop-offs as the supply a new facility draws from. The idle Hauler time, funded streak, one unfinished plan and site checks still apply.

A swarm with a bank now turns it into Defenders down to what its economy needs, and builds another facility when its income keeps that bank from shrinking and its Haulers and a site can supply it. Surplus production can still keep Haulers busy, but it never makes the swarm build more of them.

This supersedes [ADR 0019](0019-demand-driven-automatic-production.md)'s rule that facilities idle once demand is covered, and amends ADR 0041's expansion evidence. Room at idle facilities no longer counts among [ADR 0058](0058-size-the-work-backlog-by-time.md)'s owed minerals.
