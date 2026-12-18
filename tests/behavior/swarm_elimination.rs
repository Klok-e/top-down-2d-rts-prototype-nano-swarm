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

mod recovery {
    use super::*;
    use top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmEliminationPlugin;
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Nanobot, ProductionFacility, SupportCondition, SwarmEliminationState, SwarmMember,
    };
    use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;

    /// The player holds a cell with a facility and one Worker; the opponent
    /// holds a cell and has Nanobots.
    fn match_with_one_worker() -> (App, Entity) {
        let mut app = common::sim_app_with_elimination();
        let player =
            common::spawn_swarm_with_nanobots(&mut app, Vec2::ZERO, &[(NanobotType::Worker, 1)]);
        common::spawn_home(&mut app, player);
        let opponent = common::spawn_opponent_swarm_with_nanobots(
            &mut app,
            Vec2::X * 500.0,
            &[(NanobotType::Worker, 1)],
        );
        common::spawn_home(&mut app, opponent);
        app.update();
        assert_eq!(
            *app.world().resource::<MatchOutcome>(),
            MatchOutcome::InProgress
        );
        (app, player)
    }

    fn kill_every_nanobot_of(app: &mut App, swarm: SwarmId) {
        let world = app.world_mut();
        let dead = world
            .query_filtered::<(Entity, &SwarmMember), With<Nanobot>>()
            .iter(world)
            .filter(|(_, member)| member.0 == swarm)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        assert!(!dead.is_empty());
        for entity in dead {
            world.despawn(entity);
        }
    }

    fn facility_of(app: &mut App, swarm: Entity) -> Entity {
        let world = app.world_mut();
        world
            .query::<(
                Entity,
                &ProductionFacility,
                &top_down_2d_rts_prototype_nano_swarm::nanobot::OwnerSwarm,
            )>()
            .iter(world)
            .find(|(_, _, owner)| owner.0 == swarm)
            .map(|(entity, ..)| entity)
            .expect("the swarm has a facility")
    }

    fn eliminated(app: &App, swarm: SwarmId) -> bool {
        app.world()
            .resource::<SwarmEliminationState>()
            .is_eliminated(swarm)
    }

    #[test]
    fn a_swarm_whose_last_nanobot_dies_with_no_build_and_an_empty_input_is_eliminated_at_once() {
        let (mut app, _) = match_with_one_worker();
        kill_every_nanobot_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER));
        assert_eq!(
            *app.world().resource::<MatchOutcome>(),
            MatchOutcome::Winner(SwarmId(1)),
            "though it still holds ground and a facility"
        );
    }

    #[test]
    fn a_swarm_with_a_build_under_way_or_the_minerals_for_a_worker_is_not_eliminated() {
        for under_way in [true, false] {
            let (mut app, player) = match_with_one_worker();
            let facility = facility_of(&mut app, player);
            let cost = app
                .world()
                .resource::<Tuning>()
                .production
                .cycle_cost(NanobotType::Worker);
            {
                let mut entity = app.world_mut().entity_mut(facility);
                let mut facility = entity.get_mut::<ProductionFacility>().unwrap();
                if under_way {
                    facility.current_target = Some(NanobotType::Worker);
                } else {
                    facility.input_amount = cost;
                }
            }
            kill_every_nanobot_of(&mut app, SwarmId::PLAYER);
            for _ in 0..5 {
                app.update();
            }
            assert!(!eliminated(&app, SwarmId::PLAYER), "under way {under_way}");
            assert_eq!(
                *app.world().resource::<MatchOutcome>(),
                MatchOutcome::InProgress
            );
            // One mineral short of a Worker is no recovery.
            if !under_way {
                app.world_mut()
                    .get_mut::<ProductionFacility>(facility)
                    .unwrap()
                    .input_amount = cost - 1;
                app.update();
                assert!(eliminated(&app, SwarmId::PLAYER));
            }
        }
    }

    #[test]
    fn a_facility_that_is_not_operational_or_belongs_to_another_swarm_does_not_save_the_swarm() {
        let (mut app, player) = match_with_one_worker();
        let facility = facility_of(&mut app, player);
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .current_target = Some(NanobotType::Worker);
        let condition = SupportCondition {
            suspended: true,
            ..default()
        };
        app.world_mut().entity_mut(facility).insert(condition);
        kill_every_nanobot_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER), "a suspended facility");

        let (mut app, _) = match_with_one_worker();
        let opponent = *app
            .world_mut()
            .query_filtered::<Entity, With<top_down_2d_rts_prototype_nano_swarm::nanobot::OpponentSwarm>>()
            .iter(app.world())
            .collect::<Vec<_>>()
            .first()
            .unwrap();
        let theirs = facility_of(&mut app, opponent);
        app.world_mut()
            .get_mut::<ProductionFacility>(theirs)
            .unwrap()
            .current_target = Some(NanobotType::Worker);
        kill_every_nanobot_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER), "the opponent's build");
    }

    #[test]
    fn a_swarm_that_lost_every_nanobot_while_it_funds_a_worker_builds_it_and_recovers() {
        use top_down_2d_rts_prototype_nano_swarm::nanobot::{
            HeldGroundPlugin, PopulationDemandPlugin, ProductionPlugin,
            nanobot_death_cleanup_system,
        };
        let mut app = common::sim_app();
        app.add_plugins((
            PopulationDemandPlugin,
            ProductionPlugin,
            SwarmEliminationPlugin,
            HeldGroundPlugin,
        ))
        .add_systems(FixedLast, nanobot_death_cleanup_system);
        let player =
            common::spawn_swarm_with_nanobots(&mut app, Vec2::ZERO, &[(NanobotType::Worker, 1)]);
        common::spawn_home(&mut app, player);
        let facility = common::spawn_facility_at(&mut app, player, Vec2::new(0.0, 200.0));
        let opponent = common::spawn_opponent_swarm_with_nanobots(
            &mut app,
            Vec2::X * 500.0,
            &[(NanobotType::Worker, 1)],
        );
        common::spawn_home(&mut app, opponent);
        app.update();
        assert!(
            app.world()
                .get::<ProductionFacility>(facility)
                .unwrap()
                .input_amount
                > 0
        );
        kill_every_nanobot_of(&mut app, SwarmId::PLAYER);
        let mut recovered = false;
        for _ in 0..3_000 {
            app.update();
            assert!(!eliminated(&app, SwarmId::PLAYER), "it can still recover");
            let world = app.world_mut();
            recovered |= world
                .query_filtered::<&SwarmMember, With<Nanobot>>()
                .iter(world)
                .any(|member| member.0 == SwarmId::PLAYER);
            if recovered {
                break;
            }
        }
        assert!(recovered, "the facility built a Nanobot");
        assert_eq!(
            *app.world().resource::<MatchOutcome>(),
            MatchOutcome::InProgress
        );
    }

    /// The player holds a cell with an empty facility, a Worker, two Haulers
    /// and a Defender; the opponent holds a cell and has a Worker.
    fn match_with_a_mixed_swarm() -> (App, Entity) {
        let mut app = common::sim_app_with_elimination();
        let player = common::spawn_swarm_with_nanobots(
            &mut app,
            Vec2::ZERO,
            &[
                (NanobotType::Worker, 1),
                (NanobotType::Hauler, 2),
                (NanobotType::Defender, 1),
            ],
        );
        common::spawn_home(&mut app, player);
        let opponent = common::spawn_opponent_swarm_with_nanobots(
            &mut app,
            Vec2::X * 500.0,
            &[(NanobotType::Worker, 1)],
        );
        common::spawn_home(&mut app, opponent);
        app.update();
        (app, player)
    }

    fn kill_workers_of(app: &mut App, swarm: SwarmId) {
        let world = app.world_mut();
        let dead = world
            .query_filtered::<(Entity, &SwarmMember, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter(|(_, member, kind)| member.0 == swarm && **kind == NanobotType::Worker)
            .map(|(entity, ..)| entity)
            .collect::<Vec<_>>();
        assert!(!dead.is_empty());
        for entity in dead {
            world.despawn(entity);
        }
    }

    #[test]
    fn a_swarm_with_haulers_and_defenders_but_no_worker_and_no_way_to_make_one_is_eliminated() {
        let (mut app, _) = match_with_a_mixed_swarm();
        kill_workers_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER));
    }

    #[test]
    fn a_swarm_without_a_worker_is_not_eliminated_while_a_facility_holds_a_workers_cost_or_can_be_brought_it()
     {
        use top_down_2d_rts_prototype_nano_swarm::{nanobot::PlannedKind, resources::Stockpile};
        let cost = |app: &App| {
            app.world()
                .resource::<Tuning>()
                .production
                .cycle_cost(NanobotType::Worker)
        };
        // The facility's own input holds the cost.
        let (mut app, player) = match_with_a_mixed_swarm();
        let facility = facility_of(&mut app, player);
        let amount = cost(&app);
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .input_amount = amount;
        kill_workers_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(!eliminated(&app, SwarmId::PLAYER), "minerals in the input");

        // A Stockpile of the swarm holds the cost and a Hauler lives.
        let (mut app, player) = match_with_a_mixed_swarm();
        let stockpile =
            common::spawn_empty_completed_structure(&mut app, player, PlannedKind::SourceStockpile);
        let amount = cost(&app);
        app.world_mut()
            .get_mut::<Stockpile>(stockpile)
            .unwrap()
            .amount = amount;
        kill_workers_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(!eliminated(&app, SwarmId::PLAYER), "stock and a Hauler");

        // The same stock with no Hauler left is no way to rebuild.
        let world = app.world_mut();
        let haulers = world
            .query_filtered::<(Entity, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter(|(_, kind)| **kind == NanobotType::Hauler)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        for hauler in haulers {
            world.despawn(hauler);
        }
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER), "stock and no Hauler");
    }

    #[test]
    fn a_swarms_stockpiles_together_can_fund_a_worker_though_none_holds_its_cost_alone() {
        use top_down_2d_rts_prototype_nano_swarm::{nanobot::PlannedKind, resources::Stockpile};
        let (mut app, player) = match_with_a_mixed_swarm();
        let cost = app
            .world()
            .resource::<Tuning>()
            .production
            .cycle_cost(NanobotType::Worker);
        let held = [cost / 2 + 1, cost / 2 + 1];
        assert!(held[0] < cost && held[0] + held[1] >= cost);
        for amount in held {
            let stockpile = common::spawn_empty_completed_structure(
                &mut app,
                player,
                PlannedKind::SourceStockpile,
            );
            app.world_mut()
                .get_mut::<Stockpile>(stockpile)
                .unwrap()
                .amount = amount;
        }
        kill_workers_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(
            !eliminated(&app, SwarmId::PLAYER),
            "two Stockpiles, a Hauler"
        );
    }

    #[test]
    fn a_workers_cost_split_between_a_facility_input_and_a_stockpile_is_a_way_to_rebuild() {
        use top_down_2d_rts_prototype_nano_swarm::{nanobot::PlannedKind, resources::Stockpile};
        let (mut app, player) = match_with_a_mixed_swarm();
        let cost = app
            .world()
            .resource::<Tuning>()
            .production
            .cycle_cost(NanobotType::Worker);
        let facility = facility_of(&mut app, player);
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .input_amount = cost / 2;
        let stockpile =
            common::spawn_empty_completed_structure(&mut app, player, PlannedKind::SourceStockpile);
        app.world_mut()
            .get_mut::<Stockpile>(stockpile)
            .unwrap()
            .amount = cost - cost / 2;
        kill_workers_of(&mut app, SwarmId::PLAYER);
        app.update();
        assert!(
            !eliminated(&app, SwarmId::PLAYER),
            "the Hauler can bring the rest"
        );
        // A Stockpile that is suspended holds minerals nobody can bring.
        app.world_mut()
            .entity_mut(stockpile)
            .insert(SupportCondition {
                suspended: true,
                ..default()
            });
        app.update();
        assert!(eliminated(&app, SwarmId::PLAYER), "a suspended Stockpile");
    }

    #[test]
    fn a_swarm_with_no_worker_defenders_a_hauler_and_a_workers_cost_in_stock_rebuilds_one_under_upkeep()
     {
        use top_down_2d_rts_prototype_nano_swarm::{
            nanobot::{HeldGroundPlugin, nanobot_death_cleanup_system},
            resources::{ResourceKind, ResourceLedger},
        };
        let mut app = common::sim_app_with_production();
        app.insert_resource(top_down_2d_rts_prototype_nano_swarm::claim::ClaimGrid::new(
            48, 48,
        ));
        app.add_plugins((SwarmEliminationPlugin, HeldGroundPlugin))
            .add_systems(FixedLast, nanobot_death_cleanup_system);
        common::without_defender_demand(&mut app);
        app.world_mut()
            .resource_mut::<Tuning>()
            .production
            .defender_upkeep_per_minute = 3.0;
        let cost = app
            .world()
            .resource::<Tuning>()
            .production
            .cycle_cost(NanobotType::Worker);
        let player = common::spawn_swarm_with_nanobots(
            &mut app,
            Vec2::ZERO,
            &[
                (NanobotType::Worker, 1),
                (NanobotType::Hauler, 1),
                (NanobotType::Defender, 60),
            ],
        );
        common::spawn_home(&mut app, player);
        let opponent = common::spawn_opponent_swarm_with_nanobots(
            &mut app,
            Vec2::X * 500.0,
            &[(NanobotType::Worker, 1)],
        );
        common::spawn_home(&mut app, opponent);
        app.world_mut().resource_mut::<ResourceLedger>().add_for(
            SwarmId::PLAYER,
            ResourceKind::Minerals,
            cost + 10,
        );
        common::spawn_owned_source(&mut app, player, Vec2::new(0.0, 200.0), cost + 10, 1_000);
        let facility =
            common::spawn_facility_with_hopper(&mut app, player, Vec2::new(0.0, 100.0), 0);
        app.world_mut()
            .get_mut::<ProductionFacility>(facility)
            .unwrap()
            .current_target = Some(NanobotType::Worker);
        for _ in 0..120 {
            app.update();
        }
        kill_workers_of(&mut app, SwarmId::PLAYER);
        let mut rebuilt = false;
        for _ in 0..3_000 {
            app.update();
            assert!(!eliminated(&app, SwarmId::PLAYER), "it can still recover");
            let world = app.world_mut();
            rebuilt |= world
                .query::<(&SwarmMember, &NanobotType)>()
                .iter(world)
                .any(|(member, kind)| member.0 == SwarmId::PLAYER && *kind == NanobotType::Worker);
            if rebuilt {
                break;
            }
        }
        assert!(rebuilt, "the facility built a Worker from the stock");
    }

    #[test]
    fn a_swarm_with_one_worker_and_nothing_else_is_not_eliminated() {
        let (mut app, _) = match_with_a_mixed_swarm();
        let world = app.world_mut();
        let others = world
            .query_filtered::<(Entity, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter(|(_, kind)| **kind != NanobotType::Worker)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        for entity in others {
            world.despawn(entity);
        }
        for _ in 0..3 {
            app.update();
        }
        assert!(!eliminated(&app, SwarmId::PLAYER));
    }

    #[test]
    fn a_swarm_that_never_had_a_worker_is_not_eliminated_for_having_none() {
        let mut app = common::sim_app_with_elimination();
        let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        common::spawn_home(&mut app, player);
        let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::X * 500.0, &[]);
        common::spawn_home(&mut app, opponent);
        for _ in 0..3 {
            app.update();
        }
        assert!(!eliminated(&app, SwarmId::PLAYER));
        assert!(!eliminated(&app, SwarmId(1)));
    }
}
