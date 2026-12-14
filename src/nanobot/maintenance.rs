//! Structure maintenance and degradation for issue #12.
//!
//! Structures require ongoing worker time to remain functional.
//! The maintenance layer is a "leaky bucket" model:
//!
//! ```text
//!   Structure.ticks_since_maintained
//!     -> increments every fixed tick
//!     -> reset to 0 each tick a worker spends maintaining
//!     -> past the buffer, health falls at a fixed degradation cadence
//!     -> at 0 health, the structure collapses and is despawned
//! ```
//!
//! Maintenance consumes only worker time. The maintenance work
//! system never reads a stockpile, never pulls from the resource
//! ledger, and never advances a build site. A worker assigned to
//! maintenance spends `tuning.maintenance.work_ticks` ticks
//! holding the structure's `ticks_since_maintained` at 0 and
//! restoring a small amount of health per tick, then is freed.
//!
//! Worker state machine for the maintenance path:
//!
//! ```text
//!   Idle -> (assignment system) -> Moving (MaintenanceAssignment + DMC)
//!   Moving -> (arrive system)   -> Working (MaintenanceProgress)
//!   Working -> (work system)    -> Working (no resource, just time)
//!   Working -> (work duration reached OR target collapsed)
//!            -> Idle
//! ```
//!
//! The build layer (issue #10) is the demand signal: a worker
//! scoring a Build cell first looks for a build site, then a
//! damaged structure (repair), and now also looks for a structure
//! that needs maintenance. The maintenance work is the cheapest
//! of the three (no material, no travel budget pressure) so the
//! build cell's soft work slot is reused for it. A future
//! tracking issue can split maintenance into its own slot if
//! player feedback shows crowding.

use crate::battle_statistics::{BattleCounters, BattleEvent};
use crate::tuning::Tuning;
use bevy::prelude::*;

use crate::nanobot::InteractionRegion;

use crate::intent::{IntentGrid, IntentKind};
use crate::nanobot::autonomy::{Commitment, NanobotType, SoftWorkSlots, best_candidate};
use crate::nanobot::components::SwarmMember;
// `StructureKind` is only used by the unit tests in this
// module. Marked `allow(unused_imports)` so the lib build does
// not warn; the tests do pick the import up via `use super::*`.
use crate::ZONE_BLOCK_SIZE;
#[allow(unused_imports)]
use crate::nanobot::build::{Structure, StructureKind};
use crate::nanobot::components::{DirectMovementComponent, Nanobot};
use crate::nanobot::gather::world_to_cell;
use crate::nanobot::{
    Charger, Filament, HeldGroundRules, OwnerSwarm, PowerStation, ProductionFacility, Root, SwarmId,
};
use crate::resources::{Stockpile, forget_held_minerals};

use super::combat_presentation::{NonCombatDestruction, StructureCollapsed};

/// Shared condition carried by every completed support structure.
pub type SupportCondition = Structure;

/// Minimum health for a completed support structure to operate.
pub const SUPPORT_OPERATIONAL_HEALTH_THRESHOLD: u32 = 1;

fn attach_support_condition(
    entity: Entity,
    commands: &mut Commands,
    conditions: &Query<(), With<Structure>>,
    tuning: &Tuning,
) {
    if conditions.get(entity).is_err() {
        commands
            .entity(entity)
            .insert(Structure::with_tuning(StructureKind::Basic, tuning));
    }
}

fn initialize_stockpile_condition(
    added: On<Add, Stockpile>,
    mut commands: Commands,
    conditions: Query<(), With<Structure>>,
    tuning: Res<Tuning>,
) {
    attach_support_condition(added.entity, &mut commands, &conditions, &tuning);
}

fn initialize_facility_condition(
    added: On<Add, ProductionFacility>,
    mut commands: Commands,
    conditions: Query<(), With<Structure>>,
    tuning: Res<Tuning>,
) {
    attach_support_condition(added.entity, &mut commands, &conditions, &tuning);
}

fn initialize_charger_condition(
    added: On<Add, Charger>,
    mut commands: Commands,
    conditions: Query<(), With<Structure>>,
    tuning: Res<Tuning>,
) {
    attach_support_condition(added.entity, &mut commands, &conditions, &tuning);
}

fn initialize_power_station_condition(
    added: On<Add, PowerStation>,
    mut commands: Commands,
    conditions: Query<(), With<Structure>>,
    roots: Query<(), With<Root>>,
    tuning: Res<Tuning>,
) {
    if roots.contains(added.entity) {
        return;
    }
    attach_support_condition(added.entity, &mut commands, &conditions, &tuning);
}

/// A Root starts at its own full health, `root_health`.
fn initialize_root_condition(
    added: On<Add, Root>,
    mut commands: Commands,
    mut conditions: Query<&mut Structure>,
    tuning: Res<Tuning>,
) {
    let root = Structure::with_tuning(StructureKind::Root, &tuning);
    match conditions.get_mut(added.entity) {
        Ok(mut condition) if condition.kind != StructureKind::Root => *condition = root,
        Ok(_) => {}
        Err(_) => {
            commands.entity(added.entity).insert(root);
        }
    }
}

fn initialize_filament_condition(
    added: On<Add, Filament>,
    mut commands: Commands,
    mut conditions: Query<&mut Structure>,
    tuning: Res<Tuning>,
) {
    let kind = StructureKind::Filament;
    if let Ok(mut condition) = conditions.get_mut(added.entity) {
        if condition.kind != kind {
            condition.health = condition.health.min(kind.max_health(&tuning));
            condition.ticks_since_maintained = 0;
            condition.kind = kind;
        }
    } else {
        commands
            .entity(added.entity)
            .insert(Structure::with_tuning(kind, &tuning));
    }
}

impl Structure {
    /// True when the structure is a valid maintenance target.
    /// Either the buffer is expired (`ticks_since_maintained`
    /// has reached the threshold) or the structure has been
    /// damaged and is below max health. The maintenance
    /// assignment system uses this to filter the world query.
    pub fn needs_maintenance(&self, tuning: &Tuning) -> bool {
        self.accepts_maintenance()
            && (!self.is_full_health(tuning)
                || self.kind != StructureKind::Filament
                    && self.ticks_since_maintained >= tuning.maintenance.needs_threshold)
    }

    /// Whether Workers may maintain this structure: it operates and is not a
    /// withering Filament.
    pub fn accepts_maintenance(&self) -> bool {
        self.is_operational() && !self.withering
    }

    /// Whether this structure can currently perform its gameplay function.
    pub fn is_operational(&self) -> bool {
        self.health >= SUPPORT_OPERATIONAL_HEALTH_THRESHOLD && !self.paint_suspended
    }

    /// Worker ticks its Maintenance takes: whole visits, enough to restore
    /// its missing health and at least one.
    pub fn maintenance_work_ticks(&self, tuning: &Tuning) -> u32 {
        let maintenance = &tuning.maintenance;
        let restored_per_visit = maintenance
            .health_per_tick
            .saturating_mul(maintenance.work_ticks)
            .max(1);
        let missing = self.kind.max_health(tuning).saturating_sub(self.health);
        missing
            .div_ceil(restored_per_visit)
            .max(1)
            .saturating_mul(maintenance.work_ticks)
    }
}

/// Marks a Worker as committed to maintaining a specific
/// structure in a specific cell. `target` is the `Structure`
/// entity the worker is travelling to. Set by the assignment
/// system, cleared when the worker arrives and starts work (or
/// when the target collapses or disappears).
#[derive(Debug, Component, Clone, Copy)]
pub struct MaintenanceAssignment {
    pub cell: IVec2,
    pub target: Entity,
}

/// In-flight maintenance work. The worker is at the target and
/// is doing the per-tick maintenance action (no resource, just
/// time). `ticks_worked` tracks how many of
/// `tuning.maintenance.work_ticks` the worker has spent; the
/// work system releases the worker once the budget is reached.
#[derive(Debug, Component, Clone, Copy)]
pub struct MaintenanceProgress {
    pub cell: IVec2,
    pub target: Entity,
    pub ticks_worked: u32,
}

/// Increment `ticks_since_maintained` for every structure every
/// tick, then degrade the structure once the buffer has been
/// exceeded. A structure that has been freshly maintained sees
/// its counter reset by the work system before this system
/// runs, so the order of systems matters: the work system must
/// precede the degradation system within the same chain so the
/// "maintenance was just done" tick is not also a "degrade one
/// health" tick. The `MaintenancePlugin` wires the order.
///
/// A structure collapses as soon as degradation reduces its health to zero,
/// making its cell available for construction again.
#[allow(clippy::type_complexity)]
pub fn structure_degradation_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    // Filaments never age.
    mut structures: Query<
        (Entity, &mut Structure, Option<&crate::nanobot::OwnerSwarm>),
        Without<Filament>,
    >,
    swarms: Query<&crate::nanobot::SwarmId>,
    mut counters: Option<ResMut<BattleCounters>>,
    destruction: Option<Res<Messages<NonCombatDestruction>>>,
) {
    for (entity, mut structure, owner) in &mut structures {
        // Always advance the buffer counter. Workers reset it
        // to 0 in the same tick; everything else sees it grow.
        structure.ticks_since_maintained = structure.ticks_since_maintained.saturating_add(1);

        let overdue_ticks = structure
            .ticks_since_maintained
            .saturating_sub(tuning.maintenance.buffer_ticks);
        if overdue_ticks > 0
            && overdue_ticks.is_multiple_of(tuning.maintenance.degradation_interval_ticks)
        {
            // Buffer expired; the structure is unstable and loses health at the
            // fixed degradation cadence.
            let was_operational = structure.health > 0;
            let next_health = structure
                .health
                .saturating_sub(tuning.maintenance.degradation_per_step);
            structure.health = next_health;
            if next_health == 0 {
                // Collapse: remove the structure from the
                // world. The cell becomes a valid build site
                // again because auto-creation skips cells
                // that already hold a Structure.
                if let Some(counters) = counters.as_deref_mut()
                    && let Some(swarm) = owner.and_then(|owner| swarms.get(owner.0).ok())
                {
                    counters.record(*swarm, BattleEvent::StructureLost);
                }
                if was_operational && destruction.is_some() {
                    commands.trigger(StructureCollapsed { entity });
                }
                commands.entity(entity).despawn();
            }
        }
    }
}

/// For each idle Worker with no in-flight build, repair, or
/// maintenance work, pick a Build cell through the autonomy
/// scorer and, if the cell contains a structure that needs
/// maintenance, assign the worker to the nearest such
/// structure. The (cell, Build) soft work slot is occupied so
/// future assignees see the cell as busier.
///
/// The same Build soft work slot is reused for maintenance
/// because the two are closely related: a build cell with no
/// construction work is the natural place for upkeep. Workers
/// doing build or repair in the same cell already release
/// their slot, so the maintenance assignment can pick the cell
/// back up. The capacity is shared, not duplicated.
#[allow(clippy::type_complexity)]
pub fn worker_maintenance_assignment_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    grid: Res<IntentGrid>,
    mut slots: ResMut<SoftWorkSlots>,
    workers: Query<
        (Entity, &Transform, &Commitment, &NanobotType, &SwarmMember),
        (
            With<Nanobot>,
            Without<super::build::BuildAssignment>,
            Without<super::build::BuildProgress>,
            Without<MaintenanceAssignment>,
            Without<MaintenanceProgress>,
            Without<DirectMovementComponent>,
        ),
    >,
    structures: Query<(Entity, &Transform, &Structure)>,
) {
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
            &[IntentKind::Build],
            swarm_member.0,
        ) else {
            continue;
        };
        if candidate.kind != IntentKind::Build {
            continue;
        }

        // Find the nearest structure in the chosen cell that
        // is asking for maintenance. If nothing in the cell
        // needs maintenance, the worker stays idle -- the
        // build assignment system will run next tick and may
        // pick a build site or a damaged structure.
        let Some((target_entity, _target_pos)) =
            find_nearest_needy_structure(candidate.cell, worker_pos, &structures, &tuning)
        else {
            continue;
        };

        let Ok((_, target_transform, _)) = structures.get(target_entity) else {
            continue;
        };
        slots.occupy(candidate.cell, IntentKind::Build);
        commands.entity(entity).insert((
            MaintenanceAssignment {
                cell: candidate.cell,
                target: target_entity,
            },
            InteractionRegion::structure(target_transform).movement_from(worker_pos),
        ));
    }
}

fn find_nearest_needy_structure(
    cell: IVec2,
    worker_pos: Vec2,
    structures: &Query<(Entity, &Transform, &Structure)>,
    tuning: &Tuning,
) -> Option<(Entity, Vec2)> {
    let mut best: Option<(f32, Entity, Vec2)> = None;
    for (entity, transform, structure) in structures.iter() {
        if world_to_cell(transform.translation.truncate()) != cell {
            continue;
        }
        if !structure.needs_maintenance(tuning) {
            continue;
        }
        let pos = transform.translation.truncate();
        let d = worker_pos.distance(pos);
        if best.is_none_or(|(bd, _, _)| d < bd) {
            best = Some((d, entity, pos));
        }
    }
    best.map(|(_, e, pos)| (e, pos))
}

/// Detect a worker that has arrived at its assigned maintenance
/// target and start the work phase. The `Without<MaintenanceProgress>`
/// filter makes arrival idempotent: the same tick cannot fire
/// twice. Movement, arrival, and ongoing maintenance share the target's
/// exterior interaction region.
#[allow(clippy::type_complexity)]
pub fn worker_maintenance_arrive_system(
    mut commands: Commands,
    workers: Query<
        (
            Entity,
            &Transform,
            &MaintenanceAssignment,
            Has<DirectMovementComponent>,
        ),
        (
            Without<super::WorkBlocked>,
            With<Nanobot>,
            Without<MaintenanceProgress>,
        ),
    >,
    structures: Query<(&Transform, &Structure, Option<&OwnerSwarm>)>,
    swarms: Query<&SwarmId>,
    held: HeldGroundRules,
) {
    for (entity, transform, assignment, moving) in &workers {
        let Ok((target_transform, structure, owner)) = structures.get(assignment.target) else {
            release_unavailable_maintenance(&mut commands, entity);
            continue;
        };
        if !structure.accepts_maintenance()
            || !holds_footprint(&held, structure, target_transform, owner, &swarms)
        {
            release_unavailable_maintenance(&mut commands, entity);
            continue;
        }
        if moving {
            continue;
        }
        let region = InteractionRegion::structure(target_transform);
        let position = transform.translation.truncate();
        if region.contains(position) {
            commands.entity(entity).insert(MaintenanceProgress {
                cell: assignment.cell,
                target: assignment.target,
                ticks_worked: 0,
            });
        } else {
            commands
                .entity(entity)
                .insert(region.movement_from(position));
        }
    }
}

/// Worker maintenance work system. For each worker with a
/// [`MaintenanceProgress`], reset the target structure's
/// buffer counter to 0 and restore a small amount of health
/// (capped at the max). Increment the worker's
/// `ticks_worked`; when the budget is reached, release the
/// worker back to idle.
///
/// The system does **not** read a stockpile, does **not** touch
/// the resource ledger, and does **not** create a build site.
/// That is the "consumes Worker time only, not extra resources"
/// contract from issue #12. A worker doing maintenance
/// produces zero resource churn.
///
/// The system must run **before** [`structure_degradation_system`]
/// within the same tick so the freshly-reset buffer counter is
/// not incremented in the same tick -- the worker counts as
/// having maintained the structure "this tick" and the
/// structure is not also "one tick closer to degrading".
#[allow(clippy::type_complexity)]
pub fn worker_maintenance_work_system(
    tuning: Res<Tuning>,
    mut commands: Commands,
    mut workers: Query<
        (
            Entity,
            &Transform,
            &mut MaintenanceProgress,
            Option<&mut super::RegionalLease>,
        ),
        (With<Nanobot>, Without<super::WorkBlocked>),
    >,
    mut structures: Query<(&mut Structure, &Transform, Option<&OwnerSwarm>)>,
    swarms: Query<&SwarmId>,
    held: HeldGroundRules,
) {
    for (entity, transform, mut progress, lease) in &mut workers {
        let Ok((mut structure, target_transform, owner)) = structures.get_mut(progress.target)
        else {
            release_unavailable_maintenance(&mut commands, entity);
            continue;
        };
        if !structure.accepts_maintenance()
            || !holds_footprint(&held, &structure, target_transform, owner, &swarms)
        {
            release_unavailable_maintenance(&mut commands, entity);
            continue;
        }

        let region = InteractionRegion::structure(target_transform);
        let position = transform.translation.truncate();
        if !region.contains(position) {
            commands
                .entity(entity)
                .insert(region.movement_from(position));
            continue;
        }

        // Reset the buffer counter to 0 BEFORE the
        // degradation system runs. The worker's "I just
        // maintained this" stamp is the reset.
        structure.ticks_since_maintained = 0;
        structure.health = structure
            .health
            .saturating_add(tuning.maintenance.health_per_tick)
            .min(structure.kind.max_health(&tuning));

        progress.ticks_worked += 1;
        if let Some(mut lease) = lease {
            lease.record_work();
        }
        if progress.ticks_worked >= tuning.maintenance.work_ticks {
            release_maintenance_worker(&mut commands, entity);
        }
    }
}

/// Whether the swarm of `owner` still holds the ground a visit to `structure`
/// needs; a structure of no swarm needs none.
fn holds_footprint(
    held: &HeldGroundRules,
    structure: &Structure,
    transform: &Transform,
    owner: Option<&OwnerSwarm>,
    swarms: &Query<&SwarmId>,
) -> bool {
    owner
        .and_then(|owner| swarms.get(owner.0).ok())
        .is_none_or(|&swarm| held.allows_maintenance(structure.kind, transform, swarm))
}

fn release_unavailable_maintenance(commands: &mut Commands, entity: Entity) {
    release_maintenance_worker(commands, entity);
    commands
        .entity(entity)
        .remove::<(super::RegionalLease, DirectMovementComponent)>()
        .insert(Commitment::Idle);
}

/// Clear maintenance lifecycle markers.
pub(super) fn release_maintenance_worker(commands: &mut Commands, entity: Entity) {
    commands
        .entity(entity)
        .remove::<MaintenanceAssignment>()
        .remove::<MaintenanceProgress>();
}

pub(crate) fn reconcile_maintenance_tuning(world: &mut World, old: &Tuning, new: &Tuning) {
    let mut structures = world.query::<&mut Structure>();
    for mut structure in structures.iter_mut(world) {
        let old_max = structure.kind.max_health(old);
        let new_max = structure.kind.max_health(new);
        if old_max != new_max {
            structure.health = if structure.health == 0 {
                0
            } else {
                crate::tuning::rescale_ticks(structure.health, old_max, new_max).clamp(1, new_max)
            };
        }
        if structure.kind != StructureKind::Filament
            && (old.maintenance.buffer_ticks != new.maintenance.buffer_ticks
                || old.maintenance.degradation_interval_ticks
                    != new.maintenance.degradation_interval_ticks)
        {
            let age = structure.ticks_since_maintained;
            structure.ticks_since_maintained = if age <= old.maintenance.buffer_ticks {
                crate::tuning::rescale_ticks(
                    age,
                    old.maintenance.buffer_ticks,
                    new.maintenance.buffer_ticks,
                )
            } else {
                let overdue = age - old.maintenance.buffer_ticks;
                let steps = overdue / old.maintenance.degradation_interval_ticks;
                let partial = overdue % old.maintenance.degradation_interval_ticks;
                new.maintenance
                    .buffer_ticks
                    .saturating_add(
                        steps.saturating_mul(new.maintenance.degradation_interval_ticks),
                    )
                    .saturating_add(
                        crate::tuning::rescale_ticks(
                            partial,
                            old.maintenance.degradation_interval_ticks,
                            new.maintenance.degradation_interval_ticks,
                        )
                        .min(new.maintenance.degradation_interval_ticks - 1),
                    )
            };
        }
    }
    if old.maintenance.work_ticks != new.maintenance.work_ticks {
        let mut workers = world.query::<&mut MaintenanceProgress>();
        for mut progress in workers.iter_mut(world) {
            progress.ticks_worked = if progress.ticks_worked >= old.maintenance.work_ticks {
                new.maintenance.work_ticks
            } else {
                crate::tuning::rescale_ticks(
                    progress.ticks_worked,
                    old.maintenance.work_ticks,
                    new.maintenance.work_ticks,
                )
                .min(new.maintenance.work_ticks.saturating_sub(1))
            };
        }
    }
}

/// Plugin that wires the maintenance systems into the Update
/// schedule. The chain runs after `move_velocity_system` so
/// the movement system has already pruned arrived bots, and
/// the maintenance work system runs before the degradation
/// system so a fresh "I just maintained this" stamp is not
/// also a "degrade one health" tick. The chain also runs
/// after the build work system so the build layer gets first
/// pick on workers and maintenance only catches the ones
/// build did not need.
pub struct MaintenancePlugin;

impl Plugin for MaintenancePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tuning>()
            .add_observer(initialize_stockpile_condition)
            .add_observer(initialize_facility_condition)
            .add_observer(initialize_charger_condition)
            .add_observer(initialize_power_station_condition)
            .add_observer(initialize_filament_condition)
            .add_observer(initialize_root_condition)
            .add_observer(forget_held_minerals::<Stockpile>)
            .add_observer(forget_held_minerals::<ProductionFacility>)
            .add_observer(forget_held_minerals::<PowerStation>)
            .add_systems(
                FixedUpdate,
                (
                    worker_maintenance_arrive_system,
                    worker_maintenance_work_system,
                    structure_degradation_system,
                )
                    .chain()
                    .in_set(crate::nanobot::NanobotSimulationSet::Maintenance)
                    .after(crate::nanobot::RegionalAllocationSet::Acquire)
                    .after(super::build::worker_build_work_system),
            );
    }
}

#[cfg(test)]
mod tests {
    //! Pure-helper unit tests for the maintenance data and
    //! constants. The end-to-end contracts (degradation,
    //! collapse, stable maintenance) live in
    //! `tests/maintenance_behavior.rs`.

    use super::*;

    #[test]
    fn maintenance_work_counts_whole_visits_for_missing_health() {
        let tuning = Tuning::default();
        let visit = tuning.maintenance.work_ticks;
        let restored = tuning.maintenance.health_per_tick * visit;
        let mut structure = Structure::new(StructureKind::Basic);
        assert_eq!(
            structure.maintenance_work_ticks(&tuning),
            visit,
            "an aging structure at full health needs one visit"
        );
        structure.health = StructureKind::Basic
            .max_health(&tuning)
            .saturating_sub(restored + 1);
        assert_eq!(structure.maintenance_work_ticks(&tuning), 2 * visit);
    }

    #[test]
    fn maintenance_buffer_is_longer_than_work_duration() {
        // A worker must be able to finish a maintenance shift
        // and find something else to do before the structure
        // starts losing health. The buffer needs to be larger
        // than the work duration for the "stable under enough
        // worker time" contract to make sense.
        {
            assert!(
                Tuning::default().maintenance.buffer_ticks
                    > Tuning::default().maintenance.work_ticks
            )
        };
    }

    #[test]
    fn maintenance_needs_threshold_sits_inside_buffer() {
        // The needs-threshold is the early-warning line that
        // pulls workers back before degradation starts. It
        // must sit strictly between 0 and the buffer so a
        // freshly-maintained structure is not immediately
        // flagged as needing maintenance again.
        {
            assert!(Tuning::default().maintenance.needs_threshold > 0);
            assert!(
                Tuning::default().maintenance.needs_threshold
                    < Tuning::default().maintenance.buffer_ticks
            );
        };
    }

    #[test]
    fn maintenance_shift_recovers_at_least_one_degradation_step() {
        // A single maintenance shift must restore at least
        // one tick's worth of degradation damage. Otherwise
        // a worker maintaining once cannot keep up with a
        // structure that is already losing health.
        {
            assert!(
                Tuning::default().maintenance.health_per_tick
                    >= Tuning::default().maintenance.degradation_per_step
            )
        };
    }

    #[test]
    fn structure_at_full_health_and_fresh_does_not_need_maintenance_yet() {
        // A freshly-built structure is at full health with a
        // zeroed buffer counter. It must not be flagged as
        // needing maintenance until the threshold is reached.
        let s = Structure::new(StructureKind::Basic);
        assert!(s.is_full_health(&Tuning::default()));
        assert_eq!(s.ticks_since_maintained, 0);
        assert!(
            !s.needs_maintenance(&Tuning::default()),
            "fresh structure must not be a maintenance target"
        );
    }

    #[test]
    fn structure_needs_maintenance_once_buffer_approaches() {
        // Pin the "approaching the buffer" branch of
        // `needs_maintenance`. The threshold is the line that
        // pulls a worker back early.
        let mut s = Structure::new(StructureKind::Basic);
        s.ticks_since_maintained = Tuning::default().maintenance.needs_threshold - 1;
        assert!(
            !s.needs_maintenance(&Tuning::default()),
            "structure just below the threshold is still stable"
        );
        s.ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
        assert!(
            s.needs_maintenance(&Tuning::default()),
            "structure at the threshold needs maintenance"
        );
    }

    #[test]
    fn damaged_structure_needs_maintenance_even_if_fresh() {
        // A structure with health below the max is a valid
        // maintenance target regardless of the buffer
        // counter. Combat damage or repair shortfalls pull
        // workers back even if the buffer has not yet
        // expired.
        let mut s = Structure::new(StructureKind::Basic);
        s.health = Tuning::default().construction.max_health - 1;
        s.ticks_since_maintained = 0;
        assert!(s.needs_maintenance(&Tuning::default()));
    }

    #[test]
    fn collapsed_structure_is_detected() {
        let mut s = Structure::new(StructureKind::Basic);
        assert!(!s.is_collapsed());
        s.health = 1;
        assert!(!s.is_collapsed());
        s.health = 0;
        assert!(s.is_collapsed());
    }
}
