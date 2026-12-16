//! Waves: the gathered Muster sets out together for a contested Objective,
//! later groups join it, it is broken at half, it is committed until its
//! Objective ends, and a failed Objective is barred for a while.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        CombatPlugin, DefenderResponse, DefenderRout, GarrisonPost, GrowingCells, MusterCalls,
        MusterMember, NanobotType, Objectives, PlannedKind, PlannedStructure, PopulationDemand,
        PopulationDemandPlugin, SwarmId, SwarmMember, WaveMember, Waves, world_to_cell,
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
/// whatever the test makes it: in the Muster, or out in a Wave.
fn scene(enemy_cells: &[IVec2], claimed: &[IVec2]) -> Scene {
    scene_with(enemy_cells, claimed, false)
}

/// [`scene`], with Defenders that fight and rout if `combat`.
fn scene_with(enemy_cells: &[IVec2], claimed: &[IVec2], combat: bool) -> Scene {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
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
fn plain_in(app: &mut App, cell: IVec2, count: usize) -> Vec<Entity> {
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

/// Raise the size of `swarm`'s Muster that its review called by `count`: the
/// reviews of these tests are over before the Defenders are placed.
fn raise_call(app: &mut App, swarm: SwarmId, count: usize) {
    let mut calls = app.world_mut().resource_mut::<MusterCalls>();
    let size = calls.get(swarm) + count as u32;
    calls.set(swarm, size);
}

/// Set the size of the player's Muster as its review called it.
fn call(app: &mut App, size: usize) {
    app.world_mut()
        .resource_mut::<MusterCalls>()
        .set(SwarmId::PLAYER, size as u32);
}

/// `count` Defenders of the player's Muster that never move, standing in
/// `cell`.
fn stationary_in(app: &mut App, cell: IVec2, count: usize) -> Vec<Entity> {
    raise_call(app, SwarmId::PLAYER, count);
    let defenders = plain_in(app, cell, count);
    for &defender in &defenders {
        app.world_mut().entity_mut(defender).insert(MusterMember);
    }
    defenders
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

/// A fraction of one: the Muster's full size is the ready count.
fn whole_muster(app: &mut App) {
    tuning(app).combat.wave_ready_fraction = 1.0;
}

/// A Muster of `size` Defenders, `gathered` of them in MUSTER and the rest
/// two cells away in WEST, standing still.
fn muster_of(app: &mut App, size: usize, gathered: usize) -> (Vec<Entity>, Vec<Entity>) {
    let here = stationary_in(app, MUSTER, gathered);
    let away = stationary_in(app, WEST, size - gathered);
    (here, away)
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

/// A Muster of `size`: one fewer gathered Defender than the ready count sets
/// nothing out, and the last one to gather sets the Wave out.
fn assert_sets_out_at(size: usize, ready: usize) {
    let Scene { mut app, .. } = one_enemy_cell();
    let (_, away) = muster_of(&mut app, size, ready - 1);
    advance(&mut app, 30);
    assert!(members(&mut app).is_empty(), "{} gathered wait", ready - 1);
    place(&mut app, away[0], common::cell_world_center(MUSTER));
    app.update();
    assert_eq!(
        out(&mut app).len(),
        ready,
        "{ready} gathered set out together"
    );
    assert!(
        members(&mut app)
            .iter()
            .all(|(_, member)| member.muster == MUSTER)
    );
    let wave = waves(&app).out(SwarmId::PLAYER).unwrap();
    assert_eq!((wave.objective, wave.set_out), (OBJECTIVE, ready as u32));
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 1);
}

#[test]
fn a_wave_sets_out_at_three_quarters_of_the_musters_full_size_rounded_up() {
    assert_sets_out_at(12, 9);
    assert_sets_out_at(20, 15);
    assert_sets_out_at(10, 8);
}

#[test]
fn later_groups_join_the_wave_at_its_ready_count() {
    let Scene { mut app, .. } = one_enemy_cell();
    whole_muster(&mut app);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);
    for member in out(&mut app) {
        place(&mut app, member, common::cell_world_center(OBJECTIVE));
    }

    call(&mut app, 0);
    let (_, away) = muster_of(&mut app, 4, 3);
    advance(&mut app, 10);
    assert_eq!(out(&mut app).len(), 4, "three gathered do not reach four");
    place(&mut app, away[0], common::cell_world_center(MUSTER));
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 8, "the next four set out together and join");
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().set_out, 8);
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 1, "one Wave");
}

#[test]
fn the_ready_count_follows_the_hostile_defenders_as_they_stand() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    let hostiles = hostiles_in(&mut app, enemy, OBJECTIVE, 1);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);

    // Four more hostile Defenders come: the next group needs odds of 1.5 to 5,
    // which the four it was called for do not reach.
    let more = hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    call(&mut app, 0);
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 10);
    assert_eq!(out(&mut app).len(), 4, "four gathered do not meet the odds");

    // The reinforcements fall, and the same four join the Wave.
    for hostile in more {
        app.world_mut().despawn(hostile);
    }
    advance(&mut app, 12);
    assert_eq!(hostile_defenders(&app), hostiles.len() as u32);
    assert_eq!(out(&mut app).len(), 8, "four gathered join the Wave");
}

#[test]
fn a_later_group_does_not_join_a_wave_while_its_objective_is_clear() {
    let Scene { mut app, enemy, .. } = scene(&[], &[OBJECTIVE]);
    whole_muster(&mut app);
    let hostiles = hostiles_in(&mut app, enemy, OBJECTIVE, 1);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    assert_eq!(out(&mut app).len(), 4);

    for hostile in hostiles {
        app.world_mut().despawn(hostile);
    }
    advance(&mut app, 12);
    let objective = app.world().resource::<Objectives>().get(SwarmId::PLAYER);
    assert!(objective.is_some_and(|objective| !objective.contested));
    call(&mut app, 0);
    stationary_in(&mut app, MUSTER, 4);
    advance(&mut app, 30);
    assert_eq!(out(&mut app).len(), 4, "no group sets out for a clear one");
    assert_eq!(waves(&app).out(SwarmId::PLAYER).unwrap().set_out, 4);
}

#[test]
fn the_ready_count_is_a_share_of_the_size_the_claims_called_not_of_the_living_muster() {
    let Scene { mut app, .. } = one_enemy_cell();
    // Twelve were called, four have died: nine of the twelve set a Wave out.
    stationary_in(&mut app, MUSTER, 8);
    call(&mut app, 12);
    advance(&mut app, 30);
    assert!(out(&mut app).is_empty(), "eight gathered wait for nine");
    stationary_in(&mut app, MUSTER, 1);
    call(&mut app, 12);
    app.update();
    assert_eq!(out(&mut app).len(), 9, "nine gathered set out");
}

#[test]
fn the_muster_is_released_at_once_when_its_objective_ends() {
    let mut scene = one_enemy_cell();
    whole_muster(&mut scene.app);
    let hostiles = hostiles_in(&mut scene.app, scene.enemy, OBJECTIVE, 5);
    let muster = stationary_in(&mut scene.app, MUSTER, 3);
    advance(&mut scene.app, 10);
    assert!(out(&mut scene.app).is_empty(), "short of the odds");
    assert!(
        muster
            .iter()
            .all(|defender| scene.app.world().get::<MusterMember>(*defender).is_some())
    );

    for hostile in hostiles {
        scene.app.world_mut().despawn(hostile);
    }
    take_objective(&mut scene);
    advance(&mut scene.app, 4);
    assert!(
        muster
            .iter()
            .all(|defender| scene.app.world().get::<MusterMember>(*defender).is_none()),
        "no review has run, and the Muster is free"
    );
}

#[test]
fn a_wave_is_broken_once_fewer_than_half_of_those_that_set_out_live() {
    let Scene { mut app, .. } = one_enemy_cell();
    whole_muster(&mut app);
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
fn a_returning_member_is_out_in_the_wave_until_it_arrives_and_then_awaits_a_post() {
    let Scene { mut app, .. } = one_enemy_cell();
    whole_muster(&mut app);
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
        "arrived, it is no longer out in the Wave"
    );
    assert!(app.world().get::<MusterMember>(survivor).is_none());
}

#[test]
fn after_a_wave_takes_a_cell_its_members_hold_posts_again_and_the_new_cell_has_its_share() {
    let mut scene = one_enemy_cell();
    whole_muster(&mut scene.app);
    stationary_in(&mut scene.app, MUSTER, 4);
    scene.app.update();
    let wave = out(&mut scene.app);
    assert_eq!(wave.len(), 4);
    for member in &wave {
        place(
            &mut scene.app,
            *member,
            common::cell_world_center(OBJECTIVE),
        );
    }

    take_objective(&mut scene);
    advance(&mut scene.app, 3);
    assert_eq!(waves(&scene.app).counts(SwarmId::PLAYER).completed, 1);
    assert!(waves(&scene.app).out(SwarmId::PLAYER).is_none());
    assert!(
        wave.iter()
            .all(|member| scene.app.world().get::<WaveMember>(*member).is_some()),
        "they are out in the Wave until they arrive"
    );
    for member in &wave {
        place(&mut scene.app, *member, common::cell_world_center(MUSTER));
    }
    advance(&mut scene.app, 2);
    assert!(members(&mut scene.app).is_empty(), "all have arrived");

    // The next review posts them, the new cell included.
    tuning(&mut scene.app).combat.garrison_review_ticks = 1;
    advance(&mut scene.app, 4);
    let posts = wave
        .iter()
        .map(|member| {
            scene
                .app
                .world()
                .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::GarrisonPost>(*member)
                .map(|post| post.cell)
        })
        .collect::<Vec<_>>();
    assert!(posts.iter().all(Option::is_some), "all posted: {posts:?}");
    assert!(
        posts.contains(&Some(OBJECTIVE)),
        "the cell the Wave took has its share: {posts:?}"
    );
}

#[test]
fn an_objective_a_wave_left_unheld_is_barred_for_objective_retry_ticks() {
    let Scene { mut app, .. } = one_enemy_cell();
    let retry = 300;
    whole_muster(&mut app);
    tuning(&mut app).combat.objective_retry_ticks = retry;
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
    whole_muster(&mut app);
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
    // Only the opponent's Filaments hold the Objective; its home Filament stands beyond.
    let Scene {
        mut app,
        enemy,
        player,
        ..
    } = scene(&[OBJECTIVE + IVec2::X, OBJECTIVE], &[OBJECTIVE]);
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::CombatPlugin);
    whole_muster(&mut app);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(OBJECTIVE, SwarmId::PLAYER);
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
fn defender_demand_ignores_a_pending_objective_and_the_wave_members() {
    let Scene { mut app, .. } = one_enemy_cell();
    app.add_plugins(PopulationDemandPlugin);
    let demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    app.update();
    // Three Garrisons of four for the claimed and held cells, and nothing for
    // the pending cell or the attack.
    assert_eq!(demand(&app), 12, "a pending cell asks for no Defender");

    stationary_in(&mut app, MUSTER, 9);
    advance(&mut app, 2);
    assert_eq!(out(&mut app).len(), 9);
    assert_eq!(demand(&app), 12, "Wave members count among the Defenders");

    let Scene { mut app, .. } = scene(&[], &[OBJECTIVE]);
    app.add_plugins(PopulationDemandPlugin);
    app.update();
    assert_eq!(demand(&app), 12, "a clear Objective asks for nothing");
}

#[test]
fn hostile_defenders_in_the_objective_add_no_defender_demand() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    app.add_plugins(PopulationDemandPlugin);
    let demand = |app: &App| {
        app.world()
            .resource::<PopulationDemand>()
            .desired_for(SwarmId::PLAYER, NanobotType::Defender)
    };
    app.update();
    assert_eq!(demand(&app), 12);
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    assert_eq!(demand(&app), 12, "hostiles in the Objective add no demand");
    hostiles_in(&mut app, enemy, OBJECTIVE, 44);
    assert_eq!(demand(&app), 12, "nor does a larger host");
}

#[test]
fn hostiles_in_a_contested_objective_are_threats_to_its_wave_only() {
    let Scene { mut app, .. } = one_enemy_cell();
    whole_muster(&mut app);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    let reserve = plain_in(&mut app, MUSTER, 1)[0];
    // Every Wave member answers the opponent's home Filament in the Objective.
    advance(&mut app, 2);
    let home_responses = wave
        .iter()
        .filter(|member| app.world().get::<DefenderResponse>(**member).is_some())
        .count();
    assert_eq!(
        home_responses, 4,
        "a hostile structure accepts the whole Wave"
    );
    assert!(
        app.world().get::<DefenderResponse>(reserve).is_none(),
        "a Defender at home leaves the Objective's Threats to the Wave"
    );

    // A hostile Worker in the player's ground is a Threat to the Defenders at
    // home, not to the Wave.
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
    // Four of the Muster's five set a Wave out.
    tuning(&mut app).combat.wave_ready_fraction = 0.8;
    call(&mut app, 5);
    // The routed Defender in the Muster Cell's north-west corner, the others
    // in its south-east corner, beyond the rout radius.
    let corner = common::cell_world_center(MUSTER) + Vec2::splat(200.0) * Vec2::new(-1.0, 1.0);
    let routed = common::spawn_stationary_defender_at(&mut app, corner, SwarmId::PLAYER);
    app.world_mut().entity_mut(routed).insert(MusterMember);
    // The hostiles leave once it routs, so they are no odds against the Wave;
    // the Rout lasts its minimum time.
    for hostile in rout(&mut app, routed, enemy) {
        app.world_mut().despawn(hostile);
    }
    let far = common::cell_world_center(MUSTER) + Vec2::splat(200.0) * Vec2::new(1.0, -1.0);
    let others = (0..3)
        .map(|index| {
            let defender = common::spawn_stationary_defender_at(
                &mut app,
                far - Vec2::X * (index as f32 * 24.0),
                SwarmId::PLAYER,
            );
            app.world_mut().entity_mut(defender).insert(MusterMember);
            defender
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
    app.world_mut().entity_mut(fourth).insert(MusterMember);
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
    whole_muster(&mut app);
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
fn a_hostile_nanobot_in_the_objective_is_a_threat_to_the_wave() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    stationary_in(&mut app, MUSTER, 4);
    app.update();
    let wave = out(&mut app);
    assert_eq!(wave.len(), 4);
    let worker = common::spawn_worker_at(&mut app, common::cell_world_center(OBJECTIVE));
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(enemy));
    let reserve = plain_in(&mut app, MUSTER, 1)[0];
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
    let returning = plain_in(&mut app, WEST, 1)[0];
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
    let reserve = plain_in(&mut app, WEST, 1)[0];
    advance(&mut app, 3);
    assert_eq!(
        app.world()
            .get::<DefenderResponse>(reserve)
            .map(|response| response.target),
        Some(worker),
        "the hostile Worker in WEST is a Threat"
    );
}

#[test]
fn a_wave_whose_swarm_loses_live_ground_ends_and_its_members_are_free_at_once() {
    let Scene {
        mut app, player, ..
    } = one_enemy_cell();
    whole_muster(&mut app);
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
        "with no live ground its members are out no longer"
    );
}

#[test]
fn a_muster_gathering_in_a_muster_cell_the_swarm_loses_sets_no_wave_out() {
    let Scene {
        mut app,
        mut player,
        ..
    } = one_enemy_cell();
    whole_muster(&mut app);
    let (_, away) = muster_of(&mut app, 4, 3);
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
    place(&mut app, away[0], common::cell_world_center(MUSTER));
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
fn a_muster_below_the_odds_waits_and_sets_out_once_it_reaches_them() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    assert_eq!(hostile_defenders(&app), 4);
    // A Muster of six, the odds against four, one of them still on its way.
    let (_, away) = muster_of(&mut app, 6, 5);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "five gathered, short of the six the odds ask for, wait"
    );
    place(&mut app, away[0], common::cell_world_center(MUSTER));
    app.update();
    assert_eq!(out(&mut app).len(), 6, "six gathered set out");
}

#[test]
fn a_muster_too_small_for_the_odds_waits_however_long_it_stands() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    stationary_in(&mut app, MUSTER, 5);
    advance(&mut app, 120);
    assert!(out(&mut app).is_empty());
    assert_eq!(waves(&app).counts(SwarmId::PLAYER).set_out, 0);
}

#[test]
fn a_wave_of_72_sets_out_against_48_hostile_defenders() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    hostiles_in(&mut app, enemy, OBJECTIVE, 48);
    let (_, away) = muster_of(&mut app, 72, 71);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "71 of the 72 the odds ask for wait"
    );
    place(&mut app, away[0], common::cell_world_center(MUSTER));
    app.update();
    assert_eq!(out(&mut app).len(), 72, "72 set out");
}

#[test]
fn of_two_swarms_mustering_in_each_others_objective_the_one_that_gathers_its_odds_sets_out() {
    // The opponent holds OBJECTIVE and FAR and claims MUSTER, so each swarm's
    // Objective is the other's Muster Cell.
    const FAR: IVec2 = IVec2::new(4, 1);
    let Scene { mut app, enemy, .. } = scene(&[OBJECTIVE, FAR], &[OBJECTIVE]);
    whole_muster(&mut app);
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
    assert_eq!(out(&mut app).len(), 11, "eleven set out");
    assert!(
        opponent
            .iter()
            .all(|defender| app.world().get::<WaveMember>(*defender).is_none()),
        "the opponent's seven would need seventeen"
    );
}

#[test]
fn a_wave_weighs_a_hostile_muster_beside_its_objective() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    // A Garrison of four in the Objective, and six more in the cell beside it.
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
    hostiles_in(&mut app, enemy, OBJECTIVE + IVec2::Y, 6);
    assert_eq!(hostile_defenders(&app), 10);
    let (_, away) = muster_of(&mut app, 15, 14);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "fourteen, short of the odds against both, wait"
    );
    place(&mut app, away[0], common::cell_world_center(MUSTER));
    app.update();
    assert_eq!(
        out(&mut app).len(),
        15,
        "fifteen, the odds against both, set out"
    );
}

#[test]
fn the_wave_weighs_hostiles_from_the_tick_they_arrive() {
    let Scene { mut app, enemy, .. } = one_enemy_cell();
    whole_muster(&mut app);
    hostiles_in(&mut app, enemy, OBJECTIVE, 4);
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
    assert!(out(&mut app).is_empty(), "six, the odds against four, wait");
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

/// A swarm's `count` mobile Defenders gathered in `cell`, of its Muster.
fn mobile_in(app: &mut App, swarm: SwarmId, cell: IVec2, count: usize) -> Vec<Entity> {
    raise_call(app, swarm, count);
    (0..count)
        .map(|index| {
            let offset = Vec2::new((index % 5) as f32 * 30.0 - 60.0, (index / 5) as f32 * 30.0);
            let defender = common::spawn_defender_at(app, common::cell_world_center(cell) + offset);
            app.world_mut()
                .entity_mut(defender)
                .insert((SwarmMember::new(swarm), MusterMember));
            defender
        })
        .collect()
}

#[test]
fn two_musters_gathering_for_each_other_fight_when_they_meet_and_the_larger_ones_wave_takes_its_objective()
 {
    // The opponent's home Filament stands in FAR and its Filaments reach
    // OBJECTIVE; it claims MUSTER, so each swarm's Objective is the other's
    // Muster Cell.
    const FAR: IVec2 = IVec2::new(4, 1);
    let Scene { mut app, enemy, .. } = scene_with(&[FAR, OBJECTIVE], &[OBJECTIVE], true);
    common::claim_cells(&mut app, enemy, [FAR, OBJECTIVE, MUSTER]);
    advance(&mut app, 12);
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
        "seventeen against twelve wait for eighteen, until the fighting thins the twelve"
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
        "the two Musters fought: both took damage"
    );
    assert!(set_out.is_some(), "the larger Muster's Wave set out");
    assert!(
        !app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .is_held_by(OBJECTIVE, enemy),
        "and cleared the opponent from its Objective"
    );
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
    // home Filament than MUSTER.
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
fn a_muster_crowded_out_of_a_rocky_muster_cell_still_gathers_and_sets_out() {
    let Scene { mut app, .. } = one_enemy_cell();
    whole_muster(&mut app);
    rocky_muster(&mut app);
    assert_eq!(muster(&app), Some(MUSTER), "the only cell beside OBJECTIVE");
    let edge = common::cell_world_center(MUSTER) - Vec2::new(256.0, 200.0);
    let beside = |app: &mut App, dy: f32| {
        let defender =
            common::spawn_stationary_defender_at(app, edge + Vec2::new(-60.0, dy), SwarmId::PLAYER);
        app.world_mut().entity_mut(defender).insert(MusterMember);
        defender
    };
    call(&mut app, 4);
    // Three stand in MIDDLE just west of MUSTER's edge, and one just inside
    // OBJECTIVE, east of it, which is no gathering ground.
    for dy in [0.0, 30.0, 60.0] {
        beside(&mut app, dy);
    }
    let inside = common::spawn_stationary_defender_at(
        &mut app,
        edge + Vec2::new(512.0 + 40.0, 0.0),
        SwarmId::PLAYER,
    );
    app.world_mut().entity_mut(inside).insert(MusterMember);
    advance(&mut app, 10);
    assert!(
        out(&mut app).is_empty(),
        "three gathered of the four the Wave needs"
    );
    place(&mut app, inside, edge + Vec2::new(-60.0, 90.0));
    app.update();
    assert_eq!(
        out(&mut app).len(),
        4,
        "four gathered beside MUSTER set out"
    );
}

#[test]
fn a_wave_at_exactly_the_shipped_odds_takes_a_garrisoned_cell_unbroken() {
    // The opponent's home Filament stands in FAR, beyond OBJECTIVE.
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
    assert!(
        ready > 9,
        "the odds, not the ready fraction, set the Wave's size"
    );
    for index in 0..ready {
        let defender = common::spawn_defender_at(
            &mut app,
            common::cell_world_center(MUSTER)
                + Vec2::new((index % 6) as f32 * 30.0 - 75.0, (index / 6) as f32 * 30.0),
        );
        app.world_mut().entity_mut(defender).insert(MusterMember);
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
