//! Completed Filaments hold ground. Each swarm's Filaments that stand in cells
//! it claims join into networks edge to edge; the network standing in the most
//! cells is live, with ties keeping the incumbent. A Filament outside the live
//! network withers. Held Ground is published after the fixed
//! tick's construction and losses.

use std::collections::BTreeSet;

use bevy::{
    ecs::{change_detection::Tick, system::SystemParam},
    platform::collections::{HashMap, HashSet},
    prelude::*,
};

use super::PlannedStructure;
use super::build::StructureKind;
use super::components::{Swarm, SwarmId};
use super::filament::{EDGE_NEIGHBOURS, Filament, footprint_cells, nav_cell_center};
use super::gather::world_to_cell;
use super::maintenance::SupportCondition;
use super::placement::footprint_claim_cells;
use super::production::OwnerSwarm;
use crate::claim::ClaimGrid;
use crate::navigation::Obstacle;
use crate::tuning::Tuning;

/// A Held Cell's holder and whether the cell is cut off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldCell {
    pub holder: SwarmId,
    pub cut_off: bool,
}

/// Every swarm's Held Cells and live Filaments on the current fixed tick.
#[derive(Resource, Debug, Default, Clone)]
pub struct HeldGround {
    cells: HashMap<IVec2, HeldCell>,
    live: HashSet<Entity>,
    /// Consecutive ticks each withering Filament has withered.
    withering: HashMap<Entity, u32>,
}

impl HeldGround {
    /// Ground in which each listed swarm holds its cell, none of it cut off.
    #[cfg(test)]
    pub(crate) fn from_holders(cells: impl IntoIterator<Item = (IVec2, SwarmId)>) -> Self {
        Self {
            cells: cells
                .into_iter()
                .map(|(cell, holder)| {
                    (
                        cell,
                        HeldCell {
                            holder,
                            cut_off: false,
                        },
                    )
                })
                .collect(),
            ..default()
        }
    }

    /// Ground made of exactly `cells`, cut-off ones included.
    #[cfg(test)]
    pub(crate) fn from_held_cells(cells: impl IntoIterator<Item = (IVec2, HeldCell)>) -> Self {
        Self {
            cells: cells.into_iter().collect(),
            ..default()
        }
    }

    /// The holder of Claim Grid `cell` and whether it is cut off.
    pub fn cell(&self, cell: IVec2) -> Option<HeldCell> {
        self.cells.get(&cell).copied()
    }

    /// Consecutive ticks the Filament `filament` has withered.
    pub(crate) fn withered_ticks(&self, filament: Entity) -> u32 {
        self.withering.get(&filament).copied().unwrap_or_default()
    }

    /// Every Held Cell, in no particular order.
    pub fn cells(&self) -> impl Iterator<Item = (IVec2, HeldCell)> + '_ {
        self.cells.iter().map(|(&cell, &held)| (cell, held))
    }

    pub fn holder(&self, cell: IVec2) -> Option<SwarmId> {
        self.cell(cell).map(|held| held.holder)
    }

    pub fn is_held_by(&self, cell: IVec2, swarm: SwarmId) -> bool {
        self.holder(cell) == Some(swarm)
    }

    /// Whether `swarm` holds any cell.
    pub fn holds_any(&self, swarm: SwarmId) -> bool {
        self.cells.values().any(|held| held.holder == swarm)
    }

    /// Whether `cell` is `swarm`'s live ground: held by it and not cut off.
    pub fn is_live_ground(&self, cell: IVec2, swarm: SwarmId) -> bool {
        self.cell(cell)
            == Some(HeldCell {
                holder: swarm,
                cut_off: false,
            })
    }

    /// `swarm`'s Held Cells with whether each is cut off, by row then column.
    pub fn held_cells(&self, swarm: SwarmId) -> Vec<(IVec2, bool)> {
        let mut cells = self
            .cells
            .iter()
            .filter(|(_, held)| held.holder == swarm)
            .map(|(&cell, held)| (cell, held.cut_off))
            .collect::<Vec<_>>();
        cells.sort_unstable_by_key(|(cell, _)| (cell.y, cell.x));
        cells
    }

    /// Whether completed Filament `filament` is live. A completed Filament
    /// that is not live is withering.
    pub fn is_live(&self, filament: Entity) -> bool {
        self.live.contains(&filament)
    }
}

/// What the rules of building and gathering ask of held ground. Where held
/// ground is not simulated (an app without the Held Ground Plugin) every rule
/// admits.
#[derive(SystemParam)]
pub struct HeldGroundRules<'w> {
    ground: Option<Res<'w, HeldGround>>,
}

impl HeldGroundRules<'_> {
    /// The held ground, where it is simulated.
    pub fn ground(&self) -> Option<&HeldGround> {
        self.ground.as_deref()
    }

    /// Whether held ground changed since this system last ran.
    pub fn is_changed(&self) -> bool {
        self.ground
            .as_ref()
            .is_some_and(|ground| ground.is_changed())
    }

    /// Whether `cell` is `swarm`'s live ground.
    pub fn is_live_ground(&self, cell: IVec2, swarm: SwarmId) -> bool {
        self.ground
            .as_ref()
            .is_none_or(|ground| ground.is_live_ground(cell, swarm))
    }

    /// The cells `swarm` may build on: its live ground where held ground is
    /// simulated, otherwise its claimed cells.
    pub fn live_cells(&self, grid: &crate::claim::ClaimGrid, swarm: SwarmId) -> Vec<IVec2> {
        match self.ground.as_deref() {
            Some(ground) => ground
                .held_cells(swarm)
                .into_iter()
                .filter_map(|(cell, cut_off)| (!cut_off).then_some(cell))
                .collect(),
            None => grid
                .iter_active_cells()
                .filter(|(_, paint)| paint.is_claimed_by(swarm))
                .map(|(cell, _)| cell)
                .collect(),
        }
    }

    /// Whether `swarm` holds `cell`, cut off or not, where Resource Deposits are
    /// worked and Stockpile zones lie. Without simulated held ground a swarm
    /// holds the cells it claims.
    pub fn holds(&self, grid: &crate::claim::ClaimGrid, cell: IVec2, swarm: SwarmId) -> bool {
        match self.ground.as_deref() {
            Some(ground) => ground.is_held_by(cell, swarm),
            None => grid.is_claimed_by(cell, swarm),
        }
    }

    /// The swarms that hold `cell`, cut off or not; without simulated held
    /// ground, the swarms that claim it.
    pub fn holders(&self, grid: &crate::claim::ClaimGrid, cell: IVec2) -> Vec<SwarmId> {
        match self.ground.as_deref() {
            Some(ground) => ground
                .cell(cell)
                .map(|held| held.holder)
                .into_iter()
                .collect(),
            None => grid
                .cell(cell)
                .map(|claims| claims.owners().collect())
                .unwrap_or_default(),
        }
    }

    /// Whether `cell` is held by `swarm`, cut off or not.
    pub fn is_held_by(&self, cell: IVec2, swarm: SwarmId) -> bool {
        self.ground
            .as_ref()
            .is_none_or(|ground| ground.is_held_by(cell, swarm))
    }

    /// Whether every Claim Grid cell under the footprint of `transform` is
    /// held by `swarm`, cut off or not.
    pub fn footprint_is_held(&self, transform: &Transform, swarm: SwarmId) -> bool {
        self.footprint_cells(transform).all(|cell| {
            self.ground
                .as_ref()
                .is_none_or(|ground| ground.is_held_by(cell, swarm))
        })
    }

    /// Whether a completed structure of `kind` with the footprint of
    /// `transform` receives Maintenance from `swarm`: every cell under it is
    /// held. Filaments stand on their own cell's rules.
    pub fn allows_maintenance(
        &self,
        kind: StructureKind,
        transform: &Transform,
        swarm: SwarmId,
    ) -> bool {
        match kind {
            StructureKind::Filament => true,
            StructureKind::Basic => self.footprint_is_held(transform, swarm),
        }
    }

    /// Whether `swarm` holds the cell a Resource Deposit at `position` stands
    /// in: only there do its Workers extract from the deposit and its Gather
    /// Quota count the deposit's Work Positions.
    pub fn holds_deposit(&self, swarm: SwarmId, position: Vec2) -> bool {
        self.ground
            .as_ref()
            .is_none_or(|ground| ground.is_held_by(world_to_cell(position), swarm))
    }

    fn footprint_cells(&self, transform: &Transform) -> impl Iterator<Item = IVec2> + use<> {
        let Obstacle::Rectangle { center, half } = Obstacle::structure(transform) else {
            unreachable!("a structure footprint is a rectangle");
        };
        footprint_claim_cells(center, half)
    }
}

/// The holder of each cell: the previous holder while it still qualifies,
/// otherwise the qualifying swarm with the lowest id.
fn resolve_holders(
    previous: &HashMap<IVec2, HeldCell>,
    qualifying: HashMap<IVec2, BTreeSet<SwarmId>>,
) -> impl Iterator<Item = (IVec2, SwarmId)> {
    qualifying.into_iter().filter_map(|(cell, swarms)| {
        let kept = previous
            .get(&cell)
            .map(|held| held.holder)
            .filter(|holder| swarms.contains(holder));
        Some((cell, kept.or_else(|| swarms.first().copied())?))
    })
}

/// Publish held ground for the structures standing now, so readers see a new
/// session's ground before its first fixed tick.
pub(crate) fn publish_held_ground(world: &mut World) {
    if !world.contains_resource::<HeldGround>() {
        return;
    }
    world.flush();
    world
        .run_system_cached(held_ground_system)
        .expect("held ground publishes");
}

#[allow(clippy::type_complexity)]
#[derive(SystemParam)]
pub(crate) struct GroundInputs<'w, 's> {
    grid: Res<'w, ClaimGrid>,
    swarms: Query<'w, 's, &'static SwarmId, With<Swarm>>,
    filaments: Query<
        'w,
        's,
        (
            Entity,
            &'static Transform,
            &'static OwnerSwarm,
            &'static mut SupportCondition,
        ),
        (With<Filament>, Without<PlannedStructure>),
    >,
    structures: Query<
        'w,
        's,
        (&'static Transform, &'static OwnerSwarm),
        (
            With<SupportCondition>,
            Without<Filament>,
            Without<PlannedStructure>,
        ),
    >,
}

/// Everything [`GroundInputs::compute`] reads, so equal keys give equal ground.
#[derive(PartialEq)]
struct GroundKey {
    /// When held ground last changed: the previous holders and live Filaments.
    ground: Tick,
    claims: u64,
    filaments: Vec<(Entity, Vec2, Vec2, Option<SwarmId>, bool)>,
    structures: Vec<(Vec2, Option<SwarmId>)>,
}

/// The latest computed ground, kept while nothing it was computed from changes: in most
/// ticks no Filament, structure or claim does.
#[derive(Resource, Default)]
pub(crate) struct GroundCache {
    latest: Option<(GroundKey, Computed)>,
    /// The latest tick published this ground and found nothing to change, so another tick
    /// with the same inputs finds nothing either.
    settled: bool,
}

impl GroundCache {
    /// The ground for the inputs as they stand, and whether it is settled.
    fn refresh(
        &mut self,
        ground: &HeldGround,
        changed: Tick,
        inputs: &GroundInputs,
    ) -> (&Computed, bool) {
        let key = inputs.key(changed);
        if self.latest.as_ref().is_none_or(|(known, _)| *known != key) {
            self.settled = false;
            self.latest = Some((key, inputs.compute(ground, &HashSet::new())));
        }
        let (_, computed) = self.latest.as_ref().expect("the ground was computed");
        (computed, self.settled)
    }
}

/// The held cells and live Filaments of one fixed tick.
#[derive(Clone)]
struct Computed {
    cells: HashMap<IVec2, HeldCell>,
    live: HashSet<Entity>,
}

impl GroundInputs<'_, '_> {
    fn key(&self, ground: Tick) -> GroundKey {
        let swarm = |owner: &OwnerSwarm| self.swarms.get(owner.0).ok().copied();
        GroundKey {
            ground,
            claims: self.grid.revision(),
            filaments: self
                .filaments
                .iter()
                .map(|(entity, transform, owner, condition)| {
                    (
                        entity,
                        transform.translation.truncate(),
                        transform.scale.truncate(),
                        swarm(owner),
                        condition.is_operational(),
                    )
                })
                .collect(),
            structures: self
                .structures
                .iter()
                .map(|(transform, owner)| (transform.translation.truncate(), swarm(owner)))
                .collect(),
        }
    }

    fn compute(&self, ground: &HeldGround, removed: &HashSet<Entity>) -> Computed {
        let mut qualifying = HashMap::<IVec2, BTreeSet<SwarmId>>::new();
        for (entity, transform, owner, _) in &self.filaments {
            if !removed.contains(&entity)
                && let Ok(&swarm) = self.swarms.get(owner.0)
            {
                qualifying
                    .entry(cell_of(transform))
                    .or_default()
                    .insert(swarm);
            }
        }
        let mut cells = resolve_holders(&ground.cells, qualifying)
            .map(|(cell, holder)| {
                (
                    cell,
                    HeldCell {
                        holder,
                        cut_off: true,
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        // The cells a swarm both claims and holds: only Filaments standing in
        // them make its networks.
        let claimed: HashMap<IVec2, SwarmId> = cells
            .iter()
            .filter(|&(&cell, held)| {
                self.grid
                    .cell(cell)
                    .is_some_and(|paint| paint.is_claimed_by(held.holder))
            })
            .map(|(&cell, held)| (cell, held.holder))
            .collect();
        let mut structures = HashMap::<IVec2, usize>::new();
        for (transform, owner) in &self.structures {
            let cell = cell_of(transform);
            if self.swarms.get(owner.0).ok() == claimed.get(&cell) && claimed.contains_key(&cell) {
                *structures.entry(cell).or_default() += 1;
            }
        }

        // Filaments by the navigation cell they stand in: two are joined when
        // their navigation cells share an edge.
        let mut wires = HashMap::<(SwarmId, IVec2), (Entity, bool)>::new();
        for (entity, transform, owner, condition) in &self.filaments {
            let Ok(&swarm) = self.swarms.get(owner.0) else {
                continue;
            };
            if !removed.contains(&entity) && claimed.get(&cell_of(transform)) == Some(&swarm) {
                let nav = footprint_cells(transform)
                    .next()
                    .expect("a Filament has a cell");
                wires.insert((swarm, nav), (entity, condition.is_operational()));
            }
        }
        let mut seeds = wires.keys().copied().collect::<Vec<_>>();
        seeds.sort_unstable_by_key(|&(swarm, nav)| (swarm, nav.y, nav.x));
        let mut unvisited = wires.keys().copied().collect::<HashSet<_>>();
        let mut largest = HashMap::<SwarmId, Network>::new();
        for seed in seeds {
            if !unvisited.remove(&seed) {
                continue;
            }
            let swarm = seed.0;
            let mut network = Network::default();
            let mut queue = vec![seed.1];
            while let Some(nav) = queue.pop() {
                let (entity, operational) = wires[&(swarm, nav)];
                let cell = world_to_cell(nav_cell_center(nav));
                network.wires.push((entity, operational, cell));
                network.incumbent |= ground.live.contains(&entity);
                for step in EDGE_NEIGHBOURS {
                    if unvisited.remove(&(swarm, nav + step)) {
                        queue.push(nav + step);
                    }
                }
            }
            let stands = network
                .wires
                .iter()
                .map(|&(.., cell)| cell)
                .collect::<HashSet<_>>();
            network.structures = stands
                .iter()
                .map(|cell| structures.get(cell).copied().unwrap_or(0))
                .sum();
            network.lowest = stands
                .iter()
                .map(|cell| (cell.y, cell.x))
                .min()
                .expect("a network has a Filament");
            network.size = stands.len();
            if largest
                .get(&swarm)
                .is_none_or(|other| network.rank() > other.rank())
            {
                largest.insert(swarm, network);
            }
        }
        let mut live = HashSet::new();
        for network in largest.values() {
            for &(entity, operational, cell) in &network.wires {
                if operational {
                    live.insert(entity);
                    cells.get_mut(&cell).expect("a wire's cell is held").cut_off = false;
                }
            }
        }
        Computed { cells, live }
    }
}

/// A swarm's Filaments joined edge to edge.
#[derive(Default)]
struct Network {
    /// Each Filament, whether it is operational, and the Claim Grid cell it
    /// stands in.
    wires: Vec<(Entity, bool, IVec2)>,
    /// The number of Claim Grid cells its Filaments stand in.
    size: usize,
    incumbent: bool,
    structures: usize,
    lowest: (i32, i32),
}

impl Network {
    fn rank(&self) -> impl Ord {
        (
            self.size,
            self.incumbent,
            self.structures,
            std::cmp::Reverse(self.lowest),
        )
    }
}

fn cell_of(transform: &Transform) -> IVec2 {
    world_to_cell(transform.translation.truncate())
}

/// Refresh Maintenance's view after claim edits, without counting a second tick.
pub(crate) fn refresh_withering_system(
    ground: Res<HeldGround>,
    mut cache: ResMut<GroundCache>,
    mut inputs: GroundInputs,
) {
    let (computed, settled) = cache.refresh(&ground, ground.last_changed(), &inputs);
    if settled {
        return;
    }
    for (entity, _, owner, mut condition) in &mut inputs.filaments {
        if inputs.swarms.get(owner.0).is_ok() {
            let withering = !computed.live.contains(&entity);
            if condition.withering != withering {
                condition.withering = withering;
            }
        }
    }
}

pub(crate) fn held_ground_system(
    mut commands: Commands,
    mut ground: ResMut<HeldGround>,
    tuning: Res<Tuning>,
    mut cache: ResMut<GroundCache>,
    mut inputs: GroundInputs,
) {
    let mut removed = HashSet::new();
    let (next, settled) = cache.refresh(&ground, ground.last_changed(), &inputs);
    if settled {
        return;
    }
    let mut next = next.clone();
    // Expiration can uncover a new largest group. Recompute only when a
    // Filament disappears, and advance the counters once, after the result.
    loop {
        let before = removed.len();
        for (entity, _, owner, _) in &inputs.filaments {
            if inputs.swarms.get(owner.0).is_err() {
                continue;
            }
            if !next.live.contains(&entity)
                && ground.withering.get(&entity).map_or(1, |ticks| ticks + 1)
                    >= tuning.filament.wither_ticks
                && removed.insert(entity)
            {
                commands.entity(entity).despawn();
            }
        }
        if removed.len() == before {
            break;
        }
        next = inputs.compute(&ground, &removed);
    }
    let HeldGround {
        cells,
        live,
        withering,
    } = ground.bypass_change_detection();
    let mut next_live = HashSet::with_capacity(live.len());
    let mut next_withering = HashMap::with_capacity(withering.len());
    for (entity, _, owner, mut condition) in &mut inputs.filaments {
        if inputs.swarms.get(owner.0).is_err() || removed.contains(&entity) {
            continue;
        }
        let is_live = next.live.contains(&entity);
        if condition.withering == is_live {
            condition.withering = !is_live;
        }
        if is_live {
            next_live.insert(entity);
        } else {
            next_withering.insert(entity, withering.get(&entity).map_or(1, |ticks| ticks + 1));
        }
    }
    cache.settled = removed.is_empty()
        && next_withering.is_empty()
        && withering.is_empty()
        && *cells == next.cells
        && *live == next_live;
    *withering = next_withering;
    if *cells != next.cells || *live != next_live {
        *cells = next.cells;
        *live = next_live;
        ground.set_changed();
    }
}

/// Ordering point at the end of each fixed tick: held ground includes the
/// tick's completed, destroyed and collapsed structures.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldGroundSet;

/// Held ground, Growing Cells, and the Filament planning
/// that grows the ground.
pub struct HeldGroundPlugin;

/// A claim whose cell another swarm holds is withdrawn, whoever made it: it
/// would sit pending and sends nobody. The cell is not refused to the swarm's
/// Automatic Claims; it may want it back once the holder loses it.
fn withdraw_claims_on_hostile_held_cells_system(
    ground: Res<HeldGround>,
    mut grid: ResMut<crate::claim::ClaimGrid>,
) {
    let hostile = grid
        .iter_active_cells()
        .flat_map(|(cell, claims)| {
            let holder = ground.holder(cell);
            claims
                .owners()
                .filter(move |&owner| holder.is_some_and(|holder| holder != owner))
                .map(move |owner| (cell, owner))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for (cell, owner) in hostile {
        grid.withdraw(cell, owner);
    }
}

impl Plugin for HeldGroundPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tuning>()
            .init_resource::<HeldGround>()
            .init_resource::<GroundCache>()
            .init_resource::<super::GrowingCells>()
            .init_resource::<super::PendingClaims>()
            .init_resource::<super::AutomaticClaims>()
            .add_systems(
                FixedLast,
                (
                    held_ground_system,
                    withdraw_claims_on_hostile_held_cells_system,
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
                (
                    super::held_ground_buff::held_ground_buff_system,
                    ApplyDeferred,
                )
                    .chain()
                    .after(super::NanobotSimulationSet::Movement)
                    .after(super::structure_lifecycle::StructureGroundSet)
                    .before(super::RegionalAllocationSet::Project)
                    .before(super::NanobotSimulationSet::Combat),
            )
            // Maintenance sees which Filaments this tick's claim edits cut off.
            .add_systems(
                FixedUpdate,
                refresh_withering_system
                    .after(super::structure_lifecycle::StructureGroundSet)
                    .before(super::held_ground_buff::held_ground_buff_system)
                    .before(super::NanobotSimulationSet::Maintenance),
            )
            // Plans exist before planned-structure work reads them.
            .add_systems(
                FixedUpdate,
                super::filament_planning_system
                    .after(super::RegionalAllocationSet::Acquire)
                    .before(super::structure_lifecycle::worker_planned_structure_work_system),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qualifying(entries: &[(IVec2, &[u32])]) -> HashMap<IVec2, BTreeSet<SwarmId>> {
        entries
            .iter()
            .map(|(cell, swarms)| (*cell, swarms.iter().map(|&id| SwarmId(id)).collect()))
            .collect()
    }

    #[test]
    fn a_holder_keeps_its_cell_while_it_qualifies_and_new_cells_go_to_the_lowest_id() {
        let kept = IVec2::new(0, 0);
        let lost = IVec2::new(1, 0);
        let fresh = IVec2::new(2, 0);
        let previous = HashMap::from([
            (
                kept,
                HeldCell {
                    holder: SwarmId(1),
                    cut_off: false,
                },
            ),
            (
                lost,
                HeldCell {
                    holder: SwarmId(1),
                    cut_off: true,
                },
            ),
        ]);
        let holders = resolve_holders(
            &previous,
            qualifying(&[(kept, &[0, 1]), (lost, &[0, 2]), (fresh, &[3, 2])]),
        )
        .collect::<HashMap<_, _>>();
        assert_eq!(holders[&kept], SwarmId(1));
        assert_eq!(holders[&lost], SwarmId(0));
        assert_eq!(holders[&fresh], SwarmId(2));
    }
}
