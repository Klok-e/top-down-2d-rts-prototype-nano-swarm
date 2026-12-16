//! Filament planning: Grow lays Filaments from the swarm's live Filaments
//! into every uncontested candidate at once, and the Objective is the one
//! contested candidate.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ai::get_world_from_zone,
    claim::ClaimGrid,
    nanobot::{
        GrowingCells, HeldGround, HeldGroundPlugin, MaintenancePlugin, Objective, Objectives,
        OwnerSwarm, PlannedKind, PlannedStructure, Structure, StructureKind, SwarmId,
        configure_structure_lifecycle, growth_point, nav_cell_center, world_to_cell,
    },
    navigation::CELL_WIDTH,
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(1);
const HOME: IVec2 = IVec2::ZERO;
const EAST: IVec2 = IVec2::X;
const NORTH: IVec2 = IVec2::Y;
const FAR_EAST: IVec2 = IVec2::new(2, 0);
/// The player's home Filament stands on navigation cell (5, 1) in HOME.
const HOME_FILAMENT: IVec2 = IVec2::new(5, 1);

fn planning_app() -> App {
    let mut app = common::sim_app_with_logistics_planned();
    app.insert_resource(ClaimGrid::new(16, 16))
        .add_plugins((HeldGroundPlugin, MaintenancePlugin));
    configure_structure_lifecycle(&mut app);
    app
}

fn paint(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
    for cell in cells {
        assert!(grid.claim(cell, swarm));
    }
}

fn claim(app: &mut App, cells: impl IntoIterator<Item = IVec2>) {
    paint(app, SwarmId::PLAYER, cells);
}

fn filament(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    common::spawn_filament(app, owner, nav_cell_center(cell))
}

/// The player's swarm with its home Filament, claiming `claims`.
fn player(app: &mut App, claims: impl IntoIterator<Item = IVec2>) -> Entity {
    let swarm = common::spawn_swarm_at(app, Vec2::ZERO);
    claim(app, claims);
    common::spawn_filament(app, swarm, nav_cell_center(HOME_FILAMENT));
    swarm
}

fn settle(app: &mut App) {
    for _ in 0..12 {
        app.update();
    }
}

/// Navigation cells of the player's planned Filaments, by row then column.
fn planned(app: &mut App) -> Vec<IVec2> {
    let world = app.world_mut();
    let mut cells = world
        .query::<(&PlannedStructure, &Transform)>()
        .iter(world)
        .filter(|(plan, _)| plan.kind == PlannedKind::Filament)
        .map(|(_, transform)| {
            (transform.translation.truncate() / CELL_WIDTH)
                .floor()
                .as_ivec2()
        })
        .collect::<Vec<_>>();
    cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
    cells
}

fn stands_in(cell: IVec2) -> IVec2 {
    world_to_cell(nav_cell_center(cell))
}

fn objective(app: &App) -> Option<Objective> {
    app.world().resource::<Objectives>().get(SwarmId::PLAYER)
}

fn growing(app: &App) -> Vec<IVec2> {
    app.world()
        .resource::<GrowingCells>()
        .get(SwarmId::PLAYER)
        .to_vec()
}

/// The claim cells the player's planned Filaments stand in.
fn planned_into(app: &mut App) -> std::collections::HashSet<IVec2> {
    planned(app).into_iter().map(stands_in).collect()
}

/// The player holding HOME and EAST through a built row of Filaments from
/// the home Filament, claiming `claims` besides.
fn player_holding_east(app: &mut App, claims: impl IntoIterator<Item = IVec2>) -> Entity {
    let swarm = player(app, [HOME, EAST]);
    claim(app, claims);
    filament(app, swarm, IVec2::new(5, 2));
    for x in 5..=10 {
        filament(app, swarm, IVec2::new(x, 3));
    }
    swarm
}

fn hostile_defender_in(app: &mut App, cell: IVec2) -> Entity {
    common::spawn_stationary_defender_at(app, get_world_from_zone(cell), OPPONENT)
}

/// A blocking structure on navigation cell `cell`.
fn block(app: &mut App, cell: IVec2) {
    app.world_mut().spawn((
        Structure::new(StructureKind::Basic),
        PlannedKind::SinkStockpile.footprint_transform(nav_cell_center(cell).extend(0.0)),
    ));
}

/// Replace every planned Filament with a completed one.
fn build_planned(app: &mut App, owner: Entity) {
    let world = app.world_mut();
    let plans = world
        .query::<(Entity, &PlannedStructure, &Transform)>()
        .iter(world)
        .filter(|(_, plan, _)| plan.kind == PlannedKind::Filament)
        .map(|(entity, _, transform)| (entity, transform.translation.truncate()))
        .collect::<Vec<_>>();
    for (plan, position) in plans {
        app.world_mut().despawn(plan);
        common::spawn_filament(app, owner, position);
    }
}

#[test]
fn growth_lays_one_path_from_live_filaments_to_the_claims_growth_point() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST]);
    settle(&mut app);

    assert_eq!(
        objective(&app),
        None,
        "an uncontested claim is no Objective"
    );
    assert_eq!(growing(&app), [EAST]);
    let path = planned(&mut app);
    assert!(
        path.iter()
            .all(|cell| [HOME, EAST].contains(&stands_in(*cell)))
    );
    assert_eq!(
        path_ends_in(&mut app, EAST),
        [growth_point(EAST, SwarmId::PLAYER)],
        "the path ends on EAST's growth point: {path:?}"
    );
    let ends = path
        .iter()
        .filter(|cell| {
            [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y]
                .iter()
                .filter(|step| path.contains(&(**cell + **step)))
                .count()
                <= 1
        })
        .count();
    assert_eq!(ends, 2, "one path, planned once: {path:?}");
}

/// The player holding HOME shifted east by `shift` claim cells and growing
/// into the cell east of it. Nine claim cells span exactly 64 navigation
/// cells, so a shift of nine keeps the open ground's layout.
fn growing_east_of_home_shifted_by(shift: i32) -> (App, IVec2) {
    let mut app = planning_app();
    app.insert_resource(ClaimGrid::new(32, 32));
    let offset = IVec2::new(shift, 0);
    let nav_offset = IVec2::new(shift * 64 / 9, 0);
    let swarm = common::spawn_swarm_at(&mut app, get_world_from_zone(HOME + offset));
    claim(&mut app, [HOME + offset, EAST + offset]);
    common::spawn_filament(&mut app, swarm, nav_cell_center(HOME_FILAMENT + nav_offset));
    settle(&mut app);
    (app, nav_offset)
}

/// The ends of the planned paths in `cell`: planned navigation cells standing
/// in it beside at most one other planned cell.
fn path_ends_in(app: &mut App, cell: IVec2) -> Vec<IVec2> {
    let cells = planned(app);
    cells
        .iter()
        .copied()
        .filter(|nav| stands_in(*nav) == cell)
        .filter(|nav| {
            [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y]
                .iter()
                .filter(|step| cells.contains(&(*nav + **step)))
                .count()
                <= 1
        })
        .collect()
}

#[test]
fn cells_with_the_same_open_ground_get_paths_that_end_in_different_places() {
    let ends = [0, -9].map(|shift| {
        let (mut app, nav_offset) = growing_east_of_home_shifted_by(shift);
        let ends = path_ends_in(&mut app, EAST + IVec2::new(shift, 0));
        assert_eq!(ends.len(), 1, "one path into the cell: {ends:?}");
        ends[0] - nav_offset
    });
    assert_ne!(
        ends[0], ends[1],
        "the same open ground, shifted, puts the path's end elsewhere in the cell"
    );
}

#[test]
fn the_same_scene_built_twice_lays_identical_filaments() {
    let lay = || {
        let mut app = planning_app();
        let block = (0..3).flat_map(|y| (0..3).map(move |x| IVec2::new(x, y)));
        let swarm = player(&mut app, block);
        for _ in 0..4 {
            settle(&mut app);
            build_planned(&mut app, swarm);
        }
        settle(&mut app);
        let world = app.world_mut();
        let mut filaments = world
            .query_filtered::<&Transform, With<top_down_2d_rts_prototype_nano_swarm::nanobot::Filament>>()
            .iter(world)
            .map(|transform| (transform.translation.truncate() / CELL_WIDTH).floor().as_ivec2())
            .collect::<Vec<_>>();
        filaments.sort_unstable_by_key(|cell| (cell.y, cell.x));
        let held = (0..3)
            .flat_map(|y| (0..3).map(move |x| IVec2::new(x, y)))
            .filter(|cell| {
                app.world()
                    .resource::<HeldGround>()
                    .is_live_ground(*cell, SwarmId::PLAYER)
            })
            .count();
        (filaments, held)
    };
    let (first, held) = lay();
    assert_eq!(held, 9, "the whole block grows");
    assert_eq!(first, lay().0);
}

#[test]
fn every_uncontested_candidate_grows_in_the_same_review_and_is_held_without_waiting() {
    let mut app = planning_app();
    let corner = IVec2::ONE;
    let swarm = player_holding_east(&mut app, []);
    settle(&mut app);
    assert!(
        app.world()
            .resource::<HeldGround>()
            .is_live_ground(EAST, SwarmId::PLAYER)
    );
    assert!(planned(&mut app).is_empty());

    claim(&mut app, [NORTH, corner, FAR_EAST]);
    // One review.
    for _ in 0..7 {
        app.update();
    }
    let into = planned_into(&mut app);
    assert!(
        [NORTH, corner, FAR_EAST]
            .iter()
            .all(|cell| into.contains(cell)),
        "every candidate is planned for in the same review: {into:?}"
    );
    assert_eq!(growing(&app), [FAR_EAST, NORTH, corner]);
    assert_eq!(objective(&app), None);

    build_planned(&mut app, swarm);
    settle(&mut app);
    for cell in [NORTH, corner, FAR_EAST] {
        assert!(
            app.world()
                .resource::<HeldGround>()
                .is_live_ground(cell, SwarmId::PLAYER),
            "{cell} is held"
        );
    }
}

#[test]
fn candidates_whose_paths_share_navigation_cells_plan_each_cell_once() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST, NORTH]);
    // The home Filament's only way out is the corridor north through (5, 2) and (5, 3).
    for cell in [
        IVec2::new(4, 1),
        IVec2::new(6, 1),
        IVec2::new(5, 0),
        IVec2::new(4, 2),
        IVec2::new(6, 2),
        IVec2::new(4, 3),
        IVec2::new(6, 3),
    ] {
        block(&mut app, cell);
    }
    settle(&mut app);

    assert_eq!(growing(&app), [EAST, NORTH]);
    let cells = planned(&mut app);
    assert_eq!(
        planned_into(&mut app),
        [HOME, EAST, NORTH].into_iter().collect()
    );
    let corridor = cells
        .iter()
        .filter(|cell| [IVec2::new(5, 2), IVec2::new(5, 3)].contains(cell))
        .count();
    assert_eq!(
        corridor, 2,
        "both paths run through the corridor: {cells:?}"
    );
    let mut unique = cells.clone();
    unique.dedup();
    assert_eq!(unique, cells, "no navigation cell is planned twice");
}

#[test]
fn a_claim_another_swarm_holds_is_the_objective_while_the_others_grow() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST, NORTH]);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    paint(&mut app, OPPONENT, [EAST]);
    common::spawn_filament(&mut app, opponent, nav_cell_center(IVec2::new(12, 3)));
    settle(&mut app);

    assert_eq!(
        objective(&app).map(|objective| (objective.cell, objective.contested)),
        Some((EAST, true))
    );
    assert_eq!(growing(&app), [NORTH], "the held claim is not grown into");
    let into = planned_into(&mut app);
    assert!(
        !into.contains(&EAST),
        "no Filament in a cell another swarm holds"
    );
    assert!(
        into.contains(&NORTH),
        "the uncontested claim grows meanwhile"
    );
}

#[test]
fn a_hostile_defender_makes_a_growing_cell_the_objective_only_when_there_is_none() {
    let mut app = planning_app();
    player(&mut app, [HOME, NORTH, EAST]);
    common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    settle(&mut app);
    assert_eq!(objective(&app), None);

    hostile_defender_in(&mut app, NORTH);
    settle(&mut app);
    assert_eq!(
        objective(&app).map(|objective| (objective.cell, objective.contested)),
        Some((NORTH, true)),
        "a hostile Defender contests a growing cell, which becomes the Objective"
    );
    assert!(
        planned_into(&mut app).contains(&NORTH),
        "and it keeps growing"
    );

    hostile_defender_in(&mut app, EAST);
    settle(&mut app);
    assert_eq!(
        objective(&app).map(|objective| objective.cell),
        Some(NORTH),
        "with an Objective, a later-claimed contested cell is not one"
    );
    assert!(growing(&app).contains(&EAST), "it goes on growing");
}

#[test]
fn an_objective_that_turns_clear_stays_the_objective_and_grows() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST, NORTH]);
    common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    let intruder = hostile_defender_in(&mut app, NORTH);
    settle(&mut app);
    assert_eq!(objective(&app).map(|objective| objective.cell), Some(NORTH));

    app.world_mut().despawn(intruder);
    settle(&mut app);
    let kept = objective(&app).expect("the Objective stays while it is clear");
    assert_eq!((kept.cell, kept.contested), (NORTH, false));
    assert!(growing(&app).contains(&NORTH));
    assert!(planned_into(&mut app).contains(&NORTH));
}

#[test]
fn growing_cells_are_planned_oldest_claim_first() {
    for (claims, first, second) in [
        ([HOME, NORTH, EAST], NORTH, EAST),
        ([HOME, EAST, NORTH], EAST, NORTH),
    ] {
        let mut app = planning_app();
        player(&mut app, claims);
        settle(&mut app);
        let world = app.world_mut();
        let plans = world
            .query::<(Entity, &PlannedStructure, &Transform)>()
            .iter(world)
            .filter(|(_, plan, _)| plan.kind == PlannedKind::Filament)
            .map(|(entity, _, transform)| (world_to_cell(transform.translation.truncate()), entity))
            .collect::<Vec<_>>();
        let latest = |cell| {
            plans
                .iter()
                .filter(|plan| plan.0 == cell)
                .map(|plan| plan.1.index())
                .max()
        };
        let earliest = |cell| {
            plans
                .iter()
                .filter(|plan| plan.0 == cell)
                .map(|plan| plan.1.index())
                .min()
        };
        assert!(latest(first).is_some() && earliest(second).is_some());
        assert!(
            latest(first) < earliest(second),
            "claimed in the order {claims:?}"
        );
    }
}

#[test]
fn an_older_contested_claim_replaces_the_objective_only_before_a_wave_sets_out() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Waves;

    for committed in [false, true] {
        let mut app = planning_app();
        player(&mut app, [HOME, NORTH, EAST]);
        common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
        hostile_defender_in(&mut app, EAST);
        settle(&mut app);
        assert_eq!(objective(&app).map(|objective| objective.cell), Some(EAST));
        if committed {
            for offset in [-30.0, 0.0, 30.0] {
                let defender = common::spawn_stationary_defender_at(
                    &mut app,
                    common::cell_world_center(HOME) + Vec2::X * offset,
                    SwarmId::PLAYER,
                );
                app.world_mut()
                    .entity_mut(defender)
                    .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::MusterMember);
            }
            settle(&mut app);
            assert!(
                app.world()
                    .resource::<Waves>()
                    .out(SwarmId::PLAYER)
                    .is_some()
            );
        }
        hostile_defender_in(&mut app, NORTH);
        settle(&mut app);
        let expected = if committed { EAST } else { NORTH };
        assert_eq!(
            objective(&app).map(|objective| objective.cell),
            Some(expected)
        );
    }
}

#[test]
fn the_objective_is_the_earliest_claimed_contested_candidate() {
    for (claims, expected) in [([HOME, EAST, NORTH], EAST), ([HOME, NORTH, EAST], NORTH)] {
        let mut app = planning_app();
        player(&mut app, claims);
        common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
        hostile_defender_in(&mut app, EAST);
        hostile_defender_in(&mut app, NORTH);
        settle(&mut app);
        assert_eq!(
            objective(&app).map(|objective| objective.cell),
            Some(expected),
            "claimed in the order {claims:?}"
        );
    }
}

#[test]
fn a_claim_made_again_after_a_release_is_the_newest() {
    let mut app = planning_app();
    player(&mut app, [HOME, NORTH, EAST]);
    common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(NORTH, SwarmId::PLAYER);
    claim(&mut app, [NORTH]);
    hostile_defender_in(&mut app, EAST);
    hostile_defender_in(&mut app, NORTH);
    settle(&mut app);
    assert_eq!(objective(&app).map(|objective| objective.cell), Some(EAST));
}

#[test]
fn a_swarm_plans_no_filament_in_a_cell_another_swarm_holds() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST]);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    paint(&mut app, OPPONENT, [EAST]);
    common::spawn_filament(&mut app, opponent, nav_cell_center(IVec2::new(12, 3)));
    settle(&mut app);

    assert_eq!(
        objective(&app),
        Some(Objective {
            cell: EAST,
            contested: true,
            hostile_defenders: 0,
            muster: HOME
        }),
        "the held claim is the Objective and is contested"
    );
    assert!(
        planned(&mut app)
            .iter()
            .all(|cell| stands_in(*cell) != EAST),
        "a contested Objective waits"
    );
}

#[test]
fn a_hostile_defender_contests_the_objective_without_stopping_growth() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST]);
    common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    common::spawn_stationary_defender_at(&mut app, get_world_from_zone(EAST), OPPONENT);
    settle(&mut app);

    assert_eq!(
        objective(&app),
        Some(Objective {
            cell: EAST,
            contested: true,
            hostile_defenders: 1,
            muster: HOME
        })
    );
    assert!(
        planned(&mut app)
            .iter()
            .any(|cell| stands_in(*cell) == EAST),
        "a passing hostile Defender does not stop Filaments being planned"
    );
}

#[test]
fn planned_filaments_are_cancelled_only_when_their_claim_is_erased() {
    let mut app = planning_app();
    player(&mut app, [HOME, EAST]);
    settle(&mut app);
    let before = planned(&mut app);
    assert!(before.iter().any(|cell| stands_in(*cell) == EAST));

    common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    common::spawn_stationary_defender_at(&mut app, get_world_from_zone(EAST), OPPONENT);
    settle(&mut app);
    assert_eq!(
        planned(&mut app),
        before,
        "a hostile Defender cancels nothing"
    );

    assert!(
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .release(EAST, SwarmId::PLAYER)
    );
    settle(&mut app);
    let after = planned(&mut app);
    assert!(after.iter().all(|cell| stands_in(*cell) == HOME));
    assert_eq!(
        after,
        before
            .into_iter()
            .filter(|cell| stands_in(*cell) == HOME)
            .collect::<Vec<_>>(),
        "plans in claimed cells stay"
    );
    assert_eq!(objective(&app), None);
}

/// Navigation cells of every planned Filament, with the swarm that owns it.
fn planned_by_owner(app: &mut App) -> Vec<(IVec2, Entity)> {
    let world = app.world_mut();
    let mut plans = world
        .query::<(&PlannedStructure, &Transform, &OwnerSwarm)>()
        .iter(world)
        .filter(|(plan, ..)| plan.kind == PlannedKind::Filament)
        .map(|(_, transform, owner)| {
            let cell = (transform.translation.truncate() / CELL_WIDTH)
                .floor()
                .as_ivec2();
            (cell, owner.0)
        })
        .collect::<Vec<_>>();
    plans.sort_unstable_by_key(|(cell, _)| (cell.y, cell.x));
    plans
}

#[test]
fn two_swarms_growing_into_one_cell_at_once_plan_different_navigation_cells() {
    let mut app = planning_app();
    let player = player(&mut app, [HOME, EAST]);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::splat(2_000.0), &[]);
    paint(&mut app, OPPONENT, [EAST, FAR_EAST]);
    common::spawn_filament(&mut app, opponent, nav_cell_center(IVec2::new(16, 3)));
    settle(&mut app);

    let plans = planned_by_owner(&mut app);
    for owner in [player, opponent] {
        assert!(
            plans
                .iter()
                .any(|(cell, plan_owner)| *plan_owner == owner && stands_in(*cell) == EAST),
            "each swarm plans into EAST: {plans:?}"
        );
    }
    let mut cells = plans.iter().map(|(cell, _)| *cell).collect::<Vec<_>>();
    cells.dedup();
    assert_eq!(
        cells.len(),
        plans.len(),
        "no navigation cell is planned twice: {plans:?}"
    );
}

/// Times one planning review with 1, 10 and 60 growing cells around a held
/// block. Run with `--ignored --nocapture`.
#[test]
#[ignore = "a timing measurement, not a check"]
fn measure_the_planning_review_by_growing_cell_count() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::filament_planning_system;
    for count in [1usize, 10, 60] {
        let mut app = planning_app();
        app.insert_resource(ClaimGrid::new(48, 48));
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        // Hold a 15 x 15 block, whose 60 edge neighbours can all be claimed.
        let held = (8..23)
            .flat_map(|y| (8..23).map(move |x| IVec2::new(x, y)))
            .collect::<Vec<_>>();
        claim(&mut app, held.iter().copied());
        common::hold_cells(&mut app, swarm, &held);
        let centre = IVec2::splat(15);
        let mut ring = (7..24)
            .flat_map(|y| (7..24).map(move |x| IVec2::new(x, y)))
            .filter(|cell| {
                let away = (*cell - centre).abs();
                away.max_element() == 8 && away.min_element() < 8
            })
            .collect::<Vec<_>>();
        ring.sort_by_key(|cell| (cell.y, cell.x));
        app.update();
        claim(&mut app, ring.into_iter().take(count));
        app.update();
        let reviews = 20;
        let mut total = std::time::Duration::ZERO;
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..reviews {
            let start = std::time::Instant::now();
            app.world_mut()
                .run_system_cached(filament_planning_system)
                .unwrap();
            let took = start.elapsed();
            total += took;
            worst = worst.max(took);
            // Let the next review run.
            for _ in 0..6 {
                app.update();
            }
        }
        eprintln!(
            "MEASURE {count} claims: growing {}, mean {:?}, worst {:?}",
            growing(&app).len(),
            total / reviews,
            worst
        );
    }
}

/// The player's planned Filaments that are Rejoin plans, by navigation cell.
fn rejoin_plans(app: &mut App) -> Vec<IVec2> {
    let world = app.world_mut();
    let mut cells = world
        .query::<(&PlannedStructure, &Transform)>()
        .iter(world)
        .filter(|(plan, _)| plan.is_rejoin())
        .map(|(_, transform)| {
            (transform.translation.truncate() / CELL_WIDTH)
                .floor()
                .as_ivec2()
        })
        .collect::<Vec<_>>();
    cells.sort_unstable_by_key(|cell| (cell.y, cell.x));
    cells
}

#[test]
fn a_group_cut_off_beside_live_ground_is_rejoined_by_the_cheapest_path_before_any_growth() {
    let mut app = planning_app();
    let swarm = player_holding_east(&mut app, [FAR_EAST]);
    // Built wire standing in EAST by itself, two navigation cells from the
    // swarm's live row.
    let piece = filament(&mut app, swarm, IVec2::new(9, 5));
    settle(&mut app);
    let rejoin = rejoin_plans(&mut app);
    assert_eq!(
        rejoin,
        vec![IVec2::new(9, 4)],
        "one piece joins it to the row"
    );
    build_planned(&mut app, swarm);
    settle(&mut app);
    assert!(
        app.world().resource::<HeldGround>().is_live(piece),
        "the piece is live once joined"
    );
}

#[test]
fn a_group_far_from_live_ground_gets_no_rejoin_plan() {
    let mut app = planning_app();
    let swarm = player_holding_east(&mut app, [FAR_EAST]);
    // Wire in FAR_EAST, which the live row does not reach or touch.
    filament(&mut app, swarm, IVec2::new(24, 5));
    settle(&mut app);
    assert!(rejoin_plans(&mut app).is_empty());
}

#[test]
fn a_rejoin_plan_is_cancelled_when_its_group_joins_by_another_route_or_is_gone() {
    for route in [true, false] {
        let mut app = planning_app();
        let swarm = player_holding_east(&mut app, [FAR_EAST]);
        let piece = filament(&mut app, swarm, IVec2::new(9, 5));
        settle(&mut app);
        assert_eq!(rejoin_plans(&mut app), vec![IVec2::new(9, 4)]);
        if route {
            // The group joins the row by a wire of its own.
            for nav in [IVec2::new(10, 5), IVec2::new(10, 4)] {
                filament(&mut app, swarm, nav);
            }
        } else {
            app.world_mut().despawn(piece);
        }
        settle(&mut app);
        assert!(
            rejoin_plans(&mut app).is_empty(),
            "the plan has no group to join (another route: {route})"
        );
    }
}

#[test]
fn a_worker_takes_a_rejoin_plan_before_an_older_planned_filament() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedStructureClaim;

    let mut app = common::sim_app_with_planned();
    app.insert_resource(ClaimGrid::new(16, 16));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    claim(&mut app, [HOME, EAST]);
    let plan = |app: &mut App, nav: IVec2, rejoin: bool| {
        let plan = PlannedStructure::new(PlannedKind::Filament, stands_in(nav));
        app.world_mut()
            .spawn((
                if rejoin { plan.for_rejoin() } else { plan },
                OwnerSwarm(swarm),
                PlannedKind::Filament.footprint_transform(nav_cell_center(nav).extend(0.0)),
            ))
            .id()
    };
    // The older plan is in the cell claimed first and nearer the Worker.
    let older = plan(&mut app, IVec2::new(2, 2), false);
    let rejoin = plan(&mut app, IVec2::new(12, 2), true);
    let worker = common::spawn_worker_at(&mut app, nav_cell_center(IVec2::new(3, 2)));
    for _ in 0..30 {
        app.update();
        if app.world().get::<PlannedStructureClaim>(worker).is_some() {
            break;
        }
    }
    let claim = app
        .world()
        .get::<PlannedStructureClaim>(worker)
        .expect("the Worker takes a plan");
    assert_eq!(claim.target, rejoin, "not the older plan {older:?}");
}
