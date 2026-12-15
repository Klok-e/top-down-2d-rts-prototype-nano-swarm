---
status: superseded in part by ADR-0072
---

# Power Chargers and Production Facilities through a power network, and charge Defenders within a radius

In a Standard playtest against the learned brush policy, the Opponent Swarm sent unbroken streams of Defenders at the player's base without any supply line and was very hard to beat. A full Charge gave a Defender 85 seconds at full strength wherever it went, so supply barely mattered until it ran empty, and running empty killed it: losing supply was a cliff rather than a disadvantage. Charging also meant walking: low Defenders left the front, queued for a few slots per Charger, and at most half the army rotated at once.

## Decision

### Charge is a buff

An uncharged Defender fights at base strength, and empty Charge never damages it. While a Defender has any Charge left it has the Charge buff, `charged_attack_bonus` and `charged_defense_bonus` (both +50%) over base attack and defense; the buff ends when Charge reaches zero and does not shrink as Charge drains. A full Charge still drains in 90 seconds. The weakened threshold, its strength floor, empty-Charge damage, and the disengagement that sent low Defenders to recharge are removed.

### Chargers charge everything within their radius

Every `pulse_interval_ticks`, an operational Charger restores full Charge to friendly Defenders within `charging_radius` of its center, most depleted first, stopping when the network cannot pay for the next one. A Defender within several radii is charged once. Defenders never travel to Chargers: Defend paint and Threats decide where they go. Admission, slots, rotation, and the service forecast are removed.

Defenders within the radius of an operational friendly Charger also have the Charger defense bonus, `charger_defense_bonus` (+50%) over base defense. Bonuses add up: a charged Defender beside a Charger defends at twice base defense.

Chargers stand on Build paint instead of Defend paint, and their radius is drawn around them.

### Power network

A **Power Station** is a terminal consumer that Haulers stock with minerals. A **Power Line** is a one-cell structure that connects network members. Power Stations, Power Lines, Chargers, and Production Facilities belong to their swarm's power network, and two members connect when their Building Footprints share an edge. A Charger or Production Facility is powered while it connects to an operational Power Station holding at least one whole mineral.

- Chargers and Production Facilities operate only while powered. Stockpiles need no power.
- Charge costs `minerals_per_full_charge` (2) for a full Charge, in proportion to the Charge restored. A Production Facility spends `power_per_bot` (1) for each Nanobot it produces, on top of its own hauled input. A network pays from its station holding the most minerals, and fractions of a mineral carry over on the station.
- Chargers hold no minerals. Haulers deliver to Power Stations instead, which refill at the urgency of a production restart below half their `power_station_capacity`.
- Power Lines take `power_line_work_ticks` of construction work and, under [ADR 0056](0056-deliver-build-costs-before-construction.md), a Build Cost like every other structure. They never block movement or age, but can take combat damage and receive Maintenance. Their health is set by `power_line_health`. Destroying a line unpowers every member that loses its connection. Power Lines do not count toward Swarm Elimination; Power Stations do.
- Like other structures, a network member operates only while its swarm's Build paint covers its Building Footprint.
- Each swarm starts with a stocked Power Station beside its home Production Facility.

### Where power structures appear

Structures still come from demand:

- **Charger:** planned on Build paint where its radius would cover at least `charger_min_uncovered_defenders` of the swarm's Defenders that no friendly radius covers. Built Chargers count even while unpowered, and planned Chargers count as well. A swarm has one Charger plan at a time. The site covering the most uncovered Defenders wins among sites with accepted construction access; a pending higher-ranked site does not block it.
- **Power Line:** planned along the cheapest path of free Build-painted cells between a network without a station and one with a station, using every member of both networks as potential connection points. Built and planned members count. Existing lines cost nothing to reuse, and Build paint must cover each new line's entire footprint.
- **Power Station:** planned on Build paint beside a Charger or Production Facility that no such path can connect. A connected network gets another station only if it could not pay for a consumer after one of its stations had been full, with both events in the last Charge cycle. A station that has never filled points to a delivery limit rather than a capacity limit. A swarm has one unfinished station plan at a time.

## Considered Options

- **Keep death at empty Charge and add the radius.** Rejected: losing supply stays a cliff, and the maintainer wanted supply to be an advantage rather than a requirement for survival.
- **Scale the buff with remaining Charge.** Rejected for readability: the buff is either on or off.
- **Keep travelling to Chargers alongside the radius.** Rejected: two charging systems, and the travel and admission code was the bulk of the Charger complexity.
- **Supply Chargers by Haulers and power only Production Facilities.** Rejected: the maintainer wanted supply lines to be visible structures that can be cut.
- **Wireless power within a range of each station.** Rejected: lines make supply routes visible and give attackers something to cut.
- **New Power paint for lines.** Rejected: it adds a brush and a policy action; Build paint already decides where the swarm may build.

## Consequences

Policies trained on the earlier balance may place Build paint too far from Defenders for a Charger plan. The runtime warns when a learned policy's training balance differs from the current balance.

This supersedes the Charge and support, and disengagement, rules of [ADR 0025](0025-defender-engagement.md), [ADR 0048](0048-plan-chargers-for-large-armies.md), and Charger placement on Defend paint in [ADR 0035](0035-structure-footprints-require-owned-intent.md). It revises [ADR 0049](0049-ninety-second-charge.md), whose ninety-second Charge remains but no longer ends in death, the charge demand of [ADR 0052](0052-measure-charge-demand.md), which now measures Power Station spending on Charge, and the refill tier of [ADR 0048](0048-plan-chargers-for-large-armies.md), which moves from Chargers to Power Stations. Swarm Elimination in [ADR 0045](0045-structure-only-swarm-elimination.md) now counts Power Stations.
