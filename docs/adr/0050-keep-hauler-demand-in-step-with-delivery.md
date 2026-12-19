---
status: superseded in part by ADR-0058, ADR-0061 and ADR-0073
---

# Keep Hauler demand in step with delivery

[ADR 0058](0058-size-the-work-backlog-by-time.md) replaces the count of each terminal's free room in whole Hauler loads: Haulers beyond the Haul Quota now deliver the minerals owed within the backlog horizon. [ADR 0061](0061-build-workers-and-haulers-before-defenders.md) judges a failed trial once more from a window in which Production Facilities lost a production cycle waiting for minerals in their hoppers while stock was above the Reserve Target, once each time they start waiting.

Haulers outnumbered Workers three to five times by mid-game, 32 to 51 per swarm at fifteen minutes, and banked minerals turned into Haulers instead of Defenders. Two parts of Hauler Population Demand grew without raising delivery.

Pickup demand counted the trips each stockpile could make to every terminal, so one Production Facility's free hopper room justified a Hauler for each nearby stockpile, and Sink buffering legs between stockpiles added more. Pickup demand now counts each terminal's free room once, in whole Hauler loads, however many stockpiles could fill it. Stockpile-to-stockpile legs justify no Haulers beyond the Haul Quota. Haulers fell to 8 to 13 per swarm at fifteen minutes.

The Haul Quota then still let Haulers creep up for the rest of a battle, from about 6 per swarm at five minutes to 18 at twenty-five, while delivery stayed flat. Its target flow assumes every Defender pays full Charge upkeep, but many die before they need another Charge, so terminals consume less than the target and the quota keeps asking for more. Its growth guard held the current Hauler count after a failed step, including the Haulers that had just failed, and grew from that count on each retry; one lucky 20 s window could also pass a verdict. The guard now holds demand at the most Haulers whose addition raised delivery, and Haulers beyond that count are not replaced when lost. Once added Haulers fail, each later window judges them on a running average of their deliveries in which a new window weighs a third, so a single lucky window no longer overturns the verdict; the delivery they are compared against is averaged the same way. Growth retries `haul_growth_retry_ticks` after the last window in which added Haulers failed. A new step can still pass on its first window, but each pass raises the delivery later steps must beat. Over twenty-four thirty-minute AI Battles, surviving swarms averaged 5 to 7 Haulers and 6 to 8 Workers from ten to twenty-five minutes, and 22 battles ended in Swarm Elimination. On the twelve battles also measured before the change, 11 ended against 10.

This revises how pickup trips enter Hauler Population Demand and the growth guard of the Haul Quota in [ADR 0033](0033-economy-driven-gathering.md).
