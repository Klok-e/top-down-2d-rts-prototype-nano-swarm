//! The power network: Power Stations, Filaments, and the Production
//! Facilities they power.
//!
//! A swarm's network members are its completed, operational Power Stations,
//! Filaments and Production Facilities. Two members connect when
//! their Building Footprints share a cell edge. A member is powered while its
//! connected network holds a Power Station with minerals. Payments come from
//! the network's station holding the most minerals.

use std::collections::HashMap;
use std::time::Duration;

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::navigation::{CELL_WIDTH, Obstacle};
use crate::resources::ResourceKind;
use crate::tuning::Tuning;

use super::PlannedStructure;
use super::components::{Swarm, SwarmId};
use super::maintenance::SupportCondition;
use super::production::{OwnerSwarm, ProductionFacility};

/// A terminal consumer whose mineral buffer powers its network. Haulers stock
/// it; fractions of a mineral already taken carry over as `mineral_credit`.
#[derive(Debug, Component, Clone, Copy, PartialEq)]
pub struct PowerStation {
    pub kind: ResourceKind,
    pub amount: u32,
    pub capacity: u32,
    /// Part of a mineral already taken from `amount` and not yet spent.
    pub mineral_credit: f32,
}

impl PowerStation {
    /// An empty station with the tuned capacity.
    pub fn with_tuning(tuning: &Tuning) -> Self {
        Self {
            kind: ResourceKind::Minerals,
            amount: 0,
            capacity: tuning.power.power_station_capacity,
            mineral_credit: 0.0,
        }
    }

    /// A station filled to its tuned capacity.
    pub fn full(tuning: &Tuning) -> Self {
        let empty = Self::with_tuning(tuning);
        Self {
            amount: empty.capacity,
            ..empty
        }
    }

    /// Fractional credit carries forward but cannot keep a network powered.
    pub fn has_supply(&self) -> bool {
        self.amount > 0
    }

    /// Minerals plus carried credit.
    pub fn holding(&self) -> f32 {
        self.amount as f32 + self.mineral_credit
    }

    /// Free capacity for Hauler delivery, mirroring
    /// [`crate::resources::Stockpile::free_space`].
    pub fn free_space(&self) -> u32 {
        self.capacity.saturating_sub(self.amount)
    }

    /// Pay `minerals` from the credit left by earlier payments and whole
    /// minerals from the buffer. Returns the whole minerals taken, or `None`,
    /// leaving the station unchanged, when it cannot pay.
    pub fn pay(&mut self, minerals: f32) -> Option<u32> {
        let owed = (minerals - self.mineral_credit).max(0.0);
        let whole = owed.ceil();
        if whole > self.amount as f32 {
            return None;
        }
        let whole = whole as u32;
        self.amount -= whole;
        self.mineral_credit = (self.mineral_credit + whole as f32 - minerals).max(0.0);
        Some(whole)
    }
}

/// Power structures: placement obstacles that other planners neither feed
/// nor build Stockpiles for.
pub(crate) type PowerStructure = Or<(With<PowerStation>, With<Filament>)>;

/// A one-cell structure that connects network members. It never blocks
/// movement, never ages, and does not count toward Swarm Elimination.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct Filament;

/// One connected group of a swarm's network members.
#[derive(Debug, Clone)]
pub struct PowerNetwork {
    pub swarm: SwarmId,
    /// Members in stable entity order.
    pub members: Vec<Entity>,
    /// Power Stations among `members`, in stable entity order.
    pub stations: Vec<Entity>,
    /// A station in the network holds minerals.
    pub powered: bool,
}

/// The current power networks, recomputed every fixed tick before
/// facilities produce. Every gameplay, presentation, and reporting
/// question about power reads this resource.
#[derive(Resource, Debug, Default)]
pub struct PowerNetworks {
    member_network: HashMap<Entity, usize>,
    networks: Vec<PowerNetwork>,
}

impl PowerNetworks {
    pub fn networks(&self) -> &[PowerNetwork] {
        &self.networks
    }

    pub fn network_of(&self, member: Entity) -> Option<&PowerNetwork> {
        self.member_network
            .get(&member)
            .map(|&index| &self.networks[index])
    }

    pub fn is_powered(&self, member: Entity) -> bool {
        self.network_of(member)
            .is_some_and(|network| network.powered)
    }

    /// Whether members `a` and `b` belong to the same network.
    pub fn connected(&self, a: Entity, b: Entity) -> bool {
        self.member_network
            .get(&a)
            .is_some_and(|network| self.member_network.get(&b) == Some(network))
    }
}

/// Whether `member` is powered. Without power simulation, as in focused tests
/// that do not install [`PowerPlugin`], every member is.
pub fn is_powered(networks: Option<&PowerNetworks>, member: Entity) -> bool {
    networks.is_none_or(|networks| networks.is_powered(member))
}

/// Navigation cells covered by a structure's Building Footprint.
pub fn footprint_cells(transform: &Transform) -> impl Iterator<Item = IVec2> {
    let Obstacle::Rectangle { center, half } = Obstacle::structure(transform) else {
        unreachable!("structures are rectangles")
    };
    let min = ((center - half) / CELL_WIDTH + Vec2::splat(0.01))
        .floor()
        .as_ivec2();
    let max = ((center + half) / CELL_WIDTH - Vec2::splat(0.01))
        .floor()
        .as_ivec2();
    (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec2::new(x, y)))
}

/// World center of a navigation cell.
pub fn nav_cell_center(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * CELL_WIDTH
}

pub const EDGE_NEIGHBOURS: [IVec2; 4] = [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y];

/// Group `members` into connected components by edge-adjacent footprint cells.
/// Members of different swarms never connect. Returns each member's component
/// index, in input order, and the component count.
pub fn connect(members: &[(SwarmId, Vec<IVec2>)]) -> (Vec<usize>, usize) {
    let mut parent = (0..members.len()).collect::<Vec<_>>();
    fn find(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let mut owner_of = HashMap::<(SwarmId, IVec2), usize>::new();
    for (index, (swarm, cells)) in members.iter().enumerate() {
        for &cell in cells {
            owner_of.insert((*swarm, cell), index);
        }
    }
    for (index, (swarm, cells)) in members.iter().enumerate() {
        for &cell in cells {
            for step in EDGE_NEIGHBOURS {
                if let Some(&other) = owner_of.get(&(*swarm, cell + step))
                    && other != index
                {
                    let (a, b) = (find(&mut parent, index), find(&mut parent, other));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
    }
    let mut component_of_root = HashMap::new();
    let components = (0..members.len())
        .map(|index| {
            let root = find(&mut parent, index);
            let next = component_of_root.len();
            *component_of_root.entry(root).or_insert(next)
        })
        .collect();
    (components, component_of_root.len())
}

#[allow(clippy::type_complexity)]
pub fn power_network_system(
    mut networks: ResMut<PowerNetworks>,
    members: Query<
        (
            Entity,
            &Transform,
            &OwnerSwarm,
            &SupportCondition,
            Option<&PowerStation>,
        ),
        (
            Or<(With<PowerStation>, With<Filament>, With<ProductionFacility>)>,
            Without<PlannedStructure>,
        ),
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    let mut found = members
        .iter()
        .filter(|(_, _, _, condition, _)| condition.is_operational())
        .filter_map(|(entity, transform, owner, _, station)| {
            let swarm = *swarms.get(owner.0).ok()?;
            Some((entity, swarm, footprint_cells(transform).collect(), station))
        })
        .collect::<Vec<(Entity, SwarmId, Vec<IVec2>, Option<&PowerStation>)>>();
    found.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    let shapes = found
        .iter()
        .map(|(_, swarm, cells, _)| (*swarm, cells.clone()))
        .collect::<Vec<_>>();
    let (components, count) = connect(&shapes);
    let mut next = (0..count)
        .map(|_| PowerNetwork {
            swarm: SwarmId::PLAYER,
            members: Vec::new(),
            stations: Vec::new(),
            powered: false,
        })
        .collect::<Vec<_>>();
    let mut member_network = HashMap::with_capacity(found.len());
    for ((entity, swarm, _, station), component) in found.into_iter().zip(components) {
        let network = &mut next[component];
        network.swarm = swarm;
        network.members.push(entity);
        if let Some(station) = station {
            network.stations.push(entity);
            network.powered |= station.has_supply();
        }
        member_network.insert(entity, component);
    }
    networks.member_network = member_network;
    networks.networks = next;
}

/// The station in `member`'s network holding the most minerals, ties by
/// stable entity order.
fn richest_station(
    networks: &PowerNetworks,
    member: Entity,
    holding: impl Fn(Entity) -> Option<f32>,
) -> Option<Entity> {
    let network = networks.network_of(member)?;
    let mut richest: Option<(Entity, f32)> = None;
    for &station in &network.stations {
        let Some(held) = holding(station) else {
            continue;
        };
        if richest.is_none_or(|(_, best)| held > best) {
            richest = Some((station, held));
        }
    }
    richest.map(|(station, _)| station)
}

/// Pay `minerals` for `member` from the richest station in its network.
/// Returns the paying station and the whole minerals it took, or `None` when
/// the network cannot pay.
fn pay_for_member(
    networks: &PowerNetworks,
    member: Entity,
    minerals: f32,
    stations: &mut Query<&mut PowerStation>,
) -> Option<(Entity, u32)> {
    let station = richest_station(networks, member, |station| {
        stations
            .get(station)
            .ok()
            .filter(|station| station.has_supply())
            .map(PowerStation::holding)
    })?;
    let paid = stations.get_mut(station).ok()?.pay(minerals)?;
    Some((station, paid))
}

#[derive(Debug)]
struct CapacityShortfall {
    station: Entity,
    full_at: Duration,
    short_at: Duration,
}

/// Shortfalls after a station hit capacity can justify expanding the network.
#[derive(Resource, Debug, Default)]
pub struct PowerShortfalls {
    last_full: HashMap<Entity, Duration>,
    last: HashMap<Entity, CapacityShortfall>,
}

impl PowerShortfalls {
    pub(crate) fn observe_station(
        &mut self,
        entity: Entity,
        station: &PowerStation,
        now: Duration,
    ) {
        if station.has_supply() && station.free_space() == 0 {
            self.last_full.insert(entity, now);
        }
    }

    fn record(&mut self, network: &PowerNetwork, member: Entity, now: Duration) {
        if let Some((station, full_at)) = network
            .stations
            .iter()
            .filter_map(|station| Some((*station, *self.last_full.get(station)?)))
            .max_by_key(|&(_, full_at)| full_at)
        {
            self.last.insert(
                member,
                CapacityShortfall {
                    station,
                    full_at,
                    short_at: now,
                },
            );
        }
    }

    pub fn recent(&self, networks: &PowerNetworks, now: Duration, window: Duration) -> Vec<Entity> {
        let cutoff = now.saturating_sub(window);
        let mut recent = self
            .last
            .iter()
            .filter(|(member, evidence)| {
                evidence.full_at >= cutoff
                    && evidence.short_at >= cutoff
                    && networks
                        .network_of(**member)
                        .is_some_and(|network| network.stations.contains(&evidence.station))
            })
            .map(|(member, _)| *member)
            .collect::<Vec<_>>();
        recent.sort_unstable_by_key(|member| member.to_bits());
        recent
    }

    pub fn forget_network(&mut self, network: &PowerNetwork) {
        for station in &network.stations {
            self.last_full.remove(station);
        }
        for member in &network.members {
            self.last.remove(member);
        }
    }

    fn forget_before(&mut self, cutoff: Duration) {
        self.last_full.retain(|_, at| *at >= cutoff);
        self.last.retain(|_, evidence| evidence.full_at >= cutoff);
    }
}

/// How long a shortfall keeps asking for another station.
pub fn shortfall_window(tuning: &Tuning) -> Duration {
    Duration::from_secs_f64(f64::from(tuning.power.power_shortfall_ticks) / crate::SIMULATION_HZ)
}

fn observe_station_capacity(
    time: Res<Time<Fixed>>,
    tuning: Res<Tuning>,
    networks: Res<PowerNetworks>,
    stations: Query<&PowerStation>,
    mut shortfalls: ResMut<PowerShortfalls>,
) {
    let now = time.elapsed();
    let cutoff = now.saturating_sub(shortfall_window(&tuning) * 2);
    shortfalls.forget_before(cutoff);
    for station in networks
        .networks()
        .iter()
        .flat_map(|network| &network.stations)
    {
        if let Ok(buffer) = stations.get(*station) {
            shortfalls.observe_station(*station, buffer, now);
        }
    }
}

/// Record a shortfall when the network could not pay after hitting capacity.
fn note_shortfall(
    networks: Option<&PowerNetworks>,
    shortfalls: Option<&mut PowerShortfalls>,
    member: Entity,
    now: Duration,
) {
    if let Some(shortfalls) = shortfalls
        && let Some(network) = networks.and_then(|networks| networks.network_of(member))
    {
        shortfalls.record(network, member, now);
    }
}

/// Power for a consumer's work: whether it is powered, paying from its
/// network, and recording what its network could not pay.
#[derive(SystemParam)]
pub struct PowerPayment<'w, 's> {
    networks: Option<Res<'w, PowerNetworks>>,
    shortfalls: Option<ResMut<'w, PowerShortfalls>>,
    stations: Query<'w, 's, &'static mut PowerStation>,
    time: Option<Res<'w, Time<Fixed>>>,
}

impl PowerPayment<'_, '_> {
    pub fn is_powered(&self, member: Entity) -> bool {
        is_powered(self.networks.as_deref(), member)
    }

    /// Pay `minerals` for `member` from the richest station in its network and
    /// return the whole minerals taken. Without power simulation nothing is
    /// paid. A network that cannot pay records a shortfall.
    pub fn pay(&mut self, member: Entity, minerals: f32) -> Option<u32> {
        let Some(networks) = self.networks.as_deref() else {
            return Some(0);
        };
        let paid =
            pay_for_member(networks, member, minerals, &mut self.stations).map(|(_, paid)| paid);
        if paid.is_none() {
            self.short(member);
        }
        paid
    }

    /// Record that `member` needed power its network could not provide.
    pub fn short(&mut self, member: Entity) {
        note_shortfall(
            self.networks.as_deref(),
            self.shortfalls.as_deref_mut(),
            member,
            self.time.as_deref().map_or(Duration::ZERO, Time::elapsed),
        );
    }
}

pub fn reconcile_power_tuning(world: &mut World, old: &Tuning, new: &Tuning) {
    if old.power.power_station_capacity != new.power.power_station_capacity {
        for mut station in world.query::<&mut PowerStation>().iter_mut(world) {
            station.capacity = new.power.power_station_capacity;
        }
    }
}

/// Ordering point: networks are current for production.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PowerNetworkSet;

/// Ordering point at the end of each fixed tick: held ground includes the
/// tick's completed, destroyed and collapsed structures.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldGroundSet;

pub struct PowerPlugin;

impl Plugin for PowerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tuning>()
            .init_resource::<PowerNetworks>()
            .init_resource::<PowerShortfalls>()
            .init_resource::<super::HeldGround>()
            .init_resource::<super::Objectives>()
            .init_resource::<super::GrowingCells>()
            .add_systems(
                FixedLast,
                (
                    power_network_system,
                    super::held_ground::held_ground_system,
                    super::structure_lifecycle::remove_displaced_filaments_system,
                    super::held_ground_buff::held_ground_buff_system,
                    ApplyDeferred,
                )
                    .chain()
                    .in_set(HeldGroundSet)
                    .after(super::cargo::nanobot_death_cleanup_system)
                    .before(super::SwarmEliminationSet),
            )
            .add_systems(
                FixedUpdate,
                (power_network_system, observe_station_capacity)
                    .chain()
                    .in_set(PowerNetworkSet)
                    .after(super::NanobotSimulationSet::Movement)
                    .after(super::structure_lifecycle::StructurePaintSet)
                    .before(super::production::production_facility_pick_target_system)
                    .before(super::production::production_facility_work_system),
            )
            .add_systems(
                FixedUpdate,
                (
                    super::held_ground_buff::held_ground_buff_system,
                    ApplyDeferred,
                )
                    .chain()
                    .after(super::NanobotSimulationSet::Movement)
                    .after(super::structure_lifecycle::StructurePaintSet)
                    .before(super::NanobotSimulationSet::Combat),
            )
            // Maintenance sees which Filaments this tick's claim edits cut off.
            .add_systems(
                FixedUpdate,
                super::held_ground::refresh_withering_system
                    .after(super::structure_lifecycle::StructurePaintSet)
                    .before(super::NanobotSimulationSet::Maintenance),
            )
            // Plans exist before planned-structure work reads them.
            .add_systems(
                FixedUpdate,
                super::power_auto_creation_system
                    .after(super::RegionalAllocationSet::Acquire)
                    .before(super::structure_lifecycle::worker_planned_structure_work_system),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_station_pays_whole_minerals_and_carries_the_fraction() {
        let mut station = PowerStation {
            amount: 2,
            ..PowerStation::with_tuning(&Tuning::default())
        };
        assert_eq!(station.pay(0.4), Some(1));
        assert_eq!(station.amount, 1);
        assert!((station.mineral_credit - 0.6).abs() < 1e-6);
        assert_eq!(station.pay(0.5), Some(0));
        assert!((station.mineral_credit - 0.1).abs() < 1e-6);
        assert_eq!(
            station.pay(1.5),
            None,
            "a station that cannot pay is unchanged"
        );
        assert_eq!(station.amount, 1);
        assert!((station.mineral_credit - 0.1).abs() < 1e-6);
        assert_eq!(station.pay(1.1), Some(1));
        assert_eq!(station.amount, 0);
        assert!(!station.has_supply());
    }

    #[test]
    fn footprints_connect_through_shared_edges_but_not_corners_or_swarms() {
        let a = SwarmId::PLAYER;
        let b = SwarmId(1);
        let facility = (0..3)
            .flat_map(|y| (0..3).map(move |x| IVec2::new(x, y)))
            .collect::<Vec<_>>();
        let (components, count) = connect(&[
            (a, facility),
            (a, vec![IVec2::new(3, 1)]),
            (a, vec![IVec2::new(4, 1)]),
            (a, vec![IVec2::new(5, 2)]),
            (b, vec![IVec2::new(5, 1)]),
        ]);
        assert_eq!(count, 3);
        assert_eq!(components[0], components[1]);
        assert_eq!(components[1], components[2]);
        assert_ne!(components[2], components[3], "corners do not connect");
        assert_ne!(components[2], components[4], "swarms do not connect");
    }

    #[test]
    fn a_three_cell_footprint_covers_nine_cells() {
        let transform = super::super::PlannedKind::ProductionFacility
            .footprint_transform(Vec3::new(396.0, 252.0, 0.0));
        let mut cells = footprint_cells(&transform).collect::<Vec<_>>();
        cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
        assert_eq!(cells.len(), 9);
        assert_eq!(cells[0], IVec2::new(4, 2));
        assert_eq!(cells[8], IVec2::new(6, 4));
    }
}
