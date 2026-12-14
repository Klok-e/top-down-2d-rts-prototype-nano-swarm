//! Plan Chargers where a swarm's Defenders stand outside every Charger radius.

use std::{collections::HashMap, time::Duration};

use bevy::{ecs::system::SystemParam, prelude::*};

use crate::{
    battle_statistics::{BattleCounters, BattleEvent},
    intent::{IntentGrid, IntentKind},
    navigation::{AccessStatus, Obstacle},
    resources::{ResourceDeposit, Stockpile},
    structure_sprites::StructureSprites,
    terrain::RockFormation,
    tuning::Tuning,
};

use super::{
    Charger, Health, Nanobot, NanobotType, OwnerSwarm, PlannedKind, PlannedStructure,
    ProductionFacility, SupportCondition, Swarm, SwarmId, SwarmMember,
    construction_access::ConstructionAccess, placement::SiteLattice, planned_visual_components,
};

const REVIEW_PERIOD: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct ChargerPlanning {
    last_review: Option<Duration>,
    lattices: HashMap<SwarmId, SiteLattice>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct ChargerPlanningInputs<'w, 's> {
    structure_sprites: Res<'w, StructureSprites>,
    swarms: Query<'w, 's, (Entity, &'static SwarmId), With<Swarm>>,
    structures: Query<
        'w,
        's,
        (
            &'static Transform,
            Option<&'static OwnerSwarm>,
            Option<&'static PlannedStructure>,
            Has<Charger>,
            Has<super::Filament>,
        ),
        Or<(
            With<PlannedStructure>,
            With<SupportCondition>,
            With<Charger>,
            With<Stockpile>,
            With<ProductionFacility>,
        )>,
    >,
    deposits: Query<'w, 's, (&'static ResourceDeposit, &'static Transform)>,
    rocks: Query<'w, 's, (&'static RockFormation, &'static Transform)>,
    defenders: Query<
        'w,
        's,
        (
            &'static Transform,
            &'static NanobotType,
            &'static SwarmMember,
            Option<&'static Health>,
        ),
        With<Nanobot>,
    >,
}

#[derive(Default)]
struct SwarmCoverage {
    /// Centers of the swarm's built and planned Chargers.
    radii: Vec<Vec2>,
    planning: bool,
    defenders: Vec<Vec2>,
}

/// A Charger site and the uncovered Defenders its radius would reach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CoverageSite {
    pub cell: IVec2,
    pub position: Vec2,
    pub covered: usize,
    /// Squared distance to the centroid of the Defenders it covers.
    pub offset: f32,
}

/// Sites covering at least `minimum` of `uncovered`, best first: most covered,
/// then nearest the centroid of the Defenders they cover, then cell and
/// position order.
pub(crate) fn rank_coverage_sites(
    sites: impl IntoIterator<Item = (IVec2, Vec2)>,
    uncovered: &[Vec2],
    radius: f32,
    minimum: usize,
) -> Vec<CoverageSite> {
    let radius_squared = radius * radius;
    // Sites come grouped by cell; only Defenders near a cell can be in reach
    // of its sites.
    let cell_reach = radius + crate::ZONE_BLOCK_SIZE * std::f32::consts::FRAC_1_SQRT_2;
    let mut near_cell: Option<(IVec2, Vec<Vec2>)> = None;
    let mut ranked = sites
        .into_iter()
        .filter_map(|(cell, position)| {
            if near_cell.as_ref().is_none_or(|(near, _)| *near != cell) {
                let center = crate::ai::get_world_from_zone(cell);
                near_cell = Some((
                    cell,
                    uncovered
                        .iter()
                        .copied()
                        .filter(|defender| defender.distance(center) <= cell_reach)
                        .collect(),
                ));
            }
            let (_, nearby) = near_cell.as_ref()?;
            let (covered, sum) = nearby
                .iter()
                .filter(|defender| defender.distance_squared(position) <= radius_squared)
                .fold((0, Vec2::ZERO), |(count, sum), defender| {
                    (count + 1, sum + *defender)
                });
            (covered >= minimum.max(1)).then(|| CoverageSite {
                cell,
                position,
                covered,
                offset: position.distance_squared(sum / covered as f32),
            })
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| {
        b.covered
            .cmp(&a.covered)
            .then_with(|| a.offset.total_cmp(&b.offset))
            .then_with(|| (a.cell.x, a.cell.y).cmp(&(b.cell.x, b.cell.y)))
            .then_with(|| a.position.x.total_cmp(&b.position.x))
            .then_with(|| a.position.y.total_cmp(&b.position.y))
    });
    ranked
}

/// Ask for the access of the best site, moving on only when it is rejected.
/// While it waits, a lower site already known to be accepted wins: Defenders
/// need the Charge now.
fn choose_site<T>(
    ranked: impl IntoIterator<Item = T>,
    mut ask: impl FnMut(&T) -> AccessStatus,
    known_accepted: impl Fn(&T) -> bool,
) -> Option<T> {
    let mut waiting = false;
    ranked.into_iter().find(|site| {
        if waiting {
            return known_accepted(site);
        }
        let status = ask(site);
        waiting = status == AccessStatus::Pending;
        status == AccessStatus::Accepted
    })
}

/// Plan a Charger in a swarm's Build paint where its radius would cover at
/// least `charger_min_uncovered_defenders` living Defenders of the swarm that
/// no radius of its built or planned Chargers covers. A swarm has at most one
/// unfinished Charger plan.
pub fn charger_auto_creation_system(
    mut commands: Commands,
    mut counters: Option<ResMut<BattleCounters>>,
    access: ConstructionAccess,
    inputs: ChargerPlanningInputs,
    (grid, time, tuning): (Res<IntentGrid>, Res<Time<Fixed>>, Res<Tuning>),
    held: crate::nanobot::HeldGroundRules,
    mut planning: Local<ChargerPlanning>,
) {
    let now = time.elapsed();
    if let Some(last_review) = planning.last_review {
        if now < last_review {
            *planning = ChargerPlanning::default();
        } else if now - last_review < REVIEW_PERIOD {
            return;
        }
    }
    planning.last_review = Some(now);

    let swarm_of = |owner: Option<&OwnerSwarm>| {
        owner
            .and_then(|owner| inputs.swarms.get(owner.0).ok())
            .map(|(_, &id)| id)
    };
    let mut coverage = HashMap::<SwarmId, SwarmCoverage>::new();
    for (transform, member_kind, member, health) in &inputs.defenders {
        if *member_kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0) {
            coverage
                .entry(member.0)
                .or_default()
                .defenders
                .push(transform.translation.truncate());
        }
    }
    for (transform, owner, plan, charger, _) in &inputs.structures {
        let planned_charger = plan.is_some_and(|plan| plan.kind == PlannedKind::Charger);
        if (charger || planned_charger)
            && let Some(swarm) = swarm_of(owner)
        {
            let entry = coverage.entry(swarm).or_default();
            entry.radii.push(transform.translation.truncate());
            entry.planning |= planned_charger;
        }
    }
    let mut obstacles = None;

    let radius = tuning.charge.charging_radius;
    let minimum = tuning.charge.charger_min_uncovered_defenders as usize;
    let mut swarms = inputs.swarms.iter().collect::<Vec<_>>();
    swarms.sort_unstable_by_key(|(_, id)| **id);
    let mut layout = None;
    for (owner, &swarm) in swarms {
        let Some(entry) = coverage.get(&swarm) else {
            continue;
        };
        if entry.planning {
            continue;
        }
        let uncovered = entry
            .defenders
            .iter()
            .copied()
            .filter(|defender| {
                entry
                    .radii
                    .iter()
                    .all(|center| center.distance_squared(*defender) > radius * radius)
            })
            .collect::<Vec<_>>();
        if uncovered.len() < minimum.max(1) {
            continue;
        }
        let mut build_cells = grid
            .iter_active_cells()
            .filter_map(|(cell, intent)| {
                (intent.has_owned(IntentKind::Build, swarm) && held.is_live_ground(cell, swarm))
                    .then_some(cell)
            })
            .collect::<Vec<_>>();
        build_cells.sort_unstable_by_key(|cell| (cell.x, cell.y));
        let obstacles = obstacles.get_or_insert_with(|| site_obstacles(&inputs));
        let lattice = planning
            .lattices
            .entry(swarm)
            .or_insert_with(|| SiteLattice::build(&build_cells, obstacles));
        if !lattice.is_for(&build_cells, obstacles) {
            *lattice = SiteLattice::build(&build_cells, obstacles);
        }
        let ranked = rank_coverage_sites(lattice.sites(), &uncovered, radius, minimum);
        if ranked.is_empty() {
            continue;
        }
        let layout = layout.get_or_insert_with(|| access.snapshot());
        let chosen = {
            let known = access.known_status(layout, &grid, swarm, PlannedKind::Charger);
            choose_site(
                ranked,
                |site| {
                    access.site_status(layout, &grid, swarm, PlannedKind::Charger, site.position)
                },
                |site| known(site.position) == Some(AccessStatus::Accepted),
            )
        };
        let Some(site) = chosen else {
            continue;
        };
        commands.spawn((
            PlannedStructure::with_tuning(PlannedKind::Charger, site.cell, &tuning),
            OwnerSwarm(owner),
            planned_visual_components(
                PlannedKind::Charger,
                &inputs.structure_sprites,
                site.position,
            ),
        ));
        if let Some(counters) = counters.as_deref_mut() {
            counters.record(swarm, BattleEvent::ChargerPlanStarted);
        }
        let transform = PlannedKind::Charger.footprint_transform(site.position.extend(0.0));
        layout.reserve(swarm, transform);
        obstacles.push(Obstacle::structure(&transform));
    }
}

fn site_obstacles(inputs: &ChargerPlanningInputs) -> Vec<Obstacle> {
    inputs
        .deposits
        .iter()
        .map(|(deposit, transform)| {
            Obstacle::deposit(transform.translation.truncate(), deposit.radius)
        })
        .chain(
            inputs
                .rocks
                .iter()
                .map(|(rock, transform)| rock.obstacle(transform)),
        )
        .chain(
            inputs
                .structures
                .iter()
                .map(|(transform, _, plan, _, filament)| {
                    super::placement::placement_obstacle(
                        transform,
                        filament || super::placement::plans_filament(plan),
                    )
                }),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_accepted_site_wins_while_a_better_one_waits() {
        use AccessStatus::{Accepted, Pending, Rejected};
        let choose = |statuses: &[AccessStatus]| {
            let mut asked = Vec::new();
            let chosen = choose_site(
                0..statuses.len(),
                |&site| {
                    asked.push(site);
                    statuses[site]
                },
                |&site| statuses[site] == Accepted,
            );
            (chosen, asked)
        };
        assert_eq!(choose(&[Accepted, Accepted]), (Some(0), vec![0]));
        assert_eq!(choose(&[Rejected, Accepted]), (Some(1), vec![0, 1]));
        assert_eq!(
            choose(&[Pending, Rejected, Accepted]),
            (Some(2), vec![0]),
            "no new check starts behind a waiting site"
        );
        assert_eq!(choose(&[Pending, Pending]), (None, vec![0]));
    }

    #[test]
    fn sites_rank_by_coverage_then_centroid_distance_then_cell() {
        let defenders = [
            Vec2::new(0.0, 100.0),
            Vec2::new(10.0, 100.0),
            Vec2::new(400.0, 100.0),
        ];
        let sites = [
            (IVec2::new(0, 0), Vec2::new(400.0, 100.0)),
            (IVec2::new(0, 0), Vec2::new(15.0, 100.0)),
            (IVec2::new(-1, 0), Vec2::new(-5.0, 100.0)),
            (IVec2::new(0, 0), Vec2::new(5.0, 100.0)),
        ];
        let ranked = rank_coverage_sites(sites, &defenders, 20.0, 1);
        assert_eq!(
            ranked
                .iter()
                .map(|site| (site.position.x, site.covered))
                .collect::<Vec<_>>(),
            [(5.0, 2), (-5.0, 2), (15.0, 2), (400.0, 1)]
        );
        assert!(rank_coverage_sites(sites, &defenders, 20.0, 3).is_empty());
    }
}
