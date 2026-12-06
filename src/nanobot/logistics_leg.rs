use crate::resources::{ResourceKind, StockpileRole};

use super::{Cargo, SwarmId};

#[derive(Clone, Copy)]
pub(super) enum DestinationRole {
    Stockpile(StockpileRole),
    ProductionFacility,
    PowerStation,
    /// A Planned Structure awaiting its Build Cost.
    PlannedStructure,
}

#[derive(Clone, Copy)]
pub(super) struct Destination {
    pub owner: Option<SwarmId>,
    pub kind: ResourceKind,
    pub role: DestinationRole,
    pub free_space: u32,
    /// False for a Sink that no longer repays its Maintenance: it takes no
    /// new material, though returning cargo may still land there.
    pub accepts_fill: bool,
}

impl Destination {
    /// Minerals a pickup could move here. Sinks are filled only from Sources;
    /// terminals draw from Sources and Sinks alike.
    pub fn projected_amount(
        self,
        source_owner: Option<SwarmId>,
        source_kind: ResourceKind,
        source_role: StockpileRole,
        source_amount: u32,
    ) -> u32 {
        let valid_tier = match self.role {
            DestinationRole::Stockpile(StockpileRole::Source) => false,
            DestinationRole::Stockpile(StockpileRole::Sink) => {
                source_role == StockpileRole::Source && self.accepts_fill
            }
            DestinationRole::ProductionFacility
            | DestinationRole::PowerStation
            | DestinationRole::PlannedStructure => true,
        };
        if valid_tier && source_owner.is_some_and(|owner| self.accepts(owner, source_kind)) {
            source_amount.min(self.free_space)
        } else {
            0
        }
    }

    /// Whether a Hauler carrying `cargo` may unload some of it here: Haulers
    /// drop what fits and carry the rest on.
    pub fn can_receive_load(
        self,
        owner: SwarmId,
        cargo: Cargo,
        returning: bool,
        incoming: u32,
    ) -> bool {
        let valid_tier = match self.role {
            DestinationRole::Stockpile(role) => {
                returning || (role == StockpileRole::Sink && self.accepts_fill)
            }
            DestinationRole::ProductionFacility
            | DestinationRole::PowerStation
            | DestinationRole::PlannedStructure => true,
        };
        valid_tier
            && cargo.amount > 0
            && self.accepts(owner, cargo.kind)
            && unclaimed_space(self.free_space, incoming) > 0
    }

    fn accepts(self, owner: SwarmId, kind: ResourceKind) -> bool {
        self.owner == Some(owner) && self.kind == kind
    }
}

pub(super) struct PickupBuffer {
    pub role: DestinationRole,
    pub buffered: u32,
    pub capacity: u32,
    /// False for a Production Facility that idles or produces only from
    /// Mineral Surplus: its refills never rank urgent.
    pub serves_demand: bool,
}

pub(super) struct PickupQuote {
    /// What the Hauler loads: a full load whenever the pickup holds one.
    pub load: u32,
    /// What this destination receives from that load; the rest goes on to the
    /// next destination with room.
    pub drop: u32,
    pub unclaimed_space: u32,
    pub base_urgency: u8,
}

impl PickupBuffer {
    pub fn quote(
        &self,
        source_amount: u32,
        source_claims: u32,
        incoming: u32,
        hauler_capacity: u32,
        production_cost: u32,
    ) -> PickupQuote {
        let unclaimed_space =
            unclaimed_space(self.capacity.saturating_sub(self.buffered), incoming);
        let load = hauler_capacity.min(source_amount.saturating_sub(source_claims));
        let drop = load.min(unclaimed_space);
        let base_urgency = match self.role {
            // Startable only when this load is what lets the next cycle
            // start. Loads queued behind an already funded cycle cannot raise
            // output sooner, so they rank as ordinary refill and a starving
            // facility elsewhere outranks them.
            DestinationRole::ProductionFacility
                if self.serves_demand
                    && self.buffered.saturating_add(incoming) < production_cost
                    && self.buffered.saturating_add(incoming).saturating_add(drop)
                        >= production_cost =>
            {
                3
            }
            // A Power Station below half its buffer refills like a facility restart.
            DestinationRole::PowerStation
                if self.buffered.saturating_add(incoming) < self.capacity / 2 =>
            {
                3
            }
            DestinationRole::PowerStation => 4,
            // The load that completes a Build Cost lets construction start.
            DestinationRole::PlannedStructure if drop == unclaimed_space => 3,
            DestinationRole::PlannedStructure => 4,
            DestinationRole::Stockpile(_) => 5,
            DestinationRole::ProductionFacility => 4,
        };
        PickupQuote {
            load,
            drop,
            unclaimed_space,
            base_urgency,
        }
    }
}

/// How much farther than a terminal's nearest stocked Source or Sink
/// Stockpile another pickup may be: two cells, so near-equal pickups share the
/// load.
pub(super) const NEAREST_TERMINAL_SOURCE_SLACK: f32 = 2.0 * crate::navigation::CELL_WIDTH;

/// Terminals skip a refilling Sink sliver rather than spend a round trip on it.
pub(super) fn refilling_sliver(unclaimed: u32, inbound: u32, hauler_capacity: u32) -> bool {
    inbound > 0 && unclaimed < hauler_capacity
}

fn unclaimed_space(free_space: u32, incoming: u32) -> u32 {
    free_space.saturating_sub(incoming)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facility(buffered: u32) -> PickupBuffer {
        PickupBuffer {
            role: DestinationRole::ProductionFacility,
            buffered,
            capacity: 25,
            serves_demand: true,
        }
    }

    fn urgency(buffer: &PickupBuffer, incoming: u32) -> u8 {
        buffer.quote(100, 0, incoming, 10, 5).base_urgency
    }

    #[test]
    fn only_the_load_that_funds_the_next_cycle_is_startable() {
        assert_eq!(
            urgency(&facility(0), 0),
            3,
            "an empty hopper starts a cycle"
        );
        assert_eq!(urgency(&facility(3), 0), 3, "topping up to one cycle");
        assert_eq!(
            urgency(&facility(5), 0),
            4,
            "a funded hopper only queues the load"
        );
        assert_eq!(
            urgency(&facility(0), 10),
            4,
            "a load already on its way funds the cycle"
        );
        let surplus_only = PickupBuffer {
            serves_demand: false,
            ..facility(0)
        };
        assert_eq!(
            urgency(&surplus_only, 0),
            4,
            "a cycle for Mineral Surplus is never urgent"
        );
    }

    #[test]
    fn the_load_that_completes_a_build_cost_starts_construction() {
        let site = |buffered| PickupBuffer {
            role: DestinationRole::PlannedStructure,
            buffered,
            capacity: 25,
            serves_demand: true,
        };
        assert_eq!(
            urgency(&site(0), 0),
            4,
            "a partial load leaves work waiting"
        );
        assert_eq!(urgency(&site(15), 0), 3, "the last load pays for the work");
        assert_eq!(
            urgency(&site(0), 15),
            3,
            "loads already on their way count toward the cost"
        );
    }

    #[test]
    fn a_hauler_loads_in_full_whatever_the_destination_still_needs() {
        let site = PickupBuffer {
            role: DestinationRole::PlannedStructure,
            buffered: 0,
            capacity: 1,
            serves_demand: true,
        };
        let quote = site.quote(100, 0, 0, 10, 5);
        assert_eq!((quote.load, quote.drop), (10, 1));
        assert_eq!(quote.base_urgency, 3, "the drop pays the whole Build Cost");

        let nearly_empty = site.quote(13, 10, 0, 10, 5);
        assert_eq!(
            (nearly_empty.load, nearly_empty.drop),
            (3, 1),
            "a pickup short of a full load gives what it has left"
        );
    }

    #[test]
    fn a_dry_power_station_refills_like_a_facility_restart() {
        let station = |buffered| PickupBuffer {
            role: DestinationRole::PowerStation,
            buffered,
            capacity: 10,
            serves_demand: true,
        };
        assert_eq!(
            urgency(&station(0), 0),
            3,
            "an empty Power Station powers nothing"
        );
        assert_eq!(urgency(&station(4), 0), 3, "below half it is still dry");
        assert_eq!(urgency(&station(0), 10), 4, "a load on its way refills it");
        assert_eq!(
            urgency(&station(6), 0),
            4,
            "a stocked Power Station tops up as usual"
        );
    }
}
