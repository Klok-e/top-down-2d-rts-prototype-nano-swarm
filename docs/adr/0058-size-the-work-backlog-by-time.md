---
status: superseded in part by ADR-0073
---

# Size the Work Backlog by the time it takes to clear

Population Demand counted one Worker per paid Planned Structure or Maintenance need and at least one Hauler per Terminal Consumer with room, however little work each needed. A Power Line route is planned all at once, so twelve lines asked for twelve Haulers while unpaid, at one mineral each, and twelve Workers once paid, at two seconds of building each. In AI Battles, routes raised Worker demand by up to 10 and Hauler demand by up to 12, Maintenance needs added 3 or 4 Workers at a time, and the Gather Quota's reserve gap, closed over `reserve_seconds`, asked for 7 to 9 Workers in the first minute. Nanobots are never recycled, so the Workers and Haulers built for such bursts mostly idled afterwards.

The Work Backlog is the one-off work a swarm has queued: Planned Structures to build, structures to maintain, minerals owed to Terminal Consumers, and stock short of the Reserve Target. Population Demand now asks for the Nanobots that clear it within `production.backlog_horizon_seconds`, 30 s by default:

- **Workers**: the Gather Quota, plus enough Workers to finish the remaining construction and Maintenance work. Each job also counts `production.backlog_travel_seconds`, 2 s by default, of walking, because a Maintenance visit is half a second of work and the walk between visits takes far longer.
- **Haulers**: the larger of the Haul Quota and enough Haulers to deliver the owed minerals: unpaid Build Costs plus the room at Production Facilities and Power Stations, capped by the stock that could fill them. Each Hauler is credited with the Haul Quota's measured delivery per busy Hauler, but with at least one full load per horizon, which is also all it gets before a rate is measured. A low measured rate would otherwise ask for a Hauler for every few owed minerals.
- **Reserve gap**: the Gather Quota closes the gap to its Reserve Target over the backlog horizon. `reserve_seconds` still sizes the target.

With the shipped balance, a paid 12-line route asks for 2 Workers instead of 12, and 3 or 4 Maintenance needs ask for 1. Work that is far apart is built and maintained one job after another rather than all at once, and Nanobots built for a backlog still stay once it clears.

This revises how the Planned Build, Maintenance and Haul work of [ADR 0009](0009-regional-intent-allocation.md) enters Population Demand, replaces [ADR 0050](0050-keep-hauler-demand-in-step-with-delivery.md)'s count of each Terminal Consumer's room in whole Hauler loads, and closes the reserve gap of [ADR 0033](0033-economy-driven-gathering.md) over the backlog horizon instead of `reserve_seconds`.
