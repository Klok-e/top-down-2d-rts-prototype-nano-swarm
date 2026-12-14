//! Swarm-owned resource economy data.
//!
//! The simulation owns resources as plain Rust data with no
//! dependency on Bevy rendering or shader storage buffers. Future
//! systems (production facilities, Power Stations, maintenance) read the
//! same [`ResourceLedger`] to decide whether the swarm can keep
//! going.
//!
//! The contract enforced by this module:
//!   - [`ResourceDeposit`] is a place where physical resources
//!     exist before they are picked up.
//!   - [`Stockpile`] is a place where carried resources are dropped
//!     off. Gather zones depend on a nearby stockpile so workers
//!     have a place to deliver the small loads they carry.
//!   - [`ResourceLedger`] tracks the swarm-wide total for each
//!     [`ResourceKind`] so future systems (e.g. production) can ask
//!     "how many minerals does the swarm have?" without scanning
//!     every entity. It is updated whenever material enters or leaves
//!     a physical buffer (stockpile, terminal hopper, Power Station, or
//!     Planned Structure).

use std::collections::HashMap;

use bevy::prelude::{Component, Despawn, On, Query, ResMut, Resource};

/// Kinds of resources the simulation knows about. The first
/// implementation only models [`ResourceKind::Minerals`]; adding
/// more kinds is just a matter of new variants and a wider
/// [`ResourceLedger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ResourceKind {
    #[default]
    Minerals,
}

impl ResourceKind {
    /// Number of distinct resource kinds. Mirrors the
    /// enum-variant count so callers can size tables.
    pub const COUNT: usize = 1;

    /// All resource kinds in stable order. Useful for tests and
    /// future "iterate every kind" loops.
    pub const ALL: [ResourceKind; Self::COUNT] = [ResourceKind::Minerals];
}

/// Physical resource deposit on the map. The entity carrying this
/// component is the deposit; its world position comes from
/// `Transform`. Workers extract from the exterior interaction region around
/// its world-space footprint.
#[derive(Debug, Component, Default, Clone, Copy)]
pub struct ResourceDeposit {
    pub kind: ResourceKind,
    /// How much of `kind` is currently sitting in this deposit.
    pub amount: u32,
    /// Maximum amount this deposit can hold. The simulation does
    /// not auto-respawn deposits in the first implementation; the
    /// `amount` is allowed to go to zero and stay there.
    pub capacity: u32,
    /// Physical world-space footprint radius, including authored visual scale.
    pub radius: f32,
}

impl ResourceDeposit {
    /// True when this deposit still has at least one unit to give.
    pub fn has_work(&self) -> bool {
        self.amount > 0
    }
}

/// Drop-off location for carried resources. Same component shape as
/// [`ResourceDeposit`] but conceptually the inverse: workers dump
/// their load here instead of pulling from it.
#[derive(Debug, Component, Default, Clone, Copy)]
pub struct Stockpile {
    pub kind: ResourceKind,
    pub amount: u32,
    pub capacity: u32,
    pub radius: f32,
}

impl Stockpile {
    /// How many more units this stockpile can accept before it is
    /// full. A worker delivery that would exceed this must be
    /// rejected (the worker will pick a different stockpile or
    /// wait for space to free up).
    pub fn free_space(&self) -> u32 {
        self.capacity.saturating_sub(self.amount)
    }
}

/// Distinguishes a built [`Stockpile`] by its placement role in
/// the swarm's logistics network. The shape and behaviour of the
/// buffer are the same (both carry `ResourceKind` + amount +
/// capacity + radius), but the demand system that creates it
/// and the proximity checks that consult it differ by role:
///
///   - `Source` stockpiles stage gathered resources near
///     `ResourceDeposit`s. The gather worker's "any near usable
///     Source Stockpile" check (issue #23) counts only these.
///   - `Sink` stockpiles live in `Build` cells and stage material
///     for production facilities and future base infrastructure. A
///     hauler can deliver into a sink stockpile and later draw
///     from it to feed a terminal; terminals may also draw from
///     source stockpiles directly. Worker gather
///     delivery targets only source stockpiles so deposit-side flow
///     cannot bypass the tiered logistics chain.
///
/// The marker is independent of [`Stockpile`] so the existing
/// `Stockpile` data shape stays stable: tests and gameplay
/// code that already reason about a bare `Stockpile` continue
/// to work, and the role is a precise filter for the
/// Source-only checks. A `Stockpile` without the marker is
/// treated as `Source` (the legacy default) for the proximity
/// checks, which keeps older hand-spawned stockpiles green
/// while the new Sink Stockpiles are stamped at the planned
/// structure's promotion step.
#[derive(Debug, Component, Default, Clone, Copy, PartialEq, Eq)]
pub enum StockpileRole {
    /// Built from a `PlannedKind::SourceStockpile` plan near a
    /// `ResourceDeposit`. Counts as a "near usable Source
    /// Stockpile" for the gather worker arrive / demand
    /// systems.
    #[default]
    Source,
    /// Built from a `PlannedKind::SinkStockpile` plan inside a
    /// Build cell. Feeds the base; not a Source for the gather
    /// flow.
    Sink,
}

/// Whether a Sink Stockpile repays its Maintenance for at least one own
/// Production Facility. A Sink that does not requests no Maintenance and takes
/// no new material, so terminals draw it down until it decays.
#[derive(Debug, Component, Clone, Copy, PartialEq, Eq)]
pub struct SinkUpkeep {
    pub pays: bool,
}

impl Default for SinkUpkeep {
    fn default() -> Self {
        Self { pays: true }
    }
}

impl SinkUpkeep {
    /// Whether a stockpile's upkeep is paid: true for every stockpile except a
    /// Sink judged not to repay its Maintenance.
    pub fn paid(upkeep: Option<&SinkUpkeep>) -> bool {
        upkeep.is_none_or(|upkeep| upkeep.pays)
    }
}

pub(crate) fn buffered_minerals(
    facility: Option<&crate::nanobot::ProductionFacility>,
    stockpile: Option<&Stockpile>,
    station: Option<&crate::nanobot::PowerStation>,
) -> u32 {
    facility
        .filter(|facility| facility.input_kind == ResourceKind::Minerals)
        .map_or(0, |facility| facility.input_amount)
        .saturating_add(
            stockpile
                .filter(|stockpile| stockpile.kind == ResourceKind::Minerals)
                .map_or(0, |stockpile| stockpile.amount),
        )
        .saturating_add(
            station
                .filter(|station| station.kind == ResourceKind::Minerals)
                .map_or(0, |station| station.amount),
        )
}

/// A buffer whose minerals count toward its owning swarm's ledger.
pub(crate) trait HeldMinerals: Component {
    fn held_minerals(&self) -> (ResourceKind, u32);
}

impl HeldMinerals for Stockpile {
    fn held_minerals(&self) -> (ResourceKind, u32) {
        (self.kind, self.amount)
    }
}

impl HeldMinerals for crate::nanobot::ProductionFacility {
    fn held_minerals(&self) -> (ResourceKind, u32) {
        (self.input_kind, self.input_amount)
    }
}

impl HeldMinerals for crate::nanobot::PowerStation {
    fn held_minerals(&self) -> (ResourceKind, u32) {
        (self.kind, self.amount)
    }
}

impl HeldMinerals for crate::nanobot::PlannedStructure {
    fn held_minerals(&self) -> (ResourceKind, u32) {
        (ResourceKind::Minerals, self.minerals())
    }
}

/// Minerals inside a destroyed, collapsed or cancelled structure are lost with it.
pub(crate) fn forget_held_minerals<T: HeldMinerals>(
    despawned: On<Despawn, T>,
    structures: Query<(&T, &crate::nanobot::OwnerSwarm)>,
    swarms: Query<&crate::nanobot::SwarmId>,
    ledger: Option<ResMut<ResourceLedger>>,
) {
    let (Some(mut ledger), Ok((structure, owner))) = (ledger, structures.get(despawned.entity))
    else {
        return;
    };
    if let Ok(&swarm) = swarms.get(owner.0) {
        let (kind, amount) = structure.held_minerals();
        ledger.remove_for(swarm, kind, amount);
    }
}

/// Resource totals partitioned by owning swarm.
///
/// `total` and legacy `add`/`remove` expose aggregate/player-compatible
/// behavior while ownership-aware gameplay uses `*_for` methods.
#[derive(Debug, Default, Resource, Clone)]
pub struct ResourceLedger {
    pub totals: HashMap<ResourceKind, u32>,
    swarm_totals: HashMap<crate::nanobot::SwarmId, HashMap<ResourceKind, u32>>,
    extracted_minerals: HashMap<crate::nanobot::SwarmId, u64>,
    consumed_minerals: HashMap<crate::nanobot::SwarmId, u64>,
    charge_minerals: HashMap<crate::nanobot::SwarmId, u64>,
    mineral_starved_facilities: HashMap<crate::nanobot::SwarmId, (u64, f64)>,
}

impl ResourceLedger {
    /// Empty ledger.
    pub fn new() -> Self {
        Self::default()
    }

    /// Aggregate total across all swarms.
    pub fn total(&self, kind: ResourceKind) -> u32 {
        self.totals.get(&kind).copied().unwrap_or(0)
    }

    /// Total owned by one swarm, including buffers and in-transit cargo.
    pub fn total_for(&self, swarm: crate::nanobot::SwarmId, kind: ResourceKind) -> u32 {
        self.swarm_totals
            .get(&swarm)
            .and_then(|totals| totals.get(&kind))
            .copied()
            .unwrap_or(0)
    }

    /// Legacy player-owned addition.
    pub fn add(&mut self, kind: ResourceKind, amount: u32) {
        self.add_for(crate::nanobot::SwarmId::PLAYER, kind, amount);
    }

    /// Add newly acquired physical resources to one swarm.
    pub fn add_for(&mut self, swarm: crate::nanobot::SwarmId, kind: ResourceKind, amount: u32) {
        let aggregate = self.totals.entry(kind).or_insert(0);
        *aggregate = aggregate.saturating_add(amount);
        let owned = self
            .swarm_totals
            .entry(swarm)
            .or_default()
            .entry(kind)
            .or_insert(0);
        *owned = owned.saturating_add(amount);
    }

    pub(crate) fn extract_for(
        &mut self,
        swarm: crate::nanobot::SwarmId,
        kind: ResourceKind,
        amount: u32,
    ) {
        self.add_for(swarm, kind, amount);
        if kind == ResourceKind::Minerals {
            *self.extracted_minerals.entry(swarm).or_default() += u64::from(amount);
        }
    }

    pub(crate) fn extracted_minerals_for(&self, swarm: crate::nanobot::SwarmId) -> u64 {
        self.extracted_minerals.get(&swarm).copied().unwrap_or(0)
    }

    /// Spend resources at a terminal: a production cycle or power for a produced nanobot.
    pub(crate) fn consume_for(
        &mut self,
        swarm: crate::nanobot::SwarmId,
        kind: ResourceKind,
        amount: u32,
    ) {
        self.remove_for(swarm, kind, amount);
        if kind == ResourceKind::Minerals {
            *self.consumed_minerals.entry(swarm).or_default() += u64::from(amount);
        }
    }

    /// Spend Power Station minerals on Charge.
    pub(crate) fn consume_for_charge(
        &mut self,
        swarm: crate::nanobot::SwarmId,
        kind: ResourceKind,
        amount: u32,
    ) {
        self.consume_for(swarm, kind, amount);
        if kind == ResourceKind::Minerals {
            *self.charge_minerals.entry(swarm).or_default() += u64::from(amount);
        }
    }

    /// Minerals the swarm's Power Stations have spent on Charge since the run began.
    pub(crate) fn charge_minerals_for(&self, swarm: crate::nanobot::SwarmId) -> u64 {
        self.charge_minerals.get(&swarm).copied().unwrap_or(0)
    }

    /// Minerals the swarm's terminals have consumed since the run began.
    pub(crate) fn consumed_minerals_for(&self, swarm: crate::nanobot::SwarmId) -> u64 {
        self.consumed_minerals.get(&swarm).copied().unwrap_or(0)
    }

    /// A Production Facility serving Population Demand spent a tick unable to
    /// start a cycle for want of minerals.
    pub(crate) fn record_mineral_starved_facility_tick(
        &mut self,
        swarm: crate::nanobot::SwarmId,
        cycle_ticks: u32,
    ) {
        let (ticks, cycles) = self.mineral_starved_facilities.entry(swarm).or_default();
        *ticks += 1;
        *cycles += 1.0 / f64::from(cycle_ticks.max(1));
    }

    /// Facility-ticks the swarm's Production Facilities have waited for
    /// minerals since the run began.
    pub fn mineral_starved_facility_ticks_for(&self, swarm: crate::nanobot::SwarmId) -> u64 {
        self.mineral_starved_facilities
            .get(&swarm)
            .map_or(0, |&(ticks, _)| ticks)
    }

    pub(crate) fn mineral_starved_facility_cycles_for(
        &self,
        swarm: crate::nanobot::SwarmId,
    ) -> f64 {
        self.mineral_starved_facilities
            .get(&swarm)
            .map_or(0.0, |&(_, cycles)| cycles)
    }

    /// Legacy player-owned subtraction.
    pub fn remove(&mut self, kind: ResourceKind, amount: u32) {
        self.remove_for(crate::nanobot::SwarmId::PLAYER, kind, amount);
    }

    /// Remove consumed or destroyed resources from one swarm.
    pub fn remove_for(&mut self, swarm: crate::nanobot::SwarmId, kind: ResourceKind, amount: u32) {
        let removed = self
            .swarm_totals
            .get_mut(&swarm)
            .and_then(|totals| totals.get_mut(&kind))
            .map(|owned| {
                let removed = amount.min(*owned);
                *owned -= removed;
                removed
            })
            .unwrap_or(0);
        if let Some(aggregate) = self.totals.get_mut(&kind) {
            *aggregate = aggregate.saturating_sub(removed);
        }
    }

    /// Number of distinct resource kinds tracked.
    pub fn len(&self) -> usize {
        self.totals.len()
    }

    /// True when no resource kind is tracked.
    pub fn is_empty(&self) -> bool {
        self.totals.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deposit_has_work_only_when_amount_positive() {
        let mut d = ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: 0,
            capacity: 10,
            radius: 1.0,
        };
        assert!(!d.has_work());
        d.amount = 1;
        assert!(d.has_work());
        d.amount = 5;
        assert!(d.has_work());
    }

    #[test]
    fn stockpile_free_space_is_capacity_minus_amount_floored() {
        let s = Stockpile {
            kind: ResourceKind::Minerals,
            amount: 7,
            capacity: 10,
            radius: 1.0,
        };
        assert_eq!(s.free_space(), 3);

        let full = Stockpile {
            kind: ResourceKind::Minerals,
            amount: 12,
            capacity: 10,
            radius: 1.0,
        };
        assert_eq!(full.free_space(), 0, "free space never goes negative");
    }

    #[test]
    fn ledger_add_and_remove_track_totals() {
        let mut ledger = ResourceLedger::new();
        assert!(ledger.is_empty());
        assert_eq!(ledger.total(ResourceKind::Minerals), 0);

        ledger.add(ResourceKind::Minerals, 5);
        ledger.add(ResourceKind::Minerals, 3);
        assert_eq!(ledger.total(ResourceKind::Minerals), 8);

        ledger.remove(ResourceKind::Minerals, 2);
        assert_eq!(ledger.total(ResourceKind::Minerals), 6);

        ledger.remove(ResourceKind::Minerals, 100);
        assert_eq!(
            ledger.total(ResourceKind::Minerals),
            0,
            "remove is floored at zero"
        );
        assert_eq!(ledger.len(), 1);
    }

    #[test]
    fn ledger_add_saturates_at_u32_max() {
        let mut ledger = ResourceLedger::new();
        ledger.add(ResourceKind::Minerals, u32::MAX);
        ledger.add(ResourceKind::Minerals, 1);
        assert_eq!(ledger.total(ResourceKind::Minerals), u32::MAX);
    }

    #[test]
    fn stockpile_role_default_is_source() {
        // The default role is `Source` for back-compat: a
        // hand-spawned `Stockpile` without an explicit role
        // marker still satisfies the gather worker's
        // "near usable Source" check, so pre-existing
        // tests that spawn `Stockpile`s directly keep
        // passing.
        assert_eq!(StockpileRole::default(), StockpileRole::Source);
    }
}
