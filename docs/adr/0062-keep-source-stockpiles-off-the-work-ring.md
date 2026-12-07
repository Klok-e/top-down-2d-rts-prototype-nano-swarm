---
status: accepted
---

# Keep Source Stockpiles off the work ring

Source Stockpiles were placed 132 to 166 units from the center of a 64-unit Resource Deposit. A Worker on one of its Work Positions stands 98 to 102 units from the center and needs 34 units of clearance, so each Source closed about 60 to 70 degrees of the work ring. With the three or four Sources a deposit's cell held, at most six or seven of its nine Workers fit even when perfectly packed. The Gather Quota, its income headroom, the allocation's check for a full ring and Spare Gathering all still counted nine.

In a fifteen-minute AI Battle (Standard, seed 42), Workers sent to a full ring were turned away 1,161 times, up to 235 a minute: each dropped its job for a second and was sent back. When a Worker was turned away, the ring held 3.4 standing gatherers and 1.2 walking ones on average, and Haulers loading at the Sources and Workers already turned away stood behind it, blocking more of it. [ADR 0059](0059-spend-spare-production-on-defenders-and-expansion.md)'s supply check counted the missing positions at the measured gather rate, 3.5 to 9.1 minerals per second whenever a swarm planned a facility, and four of seven swarms ran three or four facilities on 5.6 to 7.1 minerals per second of Income. The maintainer's Sandbox layout turned Workers away 38 times in ten minutes; the four Sources at its second deposit left room for about four Workers.

- **Sources leave every Work Position open.** Source Stockpile placement reserves every deposit together with the bodies on its Work Positions, and its candidates start beyond that ring by the footprint, the padding and twice the jitter: 220 units from a 64-unit deposit's center. Five to seven Sources still fit inside a deposit's own cell. Trips between the ring and a Source grow by up to about 70 units each way, a quarter of a second at Nanobot speed.
- **A deposit that turns a Worker away adds no supply.** When a Worker finds no open Work Position at its deposit, that deposit adds nothing to the swarm's income headroom for the gather rate's 20 s window, whatever filled the ring: Sources, Haulers loading beside it, Workers standing behind it or loose packing. The Gather Quota and the allocation still count every Work Position.

With these rules, the Standard seed 42 battle turned Workers away 167 times, most of them in its last three minutes before an elimination at 655 s, and the Sandbox layout 3 times. In the four AI Battles of [ADR 0061](0061-build-workers-and-haulers-before-defenders.md), a swarm's gathering fell short of its Gather Quota by 0.04 to 0.54 Workers on average, against 0.45 to 1.6 when Sources could stand on the work ring, and no swarm planned a fourth facility, where one had. Between 60 and 180 s after a facility plan, Income fell short of the new spending by at most 1.1 minerals per second, against up to 5.0, apart from swarms that were being eliminated.

Considered options:

- **Counting only the Work Positions clear of obstacles** in the Gather Quota, its income headroom, the full-ring check and Spare Gathering. The count would follow Rock Formations and other structures too, but the positions the Sources took would stay lost, and bodies standing beside the ring would still go unseen.

This amends ADR 0059's supply check.
