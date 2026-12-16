//! Which hostiles a Defender acts on: it fires at, engages and counts toward a
//! Rout only a hostile in its swarm's Held Cells, the Threat it is answering,
//! and a hostile Defender out in a Wave; a Defender out in a Wave acts on
//! every hostile Nanobot, and on a hostile structure only in its Objective.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        CombatPlugin, DefenderResponse, DefenderRout, GarrisonPost, Health, SwarmId, WaveMember,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const WEST: IVec2 = IVec2::new(0, 1);
const MIDDLE: IVec2 = IVec2::new(1, 1);
/// The player's cell on the border.
const BORDER: IVec2 = IVec2::new(2, 1);
/// The opponent's cell across the border.
const ACROSS: IVec2 = IVec2::new(3, 1);
/// A cell nobody holds.
const OPEN: IVec2 = IVec2::new(1, 3);

struct Border {
    app: App,
    enemy: SwarmId,
    /// The opponent's Filament, in ACROSS.
    enemy_filament: Entity,
}

/// The player claims and holds WEST, MIDDLE and BORDER; the opponent holds
/// ACROSS. Posts are reviewed only before any Defender exists.
fn border() -> Border {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32))
        .add_plugins(CombatPlugin);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let enemy = *app.world().get::<SwarmId>(opponent).unwrap();
    common::hold_cells(&mut app, player, &[WEST, MIDDLE, BORDER]);
    let enemy_filament = common::hold_cell(&mut app, opponent, ACROSS);
    common::claim_cells(&mut app, SwarmId::PLAYER, [WEST, MIDDLE, BORDER]);
    for _ in 0..12 {
        app.update();
    }
    Border {
        app,
        enemy,
        enemy_filament,
    }
}

/// The x of the border between BORDER and ACROSS.
fn border_x() -> f32 {
    common::cell_world_center(ACROSS).x - 256.0
}

/// A point `offset` east of the border, at the row's centre height.
fn at_border(offset: f32) -> Vec2 {
    Vec2::new(border_x() + offset, common::cell_world_center(BORDER).y)
}

fn defender(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    common::spawn_stationary_defender_at(app, position, swarm)
}

/// A Defender of its swarm's Muster.
fn mustering(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    let defender = defender(app, position, swarm);
    app.world_mut()
        .entity_mut(defender)
        .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::MusterMember);
    defender
}

fn garrison(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    let defender = defender(app, position, swarm);
    app.world_mut().entity_mut(defender).insert(GarrisonPost {
        cell: world_cell(position),
    });
    defender
}

fn world_cell(position: Vec2) -> IVec2 {
    top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(position)
}

fn hostile_worker(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    let worker = common::spawn_worker_at(app, position);
    app.world_mut()
        .entity_mut(worker)
        .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmMember::new(swarm));
    worker
}

fn out_in_a_wave(app: &mut App, defender: Entity) {
    let muster = world_cell(
        app.world()
            .get::<Transform>(defender)
            .unwrap()
            .translation
            .truncate(),
    );
    app.world_mut().entity_mut(defender).insert(WaveMember {
        muster,
        returning_to: None,
    });
}

fn health(app: &App, entity: Entity) -> u32 {
    app.world().get::<Health>(entity).unwrap().current
}

fn advance(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

#[test]
fn two_garrisons_within_range_across_a_border_neither_fire_nor_rout() {
    let Border { mut app, enemy, .. } = border();
    // A weak player Garrison faces three hostile Defenders 80 units away.
    let own = garrison(&mut app, at_border(-40.0), SwarmId::PLAYER);
    app.world_mut().get_mut::<Health>(own).unwrap().current = 30;
    let hostiles =
        [-30.0, 0.0, 30.0].map(|dy| garrison(&mut app, at_border(40.0) + Vec2::Y * dy, enemy));
    advance(&mut app, 300);
    assert_eq!(health(&app, own), 30, "no hostile fires across the border");
    for hostile in hostiles {
        assert_eq!(
            health(&app, hostile),
            100,
            "the Garrison fires at none of them"
        );
    }
    assert!(
        app.world().get::<DefenderRout>(own).is_none(),
        "hostiles it does not act on count toward no Rout"
    );
}

#[test]
fn two_garrisons_within_engagement_range_across_a_border_do_not_close() {
    let Border { mut app, enemy, .. } = border();
    // 200 units apart: beyond the attack range, within the engagement range.
    let own = common::spawn_defender_at(&mut app, at_border(-100.0));
    let hostile = common::spawn_defender_at(&mut app, at_border(100.0));
    app.world_mut()
        .entity_mut(hostile)
        .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmMember::new(enemy));
    for (defender, cell) in [(own, BORDER), (hostile, ACROSS)] {
        app.world_mut()
            .entity_mut(defender)
            .insert(GarrisonPost { cell });
    }
    let mut closest = f32::INFINITY;
    for _ in 0..300 {
        app.update();
        closest = closest.min(position(&app, own).distance(position(&app, hostile)));
    }
    assert!(closest > 150.0, "the Garrisons closed to {closest}");
    assert_eq!((health(&app, own), health(&app, hostile)), (100, 100));
}

fn position(app: &App, entity: Entity) -> Vec2 {
    app.world()
        .get::<Transform>(entity)
        .unwrap()
        .translation
        .truncate()
}

#[test]
fn a_worker_beside_a_hostile_garrisons_border_is_left_alone() {
    let Border { mut app, enemy, .. } = border();
    let worker = common::spawn_worker_at(&mut app, at_border(-40.0));
    garrison(&mut app, at_border(40.0), enemy);
    advance(&mut app, 300);
    assert_eq!(health(&app, worker), 100);
}

#[test]
fn a_defender_acts_on_a_hostile_in_its_swarms_held_cell() {
    let Border { mut app, enemy, .. } = border();
    let own = garrison(&mut app, at_border(-200.0), SwarmId::PLAYER);
    let intruder = hostile_worker(&mut app, at_border(-120.0), enemy);
    advance(&mut app, 120);
    assert!(health(&app, intruder) < 100);
    assert_eq!(health(&app, own), 100);
}

#[test]
fn a_defender_acts_on_the_threat_it_is_answering_outside_its_held_cells() {
    let Border { mut app, enemy, .. } = border();
    // A hostile Worker just past the border, in the Pursuit Halo.
    let own = common::spawn_stationary_defender_at(&mut app, at_border(-40.0), SwarmId::PLAYER);
    let fleeing = hostile_worker(&mut app, at_border(40.0) + Vec2::Y * 300.0, enemy);
    let bystander = hostile_worker(&mut app, at_border(40.0) - Vec2::Y * 60.0, enemy);
    app.world_mut()
        .entity_mut(own)
        .insert(DefenderResponse { target: fleeing });
    app.world_mut()
        .get_mut::<Transform>(fleeing)
        .unwrap()
        .translation = at_border(60.0).extend(0.0);
    advance(&mut app, 120);
    assert!(
        health(&app, fleeing) < 100,
        "it fires at the Threat it answers"
    );
    assert_eq!(
        health(&app, bystander),
        100,
        "and at no other hostile outside its Held Cells"
    );
}

#[test]
fn a_defender_acts_on_a_hostile_wave_member_anywhere_in_range() {
    let Border { mut app, enemy, .. } = border();
    let center = common::cell_world_center(OPEN);
    defender(&mut app, center, SwarmId::PLAYER);
    let raider = defender(&mut app, center + Vec2::X * 80.0, enemy);
    let other = defender(&mut app, center - Vec2::X * 80.0, enemy);
    out_in_a_wave(&mut app, raider);
    advance(&mut app, 120);
    assert!(
        health(&app, raider) < 100,
        "a Defender out in a Wave is acted on"
    );
    assert_eq!(health(&app, other), 100, "another off held ground is not");
}

#[test]
fn a_wave_member_acts_on_every_hostile_nanobot_but_no_structure_outside_its_objective() {
    let Border { mut app, enemy, .. } = border();
    let center = common::cell_world_center(OPEN);
    let member = defender(&mut app, center, SwarmId::PLAYER);
    out_in_a_wave(&mut app, member);
    let worker = hostile_worker(&mut app, center + Vec2::X * 80.0, enemy);
    let structure = common::spawn_structure_at(&mut app, center - Vec2::X * 80.0);
    let opponent = app
        .world_mut()
        .query::<(Entity, &SwarmId)>()
        .iter(app.world())
        .find(|(_, swarm)| **swarm == enemy)
        .map(|(entity, _)| entity)
        .unwrap();
    app.world_mut().entity_mut(structure).insert(
        top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm(opponent),
    );
    let before = structure_health(&app, structure);
    advance(&mut app, 300);
    assert!(health(&app, worker) < 100 || app.world().get_entity(worker).is_err());
    assert_eq!(
        structure_health(&app, structure),
        before,
        "a hostile structure outside the Wave's Objective is left alone"
    );
}

#[test]
fn a_wave_member_acts_on_a_hostile_structure_in_its_objective() {
    let Border {
        mut app,
        enemy_filament,
        ..
    } = border();
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.wave_ready_fraction = 1.0;
    }
    // The player claims ACROSS, so its Muster gathers in BORDER.
    common::claim_cells(&mut app, SwarmId::PLAYER, [ACROSS]);
    advance(&mut app, 12);
    let members = [-60.0, -20.0, 20.0, 60.0].map(|dy| {
        let member = defender(
            &mut app,
            common::cell_world_center(BORDER) + Vec2::Y * dy,
            SwarmId::PLAYER,
        );
        app.world_mut()
            .entity_mut(member)
            .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::MusterMember);
        member
    });
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::MusterCalls>()
        .set(SwarmId::PLAYER, 4);
    advance(&mut app, 2);
    assert!(
        members
            .iter()
            .all(|member| app.world().get::<WaveMember>(*member).is_some()),
        "the four gathered set out"
    );
    let root = position(&app, enemy_filament);
    for (index, member) in members.into_iter().enumerate() {
        app.world_mut()
            .get_mut::<Transform>(member)
            .unwrap()
            .translation = (root + Vec2::from_angle(index as f32) * 80.0).extend(0.0);
    }
    let before = structure_health(&app, enemy_filament);
    advance(&mut app, 60);
    assert!(structure_health(&app, enemy_filament) < before);
}

#[test]
fn a_wave_out_for_one_cell_leaves_a_hostile_structure_in_another_alone() {
    let Border { mut app, enemy, .. } = border();
    {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.combat.wave_ready_fraction = 1.0;
    }
    // The player claims ACROSS, cell A, so its Muster gathers in BORDER.
    common::claim_cells(&mut app, SwarmId::PLAYER, [ACROSS]);
    advance(&mut app, 12);
    let members = [-60.0, -20.0, 20.0, 60.0].map(|dy| {
        let member = defender(
            &mut app,
            common::cell_world_center(BORDER) + Vec2::Y * dy,
            SwarmId::PLAYER,
        );
        app.world_mut()
            .entity_mut(member)
            .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::MusterMember);
        member
    });
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::MusterCalls>()
        .set(SwarmId::PLAYER, 4);
    advance(&mut app, 2);
    let wave = app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::Waves>()
        .out(SwarmId::PLAYER)
        .expect("the four gathered set out");
    assert_eq!(wave.objective, ACROSS);
    // A hostile structure in cell B, beside ACROSS, with the Wave around it.
    let beside = ACROSS + IVec2::Y;
    let centre = common::cell_world_center(beside);
    let structure = common::spawn_structure_at(&mut app, centre);
    let opponent = app
        .world_mut()
        .query::<(Entity, &SwarmId)>()
        .iter(app.world())
        .find(|(_, swarm)| **swarm == enemy)
        .map(|(entity, _)| entity)
        .unwrap();
    app.world_mut().entity_mut(structure).insert(
        top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm(opponent),
    );
    for (index, member) in members.into_iter().enumerate() {
        app.world_mut()
            .get_mut::<Transform>(member)
            .unwrap()
            .translation = (centre + Vec2::from_angle(index as f32) * 80.0).extend(0.0);
    }
    let before = structure_health(&app, structure);
    advance(&mut app, 120);
    assert_eq!(
        structure_health(&app, structure),
        before,
        "the Wave acts on structures in its Objective only"
    );
}

fn structure_health(app: &App, structure: Entity) -> u32 {
    app.world()
        .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::Structure>(structure)
        .unwrap()
        .health
}

#[test]
fn a_garrison_beside_a_hostile_reserve_gathered_in_its_muster_cell_does_not_rout() {
    let Border { mut app, enemy, .. } = border();
    // The opponent claims BORDER, so it gathers its Reserve in ACROSS.
    common::claim_cells(&mut app, enemy, [ACROSS, BORDER]);
    let own = garrison(&mut app, at_border(-40.0), SwarmId::PLAYER);
    app.world_mut().get_mut::<Health>(own).unwrap().current = 30;
    let reserve = [-60.0, -20.0, 20.0, 60.0]
        .map(|dy| defender(&mut app, at_border(60.0) + Vec2::Y * dy, enemy));
    advance(&mut app, 30);
    let objective = app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::Objectives>()
        .get(enemy)
        .expect("the opponent's Objective is the player's border cell");
    assert_eq!((objective.cell, objective.muster), (BORDER, ACROSS));
    assert!(
        reserve
            .iter()
            .all(|defender| app.world().get::<WaveMember>(*defender).is_none()),
        "four gathered set no Wave out"
    );
    advance(&mut app, 270);
    assert!(app.world().get::<DefenderRout>(own).is_none());
    assert_eq!(
        health(&app, own),
        30,
        "the mustering Reserve does not fire on it"
    );
    for defender in reserve {
        assert_eq!(
            health(&app, defender),
            100,
            "nor does the Garrison fire on it"
        );
    }
}

/// The player's Objective is ACROSS, contested by the opponent's hold, so
/// its Reserve musters in BORDER; no Wave sets out below twelve.
fn player_mustering_for_across(app: &mut App) {
    common::claim_cells(app, SwarmId::PLAYER, [ACROSS]);
    advance(app, 12);
    let objective = app
        .world()
        .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::Objectives>()
        .get(SwarmId::PLAYER)
        .expect("the player's Objective");
    assert!(objective.contested);
    assert_eq!((objective.cell, objective.muster), (ACROSS, BORDER));
}

#[test]
fn a_mustering_reserve_leaves_the_garrison_worker_and_structure_in_its_objective_alone() {
    let Border {
        mut app,
        enemy,
        enemy_filament,
    } = border();
    player_mustering_for_across(&mut app);
    let reserve = [-30.0, 0.0, 30.0]
        .map(|dy| defender(&mut app, at_border(-40.0) + Vec2::Y * dy, SwarmId::PLAYER));
    let across = garrison(&mut app, at_border(40.0), enemy);
    let worker = hostile_worker(&mut app, at_border(40.0) + Vec2::Y * 40.0, enemy);
    let structure = common::spawn_structure_at(&mut app, at_border(60.0) - Vec2::Y * 40.0);
    let opponent = app
        .world()
        .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm>(enemy_filament)
        .unwrap()
        .0;
    app.world_mut().entity_mut(structure).insert(
        top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm(opponent),
    );
    let before = structure_health(&app, structure);
    advance(&mut app, 300);
    assert_eq!((health(&app, across), health(&app, worker)), (100, 100));
    assert_eq!(structure_health(&app, structure), before);
    for defender in reserve {
        assert_eq!(
            health(&app, defender),
            100,
            "and the Garrison leaves it alone"
        );
    }
}

#[test]
fn a_reserve_without_a_contested_objective_neither_acts_nor_is_acted_on() {
    let Border { mut app, enemy, .. } = border();
    // The opponent musters in ACROSS for BORDER; the player has no Objective.
    common::claim_cells(&mut app, enemy, [ACROSS, BORDER]);
    advance(&mut app, 12);
    let ours = [-30.0, 0.0, 30.0]
        .map(|dy| defender(&mut app, at_border(-40.0) + Vec2::Y * dy, SwarmId::PLAYER));
    let theirs =
        [-30.0, 0.0, 30.0].map(|dy| defender(&mut app, at_border(40.0) + Vec2::Y * dy, enemy));
    advance(&mut app, 120);
    // Growth into a free cell beside BORDER is no contest either.
    common::claim_cells(&mut app, SwarmId::PLAYER, [BORDER + IVec2::Y]);
    advance(&mut app, 180);
    assert!(
        app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::Objectives>()
            .get(SwarmId::PLAYER)
            .is_none()
    );
    for defender in ours.into_iter().chain(theirs) {
        assert_eq!(health(&app, defender), 100);
    }
}

#[test]
fn two_mustering_reserves_out_of_reach_of_each_other_stay_at_rest() {
    let Border { mut app, enemy, .. } = border();
    player_mustering_for_across(&mut app);
    common::claim_cells(&mut app, enemy, [ACROSS, BORDER]);
    advance(&mut app, 12);
    // Each Reserve at the far side of its Muster Cell, 600 units apart.
    let ours = [-30.0, 0.0, 30.0]
        .map(|dy| defender(&mut app, at_border(-300.0) + Vec2::Y * dy, SwarmId::PLAYER));
    let theirs =
        [-30.0, 0.0, 30.0].map(|dy| defender(&mut app, at_border(300.0) + Vec2::Y * dy, enemy));
    advance(&mut app, 300);
    for defender in ours.into_iter().chain(theirs) {
        assert_eq!(health(&app, defender), 100);
    }
}

#[test]
fn a_rout_ends_beside_a_hostile_garrison_across_the_border() {
    let Border { mut app, enemy, .. } = border();
    app.world_mut().resource_mut::<Tuning>().combat.rout_radius = 500.0;
    let across =
        [-30.0, 0.0, 30.0].map(|dy| garrison(&mut app, at_border(40.0) + Vec2::Y * dy, enemy));
    // Three intruders in BORDER outnumber a weak Defender, which routs to
    // MIDDLE, within twice the rout radius of the Garrison across the border.
    let own = common::spawn_defender_at(&mut app, at_border(-100.0));
    app.world_mut().get_mut::<Health>(own).unwrap().current = 30;
    let intruders =
        [-30.0, 0.0, 30.0].map(|dy| defender(&mut app, at_border(-200.0) + Vec2::Y * dy, enemy));
    let mut routed = false;
    for _ in 0..300 {
        app.update();
        if app.world().get::<DefenderRout>(own).is_some() {
            routed = true;
            break;
        }
    }
    assert!(routed, "the intruders it acts on rout it");
    for intruder in intruders {
        app.world_mut().despawn(intruder);
    }
    advance(&mut app, 600);
    assert!(
        position(&app, own).distance(position(&app, across[1])) < 1000.0,
        "it rests within twice the rout radius of the Garrison across the border"
    );
    assert!(
        app.world().get::<DefenderRout>(own).is_none(),
        "a hostile it does not act on keeps no Rout going"
    );
}

/// Each swarm musters for the other's border cell: the player in BORDER for
/// ACROSS, the opponent in ACROSS for BORDER.
fn both_mustering(app: &mut App, enemy: SwarmId) {
    player_mustering_for_across(app);
    common::claim_cells(app, enemy, [ACROSS, BORDER]);
    advance(app, 12);
}

#[test]
fn a_hostile_muster_routs_a_mustering_defender_to_a_cell_clear_of_it() {
    let Border { mut app, enemy, .. } = border();
    app.world_mut().resource_mut::<Tuning>().combat.rout_radius = 400.0;
    both_mustering(&mut app, enemy);
    let own = mustering(&mut app, at_border(-60.0), SwarmId::PLAYER);
    app.world_mut().get_mut::<Health>(own).unwrap().current = 30;
    for dy in [-45.0, -15.0, 15.0, 45.0] {
        mustering(&mut app, at_border(60.0) + Vec2::Y * dy, enemy);
    }
    let mut rout = None;
    for _ in 0..300 {
        app.update();
        if let Some(found) = app.world().get::<DefenderRout>(own) {
            rout = Some(found.cell);
            break;
        }
    }
    let rout = rout.expect("the hostile Muster counts toward its Rout");
    assert_eq!(
        rout, MIDDLE,
        "it routs past BORDER, beside the hostile Muster"
    );
}

#[test]
fn a_fight_between_two_musters_stops_on_both_sides_once_one_objective_ends() {
    let Border { mut app, enemy, .. } = border();
    both_mustering(&mut app, enemy);
    let ours = [-30.0, 0.0, 30.0]
        .map(|dy| mustering(&mut app, at_border(-60.0) + Vec2::Y * dy, SwarmId::PLAYER));
    let theirs =
        [-30.0, 0.0, 30.0].map(|dy| mustering(&mut app, at_border(60.0) + Vec2::Y * dy, enemy));
    let all = ours.into_iter().chain(theirs).collect::<Vec<_>>();
    let healths = |app: &App| {
        all.iter()
            .map(|defender| health(app, *defender))
            .collect::<Vec<_>>()
    };
    advance(&mut app, 60);
    let hurt =
        |side: &[Entity], app: &App| side.iter().any(|defender| health(app, *defender) < 100);
    assert!(
        hurt(&ours, &app) && hurt(&theirs, &app),
        "the two Musters fight"
    );
    // The player's Objective ends with its claim.
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(ACROSS, SwarmId::PLAYER);
    for _ in 0..30 {
        app.update();
        if app
            .world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::Objectives>()
            .get(SwarmId::PLAYER)
            .is_none()
        {
            break;
        }
    }
    // Shots already in flight land within a few ticks.
    advance(&mut app, 30);
    let after = healths(&app);
    advance(&mut app, 300);
    assert_eq!(
        healths(&app),
        after,
        "neither side fires once the player's Muster is not mustering"
    );
}
