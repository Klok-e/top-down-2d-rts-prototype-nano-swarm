//! Held ground: the Intent Grid cells each swarm holds through its Root and
//! its Filaments.
//!
//! A Filament is live while it is operational and shares a Power Network with
//! its swarm's operational Root. A cell is held by a swarm whose Root, or one
//! of whose Filaments that is live or has been live, stands in it. A Held Cell
//! is cut off while neither a live Filament nor the operational Root of its
//! holder stands in it. A completed Filament that is not live withers and is
//! removed after `wither_ticks` consecutive ticks. [`HeldGround`] is
//! recomputed at the end of every fixed tick, after the tick's construction
//! and losses, and every reader of held ground uses it.

use std::collections::{BTreeSet, HashMap, HashSet};

use bevy::{ecs::system::SystemParam, prelude::*};

use super::PlannedStructure;
use super::build::StructureKind;
use super::components::{Swarm, SwarmId};
use super::gather::world_to_cell;
use super::maintenance::SupportCondition;
use super::placement::footprint_intent_cells;
use super::power::{Filament, PowerNetworks};
use super::production::OwnerSwarm;
use crate::navigation::Obstacle;
use crate::tuning::Tuning;

/// The Power Station a swarm starts with. It holds its cell, makes the
/// Filaments of its Power Network live, ignores paint, and has `root_health`.
#[derive(Debug, Component, Clone, Copy, Default)]
pub struct Root;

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
    once_live: HashSet<Entity>,
    /// Consecutive ticks each withering Filament has withered.
    withering: HashMap<Entity, u32>,
    /// Cells each swarm has held and lost since it last held them.
    lost: HashSet<(IVec2, SwarmId)>,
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

    /// The holder of Intent Grid `cell` and whether it is cut off.
    pub fn cell(&self, cell: IVec2) -> Option<HeldCell> {
        self.cells.get(&cell).copied()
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

    /// Whether Filament `filament` is or has been live.
    pub fn was_live(&self, filament: Entity) -> bool {
        self.once_live.contains(&filament)
    }

    /// Whether `swarm` held `cell` and has lost it since.
    pub fn was_lost_by(&self, cell: IVec2, swarm: SwarmId) -> bool {
        self.lost.contains(&(cell, swarm))
    }
}

/// What the rules of building and gathering ask of held ground. Where held
/// ground is not simulated (an app without the Power Plugin) every rule
/// admits, as power rules do without Power Networks.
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

    /// Whether every Intent Grid cell under the footprint of `transform` is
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
    /// held. Filaments stand on their own cell's rules, and the Root keeps
    /// its Maintenance whatever its footprint touches.
    pub fn allows_maintenance(
        &self,
        kind: StructureKind,
        transform: &Transform,
        swarm: SwarmId,
    ) -> bool {
        match kind {
            StructureKind::Filament | StructureKind::Root => true,
            StructureKind::Basic => self.footprint_is_held(transform, swarm),
        }
    }

    /// Whether `swarm` holds the cell a Resource Deposit at `position` stands
    /// in: only there do its Workers extract from the deposit and its Gather
    /// paint count the deposit's Work Positions.
    pub fn holds_deposit(&self, swarm: SwarmId, position: Vec2) -> bool {
        self.ground
            .as_ref()
            .is_none_or(|ground| ground.is_held_by(world_to_cell(position), swarm))
    }

    fn footprint_cells(&self, transform: &Transform) -> impl Iterator<Item = IVec2> + use<> {
        let Obstacle::Rectangle { center, half } = Obstacle::structure(transform) else {
            unreachable!("a structure footprint is a rectangle");
        };
        footprint_intent_cells(center, half)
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
    if !world.contains_resource::<HeldGround>() || !world.contains_resource::<PowerNetworks>() {
        return;
    }
    world.flush();
    world
        .run_system_cached(super::power::power_network_system)
        .expect("power networks publish");
    world
        .run_system_cached(held_ground_system)
        .expect("held ground publishes");
}

type RootsQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Transform,
        &'static OwnerSwarm,
        &'static SupportCondition,
    ),
    (With<Root>, Without<PlannedStructure>),
>;

type RootEntry<'a> = (Entity, &'a Transform, &'a OwnerSwarm, &'a SupportCondition);

/// The Roots standing now, in stable entity order.
fn sorted_roots<'a>(roots: impl Iterator<Item = RootEntry<'a>>) -> Vec<RootEntry<'a>> {
    let mut roots = roots.collect::<Vec<_>>();
    roots.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    roots
}

/// The operational Root each swarm's Filaments must reach to be live.
fn operational_roots(
    roots: &[RootEntry<'_>],
    swarms: &Query<&SwarmId, With<Swarm>>,
) -> HashMap<SwarmId, Entity> {
    let mut by_swarm = HashMap::new();
    for &(entity, _, owner, condition) in roots {
        if let Ok(&swarm) = swarms.get(owner.0)
            && condition.is_operational()
        {
            by_swarm.entry(swarm).or_insert(entity);
        }
    }
    by_swarm
}

/// Whether Filament `filament` of `swarm` shares a Power Network with the
/// swarm's operational Root.
fn filament_is_live(
    root_of: &HashMap<SwarmId, Entity>,
    networks: &PowerNetworks,
    swarm: SwarmId,
    filament: Entity,
) -> bool {
    root_of
        .get(&swarm)
        .is_some_and(|&root| networks.connected(root, filament))
}

/// Mark each Filament that does not share a Power Network with its swarm's
/// operational Root as withering, as of the Power Networks of this tick, so
/// that systems reading the flag before [`held_ground_system`] runs see a
/// Filament cut off this tick. It counts no withering ticks.
#[allow(clippy::type_complexity)]
pub fn refresh_withering_system(
    networks: Res<PowerNetworks>,
    roots: RootsQuery,
    mut filaments: Query<
        (Entity, &OwnerSwarm, &mut SupportCondition),
        (With<Filament>, Without<PlannedStructure>, Without<Root>),
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    let roots = sorted_roots(roots.iter());
    let root_of = operational_roots(&roots, &swarms);
    for (entity, owner, mut condition) in &mut filaments {
        let Ok(swarm) = swarms.get(owner.0) else {
            continue;
        };
        let withering = !filament_is_live(&root_of, &networks, *swarm, entity);
        if condition.withering != withering {
            condition.withering = withering;
        }
    }
}

#[allow(clippy::type_complexity)]
pub fn held_ground_system(
    mut commands: Commands,
    // Changed only when a Held Cell or a Filament's liveness changes.
    mut ground: ResMut<HeldGround>,
    networks: Res<PowerNetworks>,
    tuning: Res<Tuning>,
    roots: RootsQuery,
    mut filaments: Query<
        (Entity, &Transform, &OwnerSwarm, &mut SupportCondition),
        (With<Filament>, Without<PlannedStructure>, Without<Root>),
    >,
    swarms: Query<&SwarmId, With<Swarm>>,
) {
    let cell_of = |transform: &Transform| world_to_cell(transform.translation.truncate());
    let mut qualifying = HashMap::<IVec2, BTreeSet<SwarmId>>::new();
    // Cells where a swarm's operational Root or live Filament stands.
    let mut sustained = HashSet::<(IVec2, SwarmId)>::new();
    let roots = sorted_roots(roots.iter());
    let root_of = operational_roots(&roots, &swarms);
    for &(_, transform, owner, condition) in &roots {
        let Ok(&swarm) = swarms.get(owner.0) else {
            continue;
        };
        let cell = cell_of(transform);
        qualifying.entry(cell).or_default().insert(swarm);
        if condition.is_operational() {
            sustained.insert((cell, swarm));
        }
    }

    let HeldGround {
        cells,
        live,
        once_live,
        withering,
        lost,
    } = ground.bypass_change_detection();
    let mut next_live = HashSet::with_capacity(live.len());
    once_live.retain(|&filament| filaments.contains(filament));
    let mut next_withering = HashMap::with_capacity(withering.len());
    for (entity, transform, owner, mut condition) in &mut filaments {
        let Ok(&swarm) = swarms.get(owner.0) else {
            continue;
        };
        let cell = cell_of(transform);
        let is_live = filament_is_live(&root_of, &networks, swarm, entity);
        if condition.withering == is_live {
            condition.withering = !is_live;
        }
        if is_live {
            next_live.insert(entity);
            once_live.insert(entity);
            sustained.insert((cell, swarm));
        } else {
            let ticks = withering.get(&entity).map_or(1, |ticks| ticks + 1);
            if ticks >= tuning.power.wither_ticks {
                once_live.remove(&entity);
                commands.entity(entity).despawn();
                continue;
            }
            next_withering.insert(entity, ticks);
        }
        if once_live.contains(&entity) {
            qualifying.entry(cell).or_default().insert(swarm);
        }
    }
    *withering = next_withering;

    let next_cells = resolve_holders(cells, qualifying)
        .map(|(cell, holder)| {
            let cut_off = !sustained.contains(&(cell, holder));
            (cell, HeldCell { holder, cut_off })
        })
        .collect::<HashMap<_, _>>();
    for (&cell, held) in cells.iter() {
        if next_cells
            .get(&cell)
            .is_none_or(|next| next.holder != held.holder)
        {
            lost.insert((cell, held.holder));
        }
    }
    for (&cell, held) in &next_cells {
        lost.remove(&(cell, held.holder));
    }
    if *cells != next_cells || *live != next_live {
        *cells = next_cells;
        *live = next_live;
        ground.set_changed();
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
