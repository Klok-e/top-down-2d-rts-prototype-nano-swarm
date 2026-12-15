---
status: superseded by ADR-0065
---

# Measure charge demand

[ADR 0055](0055-power-network-and-radius-charging.md) measures Charge costs at Power Stations and uses Charger power state for the full-upkeep fallback. The trailing window and Haul Quota rule still apply.

Spending Capacity charged every Defender full Charge upkeep, but many Defenders die before they need another Charge. The Reserve Target, Gather Quota, Haul Quota and facility expansion all planned for minerals Chargers never used.

The Defender term is now the minerals the swarm's Charger pulses consumed over a trailing Charge cycle, about 90 seconds. A Defender pulses about once per cycle, so a 20-second window like the Haul Quota's would swing with each rotation. Pulses need stocked Chargers, so measuring alone would let a shortage lower the demand that should end it. Full upkeep therefore applies until a cycle has passed since the first pulse, and for a cycle after a Charger that had held minerals was last empty or the swarm last had no operational Charger in its Defend paint. The no-Charger condition lasts a whole cycle because a swarm that rebuilds its only Charger would otherwise measure the cycle in which nothing could pulse, and plan no minerals to stock it. A new Charger awaiting its first delivery does not count as empty. Facility expansion uses the same charge demand.

The Haul Quota's target flow is limited by Spending Capacity averaged over its window, the same span as the delivery it is compared with.

This revises the full-upkeep assumption in [ADR 0050](0050-keep-hauler-demand-in-step-with-delivery.md) and the Defender term and charge supply rule of Spending Capacity in [ADR 0033](0033-economy-driven-gathering.md).

## Considered Options

The production term could also follow measured consumption, which would bring target flow closer to consumption. Facilities typically spent 20–40% of their time short of minerals while stock was banked, so a measured term would treat a delivery shortage as low demand and could ask for too few Haulers to end it.

## Consequences

Over twelve thirty-minute AI Battles per build, target flow exceeded consumption by 36% for surviving swarms from 400 seconds on, against 43% before. Most of the remainder is production that lacked minerals. Surviving swarms averaged 6.6 Haulers from ten to twenty-five minutes against 6.4, and 12 battles ended in Swarm Elimination against 10.

A swarm whose only remaining Charger still awaits its first delivery keeps its measured demand, which can be low if another Charger served it until recently.
