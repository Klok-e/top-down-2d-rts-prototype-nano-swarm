use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::nanobot::{MatchOutcome, NanobotType, SwarmId};
#[path = "../common/mod.rs"]
mod common;

#[test]
fn nanobots_without_ground_do_not_keep_a_swarm_alive() {
    for kind in NanobotType::ALL {
        let mut app = common::sim_app_with_elimination();
        common::spawn_swarm_with_nanobots(&mut app, Vec2::ZERO, &[(kind, 3)]);
        let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
        common::spawn_home(&mut app, opponent);
        let opponent_id = *app.world().get::<SwarmId>(opponent).unwrap();
        app.update();
        assert_eq!(
            *app.world().resource::<MatchOutcome>(),
            MatchOutcome::Winner(opponent_id),
            "{kind:?}"
        );
    }
}

#[test]
fn a_swarm_holding_a_cell_without_any_structure_is_not_eliminated() {
    let mut app = common::sim_app_with_elimination();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cell(&mut app, player, IVec2::new(-4, 0));
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
    common::spawn_home(&mut app, opponent);
    app.update();
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
}

#[test]
fn a_swarm_that_loses_its_last_cell_is_eliminated_while_its_structures_stand() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Filament, OwnerSwarm, SwarmEliminationState,
    };
    let mut app = common::sim_app_with_elimination();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_home(&mut app, player);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
    common::spawn_home(&mut app, opponent);
    app.update();
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    let world = app.world_mut();
    let filaments = world
        .query_filtered::<(Entity, &OwnerSwarm), With<Filament>>()
        .iter(world)
        .filter(|(_, owner)| owner.0 == player)
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>();
    for filament in filaments {
        world.despawn(filament);
    }
    app.update();
    assert!(
        app.world()
            .resource::<SwarmEliminationState>()
            .is_eliminated(SwarmId::PLAYER)
    );
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::Winner(*app.world().get::<SwarmId>(opponent).unwrap())
    );
}

#[test]
fn plans_structures_and_owned_terrain_do_not_keep_a_swarm_without_ground_alive() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{OwnerSwarm, PlannedKind};
    let mut app = common::sim_app_with_elimination();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
    for owner in [player, opponent] {
        for kind in [
            PlannedKind::ProductionFacility,
            PlannedKind::SourceStockpile,
            PlannedKind::SinkStockpile,
        ] {
            common::spawn_empty_completed_structure(&mut app, owner, kind);
            let plan = common::spawn_planned_structure_of_kind_at_cell(&mut app, IVec2::ZERO, kind);
            app.world_mut().entity_mut(plan).insert(OwnerSwarm(owner));
        }
        let deposit = common::spawn_deposit(
            &mut app,
            common::DepositFixture {
                world_pos: Vec2::Y * 500.0,
                amount: 100,
                capacity: 100,
                radius: 32.0,
            },
        );
        app.world_mut()
            .entity_mut(deposit)
            .insert(OwnerSwarm(owner));
    }
    app.update();
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
}

#[test]
fn every_terminal_outcome_remains_latched_when_survival_changes() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmEliminationState;
    for expected in [
        MatchOutcome::Winner(SwarmId::PLAYER),
        MatchOutcome::Winner(SwarmId(1)),
        MatchOutcome::Draw,
    ] {
        let mut app = common::sim_app_with_elimination();
        let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        common::spawn_home(&mut app, player);
        let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
        common::spawn_home(&mut app, opponent);
        app.update();
        common::destroy_homes(&mut app, |id| match expected {
            MatchOutcome::Winner(winner) => id != winner,
            _ => true,
        });
        app.update();
        assert_eq!(*app.world().resource::<MatchOutcome>(), expected);
        // Reverse survival after the match has finished; only diagnostic flags change.
        common::destroy_homes(&mut app, |_| true);
        common::spawn_home(&mut app, player);
        app.update();
        let elimination = app.world().resource::<SwarmEliminationState>();
        assert!(!elimination.is_eliminated(SwarmId::PLAYER));
        assert!(elimination.is_eliminated(SwarmId(1)));
        assert_eq!(*app.world().resource::<MatchOutcome>(), expected);
    }
}

#[test]
fn losing_both_last_cells_in_one_tick_produces_draw() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Filament;
    let mut app = common::sim_app_with_elimination();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::spawn_home(&mut app, player);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
    common::spawn_home(&mut app, opponent);
    app.update();
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    app.add_systems(
        FixedUpdate,
        |mut commands: Commands, filaments: Query<Entity, With<Filament>>| {
            for entity in &filaments {
                commands.entity(entity).despawn();
            }
        },
    );
    app.update();
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
}
