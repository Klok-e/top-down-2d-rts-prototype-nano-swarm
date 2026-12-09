---
status: accepted
---

# Rank Worker jobs by distance before job type

A Worker choosing work ranked the open jobs it could see by job type first, Planned Build before Maintenance before Gather, and counted distance only between Allocation Regions. A region spans 8 intent cells, 4,096 units, so a Worker walked to a higher-ranked job anywhere in its region. In a Sandbox swarm with Gather sites 8 cells apart, Workers crossed between them for whichever job ranked first, about 14 s each way, while gathering at the site they stood at waited.

A Worker now takes the open job nearest its own intent cell by Manhattan distance in intent cells; job type orders only jobs equally far away, and claims and scan order break the remaining ties. Regional pull budgets still decide which job types a region's Workers may take, and Haulers keep their own terminal logistics ranking.

A Worker at a gathering site keeps gathering there while the Gather Quota has room, and construction farther away waits for Workers nearer to it or beyond the quota. In a ten-minute Sandbox game with that layout, Workers crossed between the sites 108 times under the old ranking and spent 27% of their time between them; under the new one they never crossed. Together with [ADR 0059](0059-spend-spare-production-on-defenders-and-expansion.md)'s rules, each gathering Worker brought in 1.47 minerals per second against 0.77. This amends the bounded local choice of [ADR 0009](0009-regional-intent-allocation.md).
