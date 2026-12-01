---
status: superseded by ADR-0047
---

# Gate expansion on Mine Saturation

The [Supply Edge decision](0047-stage-at-the-supply-edge-and-strike-within-charge.md) replaces these expansion gates.

Normal expansion requires Mine Saturation at each Owned Resource Deposit the Strategic Controller plans to keep and a spare crew for the new site. A spare crew has the Worker and Hauler capacity to build the site's support, extract minerals, and deliver its output while meeting existing commitments. This puts Workers to use at existing sites and gives each new site time to start delivering minerals before the controller commits to another.

Normal expansion also requires a sustained mineral supply gap that extra extraction can help close. When the existing supply path is stalled, the controller prioritizes restoring delivery.

After 20 simulated seconds without advancing the Frontline or seeing health loss on a target covered by it, the controller can claim one neutral Resource Deposit when reserves exceed their target, no sustained reserve shortage is recorded, and retained mines have usable Source paths. The new mine still needs a spare crew and a viable route. The claim needs a complete plan that preserves existing mining and Frontline commitments. An active mine defense defers this claim. Another claim under this rule requires fresh Frontline progress followed by another stall.

The controller tries nearer deposits first and estimates what spare Haulers could deliver from the new mine using round-trip travel, loading, and unloading times. The navigation queue validates prospective Source access from the mine's reachable approach. The controller can revisit the claim after one simulated second.

Replacing a lost or exhausted mine serves economic recovery. A reachable deposit also qualifies for replacement when sustained evidence shows that its delivery path cannot be restored and a viable replacement is ready.

Mine Saturation requires sustained use of the site's gathering capacity and completed Worker deliveries into its Source Stockpiles. The controller evaluates both over a window so assigned Workers and minerals still in transit cannot satisfy the delivery requirement.

This revises the normal expansion rule in the [persistent deposit economy decision](0029-persistent-deposit-economy.md).
