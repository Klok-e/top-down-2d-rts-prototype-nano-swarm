---
status: superseded by ADR-0047
---

# Defend important areas when production has a surplus

The [Supply Edge decision](0047-stage-at-the-supply-edge-and-strike-within-charge.md) replaces this growth with Corridor territory that follows the bank.

When a swarm meets the Strategic Controller’s mineral-readiness threshold and an operational Production Facility has had a full hopper and remained idle for half a second, add one new Swarm Tile of Defend paint. Each pair of new tiles raises the territorial floor for Defender Population Demand by one. Defend directs that force toward useful ground. Build remains reserved for construction and structure support.

Treat home and owned Production Facilities as one area, and each retained Owned Resource Deposit as a separate area. Assign each candidate and each required Defend cell to its nearest area within nine tiles. Break equal-distance ties by home, then deposits by ID. Try areas with the fewest remembered growth allocations first, breaking ties by required Defend coverage and then the same stable area order. Each growth tile keeps its original allocation until forgotten or retired. Within an area, try reachable cells that share an edge with plan territory, nearest to the anchor first, then by row and column. If an area has no eligible cell, try the next area.

Growth cannot paint or reattach at a protected home. The Frontline does not block growth or reattachment within four tiles of any economic anchor, measured by Chebyshev distance. Outside those surroundings, a cell within nine tiles of the Frontline edge with a positive projection along the direction of advance is eligible only if it is strictly closer to its nearest current economic anchor than to the edge. The nine-tile limit and the closer-anchor comparison use straight-line distance. Reattachment checks current anchors and preserves the original allocation for balancing.

Stay within paint capacity, the expansion paint limit, and the reserved work allowance. Required strategic paint takes precedence; growth-only tiles do not count against its Defender allowance. A retained, validated plan can still grow when mine defense is clear. Do not add territory during mine defense or when checking for it is inconclusive.

Search for new growth at most once per planning work window. Divide the available work among areas with candidates and visit them in priority order. Use up to half an area's share to check its nearest candidates in order. If none is conclusively reachable, use the remaining share for one larger bounded check of a candidate whose first check was inconclusive. Resume after the last retried cell for that area, or wrap to the start of its checked list. The first conclusive success wins; otherwise move on to the next area and pass along any unused work.

After 20 seconds below the mineral-readiness threshold or without an operational Production Facility, retire the newest growth tile. Retire one more every 20 seconds until support recovers or no growth paint remains.

Capacity pressure, required paint, and an unfinished reachability check can defer a previously chosen growth tile without forgetting it. If required paint covers that cell, it counts as required territory for that plan; it remains eligible for growth paint on a later review. Retirement does not erase required paint.
