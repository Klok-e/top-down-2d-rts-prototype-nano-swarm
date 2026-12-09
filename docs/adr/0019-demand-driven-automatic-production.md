---
status: superseded in part by ADR-0059 and ADR-0061
---

# Demand-driven automatic production

[ADR 0059](0059-spend-spare-production-on-defenders-and-expansion.md) replaces the rule that facilities idle once demand is covered: they spend Spare Production on Defenders. [ADR 0061](0061-build-workers-and-haulers-before-defenders.md) serves Worker and Hauler shortages before any Defender shortage.

Production Priority is removed as both a player control and an authored opponent policy, superseding ADR-0013's weighted shortage ordering because that indirect control duplicates Population Demand without creating distinct work. Every explicitly owned Production Facility serves its swarm's greatest relative typed shortage, breaking equal ratios by the larger missing count and then stable type order; funded cycles retain their type, and facilities idle once demand is covered. Population Demand becomes required, hidden weights and compatibility fallbacks are removed, and the agent protocol advances to version 2 rather than preserving the deleted interface.
