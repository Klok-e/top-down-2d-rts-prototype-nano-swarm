#[path = "../common/mod.rs"]
mod common;

use approx::assert_abs_diff_eq;
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        CombatPlugin, Commitment, Health, HeldGroundBuff, HeldGroundPlugin, NanobotSimulationSet,
        OwnerSwarm, PlannedKind, PlannedStructure, PlannedStructureProgress, ResolvedCombatFact,
        Structure, StructureKind, Swarm, SwarmId, SwarmMember,
    },
    tuning::Tuning,
};

#[derive(Resource)]
struct AttackObservations {
    tick: u32,
    targets: [Entity; 2],
    previous_health: [u32; 2],
    hit_ticks: [Vec<u32>; 2],
}

fn observe_attack_ticks(mut observations: ResMut<AttackObservations>, health: Query<&Health>) {
    observations.tick += 1;
    for index in 0..observations.targets.len() {
        let current = health.get(observations.targets[index]).unwrap().current;
        if current < observations.previous_health[index] {
            let tick = observations.tick;
            observations.hit_ticks[index].push(tick);
            observations.previous_health[index] = current;
        }
    }
}

#[test]
fn shipped_construction_pacing_uses_one_real_budget_for_both_swarms() {
    let mut app = common::sim_app_with_planned();
    let pacing = Tuning::default();
    app.update();
    app.insert_resource(pacing.clone());
    let player = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
    let opponent_id = SwarmId(11);
    let opponent = app.world_mut().spawn((Swarm {}, opponent_id)).id();

    let mut plans = Vec::new();
    for (index, (owner, swarm)) in [(player, SwarmId::PLAYER), (opponent, opponent_id)]
        .into_iter()
        .enumerate()
    {
        let cell = IVec2::new(index as i32 * 3, 0);
        let center = common::cell_world_center(cell);
        let plan = app
            .world_mut()
            .spawn((
                PlannedStructure::new(PlannedKind::SourceStockpile, cell)
                    .with_work_budget(pacing.construction.work_ticks),
                OwnerSwarm(owner),
                Transform::from_translation(center.extend(0.0)),
            ))
            .id();
        let worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);
        app.world_mut().entity_mut(worker).insert((
            SwarmMember::new(swarm),
            PlannedStructureProgress { cell, target: plan },
        ));
        plans.push(plan);
    }

    for plan in plans.iter().copied() {
        assert_eq!(
            app.world()
                .entity(plan)
                .get::<PlannedStructure>()
                .unwrap()
                .construction_progress(),
            (0, pacing.construction.work_ticks),
        );
    }

    for _ in 0..30 {
        app.update();
    }

    for plan in plans {
        let plan = app.world().entity(plan).get::<PlannedStructure>().unwrap();
        assert_eq!(
            plan.construction_progress(),
            (30, pacing.construction.work_ticks)
        );
        assert_eq!(plan.available_work(), pacing.construction.work_ticks - 30);
    }
}

#[test]
fn both_swarms_attack_within_the_shipped_cadence_window() {
    let mut app = common::minimal_app();
    app.add_plugins(CombatPlugin);
    let pacing = Tuning::default();
    app.update();
    app.insert_resource(pacing.clone());
    app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
    let opponent_id = SwarmId(11);
    app.world_mut().spawn((Swarm {}, opponent_id));

    let player_cell = IVec2::ZERO;
    let opponent_cell = IVec2::new(3, 0);
    let player_center = common::cell_world_center(player_cell);
    let opponent_center = common::cell_world_center(opponent_cell);
    common::spawn_defender_at(&mut app, player_center - Vec2::X * 40.0);
    let player_target = common::spawn_worker_at(&mut app, player_center + Vec2::X * 40.0);
    let opponent_attacker = common::spawn_defender_at(&mut app, opponent_center - Vec2::X * 40.0);
    let opponent_target = common::spawn_worker_at(&mut app, opponent_center + Vec2::X * 40.0);
    for entity in [opponent_attacker, player_target] {
        app.world_mut()
            .entity_mut(entity)
            .insert(SwarmMember::new(opponent_id));
    }
    app.insert_resource(AttackObservations {
        tick: 0,
        targets: [player_target, opponent_target],
        previous_health: [100; 2],
        hit_ticks: [Vec::new(), Vec::new()],
    });
    app.add_systems(
        FixedUpdate,
        observe_attack_ticks.after(NanobotSimulationSet::Combat),
    );

    let interval = u32::from(pacing.combat.attack_interval_ticks);
    let max_jitter = (interval as f32 * pacing.combat.cadence_jitter).round() as u32;
    for _ in 0..2 * interval + max_jitter {
        app.update();
        if app
            .world()
            .resource::<AttackObservations>()
            .hit_ticks
            .iter()
            .all(|ticks| ticks.len() >= 2)
        {
            break;
        }
    }
    let observations = app.world().resource::<AttackObservations>();
    for hit_ticks in &observations.hit_ticks {
        assert!(hit_ticks.len() >= 2, "both swarms must deliver two attacks");
        assert!(hit_ticks[0] <= interval, "first shot took too long");
        assert!(
            (interval - max_jitter..=interval + max_jitter)
                .contains(&(hit_ticks[1] - hit_ticks[0])),
            "successive shots should use the shipped interval and jitter",
        );
    }
}

fn ticks_from_first_hit_to_destruction(app: &mut App, tick_limit: u32) -> Option<u32> {
    let mut cursor = app
        .world()
        .resource::<Messages<ResolvedCombatFact>>()
        .get_cursor();
    let mut first_hit = None;
    for tick in 1..=tick_limit {
        app.update();
        let facts = app.world().resource::<Messages<ResolvedCombatFact>>();
        for fact in cursor.read(facts) {
            match fact {
                ResolvedCombatFact::Hit(_) => {
                    first_hit.get_or_insert(tick);
                }
                ResolvedCombatFact::Death(_) => return first_hit.map(|first| tick - first),
            }
        }
    }
    None
}

/// A combat app in which the player's home Filament holds the cell at the origin, with
/// the player's Defender standing at the centre of it. Returns the app and
/// that centre.
fn defender_on_live_ground() -> (App, Vec2) {
    let mut app = common::sim_app_with_combat();
    app.insert_resource(ClaimGrid::new(16, 16))
        .add_plugins(HeldGroundPlugin);
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cell(&mut app, player, IVec2::ZERO);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::ZERO]);
    let centre = common::cell_world_center(IVec2::ZERO);
    let defender = common::spawn_defender_at(&mut app, centre);
    // A working Defender holds its position instead of roaming its cell.
    app.world_mut()
        .entity_mut(defender)
        .insert(Commitment::Working);
    app.update();
    assert!(
        app.world().get::<HeldGroundBuff>(defender).is_some(),
        "the Defender stands on its own live ground"
    );
    (app, centre)
}

#[test]
fn unbuffed_defender_duel_reaches_first_death_four_to_five_and_a_half_seconds_after_first_hit() {
    let mut app = common::minimal_app();
    app.add_plugins(CombatPlugin);
    common::spawn_defender_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_defender_at(&mut app, Vec2::X * 100.0);
    app.world_mut()
        .entity_mut(opponent)
        .insert(SwarmMember::new(SwarmId(11)));

    let elapsed = ticks_from_first_hit_to_destruction(&mut app, 400)
        .expect("in-range Defenders must fight until one is killed");
    assert!(
        (240..=330).contains(&elapsed),
        "duel lasted {elapsed} ticks"
    );
}

#[test]
fn buffed_defender_duel_reaches_first_death_two_to_three_and_a_third_seconds_after_first_hit() {
    let (mut app, centre) = defender_on_live_ground();
    let intruder = common::spawn_defender_at(&mut app, centre + Vec2::X * 100.0);
    app.world_mut()
        .entity_mut(intruder)
        .insert(SwarmMember::new(SwarmId(11)));

    let elapsed = ticks_from_first_hit_to_destruction(&mut app, 400)
        .expect("a Defender and an intruder in range must fight until one is killed");
    assert!(
        (140..=200).contains(&elapsed),
        "buffed duel lasted {elapsed} ticks"
    );
    assert_eq!(
        app.world().get::<Health>(intruder).unwrap().current,
        0,
        "the Defender on its own ground kills the intruder"
    );
}

#[test]
fn unbuffed_defender_takes_eight_to_eleven_seconds_to_destroy_a_structure() {
    let mut app = common::minimal_app();
    app.add_plugins(CombatPlugin);
    common::spawn_defender_at(&mut app, Vec2::ZERO);
    let owner = app.world_mut().spawn((Swarm {}, SwarmId(11))).id();
    app.world_mut().spawn((
        Structure {
            health: 100,
            ..Structure::new(StructureKind::Basic)
        },
        OwnerSwarm(owner),
        Transform::from_xyz(80.0, 0.0, 0.0),
    ));

    let elapsed = ticks_from_first_hit_to_destruction(&mut app, 700)
        .expect("a Defender must eventually destroy an undefended structure");
    assert!(
        (480..=660).contains(&elapsed),
        "structure lasted {elapsed} ticks"
    );
}

#[test]
fn buffed_defender_takes_five_and_a_third_to_seven_seconds_to_destroy_an_intruding_structure() {
    let (mut app, centre) = defender_on_live_ground();
    let owner = app.world_mut().spawn((Swarm {}, SwarmId(11))).id();
    app.world_mut().spawn((
        Structure {
            health: 100,
            ..Structure::new(StructureKind::Basic)
        },
        OwnerSwarm(owner),
        Transform::from_translation((centre + Vec2::X * 80.0).extend(0.0)),
    ));

    let elapsed = ticks_from_first_hit_to_destruction(&mut app, 700)
        .expect("a Defender must eventually destroy an intruding structure");
    assert!(
        (320..=420).contains(&elapsed),
        "structure lasted {elapsed} ticks"
    );
}

#[test]
fn gameplay_plugins_install_the_shipped_pacing() {
    let combat = common::sim_app_with_combat();
    assert_eq!(
        combat
            .world()
            .resource::<Tuning>()
            .combat
            .attack_interval_ticks,
        40,
    );
    let ground = common::sim_app_with_logistics();
    assert_abs_diff_eq!(
        ground
            .world()
            .resource::<Tuning>()
            .held_ground
            .held_attack_bonus,
        0.5,
    );
    let planned = common::sim_app_with_planned();
    assert_eq!(
        planned.world().resource::<Tuning>().construction.work_ticks,
        1_500,
    );
}
