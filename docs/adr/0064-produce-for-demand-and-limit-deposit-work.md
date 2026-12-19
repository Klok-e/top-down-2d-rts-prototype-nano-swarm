---
status: superseded in part by ADR-0073
---

# Produce for demand and limit deposit work

Make Resource Deposits worth expanding toward and make Defender production compete with that expansion.

- Each Resource Deposit offers `deposit_work_positions` Work Positions (initially two), regardless of circumference. Both allocation and arrival respect the limit. Source Stockpiles still leave the work ring clear, and a deposit that turned a Worker away for lack of standing room still adds no income headroom.
- Workers and Haulers retain their shared cost and time (5 minerals and 120 ticks in the shipped balance). Defenders use `defender_cost` and `defender_ticks`, initially 10 minerals and 180 ticks. A Production Facility's Build Cost starts at 60 minerals.
- A Production Facility starts only to meet Population Demand. It completes funded work and idles once demand is covered. Spending Capacity counts the production rate only of facilities with a funded cycle or a shortage to serve. Expansion still requires uninterrupted funded production at every operational facility, free Work Positions, and evidence that gathering and delivery can supply another facility at the current production mix.

This replaces Spare Production and its Spending Capacity rule in ADR 0059, and the statement in ADR 0061 that Spare Production is unchanged. ADR 0061's Worker and Hauler priority stands; Defender Population Demand changes separately. This replaces the circumference-based Work Position count in ADR 0062 and ADR 0033; the held-ground requirement for gathering changes separately.
