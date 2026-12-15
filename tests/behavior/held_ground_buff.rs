//! The Held Ground buff: a Defender fights with raised attack and defense
//! while it stands on its swarm's live ground, and loses the buff at once
//! when it leaves it or the ground is cut off.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Commitment, DefenderAttackCooldown, Health, HeldGround, HeldGroundBuff, HeldGroundPlugin,
        Swarm, SwarmId, SwarmMember, configure_structure_paint, nav_cell_center,
    },
};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(11);
const HOME: IVec2 = IVec2::ZERO;
const LIVE: IVec2 = IVec2::X;
const UNHELD: IVec2 = IVec2::Y;
const ENEMY: IVec2 = IVec2::new(2, 0);
const ROOT: IVec2 = IVec2::new(5, 1);
const LINK: IVec2 = IVec2::new(6, 1);
const REACH: IVec2 = IVec2::new(7, 1);

struct Ground {
    app: App,
}

fn claim(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        assert!(grid.paint(cell, IntentKind::Defend, swarm));
    }
}

fn ground_app(with_filaments: bool) -> Ground {
    let mut app = common::sim_app_with_combat();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins(HeldGroundPlugin);
    configure_structure_paint(&mut app);
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = app.world_mut().spawn((Swarm {}, OPPONENT)).id();
    claim(&mut app, SwarmId::PLAYER, [HOME, LIVE]);
    common::spawn_filament(&mut app, player, nav_cell_center(ROOT));
    if with_filaments {
        common::spawn_filament(&mut app, player, nav_cell_center(LINK));
        common::spawn_filament(&mut app, player, nav_cell_center(REACH));
    }
    claim(&mut app, OPPONENT, [ENEMY]);
    common::spawn_filament(&mut app, opponent, nav_cell_center(IVec2::new(17, 3)));
    app.update();
    assert!(
        app.world()
            .resource::<HeldGround>()
            .is_live_ground(ENEMY, OPPONENT)
    );
    if with_filaments {
        assert!(
            app.world()
                .resource::<HeldGround>()
                .is_live_ground(LIVE, SwarmId::PLAYER)
        );
    } else {
        assert!(
            app.world()
                .resource::<HeldGround>()
                .is_live_ground(HOME, SwarmId::PLAYER)
        );
    }
    Ground { app }
}

fn spawn_defender(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    let defender = common::spawn_defender_at(app, position);
    app.world_mut()
        .entity_mut(defender)
        .insert((Commitment::Working, SwarmMember::new(swarm)));
    defender
}

fn hostile_worker(app: &mut App, position: Vec2) -> Entity {
    let worker = common::spawn_worker_at(app, position);
    app.world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(OPPONENT));
    worker
}

/// Send `defender` out in a Wave, so it acts on every hostile Nanobot in range.
fn out_in_a_wave(app: &mut App, defender: Entity) {
    app.world_mut().entity_mut(defender).insert(
        top_down_2d_rts_prototype_nano_swarm::nanobot::WaveMember {
            muster: IVec2::new(-5, -5),
            returning_to: None,
        },
    );
}

fn first_hit(app: &mut App, defender: Entity, target: Entity, target_attack: bool) -> u32 {
    let before = app.world().get::<Health>(target).unwrap().current;
    if target_attack {
        app.world_mut()
            .entity_mut(defender)
            .insert(DefenderAttackCooldown::new(0));
    }
    app.update();
    before - app.world().get::<Health>(target).unwrap().current
}

fn defender_attack_on_worker(app: &mut App, cell: IVec2) -> u32 {
    let center = common::cell_world_center(cell);
    let defender = spawn_defender(app, center, SwarmId::PLAYER);
    let worker = hostile_worker(app, center + Vec2::X * 80.0);
    out_in_a_wave(app, defender);
    first_hit(app, defender, worker, true)
}

fn hostile_defender_attack(app: &mut App, cell: IVec2) -> u32 {
    let center = common::cell_world_center(cell);
    let target = spawn_defender(app, center, SwarmId::PLAYER);
    let attacker = spawn_defender(app, center + Vec2::X * 80.0, OPPONENT);
    out_in_a_wave(app, attacker);
    first_hit(app, attacker, target, true)
}

#[test]
fn the_buff_raises_attack_and_defense_on_live_ground() {
    let mut attack = ground_app(true);
    assert_eq!(defender_attack_on_worker(&mut attack.app, LIVE), 39);
    let mut defense = ground_app(true);
    assert_eq!(hostile_defender_attack(&mut defense.app, LIVE), 10);
}

#[test]
fn the_opponents_defender_gets_the_buff_on_its_own_live_ground() {
    let mut ground = ground_app(true);
    let center = common::cell_world_center(ENEMY);
    let defender = spawn_defender(&mut ground.app, center, OPPONENT);
    let worker = common::spawn_worker_at(&mut ground.app, center + Vec2::X * 80.0);
    ground.app.update();
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_some());
    assert_eq!(first_hit(&mut ground.app, defender, worker, true), 39);

    // On the player's live ground the same Defender is unbuffed.
    let center = common::cell_world_center(LIVE);
    let defender = spawn_defender(&mut ground.app, center, OPPONENT);
    let worker = common::spawn_worker_at(&mut ground.app, center + Vec2::X * 80.0);
    out_in_a_wave(&mut ground.app, defender);
    assert_eq!(first_hit(&mut ground.app, defender, worker, true), 26);
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_none());
}

#[test]
fn no_buff_on_cut_off_unheld_or_another_swarms_ground() {
    let mut ground = ground_app(true);
    ground.app.world_mut().resource_mut::<IntentGrid>().erase(
        LIVE,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    ground.app.update();
    let held = ground.app.world().resource::<HeldGround>().cell(LIVE);
    assert!(
        held.is_some_and(|held| held.holder == SwarmId::PLAYER && held.cut_off),
        "the cell stays held and is cut off"
    );

    assert_eq!(defender_attack_on_worker(&mut ground.app, LIVE), 26);
    assert_eq!(defender_attack_on_worker(&mut ground.app, UNHELD), 26);
    assert_eq!(defender_attack_on_worker(&mut ground.app, ENEMY), 26);
}

#[test]
fn the_buff_ends_when_a_defender_leaves_live_ground() {
    let mut ground = ground_app(false);
    let boundary = common::cell_world_center(HOME).x + 256.0;
    let position = Vec2::new(boundary - 32.0, common::cell_world_center(HOME).y);
    let defender = spawn_defender(&mut ground.app, position, SwarmId::PLAYER);
    ground.app.update();
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_some());

    ground
        .app
        .world_mut()
        .get_mut::<Transform>(defender)
        .unwrap()
        .translation
        .x = boundary + 64.0;
    let worker = hostile_worker(
        &mut ground.app,
        Vec2::new(boundary + 144.0, common::cell_world_center(HOME).y),
    );
    out_in_a_wave(&mut ground.app, defender);
    assert_eq!(first_hit(&mut ground.app, defender, worker, true), 26);
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_none());
}

#[test]
fn the_buff_ends_when_the_ground_under_a_defender_is_cut_off() {
    let mut ground = ground_app(true);
    let defender = spawn_defender(
        &mut ground.app,
        common::cell_world_center(LIVE),
        SwarmId::PLAYER,
    );
    ground.app.update();
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_some());

    ground.app.world_mut().resource_mut::<IntentGrid>().erase(
        LIVE,
        IntentKind::Defend,
        SwarmId::PLAYER,
    );
    ground.app.update();
    assert!(ground.app.world().get::<HeldGroundBuff>(defender).is_none());
    let worker = hostile_worker(
        &mut ground.app,
        common::cell_world_center(LIVE) + Vec2::X * 80.0,
    );
    assert_eq!(first_hit(&mut ground.app, defender, worker, true), 26);
}
