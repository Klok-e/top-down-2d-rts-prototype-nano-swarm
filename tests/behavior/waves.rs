//! Waves: the gathered Reserve sets out together for a contested Objective,
//! later groups join it, it is broken at half, it is committed until its
//! Objective ends, a failed Objective is barred for a while, and the members
//! nearest the centre of a taken cell become its Garrison.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        CombatPlugin, DefenderResponse, DefenderRout, GarrisonPost, GrowingCells, NanobotType,
        Objectives, PlannedKind, PlannedStructure, PopulationDemand, PopulationDemandPlugin,
        SwarmId, SwarmMember, WaveMember, Waves, world_to_cell,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

use common::HeldCellsFixture;

const WEST: IVec2 = IVec2::new(0, 1);
const MIDDLE: IVec2 = IVec2::new(1, 1);
/// The player's Muster Cell for the Objective east of it.
const MUSTER: IVec2 = IVec2::new(2, 1);
/// The cell the player claims and the opponent holds.
const OBJECTIVE: IVec2 = IVec2::new(3, 1);

struct Scene {
    app: App,
    player: HeldCellsFixture,
    opponent: Option<HeldCellsFixture>,
    enemy: SwarmId,
}

/// The player claims and holds WEST, MIDDLE and MUSTER and claims `claimed`;
/// the opponent holds `enemy_cells`, a line that starts at OBJECTIVE, unless
/// it is empty. Objectives are chosen once held ground is published. Posts
/// are reviewed only once, before any Defender exists, so every Defender is
/// in the Reserve or a Wave.
fn scene(enemy_cells: &[IVec2], claimed: &[IVec2]) -> Scene {
    scene_with(enemy_cells, claimed, false)
}

/// [`scene`], with Defenders that fight and rout if `combat`.
fn scene_with(enemy_cells: &[IVec2], claimed: &[IVec2], combat: bool) -> Scene {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(IntentGrid::new(32, 32));
    if combat {
        app.add_plugins(CombatPlugin);
    }
    tuning(&mut app).combat.garrison_review_ticks = u32::MAX;
    // The odds these tests count out; the shipped odds have their own test.
    tuning(&mut app).combat.wave_odds = 1.5;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let enemy = *app.world().get::<SwarmId>(opponent_swarm).unwrap();
    let player = common::hold_cells(&mut app, swarm, &[WEST, MIDDLE, MUSTER]);
    let opponent = (!enemy_cells.is_empty())
        .then(|| common::hold_cells(&mut app, opponent_swarm, enemy_cells));
    common::claim_cells(&mut app, enemy, enemy_cells.iter().copied());
    common::claim_cells(
        &mut app,
        SwarmId::PLAYER,
        [WEST, MIDDLE, MUSTER]
            .into_iter()
            .chain(claimed.iter().copied()),
    );
    advance(&mut app, 12);
    Scene {
        app,
        player,
        opponent,
        enemy,
    }
}

/// The scene with one claimed enemy cell, the contested Objective.
fn one_enemy_cell() -> Scene {
    scene(&[OBJECTIVE], &[OBJECTIVE])
}

fn advance(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

fn tuning(app: &mut App) -> Mut<'_, Tuning> {
    app.world_mut().resource_mut::<Tuning>()
}

/// `count` player Defenders that never move, standing in `cell`.
fn stationary_in(app: &mut App, cell: IVec2, count: usize) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
            common::spawn_stationary_defender_at(
                app,
                common::cell_world_center(cell) + offset,
                SwarmId::PLAYER,
            )
        })
        .collect()
}

/// The player's Defenders out in a Wave, returning ones included.
fn members(app: &mut App) -> Vec<(Entity, WaveMember)> {
    let world = app.world_mut();
    let mut members = world
        .query::<(Entity, &WaveMember, &SwarmMember)>()
        .iter(world)
        .filter(|(.., swarm)| swarm.0 == SwarmId::PLAYER)
        .map(|(entity, member, _)| (entity, *member))
        .collect::<Vec<_>>();
    members.sort_by_key(|(entity, _)| *entity);
    members
}

fn out(app: &mut App) -> Vec<Entity> {
    members(app)
        .into_iter()
        .filter(|(_, member)| member.returning_to.is_none())
        .map(|(entity, _)| entity)
        .collect()
}

fn objective(app: &App) -> Option<IVec2> {
    app.world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .map(|objective| objective.cell)
}

fn waves(app: &App) -> &Waves {
    app.world().resource::<Waves>()
}

fn place(app: &mut App, entity: Entity, position: Vec2) {
    app.world_mut()
        .get_mut::<Transform>(entity)
        .unwrap()
        .translation = position.extend(0.0);
}

/// Replace the opponent's hold on its cells with the player's, by Filaments
/// laid from MUSTER into OBJECTIVE.
fn take_objective(scene: &mut Scene) {
    let opponent = scene.opponent.take().expect("the opponent holds the cell");
    for filament in opponent.filaments.into_values().flatten() {
        scene.app.world_mut().despawn(filament);
    }
    scene.player.extend(&mut scene.app, MUSTER, OBJECTIVE);
}

#[test]
fn no_wave_sets_out_for_an_objective_that_turned_clear() {
    let Scene { mut app, enemy, .. } = scene(&[], &[OBJECTIVE]);
    let intruder =
        common::spawn_stationary_defender_at(&mut app, common::cell_world_center(OBJECTIVE), enemy);
    advance(&mut app, 12);
    app.world_mut().despawn(intruder);
    advance(&mut app, 12);
    let objective = app
        .world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .expect("the contested claim stays the Objective once clear");
    assert_eq!((objective.cell, objective.muster), (OBJECTIVE, MUSTER));
    assert!(!objective.contested);
    stationary_in(&mut app, MUSTER, 20);
    advance(&mut app, 60);
    assert!(members(&mut app).is_empty());
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 0);
}

/// The gathered count at which a Wave sets out for `enemy_cells` claimed
/// cells the opponent holds: one fewer gathered Defender sets nothing out.
fn assert_sets_out_at(enemy_cells: &[IVec2], ready: usize) {
    let Scene { mut app, .. } = scene(enemy_cells, enemy_cells);
    assert!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .is_some_and(|objective| objective.cell == OBJECTIVE && objective.contested)
    );
    let first = stationary_in(&mut app, MUSTER, ready - 1);
    advance(&mut app, 30);
    assert!(members(&mut app).is_empty(), "{} gathered wait", ready - 1);
    let last = stationary_in(&mut app, MUSTER, 1);
    app.update();
    let mut expected = first;
    expected.extend(last);
    expected.sort();
    assert_eq!(out(&mut app), expected, "{ready} gathered set out together");
    let members = members(&mut app);
    assert!(members.iter().all(|(_, member)| member.muster == MUSTER));
    let wave = waves(&app).out(SwarmId::PLAYER).unwrap();
    assert_eq!((wave.objective, wave.set_out), (OBJECTIVE, ready as u32));
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 1);
}

#[test]
fn a_wave_for_one_claimed_enemy_cell_sets_out_at_three_quarters_of_wave_min() {
    // The Wave target is wave_min, 12, and three quarters of it is 9.
    assert_sets_out_at(&[OBJECTIVE], 9);
}

#[test]
fn a_wave_for_five_claimed_enemy_cells_sets_out_at_three_quarters_of_twenty() {
    let cells = (0..5)
        .map(|step| OBJECTIVE + IVec2::X * step)
        .collect::<Vec<_>>();
    // Five Garrisons of four make a target of 20, and three quarters is 15.
    assert_sets_out_at(&cells, 15);
}

#[test]
fn later_groups_join_the_wave_until_it_has_wave_cap_living_members() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_cap = 6;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);
    for member in out(&mut app) {
        place(&mut app, member, common::cell_world_center(OBJECTIVE));
    }

    let joining = stationary_in(&mut app, MUSTER, 3);
    advance(&mut app, 10);
    assert_eq!(out(&mut app).len(), 4, "three gathered do not reach four");
    let fourth = stationary_in(&mut app, MUSTER, 1);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 8, "the next four set out together and join");
    assert!(
        joining
            .iter()
            .chain(&fourth)
            .all(|entity| wave.contains(entity))
    );
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().set_out, 8);
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 1, "one Wave");
    for member in &wave {
        place(&mut app, *member, common::cell_world_center(OBJECTIVE));
    }

    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 10);
    assert_eq!(
        out(&mut app).len(),
        8,
        "a Wave with wave_cap living members takes no more"
    );
}

#[test]
fn a_wave_is_broken_once_fewer_than_half_of_those_that_set_out_live() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    for member in &wave {
        place(&mut app, *member, common::cell_world_center(OBJECTIVE));
    }

    for member in &wave[..2] {
        app.world_mut().despawn(*member);
    }
    advance(&mut app, 5);
    assert!(
        waves(&app).out(SwarmId::PLAYER).is_some(),
        "half of the Wave still fights"
    );
    assert_eq!(objective(&app), Some(OBJECTIVE));

    app.world_mut().despawn(wave[2]);
    app.update();
    assert!(waves(&app).out(SwarmId::PLAYER).is_none());
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).broken, 1);
    assert_ne!(
        objective(&app),
        Some(OBJECTIVE),
        "a broken Wave ends its Objective"
    );
    assert_eq!(
        members(&mut app),
        vec![(
            wave[3],
            WaveMember {
                muster: MUSTER,
                returning_to: Some(MUSTER),
            }
        )],
        "the survivor returns to the Muster Cell it set out from"
    );
}

#[test]
fn a_returning_member_rejoins_the_reserve_on_arriving() {
    // A Wave of four, one of whom survives its breaking.
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    for member in &wave {
        place(&mut app, *member, common::cell_world_center(OBJECTIVE));
    }
    for member in &wave[..3] {
        app.world_mut().despawn(*member);
    }
    app.update();
    let survivor = wave[3];
    assert_eq!(
        app.world()
            .get::<WaveMember>(survivor)
            .unwrap()
            .returning_to,
        Some(MUSTER)
    );
    let destination = app
        .world()
        .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::DirectMovementComponent>(survivor)
        .map(|movement| world_to_cell(movement.xy));
    assert_eq!(
        destination,
        Some(MUSTER),
        "it heads back to the Muster Cell"
    );
    place(&mut app, survivor, common::cell_world_center(MUSTER));
    app.update();
    assert!(
        app.world().get::<WaveMember>(survivor).is_none(),
        "arrived, it is in the Reserve again"
    );
}

#[test]
fn an_objective_a_wave_left_unheld_is_barred_for_objective_retry_ticks() {
    let Scene { mut app, .. } = one_enemy_cell();
    let retry = 300;
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
        tuning.combat.objective_retry_ticks = retry;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    for member in &wave {
        app.world_mut().despawn(*member);
    }
    app.update();
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).broken, 1);

    let mut barred_for = 0;
    while objective(&app) != Some(OBJECTIVE) {
        assert!(barred_for < retry as usize + 20, "the bar lifts");
        app.update();
        barred_for += 1;
    }
    assert!(
        barred_for + 1 >= retry as usize,
        "the cell is no Objective for {retry} ticks, only {barred_for}"
    );
}

#[test]
fn a_cell_barred_after_its_wave_broke_is_no_objective_but_keeps_growing() {
    let Scene { mut app, enemy, .. } = scene(&[], &[OBJECTIVE]);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    // Only a hostile Defender contests the claim; no other swarm holds it.
    common::spawn_stationary_defender_at(&mut app, common::cell_world_center(OBJECTIVE), enemy);
    advance(&mut app, 12);
    assert_eq!(objective(&app), Some(OBJECTIVE));
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    for member in &wave {
        app.world_mut().despawn(*member);
    }
    app.update();
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).broken, 1);

    advance(&mut app, 12);
    assert_ne!(objective(&app), Some(OBJECTIVE), "the bar holds");
    assert!(
        app.world()
            .resource::<GrowingCells>()
            .get(SwarmId::PLAYER)
            .contains(&OBJECTIVE),
        "a barred cell no other swarm holds still grows"
    );
}

#[test]
fn a_wave_whose_claim_is_erased_fights_on_until_the_cell_is_clear_and_lays_no_filaments() {
    // Only the opponent's Filaments hold the Objective; its Root stands beyond.
    let Scene {
        mut app,
        enemy,
        player,
        ..
    } = scene(&[OBJECTIVE + IVec2::X, OBJECTIVE], &[OBJECTIVE]);
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::CombatPlugin);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    app.world_mut().resource_mut::<IntentGrid>().erase(
        OBJECTIVE,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    for member in &wave {
        app.world_mut()
            .entity_mut(*member)
            .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::VelocityComponent::default());
    }

    let filament_plans_in_objective = |app: &mut App| {
        let world = app.world_mut();
        world
            .query::<(
                &PlannedStructure,
                &Transform,
                &top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm,
            )>()
            .iter(world)
            .filter(|(plan, transform, owner)| {
                owner.0 == player.owner
                    && plan.kind == PlannedKind::Filament
                    && world_to_cell(transform.translation.truncate()) == OBJECTIVE
            })
            .count()
    };
    let mut held_by_enemy = true;
    for _ in 0..3_600 {
        app.update();
        assert_eq!(filament_plans_in_objective(&mut app), 0);
        held_by_enemy = app
            .world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .is_held_by(OBJECTIVE, enemy);
        if held_by_enemy {
            assert_eq!(
                objective(&app),
                Some(OBJECTIVE),
                "the erased claim stays the Objective while the cell is contested"
            );
            assert_eq!(out(&mut app).len(), 4, "the Wave is not called back");
        } else if waves(&app).out(SwarmId::PLAYER).is_none() {
            break;
        }
    }
    assert!(!held_by_enemy, "the Wave cleared the enemy hold");
    assert!(waves(&app).out(SwarmId::PLAYER).is_none(), "and then left");
    advance(&mut app, 30);
    assert_eq!(filament_plans_in_objective(&mut app), 0);
    assert!(
        members(&mut app)
            .iter()
            .all(|(_, member)| member.returning_to == Some(MUSTER))
    );
    assert_ne!(objective(&app), Some(OBJECTIVE));
}

#[test]
fn the_wave_members_nearest_the_centre_of_a_taken_cell_become_its_garrison() {
    let mut scene = one_enemy_cell();
    {
        let mut tuning = tuning(&mut scene.app);
        tuning.combat.wave_min = 6;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut scene.app, MUSTER, 6);
    scene.app.update();
    let wave = out(&mut scene.app);
    assert_eq!(wave.len(), 6);
    let centre = common::cell_world_center(OBJECTIVE);
    // Members 1, 3, 4 and 5 stand nearest the centre.
    for (member, distance) in wave.iter().zip([200.0, 10.0, 180.0, 40.0, 70.0, 100.0]) {
        place(&mut scene.app, *member, centre + Vec2::new(distance, 30.0));
    }

    take_objective(&mut scene);
    scene.app.update();
    scene.app.update();
    let posts = wave
        .iter()
        .map(|member| {
            scene
                .app
                .world()
                .get::<GarrisonPost>(*member)
                .map(|post| post.cell)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        posts,
        [
            None,
            Some(OBJECTIVE),
            None,
            Some(OBJECTIVE),
            Some(OBJECTIVE),
            Some(OBJECTIVE)
        ]
    );
    assert_eq!(waves(&scene.app).counts(SwarmId::PLAYER).completed, 1);
    assert!(waves(&scene.app).out(SwarmId::PLAYER).is_none());
    let returning = members(&mut scene.app);
    assert_eq!(
        returning
            .iter()
            .map(|(entity, _)| *entity)
            .collect::<Vec<_>>(),
        vec![wave[0], wave[2]]
    );
    assert!(
        returning
            .iter()
            .all(|(_, member)| member.returning_to == Some(MUSTER))
    );
}

#[test]
fn defender_demand_holds_the_wave_target_while_contested_and_counts_wave_members() {
    let Scene { mut app, .. } = one_enemy_cell();
    app.add_plugins(PopulationDemandPlugin);
    let demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    app.update();
    // Three Garrisons of four for the claimed and held cells, then the
    // Reserve target.
    assert_eq!(
        demand(&app),
        12 + 12,
        "the Wave target, wave_min, exceeds a Garrison for the one pending cell"
    );

    stationary_in(&mut app, MUSTER, 9);
    advance(&mut app, 2);
    assert_eq!(out(&mut app).len(), 9);
    assert_eq!(
        demand(&app),
        12 + 12 + 9,
        "the Wave's living members count on top"
    );

    let Scene { mut app, .. } = scene(&[], &[OBJECTIVE]);
    app.add_plugins(PopulationDemandPlugin);
    app.update();
    assert_eq!(
        demand(&app),
        12 + 4,
        "a clear Objective asks only for its Garrison"
    );
}

#[test]
fn hostiles_in_a_contested_objective_are_threats_to_its_wave_only() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    let reserve = stationary_in(&mut app, MUSTER, 1)[0];
    // Every Wave member answers the opponent's Root in the Objective.
    advance(&mut app, 2);
    let root_responses = wave
        .iter()
        .filter(|member| app.world().get::<DefenderResponse>(**member).is_some())
        .count();
    assert_eq!(
        root_responses, 4,
        "a hostile structure accepts the whole Wave"
    );
    assert!(
        app.world().get::<DefenderResponse>(reserve).is_none(),
        "the Reserve leaves the Objective's Threats to the Wave"
    );

    // A hostile Worker in the player's ground is a Threat to the Reserve, not
    // to the Wave.
    let intruder = app
        .world_mut()
        .spawn((
            top_down_2d_rts_prototype_nano_swarm::nanobot::Nanobot {},
            NanobotType::Worker,
            SwarmMember(SwarmId(1)),
            top_down_2d_rts_prototype_nano_swarm::nanobot::Health::default(),
            Transform::from_translation(common::cell_world_center(MIDDLE).extend(0.0)),
        ))
        .id();
    advance(&mut app, 2);
    assert_eq!(
        app.world()
            .get::<DefenderResponse>(reserve)
            .map(|response| response.target),
        Some(intruder)
    );
    for member in &wave {
        assert_ne!(
            app.world()
                .get::<DefenderResponse>(*member)
                .map(|response| response.target),
            Some(intruder),
            "a Wave that has set out answers no other Threat"
        );
    }
}

/// Defenders posted `counts` to WEST, MIDDLE and MUSTER, each standing in its
/// post, and posts reviewed every tick from now on.
fn garrisons(app: &mut App, counts: [usize; 3], stationary: bool) -> Vec<Entity> {
    tuning(app).combat.garrison_review_ticks = 1;
    let mut posted = Vec::new();
    for (cell, count) in [WEST, MIDDLE, MUSTER].into_iter().zip(counts) {
        for index in 0..count {
            let position =
                common::cell_world_center(cell) + Vec2::new(index as f32 * 30.0 - 45.0, -60.0);
            let defender = if stationary {
                common::spawn_stationary_defender_at(app, position, SwarmId::PLAYER)
            } else {
                common::spawn_defender_at(app, position)
            };
            app.world_mut()
                .entity_mut(defender)
                .insert(GarrisonPost { cell });
            posted.push(defender);
        }
    }
    posted
}

fn garrison_counts(app: &mut App) -> [usize; 3] {
    let world = app.world_mut();
    let posts = world
        .query::<&GarrisonPost>()
        .iter(world)
        .map(|post| post.cell)
        .collect::<Vec<_>>();
    [WEST, MIDDLE, MUSTER].map(|cell| posts.iter().filter(|post| **post == cell).count())
}

fn reserve(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    world
        .query_filtered::<(Entity, &NanobotType, &SwarmMember), (Without<GarrisonPost>, Without<WaveMember>)>()
        .iter(world)
        .filter(|(_, kind, member)| **kind == NanobotType::Defender && member.0 == SwarmId::PLAYER)
        .map(|(entity, ..)| entity)
        .collect()
}

#[test]
fn with_a_contested_objective_a_review_sends_garrison_defenders_to_the_muster_cell_down_to_the_floor()
 {
    let Scene { mut app, .. } = one_enemy_cell();
    garrisons(&mut app, [4, 4, 4], true);
    advance(&mut app, 2);
    // The Wave target is 12; with every Garrison down to the floor of one,
    // the Reserve has nine.
    assert_eq!(garrison_counts(&mut app), [1, 1, 1]);
    let reserve = reserve(&mut app);
    assert_eq!(reserve.len(), 9);
    for defender in reserve {
        let destination = app
            .world()
            .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::DirectMovementComponent>(defender)
            .map(|movement| world_to_cell(movement.xy));
        assert_eq!(destination, Some(MUSTER), "the Reserve gathers");
    }
}

#[test]
fn a_new_defender_joins_the_reserve_while_it_is_short_and_a_garrison_once_it_is_not() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        // No Garrison gives a Defender, so only new ones reach the Reserve.
        tuning.combat.garrison_floor = 4;
    }
    garrisons(&mut app, [4, 4, 3], true);
    advance(&mut app, 2);
    let first = stationary_in(&mut app, WEST, 1);
    advance(&mut app, 2);
    assert_eq!(garrison_counts(&mut app), [4, 4, 3]);
    assert_eq!(reserve(&mut app), first, "it joins the short Reserve");

    stationary_in(&mut app, WEST, 4);
    advance(&mut app, 2);
    assert_eq!(
        garrison_counts(&mut app),
        [4, 4, 4],
        "the fifth Reserve Defender fills the vacancy"
    );
    assert_eq!(reserve(&mut app).len(), 4);
}

#[test]
fn with_a_clear_objective_no_defender_leaves_a_garrison() {
    let Scene { mut app, .. } = scene(&[], &[OBJECTIVE]);
    garrisons(&mut app, [4, 4, 4], true);
    advance(&mut app, 10);
    assert_eq!(garrison_counts(&mut app), [4, 4, 4]);
    assert!(reserve(&mut app).is_empty());
}

#[test]
fn when_the_objective_ends_the_reserve_returns_to_the_emptiest_garrisons() {
    let Scene { mut app, .. } = one_enemy_cell();
    tuning(&mut app).combat.wave_min = 4;
    garrisons(&mut app, [4, 1, 3], true);
    advance(&mut app, 2);
    assert_eq!(garrison_counts(&mut app), [2, 1, 1]);
    assert_eq!(reserve(&mut app).len(), 4);
    assert!(members(&mut app).is_empty());

    app.world_mut().resource_mut::<IntentGrid>().erase(
        OBJECTIVE,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    advance(&mut app, 12);
    assert_eq!(objective(&app), None);
    // MIDDLE and MUSTER, the emptiest, first, then WEST and MIDDLE by the
    // lower column, so the last vacancy is MUSTER's.
    assert_eq!(garrison_counts(&mut app), [3, 3, 2]);
    assert!(reserve(&mut app).is_empty());
}

#[test]
fn later_groups_set_out_from_the_garrisons_while_the_wave_is_short_of_its_target() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        // A Wave target and wave_cap of eight, set out in groups of four.
        tuning.combat.wave_min = 8;
        tuning.combat.wave_cap = 8;
        tuning.combat.wave_ready_fraction = 0.5;
    }
    garrisons(&mut app, [4, 4, 4], false);
    advance(&mut app, 2);
    // 4,4,4 -> 4,4,3 -> 4,3,3 -> 3,3,3 -> 3,3,2 -> 3,2,2 -> 2,2,2 -> 2,2,1
    // -> 2,1,1, the Muster Cell's Garrison first among equally full ones.
    assert_eq!(garrison_counts(&mut app), [2, 1, 1]);
    let mut first = None;
    for _ in 0..1_200 {
        app.update();
        let out = out(&mut app).len();
        if first.is_none() && out > 0 {
            first = Some(out);
        }
        if out >= 8 {
            break;
        }
    }
    assert_eq!(first, Some(4), "the first four gathered set out");
    assert_eq!(out(&mut app).len(), 8, "the next four joined it");
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 1);
    assert_eq!(garrison_counts(&mut app), [2, 1, 1]);

    // With the target's living members out, production fills the Garrisons.
    for _ in 0..2 {
        common::spawn_defender_at(&mut app, common::cell_world_center(WEST));
    }
    advance(&mut app, 900);
    assert_eq!(garrison_counts(&mut app), [2, 2, 2]);
    assert_eq!(out(&mut app).len(), 8, "none join after wave_cap");
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().set_out, 8);
}

#[test]
fn a_wave_with_the_target_s_living_members_draws_no_more_from_the_garrisons() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    garrisons(&mut app, [4, 4, 4], true);
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 2);
    assert_eq!(out(&mut app).len(), 4, "the gathered four set out");
    advance(&mut app, 10);
    assert_eq!(
        garrison_counts(&mut app),
        [4, 4, 4],
        "the Wave has the Wave target's living members, so no Garrison gives more"
    );
}

#[test]
fn returning_wave_members_count_toward_the_reserve() {
    let Scene { mut app, .. } = one_enemy_cell();
    tuning(&mut app).combat.wave_min = 4;
    garrisons(&mut app, [4, 4, 4], true);
    // Four members of an ended Wave, still on their way to the Muster Cell.
    for member in stationary_in(&mut app, WEST, 4) {
        app.world_mut().entity_mut(member).insert(WaveMember {
            muster: MUSTER,
            returning_to: Some(MUSTER),
        });
    }
    advance(&mut app, 10);
    assert_eq!(garrison_counts(&mut app), [4, 4, 4]);
}

/// Advance until the player's Objective is `contested`, at most `ticks`.
fn until_contested(app: &mut App, contested: bool, ticks: usize) {
    for _ in 0..ticks {
        if app
            .world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .is_some_and(|objective| objective.contested == contested)
        {
            return;
        }
        app.update();
    }
    panic!("the Objective did not become contested = {contested}");
}

#[test]
fn a_contested_objective_that_turns_clear_keeps_the_defenders_drawn_for_it() {
    let Scene { mut app, enemy, .. } = scene(&[], &[OBJECTIVE]);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        // No Wave sets out with the three drawn into the Muster Cell.
        tuning.combat.wave_ready_fraction = 1.0;
    }
    let intruder =
        common::spawn_stationary_defender_at(&mut app, common::cell_world_center(OBJECTIVE), enemy);
    until_contested(&mut app, true, 600);
    garrisons(&mut app, [4, 4, 4], true);
    advance(&mut app, 2);
    assert_eq!(garrison_counts(&mut app), [4, 3, 1]);
    assert_eq!(reserve(&mut app).len(), 4);

    app.world_mut().despawn(intruder);
    until_contested(&mut app, false, 600);
    advance(&mut app, 10);
    assert_eq!(
        objective(&app),
        Some(OBJECTIVE),
        "the Objective still exists"
    );
    assert_eq!(
        garrison_counts(&mut app),
        [4, 3, 1],
        "a clear Objective returns nothing to the Garrisons"
    );
    assert_eq!(reserve(&mut app).len(), 4);
}

/// Rout `defender` by standing five hostile Defenders out in a Wave 200
/// units east of it: within engagement range, beyond attack range, and
/// stronger than it even with the Held Ground buff. Needs [`scene_with`]
/// combat.
fn rout(app: &mut App, defender: Entity, enemy: SwarmId) -> [Entity; 5] {
    let position = app
        .world()
        .get::<Transform>(defender)
        .unwrap()
        .translation
        .truncate();
    let hostiles = [-60.0, -30.0, 0.0, 30.0, 60.0].map(|dy| {
        let hostile =
            common::spawn_stationary_defender_at(app, position + Vec2::new(200.0, dy), enemy);
        app.world_mut().entity_mut(hostile).insert(WaveMember {
            muster: OBJECTIVE,
            returning_to: None,
        });
        hostile
    });
    for _ in 0..300 {
        if app.world().get::<DefenderRout>(defender).is_some() {
            return hostiles;
        }
        app.update();
    }
    panic!("the Defender did not rout");
}

#[test]
fn a_defender_in_a_rout_is_not_gathered() {
    let Scene { mut app, enemy, .. } = scene_with(&[OBJECTIVE], &[OBJECTIVE], true);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    // The routed Defender in the Muster Cell's north-west corner, the others
    // in its south-east corner, beyond the rout radius.
    let corner = common::cell_world_center(MUSTER) + Vec2::splat(200.0) * Vec2::new(-1.0, 1.0);
    let routed = common::spawn_stationary_defender_at(&mut app, corner, SwarmId::PLAYER);
    // The hostiles leave once it routs, so they are no odds against the Wave;
    // the Rout lasts its minimum time.
    for hostile in rout(&mut app, routed, enemy) {
        app.world_mut().despawn(hostile);
    }
    let far = common::cell_world_center(MUSTER) + Vec2::splat(200.0) * Vec2::new(1.0, -1.0);
    let others = (0..3)
        .map(|index| {
            common::spawn_stationary_defender_at(
                &mut app,
                far - Vec2::X * (index as f32 * 24.0),
                SwarmId::PLAYER,
            )
        })
        .collect::<Vec<_>>();
    advance(&mut app, 5);
    assert!(app.world().get::<DefenderRout>(routed).is_some());
    assert!(
        out(&mut app).is_empty(),
        "three gathered and one in a Rout wait"
    );
    let fourth =
        common::spawn_stationary_defender_at(&mut app, far + Vec2::Y * 24.0, SwarmId::PLAYER);
    app.update();
    let mut expected = others;
    expected.push(fourth);
    expected.sort();
    assert_eq!(
        out(&mut app),
        expected,
        "the four gathered set out without it"
    );
}

#[test]
fn a_wave_member_in_a_rout_does_not_count_toward_the_living_half() {
    let Scene { mut app, enemy, .. } = scene_with(&[OBJECTIVE], &[OBJECTIVE], true);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    for member in &wave[..2] {
        app.world_mut().despawn(*member);
    }
    // The two survivors in opposite corners of the Objective's row of cells,
    // beyond the rout radius of each other.
    let centre = common::cell_world_center(OBJECTIVE);
    place(&mut app, wave[2], centre + Vec2::new(-200.0, 200.0));
    place(
        &mut app,
        wave[3],
        centre + Vec2::new(200.0, -200.0) + Vec2::X * 300.0,
    );
    advance(&mut app, 2);
    assert!(
        waves(&app).out(SwarmId::PLAYER).is_some(),
        "two of four alive"
    );
    rout(&mut app, wave[2], enemy);
    app.update();
    assert_eq!(
        waves(&app).counts(SwarmId::PLAYER).broken,
        1,
        "one of four alive and not in a Rout breaks the Wave"
    );
}

#[test]
fn the_ready_count_stays_as_the_wave_set_out_with_it() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);
    // The Wave target doubles, but the Wave keeps its ready count of four.
    tuning(&mut app).combat.wave_min = 8;
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 8, "four gathered join the Wave");
    let wave = waves(&app).out(SwarmId::PLAYER).unwrap();
    assert_eq!((wave.ready, wave.set_out), (4, 8));
}

#[test]
fn a_hostile_nanobot_in_the_objective_is_a_threat_to_the_wave() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    let worker = common::spawn_worker_at(&mut app, common::cell_world_center(OBJECTIVE));
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(enemy));
    let reserve = stationary_in(&mut app, MUSTER, 1)[0];
    advance(&mut app, 2);
    let answering = wave
        .iter()
        .filter(|member| {
            app.world()
                .get::<DefenderResponse>(**member)
                .is_some_and(|response| response.target == worker)
        })
        .count();
    assert_eq!(answering, 1, "a hostile Worker accepts one Wave member");
    assert!(app.world().get::<DefenderResponse>(reserve).is_none());
}

#[test]
fn a_returning_wave_member_answers_no_threat() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    let returning = stationary_in(&mut app, WEST, 1)[0];
    app.world_mut().entity_mut(returning).insert(WaveMember {
        muster: MUSTER,
        returning_to: Some(MUSTER),
    });
    let worker = common::spawn_worker_at(&mut app, common::cell_world_center(WEST));
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(enemy));
    advance(&mut app, 3);
    assert!(app.world().get::<DefenderResponse>(returning).is_none());
    let reserve = stationary_in(&mut app, WEST, 1)[0];
    advance(&mut app, 3);
    assert_eq!(
        app.world()
            .get::<DefenderResponse>(reserve)
            .map(|response| response.target),
        Some(worker),
        "the hostile Worker in WEST is a Threat"
    );
}

fn posted_to(app: &mut App, cell: IVec2) -> Vec<Entity> {
    let world = app.world_mut();
    let mut posted = world
        .query::<(Entity, &GarrisonPost)>()
        .iter(world)
        .filter(|(_, post)| post.cell == cell)
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>();
    posted.sort();
    posted
}

#[test]
fn a_wave_with_fewer_than_garrison_size_alive_hands_them_all_over_and_a_review_fills_the_rest() {
    let mut scene = one_enemy_cell();
    {
        let mut tuning = tuning(&mut scene.app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    garrisons(&mut scene.app, [4, 4, 4], true);
    stationary_in(&mut scene.app, MUSTER, 4);
    let reserve = stationary_in(&mut scene.app, MIDDLE, 2);
    advance(&mut scene.app, 2);
    let wave = out(&mut scene.app);
    assert_eq!(wave.len(), 4);
    for member in &wave[..2] {
        scene.app.world_mut().despawn(*member);
    }
    take_objective(&mut scene);
    advance(&mut scene.app, 3);
    assert_eq!(waves(&scene.app).counts(SwarmId::PLAYER).completed, 1);
    let mut expected = wave[2..].to_vec();
    expected.extend(reserve);
    expected.sort();
    assert_eq!(
        posted_to(&mut scene.app, OBJECTIVE),
        expected,
        "both survivors are posted, and the Reserve fills the rest"
    );
}

#[test]
fn a_wave_whose_swarm_loses_live_ground_ends_and_its_members_rejoin_the_reserve() {
    let Scene {
        mut app, player, ..
    } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);
    for filament in player.filaments.into_values().flatten() {
        app.world_mut().despawn(filament);
    }
    advance(&mut app, 30);
    assert!(
        waves(&app).out(SwarmId::PLAYER).is_none(),
        "the Wave has ended"
    );
    assert_eq!(objective(&app), None);
    assert!(
        members(&mut app).is_empty(),
        "with no live ground its members rejoin the Reserve at once"
    );
}

#[test]
fn a_reserve_gathering_in_a_muster_cell_the_swarm_loses_sets_no_wave_out() {
    let Scene {
        mut app,
        mut player,
        ..
    } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 3);
    advance(&mut app, 2);
    assert!(out(&mut app).is_empty());
    player.release(&mut app, MUSTER);
    advance(&mut app, 30);
    assert_ne!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .map(|objective| objective.muster),
        Some(MUSTER),
        "a cell the swarm does not hold is no Muster Cell"
    );
    stationary_in(&mut app, MUSTER, 1);
    advance(&mut app, 30);
    assert!(
        out(&mut app).is_empty(),
        "four in a lost cell set no Wave out"
    );
}

/// `count` hostile Defenders standing still in `cell`, and the Objective
/// chosen again so it counts them.
fn hostiles_in(app: &mut App, enemy: SwarmId, cell: IVec2, count: usize) -> Vec<Entity> {
    let hostiles = (0..count)
        .map(|index| {
            let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
            common::spawn_stationary_defender_at(
                app,
                common::cell_world_center(cell) + offset,
                enemy,
            )
        })
        .collect();
    advance(app, 12);
    hostiles
}

fn hostile_defenders(app: &App) -> u32 {
    app.world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .map_or(0, |objective| objective.hostile_defenders)
}

#[test]
fn a_wave_waits_for_its_odds_against_the_hostile_defenders_in_the_objective() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    assert_eq!(hostile_defenders(&app), 4);
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "four gathered, the old ready count, wait: the odds against four ask for six"
    );
    stationary_in(&mut app, MUSTER, 2);
    app.update();
    assert_eq!(out(&mut app).len(), 6, "six gathered set out");
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().ready, 6);
}

#[test]
fn the_reserve_target_and_defender_demand_rise_with_the_hostile_defenders_past_wave_cap() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    app.add_plugins(PopulationDemandPlugin);
    tuning(&mut app).combat.wave_min = 4;
    let demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    app.update();
    assert_eq!(
        demand(&app),
        12 + 4,
        "the Wave target, with no hostile Defender"
    );
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    assert_eq!(demand(&app), 12 + 6, "one and a half times four");

    // The Reserve draws its six from the Garrisons.
    garrisons(&mut app, [4, 4, 4], true);
    advance(&mut app, 2);
    assert_eq!(garrison_counts(&mut app), [4, 1, 1]);
    assert_eq!(reserve(&mut app).len(), 6);

    hostiles_in(&mut app, enemy, OBJECTIVE, 44);
    assert_eq!(
        demand(&app),
        12 + 72,
        "one and a half times 48, past wave_cap"
    );
}

#[test]
fn a_wave_of_72_sets_out_against_48_hostile_defenders_and_takes_no_later_group() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    tuning(&mut app).combat.wave_ready_fraction = 1.0;
    hostiles_in(&mut app, enemy, OBJECTIVE, 48);
    stationary_in(&mut app, MUSTER, 71);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "71 of the 72 the odds ask for wait"
    );
    stationary_in(&mut app, MUSTER, 1);
    app.update();
    assert_eq!(out(&mut app).len(), 72, "72 set out, past wave_cap");
    // The Wave has more than wave_cap living members, so no group joins it.
    stationary_in(&mut app, MUSTER, 72);
    advance(&mut app, 10);
    assert_eq!(out(&mut app).len(), 72);
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().set_out, 72);
}

#[test]
fn of_two_swarms_mustering_in_each_others_objective_the_one_that_gathers_its_odds_sets_out() {
    // The opponent holds OBJECTIVE and FAR and claims MUSTER, so each swarm's
    // Objective is the other's Muster Cell.
    const FAR: IVec2 = IVec2::new(4, 1);
    let Scene { mut app, enemy, .. } = scene(&[OBJECTIVE, FAR], &[OBJECTIVE]);
    {
        let mut tuning = tuning(&mut app);
        // A Wave target and ready count of eight, so neither Reserve of
        // seven sets out before the odds count the other.
        tuning.combat.wave_min = 8;
        tuning.combat.wave_cap = 8;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    common::claim_cells(&mut app, enemy, [OBJECTIVE, FAR, MUSTER]);
    stationary_in(&mut app, MUSTER, 7);
    let opponent = hostiles_in(&mut app, enemy, OBJECTIVE, 7);
    advance(&mut app, 12);
    let objectives = app.world().resource::<Objectives>();
    let theirs = objectives.get(enemy).expect("the opponent's Objective");
    let ours = objectives
        .get(SwarmId::PLAYER)
        .expect("the player's Objective");
    assert_eq!((theirs.cell, theirs.muster), (MUSTER, OBJECTIVE));
    assert_eq!((ours.cell, ours.muster), (OBJECTIVE, MUSTER));
    assert!(
        out(&mut app).is_empty(),
        "seven face seven; each needs eleven"
    );

    // The player's larger production brings four more.
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 12);
    assert_eq!(out(&mut app).len(), 11, "eleven set out, past wave_cap");
    assert!(
        opponent
            .iter()
            .all(|defender| app.world().get::<WaveMember>(*defender).is_none()),
        "the opponent's seven would need seventeen"
    );
}

#[test]
fn an_objective_held_by_structures_or_a_garrison_of_four_keeps_the_old_ready_count() {
    // The Wave target is wave_min, 12, and its ready count nine; the odds
    // against four hostile Defenders ask for six.
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    stationary_in(&mut app, MUSTER, 8);
    advance(&mut app, 10);
    assert!(out(&mut app).is_empty());
    stationary_in(&mut app, MUSTER, 1);
    app.update();
    assert_eq!(out(&mut app).len(), 9);
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().ready, 9);
    // With only the opponent's structures in it, see
    // a_wave_for_one_claimed_enemy_cell_sets_out_at_three_quarters_of_wave_min.
}

fn posts(app: &mut App) -> Vec<(Entity, Option<IVec2>)> {
    let world = app.world_mut();
    let mut posts = world
        .query::<(Entity, &NanobotType, &SwarmMember, Option<&GarrisonPost>)>()
        .iter(world)
        .filter(|(_, kind, member, _)| {
            **kind == NanobotType::Defender && member.0 == SwarmId::PLAYER
        })
        .map(|(entity, .., post)| (entity, post.map(|post| post.cell)))
        .collect::<Vec<_>>();
    posts.sort_by_key(|(entity, _)| *entity);
    posts
}

#[test]
fn a_reserve_the_odds_drew_keeps_its_defenders_while_the_objective_is_clear() {
    let Scene { mut app, enemy, .. } = scene(&[], &[OBJECTIVE]);
    tuning(&mut app).combat.wave_min = 4;
    // Four hostile Defenders raise the Reserve target from four to six.
    let hostiles = hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    garrisons(&mut app, [4, 4, 4], true);
    advance(&mut app, 2);
    assert_eq!(garrison_counts(&mut app), [4, 1, 1]);
    let drawn = posts(&mut app);
    for hostile in hostiles {
        app.world_mut().despawn(hostile);
    }
    until_contested(&mut app, false, 600);
    advance(&mut app, 10);
    assert_eq!(
        posts(&mut app),
        drawn,
        "the clear Objective returns nothing"
    );
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    advance(&mut app, 10);
    assert_eq!(posts(&mut app), drawn, "and the next contest draws nothing");
}

#[test]
fn returning_members_count_toward_wave_cap() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_cap = 8;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);
    // Four members of an earlier Wave, still returning, bring it to wave_cap.
    for member in stationary_in(&mut app, WEST, 4) {
        app.world_mut().entity_mut(member).insert(WaveMember {
            muster: MUSTER,
            returning_to: Some(MUSTER),
        });
    }
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 5);
    assert_eq!(out(&mut app).len(), 4, "no group joins at wave_cap");
}

#[test]
fn the_wave_target_stops_at_wave_cap() {
    // Three claimed cells the opponent holds would ask for twelve; wave_cap
    // is eight, so eight gathered set the Wave out.
    let far = [OBJECTIVE, OBJECTIVE + IVec2::X, OBJECTIVE + IVec2::X * 2];
    let Scene { mut app, .. } = scene(&far, &far);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_cap = 8;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    stationary_in(&mut app, MUSTER, 7);
    advance(&mut app, 5);
    assert!(out(&mut app).is_empty());
    stationary_in(&mut app, MUSTER, 1);
    app.update();
    assert_eq!(out(&mut app).len(), 8);
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().ready, 8);
}

/// A swarm that out of every pair of its Reserve Defenders holds `count`
/// mobile ones gathered in `cell`.
fn mobile_in(app: &mut App, swarm: SwarmId, cell: IVec2, count: usize) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let offset = Vec2::new((index % 5) as f32 * 30.0 - 60.0, (index / 5) as f32 * 30.0);
            let defender = common::spawn_defender_at(app, common::cell_world_center(cell) + offset);
            app.world_mut()
                .entity_mut(defender)
                .insert(SwarmMember::new(swarm));
            defender
        })
        .collect()
}

/// The opponent's Root stands in FAR and its Filaments reach OBJECTIVE; it
/// claims MUSTER, so each swarm's Objective is the other's Muster Cell.
fn facing_reserves() -> (Scene, IVec2) {
    const FAR: IVec2 = IVec2::new(4, 1);
    let mut scene = scene_with(&[FAR, OBJECTIVE], &[OBJECTIVE], true);
    {
        let mut tuning = tuning(&mut scene.app);
        // A ready count of at least twelve, so no Reserve sets out before
        // the odds count the other.
        tuning.combat.wave_min = 12;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    common::claim_cells(&mut scene.app, scene.enemy, [FAR, OBJECTIVE, MUSTER]);
    advance(&mut scene.app, 12);
    (scene, FAR)
}

#[test]
fn two_facing_reserves_fight_and_the_larger_ones_wave_takes_its_objective() {
    let (scene, _) = facing_reserves();
    let Scene { mut app, enemy, .. } = scene;
    let theirs = mobile_in(&mut app, enemy, OBJECTIVE, 12);
    let ours = mobile_in(&mut app, SwarmId::PLAYER, MUSTER, 17);
    advance(&mut app, 12);
    let objectives = app.world().resource::<Objectives>();
    assert_eq!(
        objectives.get(enemy).map(|objective| objective.muster),
        Some(OBJECTIVE)
    );
    assert_eq!(objective(&app), Some(OBJECTIVE));
    assert!(
        out(&mut app).is_empty(),
        "seventeen against twelve wait for eighteen"
    );

    let mut set_out = None;
    for tick in 0..10_800 {
        app.update();
        if set_out.is_none() && waves(&app).counts(SwarmId::PLAYER).set_out > 0 {
            set_out = Some(tick);
        }
        if !app
            .world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .is_held_by(OBJECTIVE, enemy)
        {
            break;
        }
    }
    let lost = |defenders: &[Entity]| {
        defenders
            .iter()
            .filter(|defender| {
                app.world()
                    .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::Health>(**defender)
                    .is_none_or(|health| health.current < health.max)
            })
            .count()
    };
    assert!(
        lost(&theirs) > 0 && lost(&ours) > 0,
        "the two Reserves fought: both took damage"
    );
    assert!(set_out.is_some(), "the larger Reserve's Wave set out");
    assert!(
        !app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .is_held_by(OBJECTIVE, enemy),
        "and cleared the opponent from its Objective"
    );
}

#[test]
fn a_wave_weighs_a_hostile_reserve_beside_its_objective() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    // A Garrison of four in the Objective, and six more in the cell beside it.
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    hostiles_in(&mut app, enemy, OBJECTIVE + IVec2::Y, 6);
    assert_eq!(hostile_defenders(&app), 10);
    stationary_in(&mut app, MUSTER, 6);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "six, the odds against the Garrison alone, wait"
    );
    stationary_in(&mut app, MUSTER, 9);
    app.update();
    assert_eq!(
        out(&mut app).len(),
        15,
        "fifteen, the odds against both, set out"
    );
}

#[test]
fn the_reserve_target_demand_and_wave_weigh_hostiles_from_the_tick_they_arrive() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    app.add_plugins(PopulationDemandPlugin);
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    let demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    assert_eq!(demand(&app), 12 + 6);
    // Four more arrive just after a review and well before the next.
    for index in 0..4 {
        common::spawn_stationary_defender_at(
            &mut app,
            common::cell_world_center(OBJECTIVE + IVec2::Y) + Vec2::X * (index as f32 * 24.0),
            enemy,
        );
    }
    stationary_in(&mut app, MUSTER, 6);
    app.update();
    assert_eq!(hostile_defenders(&app), 8);
    assert_eq!(
        demand(&app),
        12 + 12,
        "the Reserve target is the odds against eight"
    );
    assert!(out(&mut app).is_empty(), "six, the odds against four, wait");
}

/// Rock over all of MUSTER but a strip 100 units tall along its south edge,
/// a fifth of its ground, which the Filament from MIDDLE still crosses.
fn rocky_muster(app: &mut App) {
    let strip = 100.0;
    common::spawn_rock_rectangle(
        app,
        common::cell_world_center(MUSTER) + Vec2::Y * (strip / 2.0),
        Vec2::new(256.0, (512.0 - strip) / 2.0),
    );
    advance(app, 12);
}

fn muster(app: &App) -> Option<IVec2> {
    app.world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .map(|objective| objective.muster)
}

#[test]
fn of_two_cells_beside_the_objective_the_one_with_room_is_the_muster_cell() {
    let Scene {
        mut app,
        mut player,
        ..
    } = one_enemy_cell();
    // The player also holds (3, 2), beside OBJECTIVE but farther from the
    // Root than MUSTER.
    let open = OBJECTIVE + IVec2::Y;
    player.extend(&mut app, MUSTER, MUSTER + IVec2::Y);
    player.extend(&mut app, MUSTER + IVec2::Y, open);
    common::claim_cells(&mut app, SwarmId::PLAYER, [MUSTER + IVec2::Y, open]);
    advance(&mut app, 12);
    assert_eq!(muster(&app), Some(MUSTER), "the nearer, with both open");
    rocky_muster(&mut app);
    assert_eq!(objective(&app), Some(OBJECTIVE));
    assert_eq!(muster(&app), Some(open), "the one with room");
}

#[test]
fn a_reserve_crowded_out_of_a_rocky_muster_cell_still_gathers_and_sets_out() {
    let Scene { mut app, .. } = one_enemy_cell();
    {
        let mut tuning = tuning(&mut app);
        tuning.combat.wave_min = 4;
        tuning.combat.wave_ready_fraction = 1.0;
    }
    rocky_muster(&mut app);
    assert_eq!(muster(&app), Some(MUSTER), "the only cell beside OBJECTIVE");
    let edge = common::cell_world_center(MUSTER) - Vec2::new(256.0, 200.0);
    let beside = |app: &mut App, dy: f32| {
        common::spawn_stationary_defender_at(app, edge + Vec2::new(-60.0, dy), SwarmId::PLAYER)
    };
    // Three stand in MIDDLE just west of MUSTER's edge, and one just inside
    // OBJECTIVE, east of it, which is no gathering ground.
    for dy in [0.0, 30.0, 60.0] {
        beside(&mut app, dy);
    }
    common::spawn_stationary_defender_at(
        &mut app,
        edge + Vec2::new(512.0 + 40.0, 0.0),
        SwarmId::PLAYER,
    );
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "three gathered of the four the Wave needs"
    );
    beside(&mut app, 90.0);
    app.update();
    assert_eq!(
        out(&mut app).len(),
        4,
        "four gathered beside MUSTER set out"
    );
}

#[test]
fn a_wave_at_exactly_the_shipped_odds_takes_a_garrisoned_cell_unbroken() {
    // The opponent's Root stands in FAR, beyond OBJECTIVE.
    let Scene {
        mut app,
        mut player,
        enemy,
        ..
    } = scene_with(&[IVec2::new(4, 1), OBJECTIVE], &[OBJECTIVE], true);
    let (_, shipped) = top_down_2d_rts_prototype_nano_swarm::tuning::TuningStore::load(
        top_down_2d_rts_prototype_nano_swarm::tuning::TuningStore::default_path(),
    )
    .expect("the shipped balance");
    let odds = shipped.combat.wave_odds;
    *tuning(&mut app) = shipped;
    // Posts stay as placed, and the fallen leave the field.
    tuning(&mut app).combat.garrison_review_ticks = u32::MAX;
    app.add_systems(
        FixedLast,
        top_down_2d_rts_prototype_nano_swarm::nanobot::nanobot_death_cleanup_system,
    );
    common::claim_cells(&mut app, enemy, [OBJECTIVE]);
    // A Garrison of eight on its own ground, free to engage and rout.
    for index in 0..8 {
        let defender = common::spawn_defender_at(
            &mut app,
            common::cell_world_center(OBJECTIVE)
                + Vec2::new((index % 4) as f32 * 30.0 - 45.0, (index / 4) as f32 * 30.0),
        );
        app.world_mut()
            .entity_mut(defender)
            .insert((SwarmMember(enemy), GarrisonPost { cell: OBJECTIVE }));
    }
    advance(&mut app, 12);
    let ready = (8.0 * odds).ceil() as usize;
    assert!(ready > 9, "the odds, not wave_min, set the Wave's size");
    for index in 0..ready {
        common::spawn_defender_at(
            &mut app,
            common::cell_world_center(MUSTER)
                + Vec2::new((index % 6) as f32 * 30.0 - 75.0, (index / 6) as f32 * 30.0),
        );
    }
    let held_by = |app: &App, swarm| {
        app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .is_held_by(OBJECTIVE, swarm)
    };
    let mut grown = false;
    for _ in 0..10_800 {
        app.update();
        let counts = waves(&app).counts(SwarmId::PLAYER);
        if counts.broken > 0 || counts.completed > 0 {
            break;
        }
        // Once the Wave has cut the opponent's hold, the player's Workers
        // would grow a Filament into the cell.
        if !grown && counts.set_out > 0 && !held_by(&app, enemy) {
            player.extend(&mut app, MUSTER, OBJECTIVE);
            grown = true;
        }
    }
    let counts = waves(&app).counts(SwarmId::PLAYER);
    assert_eq!(
        (counts.set_out, counts.broken, counts.completed),
        (1, 0, 1),
        "a Wave of {ready}, the odds of {odds} against eight, took its cell unbroken"
    );
}

#[test]
fn a_wave_weighs_the_hostile_defenders_two_cells_from_its_objective_and_no_farther() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    // A home's Garrison two cells off answers a Wave in the Objective within
    // seconds; one three cells off is farther than a fight lasts.
    hostiles_in(&mut app, enemy, OBJECTIVE, 2);
    hostiles_in(&mut app, enemy, OBJECTIVE + IVec2::new(-1, 2), 3);
    hostiles_in(&mut app, enemy, OBJECTIVE + IVec2::new(2, -2), 4);
    hostiles_in(&mut app, enemy, OBJECTIVE + IVec2::new(3, 0), 5);
    assert_eq!(hostile_defenders(&app), 2 + 3 + 4);
}
