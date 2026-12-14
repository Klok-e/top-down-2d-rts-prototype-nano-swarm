//! Gather behavior for Worker nanobots.
//!
//! Issue #7 contract: workers score Gather intent through the
//! dumb-autonomy path (issue #6), extract from deposits in painted
//! Gather cells, carry a small physical load, and drop it at a
//! stockpile. The Gather Zone itself is never cleared on depletion;
//! a refilled deposit pulls idle workers back through the same
//! scoring path.
//!
//! State machine carried on the worker by marker components:
//!
//! ```text
//!   Idle -> (assignment system) -> Moving (GatherAssignment + DMC)
//!   Moving -> (arrive system) -> Extracting (GatherAssignment + ExtractProgress)
//!   Extracting -> (extract system) -> Carrying (WorkerLoad)
//!   Carrying -> (carry_assign system) -> Delivering (WorkerLoad + ReturningToStockpile + DMC)
//!   Delivering -> (delivery system) -> Idle
//! ```
//!
//! Soft work slot occupancy is bumped on assignment and released
//! when the worker leaves the gather cell, so the issue #6 slot
//! pressure stays in sync with the number of workers actually
//! working a given cell.

use crate::battle_statistics::{BattleCounters, BattleEvent};
use crate::navigation::{AccessStatus, ConnectivityStatus, Navigation, Obstacle, RouteGoal};
use bevy::prelude::*;

use crate::nanobot::{HeldGroundRules, InteractionRegion, deposit_work_ring_radius};

use crate::ZONE_BLOCK_SIZE;
use crate::ai::get_world_from_zone;
use crate::intent::{IntentGrid, IntentKind};
use crate::nanobot::SupportCondition;
use crate::nanobot::autonomy::{Commitment, NanobotType, SoftWorkSlots, best_candidate};
use crate::nanobot::cargo::{Cargo, LogisticsReservation};
use crate::nanobot::components::{DirectMovementComponent, Nanobot, Swarm, SwarmId, SwarmMember};
use crate::nanobot::placement::{
    SOURCE_STOCKPILE_FOOTPRINT_RADIUS, SOURCE_STOCKPILE_JITTER_AMPLITUDE, SOURCE_STOCKPILE_PADDING,
    SOURCE_STOCKPILE_PLACEMENT_COUNT, source_stockpile_ring_radius,
};
use crate::nanobot::production::OwnerSwarm;
use crate::nanobot::{
    PlannedKind, PlannedStructure, PlannedStructureClaim, PlannedStructureProgress,
    planned_visual_components,
};
use crate::resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile, StockpileRole};
use crate::structure_sprites::StructureSprites;
use crate::tuning::Tuning;

/// Backwards-compatible name for shared physical worker cargo.
pub type WorkerLoad = Cargo;

/// Marks a Worker as committed to a specific deposit in a specific
/// Gather cell. Set by the assignment system, cleared when the
/// worker transitions to Carrying or when the deposit disappears.
#[derive(Debug, Component, Clone, Copy)]
pub struct GatherAssignment {
    pub cell: IVec2,
    pub deposit: Entity,
    painted: bool,
}

impl GatherAssignment {
    pub fn new(cell: IVec2, deposit: Entity) -> Self {
        Self {
            cell,
            deposit,
            painted: false,
        }
    }

    pub(crate) fn from_paint(cell: IVec2, deposit: Entity) -> Self {
        Self {
            cell,
            deposit,
            painted: true,
        }
    }

    pub(super) fn interaction(self, transform: &Transform, radius: f32) -> InteractionRegion {
        let region = InteractionRegion::deposit(transform, radius);
        if self.painted {
            region.within_cell(self.cell)
        } else {
            region
        }
    }

    pub(super) fn has_paint_support(self, grid: &IntentGrid, owner: SwarmId) -> bool {
        !self.painted
            || grid
                .cell(self.cell)
                .is_some_and(|cell| cell.has_owned(IntentKind::Gather, owner))
    }
}

/// Marks an optional gather trip from its initial reservation through delivery.
#[derive(Debug, Component)]
pub struct SpareGathering;

/// In-flight extraction progress. Lives only while the worker is
/// standing at the assigned deposit and pulling resources. The
/// `collected` count caps at the configured Worker carry capacity; reaching
/// the cap transitions the worker to Carrying.
#[derive(Debug, Component, Default, Clone, Copy)]
pub struct ExtractProgress {
    pub collected: u32,
}

/// Marks a Worker that is carrying a load toward a specific
/// stockpile. Set by the carry-assign system, cleared when the
/// worker reaches the stockpile and drops the load.
#[derive(Debug, Component, Clone, Copy)]
pub struct ReturningToStockpile {
    pub stockpile: Entity,
}

pub fn world_to_cell(world: Vec2) -> IVec2 {
    crate::spatial::floor_to_ivec2(world / ZONE_BLOCK_SIZE)
}

pub(super) fn painted_gather_regions(
    grid: &IntentGrid,
    owner: SwarmId,
    transform: Transform,
    radius: f32,
) -> impl Iterator<Item = (IVec2, InteractionRegion)> + '_ {
    let center = transform.translation.truncate();
    let region = InteractionRegion::deposit(&transform, radius);
    deposit_candidate_cells(grid, center, radius)
        .filter(move |cell| {
            grid.cell(*cell)
                .is_some_and(|intent| intent.has_owned(IntentKind::Gather, owner))
                && cell_overlaps_circle(*cell, center, radius)
        })
        .map(move |cell| (cell, region.within_cell(cell)))
}

pub(crate) fn deposit_candidate_cells(
    grid: &IntentGrid,
    center: Vec2,
    radius: f32,
) -> impl Iterator<Item = IVec2> + use<> {
    let size = IVec2::new(grid.width(), grid.height());
    let map_min = -(size / 2);
    let extent = Vec2::splat(radius.max(0.0));
    let min = (((center - extent) / ZONE_BLOCK_SIZE).ceil() - Vec2::ONE)
        .as_ivec2()
        .max(map_min);
    let max = world_to_cell(center + extent).min(map_min + size - IVec2::ONE);
    (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec2::new(x, y)))
}

/// True when the circle (`circle_center`, `circle_radius`) visually
/// overlaps the rectangle of `cell` in the intent grid. A cell at
/// `(i, j)` spans world coordinates
/// `[i * ZONE_BLOCK_SIZE, (i + 1) * ZONE_BLOCK_SIZE)` on x and
/// `[j * ZONE_BLOCK_SIZE, (j + 1) * ZONE_BLOCK_SIZE)` on y. The
/// standard "closest point on the rect to the circle center" test
/// gives strict overlap when the distance from the rect to the
/// center is `< radius`, and a touch (radius == distance) also
/// counts as overlap so a deposit circle that just reaches the
/// cell border still makes the deposit eligible.
///
/// A Resource Deposit is eligible for gather work when its circular work area
/// intersects a compatible painted Gather cell.
pub fn cell_overlaps_circle(cell: IVec2, circle_center: Vec2, circle_radius: f32) -> bool {
    let min = Vec2::new(
        cell.x as f32 * ZONE_BLOCK_SIZE,
        cell.y as f32 * ZONE_BLOCK_SIZE,
    );
    let max = Vec2::new(
        (cell.x + 1) as f32 * ZONE_BLOCK_SIZE,
        (cell.y + 1) as f32 * ZONE_BLOCK_SIZE,
    );
    let closest_x = circle_center.x.clamp(min.x, max.x);
    let closest_y = circle_center.y.clamp(min.y, max.y);
    let dx = circle_center.x - closest_x;
    let dy = circle_center.y - closest_y;
    dx * dx + dy * dy <= circle_radius * circle_radius
}

fn find_nearest_deposit_in_cell(
    cell: IVec2,
    kind: ResourceKind,
    worker_pos: Vec2,
    deposits: &Query<(Entity, &ResourceDeposit, &Transform)>,
) -> Option<Entity> {
    let mut best: Option<(f32, Entity)> = None;
    for (entity, deposit, transform) in deposits.iter() {
        if deposit.kind != kind || deposit.amount == 0 {
            continue;
        }
        // Issue #22: visual overlap with the painted cell's
        // rectangle, not exact intent-grid cell membership.
        let deposit_pos = transform.translation.truncate();
        if !cell_overlaps_circle(cell, deposit_pos, deposit.radius) {
            continue;
        }
        let d = worker_pos.distance(deposit_pos);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, entity));
        }
    }
    best.map(|(_, e)| e)
}

fn reserved_destination_capacity(
    reservations: &Query<(Entity, &LogisticsReservation)>,
    destination: Entity,
    excluding: Option<Entity>,
) -> u32 {
    reservations
        .iter()
        .filter(|(entity, reservation)| {
            Some(*entity) != excluding && reservation.destination == destination
        })
        .map(|(_, reservation)| reservation.destination_remaining)
        .sum()
}

fn reserved_source_amount(
    reservations: &Query<(Entity, &LogisticsReservation)>,
    source: Entity,
    excluding: Option<Entity>,
) -> u32 {
    reservations
        .iter()
        .filter(|(entity, reservation)| Some(*entity) != excluding && reservation.source == source)
        .map(|(_, reservation)| reservation.source_remaining)
        .sum()
}

/// Where a gatherer may drop off its load: Source Stockpiles within
/// `source_proximity_radius` of its deposit's edge. That covers every Source
/// [`has_any_near_source_stockpile`] counts for the deposit, so when all of
/// them are full another one is planned beside it. A gatherer whose Sources are full waits for
/// room or for a new Source to be built beside the deposit, instead of
/// carrying a few minerals across the map and walking back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DropOffArea {
    pub center: Vec2,
    pub radius: f32,
}

impl DropOffArea {
    pub(crate) fn for_deposit(deposit: Vec2, deposit_radius: f32, tuning: &Tuning) -> Self {
        Self {
            center: deposit,
            radius: deposit_radius + tuning.logistics.source_proximity_radius,
        }
    }

    pub(crate) fn contains(self, position: Vec2) -> bool {
        self.center.distance(position) <= self.radius
    }

    /// The drop-off area of a Worker carrying a load from `source`. A gather
    /// claim's source is the deposit the load came from; any other source, or
    /// a deposit that is gone, leaves the drop-off unrestricted.
    fn of(
        source: Entity,
        deposits: &Query<(&ResourceDeposit, &Transform)>,
        tuning: &Tuning,
    ) -> Option<Self> {
        let (deposit, transform) = deposits.get(source).ok()?;
        Some(Self::for_deposit(
            transform.translation.truncate(),
            deposit.radius,
            tuning,
        ))
    }
}

pub(crate) type GatherStockpiles<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Stockpile,
        &'static Transform,
        Option<&'static StockpileRole>,
        Option<&'static OwnerSwarm>,
        Option<&'static SupportCondition>,
    ),
    Without<PlannedStructure>,
>;

/// Planned structures, read for Source Stockpiles still awaiting their Build Cost.
pub(crate) type GatherSites<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static PlannedStructure,
        &'static Transform,
        Option<&'static OwnerSwarm>,
    ),
>;

/// Planned structures for systems that also claim them; `as_readonly()` gives
/// [`GatherSites`].
pub(crate) type PlannedSites<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut PlannedStructure,
        &'static Transform,
        Option<&'static OwnerSwarm>,
    ),
>;

/// A place a Worker can unload gathered material.
#[derive(Clone, Copy)]
pub(crate) struct DropOff<'q> {
    pub entity: Entity,
    pub transform: &'q Transform,
    /// Room before reservations.
    pub room: u32,
    pub capacity: u32,
}

/// Where Workers unload gathered material: built Source Stockpiles and planned
/// Source Stockpiles whose Build Cost Workers pay with what they gather, so a
/// swarm without a stocked Stockpile can still build one.
#[derive(Clone, Copy)]
pub(crate) struct DropOffs<'q, 'w, 's, 'a> {
    pub stockpiles: &'q GatherStockpiles<'w, 's>,
    pub sites: &'q GatherSites<'w, 's>,
    pub swarms: &'q Query<'w, 's, &'a SwarmId, With<Swarm>>,
}

impl<'q> DropOffs<'q, '_, '_, '_> {
    /// `entity` when it takes `kind` from `swarm`'s Workers within `area`.
    pub(crate) fn get(
        self,
        entity: Entity,
        kind: ResourceKind,
        swarm: SwarmId,
        area: Option<DropOffArea>,
    ) -> Option<DropOff<'q>> {
        if let Ok((entity, stockpile, transform, role, owner, condition)) =
            self.stockpiles.get(entity)
        {
            return eligible_drop_off(
                kind,
                swarm,
                stockpile,
                transform,
                role,
                owner,
                condition,
                self.swarms,
                area,
            )
            .then_some(DropOff {
                entity,
                transform,
                room: stockpile.free_space(),
                capacity: stockpile.capacity,
            });
        }
        let (entity, plan, transform, owner) = self.sites.get(entity).ok()?;
        (plan.kind == PlannedKind::SourceStockpile
            && kind == ResourceKind::Minerals
            && plan.minerals_needed() > 0
            && stockpile_owned_by(owner, swarm, self.swarms)
            && area.is_none_or(|area| area.contains(transform.translation.truncate())))
        .then_some(DropOff {
            entity,
            transform,
            room: plan.minerals_needed(),
            capacity: plan.mineral_cost(),
        })
    }

    fn iter(
        self,
        kind: ResourceKind,
        swarm: SwarmId,
        area: Option<DropOffArea>,
    ) -> impl Iterator<Item = DropOff<'q>> {
        let stockpiles = self.stockpiles.iter().map(|(entity, ..)| entity);
        let sites = self.sites.iter().map(|(entity, ..)| entity);
        stockpiles
            .chain(sites)
            .filter_map(move |entity| self.get(entity, kind, swarm, area))
    }
}

/// The nearest drop-off with `available_room` for at least `minimum_capacity`,
/// or for all it can ever hold when that is less.
#[allow(clippy::too_many_arguments)]
pub(crate) fn find_nearest_drop_off<'q>(
    drop_offs: DropOffs<'q, '_, '_, '_>,
    kind: ResourceKind,
    worker_pos: Vec2,
    worker_swarm: SwarmId,
    minimum_capacity: u32,
    excluding: Option<Entity>,
    identities: &Query<&super::CombatIdentity>,
    area: Option<DropOffArea>,
    mut available_room: impl FnMut(Entity, u32) -> u32,
    mut reachable: impl FnMut(&Transform) -> bool,
) -> Option<(DropOff<'q>, u32)> {
    let identity_key = |entity: Entity| {
        (
            super::combat_key(entity, identities.get(entity).ok()),
            entity.to_bits(),
        )
    };
    let mut best: Option<(f32, DropOff<'q>, u32)> = None;
    for drop_off in drop_offs.iter(kind, worker_swarm, area) {
        if Some(drop_off.entity) == excluding {
            continue;
        }
        let available = available_room(drop_off.entity, drop_off.room);
        if available < minimum_capacity.min(drop_off.capacity) || available == 0 {
            continue;
        }
        if !reachable(drop_off.transform) {
            continue;
        }
        let distance = worker_pos.distance(drop_off.transform.translation.truncate());
        if best.is_none_or(|(best_distance, best, _)| {
            distance < best_distance
                || (distance == best_distance
                    && identity_key(drop_off.entity) < identity_key(best.entity))
        }) {
            best = Some((distance, drop_off, available));
        }
    }
    best.map(|(_, drop_off, available)| (drop_off, available))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn find_reachable_drop_off(
    kind: ResourceKind,
    position: Vec2,
    swarm: SwarmId,
    minimum_capacity: u32,
    navigation: &Navigation,
    drop_offs: DropOffs,
    identities: &Query<&super::CombatIdentity>,
    area: DropOffArea,
    available_room: impl FnMut(Entity, u32) -> u32,
) -> (Option<(Entity, u32)>, bool) {
    let mut pending = false;
    let target = find_nearest_drop_off(
        drop_offs,
        kind,
        position,
        swarm,
        minimum_capacity,
        None,
        identities,
        Some(area),
        available_room,
        |transform| match navigation.query_connectivity(
            position,
            RouteGoal::Interaction(InteractionRegion::structure(transform)),
        ) {
            ConnectivityStatus::Connected { .. } => true,
            ConnectivityStatus::Pending => {
                pending = true;
                false
            }
            ConnectivityStatus::Unreachable => false,
        },
    );
    (
        target.map(|(drop_off, available)| (drop_off.entity, available)),
        pending,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn eligible_drop_off(
    kind: ResourceKind,
    worker_swarm: SwarmId,
    stockpile: &Stockpile,
    transform: &Transform,
    role: Option<&StockpileRole>,
    owner: Option<&OwnerSwarm>,
    condition: Option<&SupportCondition>,
    swarms: &Query<&SwarmId, With<Swarm>>,
    area: Option<DropOffArea>,
) -> bool {
    stockpile.kind == kind
        && !matches!(role, Some(StockpileRole::Sink))
        && stockpile_owned_by(owner, worker_swarm, swarms)
        && condition.is_none_or(SupportCondition::is_operational)
        && area.is_none_or(|area| area.contains(transform.translation.truncate()))
}

/// True when a stockpile (built or planned) is usable by
/// `swarm`. The per-swarm ownership contract: a stockpile with
/// no [`OwnerSwarm`] marker is the legacy default and stays
/// usable by any swarm (keeps pre-existing fixtures green);
/// a stockpile whose owner is a different swarm is not.
/// A broken owner reference (the owner swarm entity has been
/// despawned) makes the stockpile unusable, matching the
/// hauler leg's `candidate_owner` contract so an orphaned
/// enemy stockpile cannot silently absorb deliveries.
fn stockpile_owned_by(
    owner: Option<&OwnerSwarm>,
    swarm: SwarmId,
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> bool {
    match owner {
        None => true,
        Some(OwnerSwarm(owner_entity)) => swarms.get(*owner_entity).is_ok_and(|id| *id == swarm),
    }
}

type SourceStockpileCapacity<'a> = (
    &'a Stockpile,
    &'a Transform,
    Option<&'a StockpileRole>,
    Option<&'a OwnerSwarm>,
    Option<&'a SupportCondition>,
);

/// Whether nearby built Source Stockpile capacity satisfies planning demand.
/// The configured proximity radius governs planning; gatherers drop off only
/// within their deposit's [`DropOffArea`], which contains this radius.
///
/// ## Issue #26: Source vs Sink filter
///
/// A [`Stockpile`] carrying [`StockpileRole::Sink`] lives in
/// a Build cell (base infrastructure) and is not a valid
/// destination for a gather worker's tiny load. A bare
/// `Stockpile` without an explicit role marker still counts
/// (the legacy default is `Source`); only the explicitly
/// `Sink`-stamped ones are excluded, so pre-existing tests
/// that spawn `Stockpile` entities directly keep passing.
pub(crate) fn has_usable_built_source_stockpile(
    proximity_radius: f32,
    deposit_pos: Vec2,
    demand_swarm: SwarmId,
    stockpiles: &Query<SourceStockpileCapacity>,
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> bool {
    stockpiles
        .iter()
        .any(|(stockpile, transform, role, owner, condition)| {
            stockpile.kind == ResourceKind::Minerals
                && stockpile.free_space() > 0
                && !matches!(role, Some(StockpileRole::Sink))
                && stockpile_owned_by(owner, demand_swarm, swarms)
                && condition.is_none_or(SupportCondition::is_operational)
                && transform.translation.truncate().distance(deposit_pos) <= proximity_radius
        })
}

/// True when a built Source Stockpile (per
/// [`has_usable_built_source_stockpile`]) OR a planned Source
/// Stockpile is within the configured source proximity radius
/// of `deposit_pos`. This is the "demand is already
/// satisfied, do not plan another" half of the contract. A pending plan
/// satisfies planning demand but cannot receive physical cargo.
///
/// ## Issue #25: full-stockpile expansion
///
/// Both checks use the same "usable" definition: a built
/// stockpile with `free_space() > 0` is "usable", a full one
/// is not. So when the only nearby built Source Stockpiles
/// are full, the demand system sees no usable destination and
/// plans another Source Stockpile rather than treating the
/// saturated site as "demand satisfied". The carry-assign and
/// delivery systems apply the same `free_space() > 0` filter,
/// so a Worker carrying a load also ignores full stockpiles
/// and waits for a usable destination.
///
/// ## Issue #26: Source vs Sink filter
///
/// A `Sink` Stockpile in the same area does NOT count as a
/// usable Source. The role filter is applied in
/// [`has_usable_built_source_stockpile`] for the built check;
/// a planned structure's `kind` is the equivalent filter for
/// the pending check, since the planned-structure
/// auto-creation system plans `SinkStockpile` for Build
/// cells (not for the gather site) and the demand system
/// plans `SourceStockpile` for Gather cells. A Sink
/// Stockpile's planned form would never enter this query
/// because its world position is in a Build cell, not next
/// to a `ResourceDeposit`.
///
/// `newly_planned` is the set of positions where this same
/// demand system has just spawned a planned structure on
/// this tick. Bevy [`Commands`] are deferred, so the live
/// `planned` query cannot see them yet; passing the in-tick
/// positions keeps the "near" check correct within a single
/// tick.
pub(crate) fn has_any_near_source_stockpile(
    proximity_radius: f32,
    deposit_pos: Vec2,
    demand_swarm: SwarmId,
    stockpiles: &Query<SourceStockpileCapacity>,
    planned: &Query<(&PlannedStructure, &Transform, Option<&OwnerSwarm>)>,
    newly_planned: &[Vec2],
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> bool {
    if has_usable_built_source_stockpile(
        proximity_radius,
        deposit_pos,
        demand_swarm,
        stockpiles,
        swarms,
    ) {
        return true;
    }
    if planned.iter().any(|(p, t, owner)| {
        p.kind == PlannedKind::SourceStockpile
            && stockpile_owned_by(owner, demand_swarm, swarms)
            && t.translation.truncate().distance(deposit_pos) <= proximity_radius
    }) {
        return true;
    }
    newly_planned
        .iter()
        .any(|pos| pos.distance(deposit_pos) <= proximity_radius)
}

fn find_source_stockpile_placement_for_demand_accepting(
    deposit: &ResourceDeposit,
    deposit_pos: Vec2,
    demand_swarm: SwarmId,
    (grid, held): (&IntentGrid, &HeldGroundRules),
    obstacles: &[Obstacle],
    swarm_origin: Option<Vec2>,
    accepts: impl FnMut(Vec2) -> bool,
) -> Option<Vec2> {
    let mut gather_cells = Vec::new();
    let mut build_worlds = Vec::new();
    for (cell, intent_cell) in grid.iter_active_cells() {
        if intent_cell.has(IntentKind::Gather)
            && intent_cell.has_owned(IntentKind::Gather, demand_swarm)
            && held.is_live_ground(cell, demand_swarm)
        {
            gather_cells.push(cell);
        }
        if intent_cell.has(IntentKind::Build)
            && intent_cell.has_owned(IntentKind::Build, demand_swarm)
        {
            build_worlds.push(get_world_from_zone(cell));
        }
    }
    let haul_direction = compute_haul_direction(deposit_pos, &build_worlds, swarm_origin);
    find_deposit_source_stockpile_placement(
        deposit_pos,
        deposit.radius,
        &gather_cells,
        obstacles,
        haul_direction,
        accepts,
    )
}

pub(crate) fn find_deposit_source_stockpile_placement(
    deposit_pos: Vec2,
    deposit_radius: f32,
    gather_cells: &[IVec2],
    obstacles: &[Obstacle],
    haul_direction: Vec2,
    accepts: impl FnMut(Vec2) -> bool,
) -> Option<Vec2> {
    crate::nanobot::placement::find_source_stockpile_placement_accepting(
        deposit_pos,
        gather_cells,
        obstacles,
        haul_direction,
        source_stockpile_ring_radius(deposit_radius),
        SOURCE_STOCKPILE_PLACEMENT_COUNT,
        SOURCE_STOCKPILE_JITTER_AMPLITUDE,
        SOURCE_STOCKPILE_FOOTPRINT_RADIUS,
        SOURCE_STOCKPILE_PADDING,
        accepts,
    )
}

/// For each unique deposit that has at least one Worker with a
/// [`GatherAssignment`], ensure a Planned Source Stockpile
/// exists within the configured source proximity radius of the
/// deposit.
///
/// The demand system is the "Gather intent asks for a Source
/// Stockpile" half of the issue #23 contract. A Worker that
/// arrives at a deposit with no usable built Source Stockpile
/// pauses extraction. An open reachable plan lets the Worker
/// yield its Gather assignment and become available for
/// construction. Once the planned structure
/// promotes to a completed [`Stockpile`], the gather arrive
/// system sees the usable Source Stockpile and the Worker
/// resumes extraction.
///
/// The demand system is "demand-driven" rather than
/// "intent-driven": a Planned Source Stockpile is only created
/// when a Worker is actually assigned to the deposit, not
/// when Gather paint is applied. This matches the acceptance
/// criterion "no completed Source Stockpile appears
/// instantly from Gather paint alone" -- the visible result
/// of painting Gather intent is a planned structure, not a
/// completed stockpile, and it only appears once a Worker has
/// been routed to the deposit.
///
/// The "reused" half of the contract: if a planned Source
/// Stockpile already exists within proximity, the demand
/// system does not plan another. Two Workers assigned to the
/// same deposit (or to two deposits in the same area) share
/// the single planned structure. The reuse check accounts
/// for two sources of "existing" planned structures: the
/// live ECS query (structures spawned on a previous tick)
/// and a local set of positions planned on this same tick
/// (Bevy [`Commands`] are deferred, so a planned structure
/// spawned earlier in this tick is not yet visible to the
/// query but is still "real" for the reuse check). See
/// [`has_any_near_source_stockpile`] for the full-stockpile
/// expansion half of the contract.
///
/// ## Placement (issue #24)
///
/// The position of a new planned structure is chosen by
/// [`find_source_stockpile_placement`]. See that function
/// and the `nanobot::placement` module docs for the full
/// algorithm; in short, candidates are generated on a ring
/// at [`source_stockpile_ring_radius`] from the
/// deposit, jittered deterministically, filtered by
/// Gather-Zone containment and overlap (with
/// [`SOURCE_STOCKPILE_PADDING`]), and scored by alignment
/// with the expected haul direction. Every deposit's work
/// ring counts as an obstacle, so a Source Stockpile leaves
/// all Work Positions open. When every candidate
/// is rejected, no planned structure is created and the
/// demand is retried on a later tick.
///
/// Ownership: the assignment's `demand_swarm` selects the matching
/// [`Swarm`] entity, which is stamped as [`OwnerSwarm`] on the plan. The
/// promotion path preserves that owner on the completed Stockpile.
#[allow(clippy::too_many_arguments)]
pub fn source_stockpile_demand_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    access: super::construction_access::ConstructionAccess,
    structure_sprites: Res<StructureSprites>,
    gather_assignments: Query<(&GatherAssignment, &SwarmMember), Without<SpareGathering>>,
    deposits: Query<(&ResourceDeposit, &Transform)>,
    stockpiles: Query<SourceStockpileCapacity>,
    planned: Query<(&PlannedStructure, &Transform, Option<&OwnerSwarm>)>,
    facility_obstacles: Query<&Transform, With<crate::nanobot::production::ProductionFacility>>,
    terminal_obstacles: Query<
        (&Transform, Has<crate::nanobot::Filament>),
        crate::nanobot::power::ChargerOrPowerStructure,
    >,
    swarms: Query<(Entity, &SwarmId, &Transform), With<Swarm>>,
    swarm_ids: Query<&SwarmId, With<Swarm>>,
    grid: Res<IntentGrid>,
    held: HeldGroundRules,
) {
    let mut access_layout = access.snapshot();
    let swarm_by_id: std::collections::HashMap<SwarmId, (Entity, Vec2)> = swarms
        .iter()
        .map(|(entity, id, transform)| (*id, (entity, transform.translation.truncate())))
        .collect();
    let mut deposits_seen: std::collections::HashMap<Entity, SwarmId> =
        std::collections::HashMap::new();
    for (assignment, swarm_member) in &gather_assignments {
        deposits_seen
            .entry(assignment.deposit)
            .or_insert(swarm_member.0);
    }
    // Positions of Planned Source Stockpiles planned earlier
    // in this tick. The placement algorithm treats them as
    // obstacles so two deposits processed in the same tick
    // share a single planned structure (Bevy `Commands` are
    // deferred, so the live `planned` query cannot see the
    // in-tick spawns yet).
    let mut newly_planned_positions: Vec<Vec2> = Vec::new();
    for (deposit_entity, demand_swarm) in deposits_seen {
        let Ok((deposit, deposit_transform)) = deposits.get(deposit_entity) else {
            continue;
        };
        let deposit_pos = deposit_transform.translation.truncate();
        if has_any_near_source_stockpile(
            tuning.logistics.source_proximity_radius,
            deposit_pos,
            demand_swarm,
            &stockpiles,
            &planned,
            &newly_planned_positions,
            &swarm_ids,
        ) {
            continue;
        }
        // Reserve each deposit with the Workers on its Work Positions, and
        // scaled structure rectangles, including structures planned earlier
        // in this tick.
        let mut obstacles: Vec<Obstacle> = Vec::new();
        obstacles.extend(deposits.iter().map(|(deposit, t)| {
            Obstacle::deposit(
                t.translation.truncate(),
                deposit_work_ring_radius(deposit.radius),
            )
        }));
        obstacles.extend(stockpiles.iter().map(|(_, t, ..)| Obstacle::structure(t)));
        obstacles.extend(planned.iter().map(|(plan, t, _)| {
            super::placement::placement_obstacle(t, plan.kind == PlannedKind::Filament)
        }));
        obstacles.extend(facility_obstacles.iter().map(Obstacle::structure));
        obstacles.extend(
            terminal_obstacles
                .iter()
                .map(|(t, filament)| super::placement::placement_obstacle(t, filament)),
        );
        obstacles.extend(
            newly_planned_positions
                .iter()
                .map(|p| Obstacle::planned(*p)),
        );
        let swarm_origin = swarm_by_id.get(&demand_swarm).map(|(_, pos)| *pos);
        // Find a valid placement for the planned structure.
        // `None` here means every candidate was rejected by
        // the zone / overlap filter; the demand remains
        // unsatisfied and is retried on a later tick.
        let Some(placement_pos) = find_source_stockpile_placement_for_demand_accepting(
            deposit,
            deposit_pos,
            demand_swarm,
            (&grid, &held),
            &obstacles,
            swarm_origin,
            |position| {
                access.placement_status(
                    &access_layout,
                    &grid,
                    demand_swarm,
                    PlannedKind::SourceStockpile,
                    position,
                ) == AccessStatus::Accepted
            },
        ) else {
            continue;
        };
        access_layout.reserve(
            demand_swarm,
            crate::navigation::align_structure(Transform::from_translation(
                placement_pos.extend(0.0),
            )),
        );
        let placement_cell = world_to_cell(placement_pos);
        newly_planned_positions.push(placement_pos);
        let mut entity_commands = commands.spawn((
            PlannedStructure::with_tuning(PlannedKind::SourceStockpile, placement_cell, &tuning),
            planned_visual_components(
                PlannedKind::SourceStockpile,
                &structure_sprites,
                placement_pos,
            ),
        ));
        if let Some((swarm_entity, _)) = swarm_by_id.get(&demand_swarm) {
            entity_commands.insert(OwnerSwarm(*swarm_entity));
        }
    }
}

/// Compute the expected haul direction from `deposit_pos`. The
/// direction is the unit vector from the deposit to the
/// nearest Build-painted cell's world center (in `build_worlds`),
/// with a fallback to `swarm_origin` and a final fallback to a
/// zero vector (no bias). The Build cell wins because the
/// PRD's "expected haul direction should prefer a Build Zone
/// or base/sink direction" rule treats the Build Zone as the
/// primary sink; the swarm origin is the same destination
/// when no Build Zone has been painted yet.
fn compute_haul_direction(
    deposit_pos: Vec2,
    build_worlds: &[Vec2],
    swarm_origin: Option<Vec2>,
) -> Vec2 {
    let nearest = build_worlds
        .iter()
        .min_by(|a, b| {
            deposit_pos
                .distance(**a)
                .partial_cmp(&deposit_pos.distance(**b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .copied();
    if let Some(target) = nearest {
        let delta = target - deposit_pos;
        if delta.length() > f32::EPSILON {
            return delta.normalize();
        }
    }
    if let Some(origin) = swarm_origin {
        let delta = origin - deposit_pos;
        if delta.length() > f32::EPSILON {
            return delta.normalize();
        }
    }
    // No Build cell, no swarm origin, or both are
    // coincident with the deposit: the haul direction is
    // unknown, so the placement algorithm falls back to its
    // angle-index tie-breaker.
    Vec2::ZERO
}

/// For each idle Worker with no in-flight gather or carry work, pick
/// a Gather cell through the autonomy scoring from issue #6 and
/// assign the closest deposit in that cell. The (cell, Gather) soft
/// work slot is occupied so future assignees see the cell as busier.
#[allow(clippy::type_complexity)]
pub fn worker_gather_assignment_system(
    mut commands: Commands,
    grid: Res<IntentGrid>,
    mut slots: ResMut<SoftWorkSlots>,
    workers: Query<
        (Entity, &Transform, &Commitment, &NanobotType, &SwarmMember),
        (
            With<Nanobot>,
            Without<GatherAssignment>,
            Without<ExtractProgress>,
            Without<ReturningToStockpile>,
            Without<DirectMovementComponent>,
            Without<WorkerLoad>,
        ),
    >,
    deposits: Query<(Entity, &ResourceDeposit, &Transform)>,
) {
    // Snapshot the slot counts once per tick so the scoring
    // function reads a consistent view while we mutate the
    // resource below.
    let slots_snapshot = slots.clone();
    for (entity, transform, commitment, nanobot_type, swarm_member) in &workers {
        if *nanobot_type != NanobotType::Worker {
            continue;
        }
        if *commitment != Commitment::Idle {
            continue;
        }

        let worker_pos = transform.translation.truncate();
        let Some(candidate) = best_candidate(
            &grid,
            NanobotType::Worker,
            *commitment,
            worker_pos,
            &slots_snapshot,
            ZONE_BLOCK_SIZE,
            &[IntentKind::Gather],
            swarm_member.0,
        ) else {
            continue;
        };
        if candidate.kind != IntentKind::Gather {
            continue;
        }

        let Some(deposit_entity) = find_nearest_deposit_in_cell(
            candidate.cell,
            ResourceKind::Minerals,
            worker_pos,
            &deposits,
        ) else {
            // No deposit in the painted cell. The Gather Zone
            // still stands (it persists across depletion), so the
            // worker stays idle. A refill on this cell will be
            // picked up on a later tick.
            continue;
        };

        let Ok((_, deposit, deposit_transform)) = deposits.get(deposit_entity) else {
            continue;
        };

        slots.occupy(candidate.cell, IntentKind::Gather);
        commands.entity(entity).insert((
            GatherAssignment::from_paint(candidate.cell, deposit_entity),
            InteractionRegion::deposit(deposit_transform, deposit.radius)
                .within_cell(candidate.cell)
                .movement_from(worker_pos),
        ));
    }
}

/// Detect a worker that has arrived at its assigned deposit and
/// start the extraction phase. The `Without<ExtractProgress>` filter
/// makes arrival idempotent -- the same tick cannot fire twice.
///
/// A Worker does not start extracting until it reserves capacity in a
/// usable reachable built Source Stockpile. If no such stockpile exists,
/// the worker stays put; the
/// [`source_stockpile_demand_system`] has already (or will on a
/// subsequent tick) planned a Source Stockpile, and the planned
/// structure's claim system will route a worker -- often this
/// same worker once it is the only idle one -- to build it.
///
/// The `Without<PlannedStructureClaim>` and
/// `Without<PlannedStructureProgress>` filters ensure the
/// arrive system does not interfere with a worker that has
/// been claimed to build a nearby planned Source Stockpile;
/// the planned structure's own arrive/work systems handle
/// that worker's state machine.
///
/// When the worker is not at the deposit (for example, after
/// completing a build and walking back) the system re-issues
/// a [`DirectMovementComponent`] pointing at the deposit so
/// the movement system routes it there. This is the "resume
/// extraction after the Source Stockpile exists" half of the
/// contract.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn worker_gather_arrive_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    grid: Res<IntentGrid>,
    navigation: Res<Navigation>,
    clock: Option<Res<super::AllocationClock>>,
    mut workers: Query<
        (
            Entity,
            &Transform,
            &GatherAssignment,
            &SwarmMember,
            Option<&mut super::RegionalLease>,
            Option<(&SpareGathering, &LogisticsReservation)>,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            With<GatherAssignment>,
            Without<DirectMovementComponent>,
            Without<ExtractProgress>,
            Without<PlannedStructureClaim>,
            Without<PlannedStructureProgress>,
        ),
    >,
    deposits: Query<(&ResourceDeposit, &Transform)>,
    stockpiles: GatherStockpiles,
    swarms: Query<&SwarmId, With<Swarm>>,
    sites: GatherSites,
    reservations: Query<(Entity, &LogisticsReservation)>,
    identities: Query<&super::CombatIdentity>,
    extracting: Query<&GatherAssignment, (With<Nanobot>, With<ExtractProgress>)>,
    held: HeldGroundRules,
    mut ordered: Local<Vec<(u64, Entity)>>,
) {
    let drop_offs = DropOffs {
        stockpiles: &stockpiles,
        sites: &sites,
        swarms: &swarms,
    };
    let mut same_tick_sources = std::collections::HashMap::<Entity, u32>::new();
    let mut same_tick_destinations = std::collections::HashMap::<Entity, u32>::new();
    let mut occupied_positions = std::collections::HashMap::<Entity, u32>::new();
    for assignment in &extracting {
        *occupied_positions.entry(assignment.deposit).or_default() += 1;
    }
    ordered.clear();
    ordered.extend(workers.iter().map(|(entity, ..)| {
        (
            super::combat_key(entity, identities.get(entity).ok()),
            entity,
        )
    }));
    ordered.sort_unstable();
    for &(_, entity) in &*ordered {
        let Ok((_, transform, assignment, swarm_member, lease, claim)) = workers.get_mut(entity)
        else {
            continue;
        };
        let release = |commands: &mut Commands| {
            if claim.is_some() {
                transition_worker_to_carrying(commands, entity, 0);
            } else {
                commands.entity(entity).remove::<GatherAssignment>();
            }
        };
        if !assignment.has_paint_support(&grid, swarm_member.0) {
            release(&mut commands);
            continue;
        }
        let Ok((deposit, deposit_transform)) = deposits.get(assignment.deposit) else {
            release(&mut commands);
            continue;
        };
        if !held.holds_deposit(swarm_member.0, deposit_transform.translation.truncate()) {
            release(&mut commands);
            continue;
        }
        let source_reserved =
            reserved_source_amount(&reservations, assignment.deposit, claim.map(|_| entity))
                .saturating_add(
                    same_tick_sources
                        .get(&assignment.deposit)
                        .copied()
                        .unwrap_or(0),
                );
        let source_available = deposit.amount.saturating_sub(source_reserved);
        if source_available == 0 {
            release(&mut commands);
            continue;
        }

        let worker_pos = transform.translation.truncate();
        let region = assignment.interaction(deposit_transform, deposit.radius);
        if !region.contains(worker_pos) {
            commands
                .entity(entity)
                .insert(region.movement_from(worker_pos));
            continue;
        }
        let occupied = occupied_positions.entry(assignment.deposit).or_default();
        if *occupied >= tuning.logistics.deposit_work_positions {
            release(&mut commands);
            continue;
        }

        let area = DropOffArea::for_deposit(
            deposit_transform.translation.truncate(),
            deposit.radius,
            &tuning,
        );
        if let Some((_, claim)) = claim {
            let Some(drop_off) =
                drop_offs.get(claim.destination, deposit.kind, swarm_member.0, Some(area))
            else {
                release(&mut commands);
                continue;
            };
            let other_claims =
                reserved_destination_capacity(&reservations, claim.destination, Some(entity));
            if drop_off.room.saturating_sub(other_claims) < claim.destination_remaining {
                release(&mut commands);
                continue;
            }
            match navigation.query_connectivity(
                worker_pos,
                RouteGoal::Interaction(InteractionRegion::structure(drop_off.transform)),
            ) {
                ConnectivityStatus::Connected { .. } => {
                    *occupied += 1;
                    commands.entity(entity).insert((
                        ExtractProgress::default(),
                        super::MaterialWorkProgress::default(),
                        Cargo::empty(deposit.kind),
                    ));
                }
                ConnectivityStatus::Pending => {}
                ConnectivityStatus::Unreachable => release(&mut commands),
            }
            continue;
        }
        let (destination, pending_navigation) = find_reachable_drop_off(
            deposit.kind,
            worker_pos,
            swarm_member.0,
            1,
            &navigation,
            drop_offs,
            &identities,
            area,
            |destination, room| {
                room.saturating_sub(
                    reserved_destination_capacity(&reservations, destination, None).saturating_add(
                        same_tick_destinations
                            .get(&destination)
                            .copied()
                            .unwrap_or(0),
                    ),
                )
            },
        );
        let Some((destination, destination_available)) = destination else {
            if pending_navigation {
                continue;
            }
            let deposit_pos = deposit_transform.translation.truncate();
            let mut waiting_for_plan = false;
            let mut can_build_source = false;
            for (_, plan, transform, owner) in &sites {
                let serves_deposit = plan.cell == assignment.cell
                    || transform.translation.truncate().distance(deposit_pos)
                        <= tuning.logistics.source_proximity_radius;
                if plan.kind != PlannedKind::SourceStockpile
                    || !serves_deposit
                    || !stockpile_owned_by(owner, swarm_member.0, &swarms)
                {
                    continue;
                }
                match navigation.query_connectivity(
                    worker_pos,
                    RouteGoal::Interaction(InteractionRegion::structure(transform)),
                ) {
                    ConnectivityStatus::Connected { .. } if plan.can_accept_worker() => {
                        can_build_source = true;
                        break;
                    }
                    ConnectivityStatus::Connected { .. } | ConnectivityStatus::Pending => {
                        waiting_for_plan = true;
                    }
                    ConnectivityStatus::Unreachable => {}
                }
            }
            if can_build_source {
                commands
                    .entity(entity)
                    .remove::<GatherAssignment>()
                    .remove::<crate::nanobot::RegionalLease>();
            } else if waiting_for_plan && let (Some(mut lease), Some(clock)) = (lease, &clock) {
                lease.defer_no_progress_expiry(
                    clock.tick(),
                    tuning.autonomy.lease_no_progress_ttl_ticks,
                );
            }
            continue;
        };
        let amount = tuning
            .logistics
            .worker_carry_capacity
            .min(source_available)
            .min(destination_available);
        *same_tick_sources.entry(assignment.deposit).or_default() += amount;
        *same_tick_destinations.entry(destination).or_default() += amount;
        *occupied += 1;
        commands.entity(entity).insert((
            ExtractProgress::default(),
            super::MaterialWorkProgress::default(),
            Cargo::empty(deposit.kind),
            LogisticsReservation::new(assignment.deposit, destination, deposit.kind, amount),
        ));
    }
}

/// Drain one mineral from the assigned deposit after each material-work
/// interval while the worker is at the deposit and the load is not
/// full. When the load is full or the deposit empties (or
/// disappears), transition the worker to Carrying.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn worker_gather_extract_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    grid: Res<IntentGrid>,
    navigation: Res<Navigation>,
    mut workers: Query<
        (
            Entity,
            &mut ExtractProgress,
            &Transform,
            &GatherAssignment,
            &mut Cargo,
            &mut LogisticsReservation,
            &SwarmMember,
            &mut super::MaterialWorkProgress,
            Option<&mut super::RegionalLease>,
        ),
        (With<Nanobot>, Without<super::WorkBlocked>),
    >,
    mut deposits: Query<(&mut ResourceDeposit, &Transform)>,
    mut ledger: ResMut<ResourceLedger>,
    mut counters: Option<ResMut<BattleCounters>>,
    held: HeldGroundRules,
) {
    for (
        entity,
        mut progress,
        transform,
        assignment,
        mut cargo,
        mut reservation,
        swarm,
        mut work,
        lease,
    ) in &mut workers
    {
        if reservation.is_added() {
            continue;
        }
        if cargo.amount >= reservation.amount
            || cargo.amount >= tuning.logistics.worker_carry_capacity
            || reservation.source_remaining == 0
            || !assignment.has_paint_support(&grid, swarm.0)
        {
            reservation.source_remaining = 0;
            reservation.destination_remaining = cargo.amount;
            transition_worker_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }
        let Ok((mut deposit, deposit_transform)) = deposits.get_mut(assignment.deposit) else {
            reservation.source_remaining = 0;
            reservation.destination_remaining = cargo.amount;
            transition_worker_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        };
        if !held.holds_deposit(swarm.0, deposit_transform.translation.truncate()) {
            reservation.source_remaining = 0;
            reservation.destination_remaining = cargo.amount;
            transition_worker_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }
        let region = assignment.interaction(deposit_transform, deposit.radius);
        let position = transform.translation.truncate();
        if !region.contains(position) {
            work.reset();
            if matches!(
                navigation.query_connectivity(position, RouteGoal::Interaction(region)),
                ConnectivityStatus::Unreachable
            ) {
                reservation.source_remaining = 0;
                reservation.destination_remaining = cargo.amount;
                commands.entity(entity).remove::<DirectMovementComponent>();
                transition_worker_to_carrying(&mut commands, entity, cargo.amount);
                continue;
            }
            commands
                .entity(entity)
                .insert(region.movement_from(position));
            continue;
        }
        let actual = tuning
            .logistics
            .worker_extract_per_pulse
            .min(deposit.amount)
            .min(reservation.source_remaining)
            .min(
                tuning
                    .logistics
                    .worker_carry_capacity
                    .saturating_sub(cargo.amount),
            );
        if actual > 0
            && let Some(mut lease) = lease
        {
            lease.record_work();
        }
        if !work.completes_unit(tuning.logistics.material_work_ticks) {
            continue;
        }
        if actual == 0 {
            reservation.source_remaining = 0;
            reservation.destination_remaining = cargo.amount;
            transition_worker_to_carrying(&mut commands, entity, cargo.amount);
            continue;
        }
        cargo.amount += actual;
        progress.collected = cargo.amount;
        deposit.amount -= actual;
        reservation.source_remaining -= actual;
        ledger.extract_for(swarm.0, deposit.kind, actual);
        if let Some(counters) = counters.as_deref_mut() {
            let painted = assignment.painted
                || painted_gather_regions(&grid, swarm.0, *deposit_transform, deposit.radius)
                    .next()
                    .is_some();
            counters.record(
                swarm.0,
                BattleEvent::Gathered {
                    amount: actual,
                    deposit: assignment.deposit,
                    painted,
                },
            );
        }
    }
}

pub(super) fn transition_worker_to_carrying(commands: &mut Commands, entity: Entity, amount: u32) {
    commands
        .entity(entity)
        .remove::<ExtractProgress>()
        .remove::<super::MaterialWorkProgress>()
        .remove::<GatherAssignment>();
    if amount == 0 {
        commands
            .entity(entity)
            .remove::<(Cargo, LogisticsReservation, SpareGathering)>();
    }
}

/// Keep loaded Workers routed to reachable, compatible stockpiles. A pending
/// route preserves the current claim; a confirmed invalid destination releases
/// capacity while the Worker retains its cargo and searches for a replacement.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn worker_gather_reroute_system(
    mut commands: Commands,
    navigation: Res<Navigation>,
    tuning: Res<Tuning>,
    workers: Query<
        (
            Entity,
            &Transform,
            &Cargo,
            &SwarmMember,
            &LogisticsReservation,
            &NanobotType,
        ),
        (With<Nanobot>, Without<ExtractProgress>),
    >,
    deposits: Query<(&ResourceDeposit, &Transform)>,
    stockpiles: GatherStockpiles,
    sites: GatherSites,
    swarms: Query<&SwarmId, With<Swarm>>,
    reservations: Query<(Entity, &LogisticsReservation)>,
    identities: Query<&super::CombatIdentity>,
    mut ordered: Local<Vec<(u64, Entity)>>,
) {
    let drop_offs = DropOffs {
        stockpiles: &stockpiles,
        sites: &sites,
        swarms: &swarms,
    };
    let mut same_tick_claims = std::collections::HashMap::new();
    ordered.clear();
    ordered.extend(
        workers
            .iter()
            .filter(|(_, _, cargo, _, _, kind)| cargo.amount > 0 && **kind == NanobotType::Worker)
            .map(|(entity, ..)| {
                (
                    super::combat_key(entity, identities.get(entity).ok()),
                    entity,
                )
            }),
    );
    ordered.sort_unstable();
    for &(_, entity) in &*ordered {
        let Ok((_, transform, cargo, swarm_member, reservation, _)) = workers.get(entity) else {
            continue;
        };
        let current = drop_offs
            .get(reservation.destination, cargo.kind, swarm_member.0, None)
            .filter(|drop_off| {
                reservation.destination_remaining > 0
                    && drop_off.room.saturating_sub(reserved_destination_capacity(
                        &reservations,
                        reservation.destination,
                        Some(entity),
                    )) >= reservation.destination_remaining.min(cargo.amount)
            });
        if let Some(current) = current {
            match navigation.query_connectivity(
                transform.translation.truncate(),
                RouteGoal::Interaction(InteractionRegion::structure(current.transform)),
            ) {
                ConnectivityStatus::Connected { .. } | ConnectivityStatus::Pending => continue,
                ConnectivityStatus::Unreachable => {}
            }
        }
        let replacement = find_nearest_drop_off(
            drop_offs,
            cargo.kind,
            transform.translation.truncate(),
            swarm_member.0,
            cargo.amount,
            (reservation.destination_remaining > 0).then_some(reservation.destination),
            &identities,
            DropOffArea::of(reservation.source, &deposits, &tuning),
            |destination, room| {
                room.saturating_sub(
                    reserved_destination_capacity(&reservations, destination, Some(entity))
                        .saturating_add(same_tick_claims.get(&destination).copied().unwrap_or(0)),
                )
            },
            |destination_transform| {
                matches!(
                    navigation.query_connectivity(
                        transform.translation.truncate(),
                        RouteGoal::Interaction(InteractionRegion::structure(destination_transform))
                    ),
                    ConnectivityStatus::Connected { .. }
                )
            },
        );
        let Some((destination, available)) = replacement else {
            let mut released = *reservation;
            released.destination_remaining = 0;
            commands
                .entity(entity)
                .insert(released)
                .remove::<ReturningToStockpile>()
                .remove::<DirectMovementComponent>();
            continue;
        };
        let claim = cargo.amount.min(available);
        *same_tick_claims.entry(destination.entity).or_default() += claim;
        let mut redirected = *reservation;
        redirected.destination = destination.entity;
        redirected.destination_remaining = claim;
        commands.entity(entity).insert((
            redirected,
            ReturningToStockpile {
                stockpile: destination.entity,
            },
            InteractionRegion::structure(destination.transform)
                .movement_from(transform.translation.truncate()),
        ));
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn worker_gather_carry_assign_system(
    mut commands: Commands,
    navigation: Res<Navigation>,
    workers: Query<
        (
            Entity,
            &Transform,
            &WorkerLoad,
            &SwarmMember,
            Option<&LogisticsReservation>,
            &NanobotType,
        ),
        (
            With<Nanobot>,
            With<WorkerLoad>,
            Without<ReturningToStockpile>,
            Without<ExtractProgress>,
        ),
    >,
    stockpiles: GatherStockpiles,
    sites: GatherSites,
    swarms: Query<&SwarmId, With<Swarm>>,
    reservations: Query<(Entity, &LogisticsReservation)>,
    identities: Query<&super::CombatIdentity>,
    mut ordered: Local<Vec<(u64, Entity)>>,
) {
    let drop_offs = DropOffs {
        stockpiles: &stockpiles,
        sites: &sites,
        swarms: &swarms,
    };
    let mut same_tick_claims = std::collections::HashMap::new();
    ordered.clear();
    ordered.extend(
        workers
            .iter()
            .filter(|(_, _, cargo, _, _, kind)| cargo.amount > 0 && **kind == NanobotType::Worker)
            .map(|(entity, ..)| {
                (
                    super::combat_key(entity, identities.get(entity).ok()),
                    entity,
                )
            }),
    );
    ordered.sort_unstable();
    for &(_, entity) in &*ordered {
        let Ok((_, transform, load, swarm_member, reservation, _)) = workers.get(entity) else {
            continue;
        };
        let selected = if let Some(reservation) = reservation {
            drop_offs
                .get(reservation.destination, load.kind, swarm_member.0, None)
                .filter(|drop_off| {
                    reservation.destination_remaining > 0
                        && drop_off
                            .room
                            .saturating_sub(reserved_destination_capacity(
                                &reservations,
                                reservation.destination,
                                Some(entity),
                            ))
                            .saturating_sub(
                                same_tick_claims
                                    .get(&reservation.destination)
                                    .copied()
                                    .unwrap_or_default(),
                            )
                            >= reservation.destination_remaining.min(load.amount)
                })
                .map(|drop_off| (drop_off.entity, drop_off.transform, None))
        } else {
            find_nearest_drop_off(
                drop_offs,
                load.kind,
                transform.translation.truncate(),
                swarm_member.0,
                load.amount,
                None,
                &identities,
                None,
                |destination, room| {
                    room.saturating_sub(
                        reserved_destination_capacity(&reservations, destination, Some(entity))
                            .saturating_add(
                                same_tick_claims.get(&destination).copied().unwrap_or(0),
                            ),
                    )
                },
                |destination_transform| {
                    matches!(
                        navigation.query_connectivity(
                            transform.translation.truncate(),
                            RouteGoal::Interaction(InteractionRegion::structure(
                                destination_transform
                            ))
                        ),
                        ConnectivityStatus::Connected { .. }
                    )
                },
            )
            .map(|(destination, available)| {
                (
                    destination.entity,
                    destination.transform,
                    Some(load.amount.min(available)),
                )
            })
        };
        let Some((stockpile_entity, stockpile_transform, new_claim)) = selected else {
            continue;
        };
        if let Some(claim) = new_claim {
            *same_tick_claims.entry(stockpile_entity).or_default() += claim;
            let mut reservation =
                LogisticsReservation::new(entity, stockpile_entity, load.kind, claim);
            reservation.source_remaining = 0;
            commands.entity(entity).insert(reservation);
        }
        commands.entity(entity).insert((
            ReturningToStockpile {
                stockpile: stockpile_entity,
            },
            InteractionRegion::structure(stockpile_transform)
                .movement_from(transform.translation.truncate()),
        ));
    }
}

/// Drop the worker's carry into the stockpile when the worker has
/// arrived. The movement system removes [`DirectMovementComponent`]
/// when the bot stops, which is the trigger this system waits for.
#[allow(clippy::type_complexity)]
pub fn worker_gather_delivery_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut workers: Query<
        (
            Entity,
            &Transform,
            &mut WorkerLoad,
            &ReturningToStockpile,
            Option<&mut LogisticsReservation>,
            &SwarmMember,
            &NanobotType,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            With<ReturningToStockpile>,
            Without<DirectMovementComponent>,
            Without<ExtractProgress>,
        ),
    >,
    mut stockpiles: Query<
        (
            Entity,
            &'static mut Stockpile,
            &'static Transform,
            Option<&'static StockpileRole>,
            Option<&'static OwnerSwarm>,
            Option<&'static SupportCondition>,
        ),
        Without<PlannedStructure>,
    >,
    mut sites: PlannedSites,
    mut expansion: Option<ResMut<super::expansion_supply::ExpansionHistory>>,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    for (entity, transform, mut load, returning, mut reservation, swarm_member, nanobot_type) in
        &mut workers
    {
        if *nanobot_type != NanobotType::Worker {
            continue;
        }
        let target = returning.stockpile;
        let drop_off = DropOffs {
            stockpiles: &stockpiles.as_readonly(),
            sites: &sites.as_readonly(),
            swarms: &swarms,
        }
        .get(target, load.kind, swarm_member.0, None)
        .map(|drop_off| {
            (
                drop_off.room,
                InteractionRegion::structure(drop_off.transform),
            )
        });
        let Some((room, region)) = drop_off.filter(|&(room, _)| room > 0) else {
            commands.entity(entity).remove::<ReturningToStockpile>();
            if let Some(reservation) = reservation.as_deref_mut() {
                reservation.destination_remaining = 0;
            }
            continue;
        };
        let position = transform.translation.truncate();
        if !region.contains(position) {
            commands
                .entity(entity)
                .insert(region.movement_from(position));
            continue;
        }

        let delivered = load
            .amount
            .min(tuning.logistics.hauler_transfer_per_pulse)
            .min(
                reservation
                    .as_ref()
                    .map_or(u32::MAX, |reservation| reservation.destination_remaining),
            )
            .min(room);
        if let Ok((_, mut stockpile, ..)) = stockpiles.get_mut(target) {
            stockpile.amount += delivered;
            if delivered > 0
                && load.kind == ResourceKind::Minerals
                && let Some(history) = expansion.as_deref_mut()
            {
                history.record_dropoff(swarm_member.0, target, delivered);
            }
        } else if let Ok((_, mut plan, ..)) = sites.get_mut(target) {
            plan.receive_minerals(delivered);
        }
        load.amount -= delivered;
        if let Some(reservation) = reservation.as_deref_mut() {
            reservation.destination_remaining =
                reservation.destination_remaining.saturating_sub(delivered);
        }
        if load.amount > 0
            && reservation
                .as_ref()
                .is_some_and(|reservation| reservation.destination_remaining == 0)
        {
            commands.entity(entity).remove::<ReturningToStockpile>();
        }
        if load.amount == 0 {
            commands
                .entity(entity)
                .remove::<ReturningToStockpile>()
                .remove::<(WorkerLoad, LogisticsReservation, SpareGathering)>();
        }
    }
}

/// Plugin that wires the gather systems into the Update schedule.
/// The chain runs after `move_velocity_system` so the movement
/// system has already pruned arrived bots (which is the trigger the
/// arrive and delivery systems wait for).
///
/// Internal order: assignment -> source stockpile demand ->
/// arrive -> extract -> carry-assign -> delivery. The demand
/// system runs after assignment so it sees the current tick's
/// new assignments and plans a Source Stockpile on the same
/// tick the Worker is routed to the deposit; the planned
/// structure's claim system (in `PlannedStructurePlugin`,
/// registered after this one) then picks up the planned
/// structure for the same tick.
pub struct GatherPlugin;

impl Plugin for GatherPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tuning>().add_systems(
            FixedUpdate,
            (
                source_stockpile_demand_system
                    .before(crate::nanobot::production::production_facility_auto_creation_system),
                worker_gather_arrive_system,
                worker_gather_extract_system,
                worker_gather_reroute_system,
                worker_gather_carry_assign_system,
                worker_gather_delivery_system,
            )
                .chain()
                .after(crate::nanobot::RegionalAllocationSet::Acquire)
                .after(crate::nanobot::NanobotSimulationSet::Movement),
        );
    }
}

#[cfg(test)]
mod tests {
    //! Pure-helper unit tests. The end-to-end contracts
    //! (extraction, delivery, persistence, reactivation) are
    //! covered by `tests/gather_zone_behavior.rs`.

    use super::*;

    #[test]
    fn world_to_cell_finds_the_correct_intent_grid_cell() {
        // ZONE_BLOCK_SIZE is 512. Origin is world (0, 0) which is
        // grid cell (0, 0); small positive offsets are still
        // inside cell (0, 0); the first cell boundary at +512
        // moves into cell (1, 0). Negative offsets floor into
        // negative cells.
        assert_eq!(world_to_cell(Vec2::new(0.0, 0.0)), IVec2::new(0, 0));
        assert_eq!(world_to_cell(Vec2::new(100.0, 100.0)), IVec2::new(0, 0));
        assert_eq!(world_to_cell(Vec2::new(511.99, 0.0)), IVec2::new(0, 0));
        assert_eq!(world_to_cell(Vec2::new(512.0, 0.0)), IVec2::new(1, 0));
        assert_eq!(world_to_cell(Vec2::new(-1.0, 0.0)), IVec2::new(-1, 0));
        assert_eq!(world_to_cell(Vec2::new(100.0, -100.0)), IVec2::new(0, -1));
    }

    #[test]
    fn cell_overlaps_circle_center_inside_cell() {
        // Deposit center in the middle of cell (0, 0); even a
        // tiny radius overlaps. The cell rect is (0, 0) -
        // (512, 512), the center is (256, 256), so the distance
        // to the rect is 0 -- strictly less than any positive
        // radius.
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(256.0, 256.0),
            0.001,
        ));
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(256.0, 256.0),
            100.0,
        ));
    }

    #[test]
    fn cell_overlaps_circle_center_on_cell_boundary() {
        // A deposit center sitting exactly on the boundary
        // between cell (0, 0) and cell (1, 0) is on the edge of
        // both cells. The closest point on cell (0, 0)'s rect to
        // the boundary point is the boundary point itself, so
        // any positive radius overlaps. (This is the case the
        // issue calls out: "even when its center is not in the
        // same intent grid cell as the selected paint" should
        // also cover the boundary case -- the new logic is
        // strictly more permissive than exact cell membership.)
        let boundary = Vec2::new(512.0, 256.0);
        assert!(cell_overlaps_circle(IVec2::new(0, 0), boundary, 0.001));
        assert!(cell_overlaps_circle(IVec2::new(1, 0), boundary, 0.001));
    }

    #[test]
    fn cell_overlaps_circle_center_outside_radius_reaches_in() {
        // Deposit center is in cell (1, 0) but its radius is
        // large enough to reach into cell (0, 0). The closest
        // point on cell (0, 0)'s rect to (768, 256) is (512,
        // 256); the distance is 256. A radius of 300 makes the
        // deposit overlap both cells.
        let center_in_cell_one = Vec2::new(768.0, 256.0);
        assert!(!cell_overlaps_circle(
            IVec2::new(0, 0),
            center_in_cell_one,
            100.0,
        ));
        assert!(!cell_overlaps_circle(
            IVec2::new(0, 0),
            center_in_cell_one,
            255.0,
        ));
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            center_in_cell_one,
            256.0,
        ));
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            center_in_cell_one,
            300.0,
        ));
        // And the deposit's "home" cell still overlaps too.
        assert!(cell_overlaps_circle(
            IVec2::new(1, 0),
            center_in_cell_one,
            100.0,
        ));
    }

    #[test]
    fn cell_overlaps_circle_far_center_does_not_overlap() {
        // Deposit center is in cell (3, 0) with a small radius
        // that does not reach back to cell (0, 0). The closest
        // point on cell (0, 0)'s rect to (1792, 256) is (512,
        // 256); the distance is 1280, well beyond any reasonable
        // radius.
        let far_center = Vec2::new(1792.0, 256.0);
        assert!(!cell_overlaps_circle(IVec2::new(0, 0), far_center, 32.0));
        assert!(!cell_overlaps_circle(IVec2::new(0, 0), far_center, 1279.0));
        assert!(!cell_overlaps_circle(IVec2::new(0, 0), far_center, 1000.0));
    }

    #[test]
    fn cell_overlaps_circle_works_for_negative_cells() {
        // Same shape on the negative side of the origin. Cell
        // (-1, 0) rect is (-512, 0) to (0, 512). A deposit
        // center in cell (-2, 0) at (-768, 256) with a radius
        // that just reaches back into cell (-1, 0) should
        // overlap cell (-1, 0) but not cell (0, 0). The closest
        // point on cell (-1, 0)'s rect to (-768, 256) is
        // (-512, 256); the distance is 256, so radius >= 256
        // overlaps.
        let center = Vec2::new(-768.0, 256.0);
        assert!(!cell_overlaps_circle(IVec2::new(-1, 0), center, 100.0));
        assert!(cell_overlaps_circle(IVec2::new(-1, 0), center, 256.0));
        assert!(cell_overlaps_circle(IVec2::new(-1, 0), center, 300.0));
        // Cell (0, 0) rect is (0, 0) to (512, 512). The closest
        // point on that rect to (-768, 256) is (0, 256); the
        // distance is 768, so no reasonable radius reaches it.
        assert!(!cell_overlaps_circle(IVec2::new(0, 0), center, 700.0));
    }

    #[test]
    fn cell_overlaps_circle_zero_radius_is_point_test() {
        // A zero radius makes the test degenerate to a point:
        // the overlap is true only when the center is inside
        // the cell rect. A center on the cell boundary counts
        // as inside because the rect is half-open in the
        // overlap helper (we use clamp, so the boundary maps
        // to itself).
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(256.0, 256.0),
            0.0,
        ));
        assert!(cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(512.0, 256.0),
            0.0,
        ));
        assert!(!cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(513.0, 256.0),
            0.0,
        ));
        assert!(!cell_overlaps_circle(
            IVec2::new(0, 0),
            Vec2::new(-1.0, 256.0),
            0.0,
        ));
    }
}
