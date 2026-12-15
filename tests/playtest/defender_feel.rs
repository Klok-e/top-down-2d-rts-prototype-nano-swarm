//! Near-runtime Defender feel flow: authored-front travel, readable combat,
//! and radius charging.

use std::{collections::HashMap, time::Duration};

use bevy::{asset::AssetPlugin, math::Vec2, prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    MAP_HEIGHT, MAP_WIDTH,
    ai::AiPlugin,
    ai_battle::AiBattleLayout,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Charge, ChargePlugin, Charger, CombatPlugin, DefenderResponse, DirectMovementComponent,
        GatherPlugin, HaulPlugin, Health, MaintenanceAssignment, MaintenancePlugin,
        MaintenanceProgress, MatchOutcome, Nanobot, NanobotPlugin, NanobotType,
        OpponentSwarmIdAlloc, OwnerSwarm, PlannedKind, PlannedStructure, PlannedStructureClaim,
        PlannedStructurePlugin, PlannedStructureProgress, PopulationDemand, PopulationDemandPlugin,
        PowerPlugin, ProductionPlugin, RegionalAllocationPlugin, StrategicControllerPlugin,
        Structure, Swarm, SwarmEliminationPlugin, SwarmEliminationState, SwarmId, SwarmMember,
        nanobot_death_cleanup_system, world_to_cell,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    scenario::spawn_selected_scenario,
    scenario_selection::Scenario,
    tuning::{Tuning, TuningStore},
};

#[path = "../common/mod.rs"]
mod common;

// Compact combat fixtures keep their own positions independently of the default map.
const PLAYER_CELL: IVec2 = IVec2::new(0, 0);
const PLAYER_DEFEND_CELL: IVec2 = IVec2::new(1, 0);
const OPPONENT_CELL: IVec2 = IVec2::new(3, 0);
const OPPONENT_DEFEND_CELL: IVec2 = IVec2::new(2, 0);
const OPPONENT_SWARM: SwarmId = SwarmId(1);
const MAX_TICKS_AFTER_CONTACT: u32 = 900;
const MAX_CONTACT_TICKS: u32 = 500;
const MOVEMENT_DISTANCE_TOLERANCE: f32 = 1e-3;

fn spawn_default_scenario_startup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut grid: ResMut<IntentGrid>,
    opponent_id_alloc: ResMut<OpponentSwarmIdAlloc>,
    tuning: Res<Tuning>,
) {
    let reachability = spawn_selected_scenario(
        Scenario::Standard,
        &mut commands,
        Some(&asset_server),
        &mut grid,
        opponent_id_alloc,
        AiBattleLayout::Standard,
        &tuning,
    )
    .expect("the authored standard scenario must be reachable");
    commands.insert_resource(reachability);
}

fn default_headless_app() -> App {
    let mut app = common::minimal_app();
    app.world_mut().resource_mut::<Tuning>().logistics.bot_speed = 5.25;
    app.insert_resource(IntentGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32))
        .add_plugins(TaskPoolPlugin::default())
        .add_plugins(AssetPlugin::default())
        .init_asset::<Image>()
        .init_resource::<OpponentSwarmIdAlloc>()
        .add_plugins(NanobotPlugin::default())
        .add_plugins(GatherPlugin)
        .add_plugins(HaulPlugin)
        .add_plugins(PlannedStructurePlugin)
        .add_plugins(MaintenancePlugin)
        .add_plugins(ProductionPlugin)
        .add_plugins(SwarmEliminationPlugin)
        .add_plugins(ChargePlugin)
        .add_plugins(PowerPlugin)
        .add_plugins(CombatPlugin)
        .add_plugins(StrategicControllerPlugin)
        .add_plugins(RegionalAllocationPlugin)
        .add_plugins(PopulationDemandPlugin)
        .add_plugins(AiPlugin)
        .add_systems(Startup, spawn_default_scenario_startup);
    app
}

#[test]
fn authored_default_scenario_keeps_separated_economies_operational() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::ProductionFacility;
    use top_down_2d_rts_prototype_nano_swarm::scenario::{
        OPPONENT_DEPOSIT_CELL, OPPONENT_LINK_CELL, PLAYER_BUILD_FLANK_CELL, PLAYER_DEPOSIT_CELL,
        PLAYER_LINK_CELL, STARTING_DEPOSIT_AMOUNT,
    };
    let mut app = default_headless_app();
    let (_, tuning) = TuningStore::load(TuningStore::default_path())
        .expect("the authored economy uses the shipped balance");
    app.insert_resource(tuning);
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();

    {
        let grid = app.world().resource::<IntentGrid>();
        assert!(
            grid.cell(PLAYER_LINK_CELL)
                .is_some_and(|cell| cell.has(IntentKind::Defend))
        );
        assert!(
            grid.cell(OPPONENT_LINK_CELL)
                .is_some_and(|cell| cell.has(IntentKind::Defend))
        );
        assert!(
            grid.cell(PLAYER_BUILD_FLANK_CELL)
                .is_some_and(|cell| cell.has(IntentKind::Defend)),
            "the home flank cell starts pending"
        );
        assert!(
            !grid
                .cell(PLAYER_LINK_CELL)
                .unwrap()
                .has_owned(IntentKind::Defend, SwarmId(1))
        );
    }

    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.update();

    let initial_defenders = |world: &mut World, swarm: SwarmId| {
        world
            .query_filtered::<(&SwarmMember, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter(|(member, kind)| member.0 == swarm && **kind == NanobotType::Defender)
            .count()
    };
    assert_eq!(initial_defenders(app.world_mut(), SwarmId::PLAYER), 3);
    assert_eq!(initial_defenders(app.world_mut(), SwarmId(1)), 3);
    let garrison_size = app.world().resource::<Tuning>().combat.garrison_size;
    let demand = app.world().resource::<PopulationDemand>();
    assert_eq!(
        demand.desired_for(SwarmId::PLAYER, NanobotType::Defender),
        4 * garrison_size,
        "four starting claims ask for a Garrison each",
    );
    assert!(
        demand.desired_for(SwarmId(1), NanobotType::Defender) >= garrison_size,
        "the strategic opponent must keep claiming ground",
    );

    for _ in 0..299 {
        app.update();
    }
    assert!(
        initial_defenders(app.world_mut(), SwarmId::PLAYER) >= 3,
        "the seeded player Defenders survive while the front is peaceful",
    );
    assert!(
        initial_defenders(app.world_mut(), SwarmId(1)) >= 3,
        "the peaceful strategic opponent must preserve its seeded Defenders",
    );
    let mut previous = positions(app.world_mut());
    for _ in 0..300 {
        app.update();
        previous = assert_default_tick_state(app.world_mut(), &previous);
    }
    assert!(
        !app.world()
            .resource::<IntentGrid>()
            .cell(PLAYER_LINK_CELL)
            .unwrap()
            .has_owned(IntentKind::Defend, SwarmId(1)),
        "the opponent must approach through the map rather than start on the player's front"
    );
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    let home_deposits = [PLAYER_DEPOSIT_CELL, OPPONENT_DEPOSIT_CELL].map(|cell| {
        app.world_mut()
            .query_filtered::<(Entity, &Transform), With<ResourceDeposit>>()
            .iter(app.world())
            .find_map(|(entity, transform)| {
                (world_to_cell(transform.translation.truncate()) == cell).then_some(entity)
            })
            .expect("the authored home deposit must exist")
    });
    // Allow startup work allocation and crowd movement to settle within thirty
    // simulated seconds while continuing to enforce movement safety each tick.
    for tick in 601..=1_800 {
        app.update();
        previous = assert_default_tick_state(app.world_mut(), &previous);
        if tick == 900 {
            let world = app.world_mut();
            let facility = world
                .query_filtered::<(&OwnerSwarm, &Transform, &Structure), With<ProductionFacility>>()
                .iter(world)
                .find(|(owner, transform, _)| {
                    world.get::<SwarmId>(owner.0) == Some(&SwarmId::PLAYER)
                        && transform
                            .translation
                            .truncate()
                            .abs_diff_eq(Vec2::new(396.0, 252.0), 0.01)
                })
                .expect("the player starter facility must survive at its authored position");
            assert_eq!(
                facility.2.health,
                world.resource::<Tuning>().construction.max_health
            );
        }
        if tick >= 900
            && home_deposits.iter().all(|&entity| {
                app.world()
                    .get::<ResourceDeposit>(entity)
                    .is_some_and(|deposit| deposit.amount < STARTING_DEPOSIT_AMOUNT)
            })
        {
            return;
        }
    }
    let remaining = home_deposits.map(|entity| {
        app.world()
            .get::<ResourceDeposit>(entity)
            .map(|deposit| deposit.amount)
    });
    panic!(
        "both sheltered economies must extract their home minerals within thirty seconds, remaining {remaining:?}"
    );
}

#[test]
fn with_shipped_build_costs_each_swarm_pays_for_its_first_source_stockpile() {
    use top_down_2d_rts_prototype_nano_swarm::resources::{Stockpile, StockpileRole};
    let mut app = default_headless_app();
    let (_, tuning) = TuningStore::load(TuningStore::default_path())
        .expect("the authored economy uses the shipped balance");
    assert!(
        tuning.construction.source_stockpile_cost > 0,
        "the shipped balance charges for Source Stockpiles"
    );
    app.insert_resource(tuning);
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));

    let has_source = |world: &mut World, swarm: SwarmId| {
        world
            .query::<(&Stockpile, &StockpileRole, &OwnerSwarm)>()
            .iter(world)
            .any(|(_, role, owner)| {
                *role == StockpileRole::Source && world.get::<SwarmId>(owner.0) == Some(&swarm)
            })
    };
    // Every swarm starts without a Stockpile, so its Workers must pay the
    // first one's Build Cost with minerals they gather.
    for _ in 0..3_600 {
        app.update();
        let world = app.world_mut();
        if has_source(world, SwarmId::PLAYER) && has_source(world, SwarmId(1)) {
            return;
        }
    }
    let world = app.world_mut();
    panic!(
        "both swarms must build a Source Stockpile within a minute: player {}, opponent {}",
        has_source(world, SwarmId::PLAYER),
        has_source(world, SwarmId(1)),
    );
}

#[test]
fn newly_held_ground_redistributes_the_full_unengaged_reserve_without_parking() {
    let mut app = common::sim_app_with_held_ground();
    let original_cell = IVec2::ZERO;
    let added_cell = IVec2::X;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let mut held = common::hold_cells(&mut app, swarm, &[original_cell]);
    app.update();
    let center = common::cell_world_center(original_cell);
    let defenders = [
        common::spawn_defender_at(&mut app, center + Vec2::new(-20.0, 0.0)),
        common::spawn_defender_at(&mut app, center),
        common::spawn_defender_at(&mut app, center + Vec2::new(20.0, 0.0)),
    ];

    app.update();
    let before_roaming = defenders.map(|defender| {
        app.world()
            .entity(defender)
            .get::<Transform>()
            .expect("authored Defender has a position")
            .translation
            .truncate()
    });
    for _ in 0..48 {
        app.update();
    }
    for (defender, before) in defenders.into_iter().zip(before_roaming) {
        let after = app
            .world()
            .entity(defender)
            .get::<Transform>()
            .expect("authored Defender remains alive while staging")
            .translation
            .truncate();
        assert_eq!(world_to_cell(after), original_cell);
        assert!(
            after.distance(before) > 1.0,
            "every unengaged Defender should keep moving before the paint edit",
        );
    }

    held.extend(&mut app, original_cell, added_cell);
    app.update();
    app.update();

    let moving_to_added = defenders
        .iter()
        .filter(|defender| {
            app.world()
                .entity(**defender)
                .get::<DirectMovementComponent>()
                .is_some_and(|movement| world_to_cell(movement.xy) == added_cell)
        })
        .count();
    assert_eq!(
        moving_to_added, 1,
        "a second Held Cell should immediately draw one of three Defenders",
    );

    for _ in 0..180 {
        app.update();
    }
    let mut occupancy = [0_usize; 2];
    let arrived_positions = defenders.map(|defender| {
        let position = app
            .world()
            .entity(defender)
            .get::<Transform>()
            .expect("the full authored cohort remains alive after redistribution")
            .translation
            .truncate();
        match world_to_cell(position) {
            cell if cell == original_cell => occupancy[0] += 1,
            cell if cell == added_cell => occupancy[1] += 1,
            cell => panic!("Defender left the authored staging layout for {cell:?}"),
        }
        position
    });
    occupancy.sort_unstable();
    assert_eq!(occupancy, [1, 2]);

    for _ in 0..48 {
        app.update();
    }
    for (defender, arrived) in defenders.into_iter().zip(arrived_positions) {
        let roaming = app
            .world()
            .entity(defender)
            .get::<Transform>()
            .expect("redistributed Defender remains alive while roaming")
            .translation
            .truncate();
        assert!(
            roaming.distance(arrived) > 1.0,
            "every redistributed Defender should continue roaming instead of parking",
        );
    }
}

#[test]
fn a_pursuit_beyond_the_post_returns_to_the_post_the_review_gives_for_each_swarm() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::GarrisonPost;
    for (defending_swarm, hostile_swarm) in [
        (SwarmId::PLAYER, SwarmId(11)),
        (SwarmId(11), SwarmId::PLAYER),
    ] {
        let mut app = common::sim_app_with_held_ground();
        app.world_mut()
            .resource_mut::<Tuning>()
            .combat
            .garrison_review_ticks = 1;
        let owner = app.world_mut().spawn((Swarm {}, defending_swarm)).id();
        app.world_mut().spawn((Swarm {}, hostile_swarm));
        let original_post = IVec2::ZERO;
        let current_post = IVec2::X;
        let unclaimed_ground = IVec2::new(2, 0);
        let diagonal_halo = unclaimed_ground + IVec2::ONE;
        common::hold_cells(
            &mut app,
            owner,
            &[original_post, current_post, unclaimed_ground],
        );
        common::claim_cells(&mut app, defending_swarm, [original_post]);
        app.update();
        let defender =
            common::spawn_defender_at(&mut app, common::cell_world_center(original_post));
        app.world_mut()
            .entity_mut(defender)
            .insert(SwarmMember::new(defending_swarm));
        app.update();
        let post = |app: &App| {
            app.world()
                .get::<GarrisonPost>(defender)
                .map(|post| post.cell)
        };
        assert_eq!(post(&app), Some(original_post));

        let target = common::spawn_worker_at(&mut app, common::cell_world_center(unclaimed_ground));
        app.world_mut()
            .entity_mut(target)
            .insert(SwarmMember::new(hostile_swarm));
        let before_intercept = app
            .world()
            .entity(defender)
            .get::<Transform>()
            .expect("authored Defender has a position")
            .translation
            .truncate();

        app.update();

        assert_eq!(
            app.world()
                .entity(defender)
                .get::<DefenderResponse>()
                .map(|response| response.target),
            Some(target),
            "{defending_swarm:?} should intercept a hostile on held, unclaimed ground",
        );
        for _ in 0..12 {
            app.update();
        }
        let intercepting = app
            .world()
            .entity(defender)
            .get::<Transform>()
            .expect("intercepting Defender remains alive")
            .translation
            .truncate();
        assert!(
            intercepting.distance(common::cell_world_center(unclaimed_ground))
                < before_intercept.distance(common::cell_world_center(unclaimed_ground)),
            "{defending_swarm:?} Defender should physically close on the Threat",
        );

        app.world_mut()
            .entity_mut(target)
            .get_mut::<Transform>()
            .expect("authored hostile has a position")
            .translation = common::cell_world_center(diagonal_halo).extend(0.0);
        {
            let mut grid = app.world_mut().resource_mut::<IntentGrid>();
            grid.erase(original_post, IntentKind::Defend, defending_swarm);
            grid.paint(current_post, IntentKind::Defend, defending_swarm);
        }
        app.update();
        assert_eq!(
            app.world()
                .entity(defender)
                .get::<DefenderResponse>()
                .map(|response| response.target),
            Some(target),
            "{defending_swarm:?} should retain its claim through the diagonal Pursuit Halo",
        );
        assert_eq!(
            post(&app),
            Some(current_post),
            "{defending_swarm:?}: the review during the pursuit moves the post with the claim",
        );

        app.world_mut().despawn(target);
        app.update();
        let returning = app.world().entity(defender);
        assert!(
            returning.get::<DefenderResponse>().is_none(),
            "removed Threat should release the response",
        );
        assert_eq!(
            returning
                .get::<DirectMovementComponent>()
                .map(|movement| world_to_cell(movement.xy)),
            Some(current_post),
            "{defending_swarm:?} should return to its post",
        );
        for _ in 0..180 {
            app.update();
        }
        let returned_cell = world_to_cell(
            app.world()
                .entity(defender)
                .get::<Transform>()
                .expect("returned Defender remains alive")
                .translation
                .truncate(),
        );
        assert_eq!(returned_cell, current_post);
    }
}

#[test]
fn authored_charger_planning_and_maintenance_follow_defenders_in_radius() {
    let mut app = common::sim_app_with_charge_planned();
    app.add_plugins(MaintenancePlugin);
    let charger_cell = IVec2::ZERO;
    let center = common::cell_world_center(charger_cell);
    let swarm = common::spawn_swarm_at(&mut app, center);
    app.world_mut().resource_mut::<IntentGrid>().paint(
        charger_cell,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    let defenders = common::spawn_uncovered_defenders(&mut app, center);
    let builder = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    for _ in 0..120 {
        app.update();
        if app
            .world_mut()
            .query::<&PlannedStructure>()
            .iter(app.world())
            .any(|plan| plan.kind == PlannedKind::Charger)
        {
            break;
        }
    }

    let planned_charger = {
        let world = app.world_mut();
        world
            .query::<(Entity, &PlannedStructure, &OwnerSwarm)>()
            .iter(world)
            .find_map(|(entity, planned, owner)| {
                (planned.kind == PlannedKind::Charger && owner.0 == swarm).then_some(entity)
            })
            .expect("uncovered Defenders should create one owner-scoped Charger plan")
    };

    let plan_position = app
        .world()
        .entity(planned_charger)
        .get::<Transform>()
        .expect("planned Charger has a position")
        .translation;
    app.world_mut().entity_mut(builder).insert((
        Transform::from_translation(plan_position),
        PlannedStructureClaim {
            cell: charger_cell,
            target: planned_charger,
        },
        PlannedStructureProgress {
            cell: charger_cell,
            target: planned_charger,
        },
    ));

    for _ in 0..(Tuning::default().construction.work_ticks as usize + 300) {
        app.update();
        if app.world().get::<Charger>(planned_charger).is_some() {
            break;
        }
    }
    assert!(
        app.world()
            .entity(planned_charger)
            .get::<Charger>()
            .is_some(),
        "the authored Worker should complete the observed-need plan",
    );
    app.world_mut()
        .entity_mut(planned_charger)
        .get_mut::<Structure>()
        .expect("completed Charger has shared condition")
        .ticks_since_maintained = Tuning::default().maintenance.needs_threshold;
    app.world_mut().despawn(builder);
    let charger_position = app
        .world()
        .get::<Transform>(planned_charger)
        .unwrap()
        .translation
        .truncate();
    let service_worker = common::spawn_worker_at(&mut app, charger_position + Vec2::X * 144.0);

    for _ in 0..80 {
        app.update();
        if app
            .world()
            .get::<MaintenanceAssignment>(service_worker)
            .is_some()
            || app
                .world()
                .get::<MaintenanceProgress>(service_worker)
                .is_some()
        {
            break;
        }
    }

    let worker = app.world().entity(service_worker);
    let maintenance_target = worker
        .get::<MaintenanceAssignment>()
        .map(|assignment| assignment.target)
        .or_else(|| {
            worker
                .get::<MaintenanceProgress>()
                .map(|progress| progress.target)
        });
    assert_eq!(
        maintenance_target,
        Some(planned_charger),
        "a Charger with Defenders in its radius should create observable Worker Maintenance",
    );

    for defender in defenders {
        app.world_mut().despawn(defender);
    }
    app.world_mut().despawn(service_worker);
    {
        let mut charger_entity = app.world_mut().entity_mut(planned_charger);
        let mut condition = charger_entity
            .get_mut::<Structure>()
            .expect("unattended Charger remains a structure");
        condition.health = Tuning::default().construction.max_health;
        condition.ticks_since_maintained = Tuning::default().maintenance.buffer_ticks
            + Tuning::default().maintenance.degradation_interval_ticks
            - 1;
    }
    let idle_worker = common::spawn_worker_at(&mut app, center);

    app.update();

    let idle_worker = app.world().entity(idle_worker);
    assert!(
        idle_worker.get::<MaintenanceAssignment>().is_none()
            && idle_worker.get::<MaintenanceProgress>().is_none(),
        "a Charger with no Defender in its radius should not consume Worker upkeep",
    );
    assert_eq!(
        app.world()
            .entity(planned_charger)
            .get::<Structure>()
            .expect("unattended Charger remains standing while degrading")
            .health,
        Tuning::default().construction.max_health - 1,
        "unattended Charger should decay through shared condition rules",
    );
}

fn live_defenders(world: &mut World, swarm: SwarmId) -> usize {
    world
        .query_filtered::<(&SwarmMember, &NanobotType, &Health), With<Nanobot>>()
        .iter(world)
        .filter(|(member, kind, health)| {
            member.0 == swarm && **kind == NanobotType::Defender && health.current > 0
        })
        .count()
}

fn aggregate_defender_health(world: &mut World, swarm: SwarmId) -> u32 {
    world
        .query_filtered::<(&SwarmMember, &NanobotType, &Health), With<Nanobot>>()
        .iter(world)
        .filter(|(member, kind, _)| member.0 == swarm && **kind == NanobotType::Defender)
        .map(|(_, _, health)| health.current)
        .sum()
}

fn positions(world: &mut World) -> HashMap<Entity, Vec2> {
    world
        .query_filtered::<(Entity, &Transform), With<Nanobot>>()
        .iter(world)
        .map(|(entity, transform)| (entity, transform.translation.truncate()))
        .collect()
}

fn assert_charge_bounds(world: &mut World) {
    for (charge, kind) in world
        .query_filtered::<(&Charge, &NanobotType), With<Nanobot>>()
        .iter(world)
    {
        if *kind != NanobotType::Defender {
            continue;
        }
        assert!(charge.current.is_finite());
        assert!(charge.current >= 0.0);
        assert!(charge.current <= charge.max);
    }
}

fn participants_in_front(world: &mut World, cell: IVec2, swarm: SwarmId) -> usize {
    world
        .query_filtered::<(&Transform, &SwarmMember, &NanobotType, &Health), With<Nanobot>>()
        .iter(world)
        .filter(|(transform, member, kind, health)| {
            member.0 == swarm
                && **kind == NanobotType::Defender
                && health.current > 0
                && world_to_cell(transform.translation.truncate()) == cell
        })
        .count()
}

fn assert_default_tick_state(
    world: &mut World,
    previous_positions: &HashMap<Entity, Vec2>,
) -> HashMap<Entity, Vec2> {
    let current_positions = positions(world);
    for (entity, position) in &current_positions {
        assert!(position.is_finite());
        if let Some(previous) = previous_positions.get(entity) {
            let displacement = position.distance(*previous);
            assert!(
                displacement <= 5.25 + MOVEMENT_DISTANCE_TOLERANCE,
                "authored default nanobot {entity:?} exceeded fixed-tick speed limit: {displacement}"
            );
        }
    }
    assert_charge_bounds(world);

    current_positions
}

fn spawn_runtime_front() -> (App, IVec2) {
    let mut app = common::sim_app_with_charge();
    app.world_mut().resource_mut::<Tuning>().logistics.bot_speed = 5.25;
    app.add_plugins(PopulationDemandPlugin);
    app.add_plugins(CombatPlugin);
    app.add_plugins(SwarmEliminationPlugin);
    app.add_plugins(PowerPlugin);
    app.add_systems(FixedLast, nanobot_death_cleanup_system);

    let player_swarm = common::spawn_swarm_at(&mut app, common::cell_world_center(PLAYER_CELL));
    let opponent_swarm = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        common::cell_world_center(OPPONENT_CELL),
        &[(NanobotType::Defender, 3)],
    );
    let opponent_id = *app
        .world()
        .entity(opponent_swarm)
        .get::<SwarmId>()
        .expect("opponent swarm id");
    assert_eq!(opponent_id, OPPONENT_SWARM);

    for position in [
        Vec2::new(220., 184.),
        Vec2::new(148., 184.),
        Vec2::new(76., 184.),
        Vec2::new(220., 256.),
        Vec2::new(148., 256.),
        Vec2::new(76., 256.),
    ] {
        common::spawn_defender_at(&mut app, position);
    }
    let opponent_defenders = app
        .world_mut()
        .query::<(Entity, &SwarmMember, &NanobotType)>()
        .iter(app.world())
        .filter_map(|(entity, member, kind)| {
            (member.0 == opponent_id && *kind == NanobotType::Defender).then_some(entity)
        })
        .collect::<Vec<_>>();
    // The opponent's army stands in the player's front cell.
    for (index, entity) in opponent_defenders.into_iter().enumerate() {
        app.world_mut()
            .get_mut::<Transform>(entity)
            .unwrap()
            .translation
            .x = 1380.;
        app.world_mut()
            .get_mut::<Transform>(entity)
            .unwrap()
            .translation
            .y = 184. + index as f32 * 72.;
    }
    let _player_worker = common::spawn_worker_at(&mut app, Vec2::new(220., 328.));
    let opponent_worker = common::spawn_worker_at(&mut app, Vec2::new(1864., 256.));
    app.world_mut()
        .entity_mut(opponent_worker)
        .insert(SwarmMember::new(opponent_id));
    let _player_hauler = common::spawn_hauler_at(&mut app, Vec2::new(148., 328.));
    let opponent_hauler = common::spawn_hauler_at(&mut app, Vec2::new(1936., 256.));
    app.world_mut()
        .entity_mut(opponent_hauler)
        .insert(SwarmMember::new(opponent_id));
    let front = OPPONENT_DEFEND_CELL;
    let held = [PLAYER_CELL, PLAYER_DEFEND_CELL, front];
    common::hold_cells(&mut app, player_swarm, &held);
    common::claim_cells(&mut app, SwarmId::PLAYER, held);
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(front, IntentKind::Defend, opponent_id);

    common::spawn_supplied_charger(&mut app, player_swarm, SwarmId::PLAYER, PLAYER_DEFEND_CELL);
    common::spawn_supplied_charger(&mut app, opponent_swarm, opponent_id, front);
    {
        let ledger = &mut *app.world_mut().resource_mut::<ResourceLedger>();
        ledger.add_for(SwarmId::PLAYER, ResourceKind::Minerals, 60);
        ledger.add_for(opponent_id, ResourceKind::Minerals, 60);
    }
    let _player_facility = common::spawn_facility_at(
        &mut app,
        player_swarm,
        common::cell_world_center(PLAYER_CELL) + Vec2::new(160.0, 0.0),
    );
    let _opponent_facility = common::spawn_facility_at(
        &mut app,
        opponent_swarm,
        common::cell_world_center(OPPONENT_CELL) - Vec2::new(160.0, 0.0),
    );

    let mut player_defenders = {
        let world = app.world_mut();
        world
            .query_filtered::<(Entity, &SwarmMember, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter_map(|(entity, member, kind)| {
                (member.0 == SwarmId::PLAYER && *kind == NanobotType::Defender).then_some(entity)
            })
            .collect::<Vec<_>>()
    };
    player_defenders.sort_by_key(|entity| entity.to_bits());
    for entity in player_defenders.into_iter().take(3) {
        app.world_mut()
            .entity_mut(entity)
            .get_mut::<Charge>()
            .unwrap()
            .current = 0.5;
    }
    let mut opponent_defenders = {
        let world = app.world_mut();
        world
            .query_filtered::<(Entity, &SwarmMember, &NanobotType), With<Nanobot>>()
            .iter(world)
            .filter_map(|(entity, member, kind)| {
                (member.0 == opponent_id && *kind == NanobotType::Defender).then_some(entity)
            })
            .collect::<Vec<_>>()
    };
    opponent_defenders.sort_by_key(|entity| entity.to_bits());
    for entity in opponent_defenders.into_iter().take(1) {
        app.world_mut()
            .entity_mut(entity)
            .get_mut::<Charge>()
            .unwrap()
            .current = 0.5;
    }

    (app, front)
}

#[test]
fn an_army_intruding_on_held_ground_meets_readable_combat_with_radius_charging() {
    let (mut app, front) = spawn_runtime_front();
    let initial_player_health = aggregate_defender_health(app.world_mut(), SwarmId::PLAYER);
    let initial_opponent_health = aggregate_defender_health(app.world_mut(), OPPONENT_SWARM);
    let mut previous_positions = positions(app.world_mut());
    let mut contact_tick = None;
    let mut checked_survival_window = false;
    let mut saw_both_participants = false;

    for tick in 0..(MAX_CONTACT_TICKS + MAX_TICKS_AFTER_CONTACT) {
        app.update();

        let current_positions = positions(app.world_mut());
        for (entity, position) in &current_positions {
            assert!(position.is_finite());
            if let Some(previous) = previous_positions.get(entity) {
                let displacement = position.distance(*previous);
                assert!(
                    displacement <= 5.25 + MOVEMENT_DISTANCE_TOLERANCE,
                    "nanobot {entity:?} exceeded fixed-tick speed limit: {displacement}"
                );
            }
        }
        previous_positions = current_positions;
        assert_charge_bounds(app.world_mut());

        let player_participants = participants_in_front(app.world_mut(), front, SwarmId::PLAYER);
        let opponent_participants = participants_in_front(app.world_mut(), front, OPPONENT_SWARM);
        if player_participants > 0 && opponent_participants > 0 {
            saw_both_participants = true;
        }

        if contact_tick.is_none()
            && (aggregate_defender_health(app.world_mut(), SwarmId::PLAYER) < initial_player_health
                || aggregate_defender_health(app.world_mut(), OPPONENT_SWARM)
                    < initial_opponent_health)
        {
            contact_tick = Some(tick);
        }

        if let Some(contact) = contact_tick {
            if tick == contact + 180 {
                assert!(live_defenders(app.world_mut(), SwarmId::PLAYER) > 0);
                assert!(live_defenders(app.world_mut(), OPPONENT_SWARM) > 0);
                checked_survival_window = true;
            }

            if tick == contact + MAX_TICKS_AFTER_CONTACT {
                break;
            }
        }
    }

    assert!(contact_tick.is_some(), "authored fronts never made contact");
    assert!(
        contact_tick.unwrap() <= MAX_CONTACT_TICKS,
        "front contact arrived too late"
    );
    assert!(checked_survival_window, "survival window was not reached");
    assert!(
        saw_both_participants,
        "front never established physical participants from both swarms"
    );
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress,
        "combat feel flow must keep both swarms in the match"
    );
    let elimination = app.world().resource::<SwarmEliminationState>();
    assert!(!elimination.is_eliminated(SwarmId::PLAYER));
    assert!(!elimination.is_eliminated(SwarmId(1)));
    assert!(live_defenders(app.world_mut(), SwarmId::PLAYER) > 0);
}

#[test]
fn each_swarm_starts_with_a_full_root_powering_its_home_facility() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        EDGE_NEIGHBOURS, HeldGround, PowerNetworks, PowerStation, Root, Structure, StructureKind,
        footprint_cells,
    };
    let mut app = default_headless_app();
    app.update();
    let world = app.world_mut();
    let stations = world
        .query::<(Entity, &PowerStation, &OwnerSwarm, &Transform)>()
        .iter(world)
        .map(|(entity, station, owner, transform)| (entity, *station, owner.0, *transform))
        .collect::<Vec<_>>();
    assert_eq!(stations.len(), 2, "one starting station per swarm");
    let tuning = world.resource::<Tuning>().clone();
    for (station, state, owner, transform) in stations {
        assert_eq!(state.amount, tuning.power.power_station_capacity);
        let swarm = *world.get::<SwarmId>(owner).unwrap();
        assert!(
            world.get::<Root>(station).is_some(),
            "it is the swarm's Root"
        );
        let condition = world.get::<Structure>(station).unwrap();
        assert_eq!(condition.kind, StructureKind::Root);
        assert_eq!(condition.health, tuning.power.root_health);
        assert!(
            world
                .resource::<HeldGround>()
                .is_live_ground(world_to_cell(transform.translation.truncate()), swarm),
            "the swarm holds its Root's cell"
        );
        assert!(
            world
                .resource::<IntentGrid>()
                .cell(world_to_cell(transform.translation.truncate()))
                .unwrap()
                .has_owned(IntentKind::Build, swarm),
            "the station stands on its owner's authored Build paint"
        );
        let facility = world
            .query::<(
                Entity,
                &OwnerSwarm,
                &Transform,
                &top_down_2d_rts_prototype_nano_swarm::nanobot::ProductionFacility,
            )>()
            .iter(world)
            .find(|(_, facility_owner, ..)| facility_owner.0 == owner)
            .map(|(entity, _, transform, _)| (entity, *transform))
            .expect("each swarm has a home facility");
        let facility_cells = footprint_cells(&facility.1).collect::<Vec<_>>();
        assert!(
            footprint_cells(&transform).any(|cell| EDGE_NEIGHBOURS
                .iter()
                .any(|step| facility_cells.contains(&(cell + *step)))),
            "the station shares an edge with the home facility"
        );
        let networks = world.resource::<PowerNetworks>();
        assert!(networks.is_powered(facility.0));
        assert!(
            networks
                .network_of(facility.0)
                .unwrap()
                .stations
                .contains(&station)
        );
    }
}

#[test]
fn each_swarm_starts_holding_three_cells_and_grows_into_its_flank_with_no_input() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Filament, HeldGround, Objectives},
        scenario::{
            OPPONENT_BUILD_FLANK_CELL, OPPONENT_CELL, OPPONENT_DEPOSIT_CELL, OPPONENT_LINK_CELL,
            PLAYER_BUILD_FLANK_CELL, PLAYER_CELL, PLAYER_DEPOSIT_CELL, PLAYER_LINK_CELL,
        },
    };
    let mut app = default_headless_app();
    let (_, tuning) = TuningStore::load(TuningStore::default_path()).unwrap();
    app.insert_resource(tuning);
    app.update();

    let opponent = SwarmId(1);
    // The opponent's structures sit 16 units off the mirror of the
    // player's, so its Filaments take a slightly longer path.
    let starts = [
        (
            SwarmId::PLAYER,
            [PLAYER_CELL, PLAYER_LINK_CELL, PLAYER_DEPOSIT_CELL],
            PLAYER_BUILD_FLANK_CELL,
            16,
        ),
        (
            opponent,
            [OPPONENT_CELL, OPPONENT_LINK_CELL, OPPONENT_DEPOSIT_CELL],
            OPPONENT_BUILD_FLANK_CELL,
            18,
        ),
    ];
    for (swarm, [home, link, deposit], flank, filament_count) in starts {
        let held = app.world().resource::<HeldGround>().held_cells(swarm);
        let mut expected = vec![(home, false), (link, false), (deposit, false)];
        expected.sort_unstable_by_key(|(cell, _)| (cell.y, cell.x));
        assert_eq!(held, expected, "{swarm:?} starts holding three live cells");

        let world = app.world_mut();
        let filaments = world
            .query_filtered::<(&OwnerSwarm, &Transform), With<Filament>>()
            .iter(world)
            .filter(|(owner, _)| world.get::<SwarmId>(owner.0) == Some(&swarm))
            .map(|(_, transform)| world_to_cell(transform.translation.truncate()))
            .collect::<Vec<_>>();
        assert_eq!(
            filaments.len(),
            filament_count,
            "{swarm:?}'s starting Filaments"
        );
        assert!(
            filaments
                .iter()
                .all(|cell| [home, link, deposit].contains(cell))
        );
        assert!(filaments.contains(&link) && filaments.contains(&deposit));

        let grid = app.world().resource::<IntentGrid>();
        let has = |cell, kind| {
            grid.cell(cell)
                .is_some_and(|paint| paint.has_owned(kind, swarm))
        };
        for cell in [home, link, deposit, flank] {
            assert!(has(cell, IntentKind::Defend), "{swarm:?} claims {cell}");
        }
        assert!(has(home, IntentKind::Build) && has(flank, IntentKind::Build));
        assert!(has(deposit, IntentKind::Gather));
    }

    let held_flank = |app: &App| {
        app.world()
            .resource::<HeldGround>()
            .is_live_ground(PLAYER_BUILD_FLANK_CELL, SwarmId::PLAYER)
    };
    for _ in 0..12 {
        app.update();
    }
    assert_eq!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .map(|objective| objective.cell),
        Some(PLAYER_BUILD_FLANK_CELL),
        "the home flank cell starts pending"
    );
    for _ in 0..90 * 60 {
        app.update();
        if held_flank(&app) {
            break;
        }
    }
    assert!(
        held_flank(&app),
        "the home flank cell is held with no input"
    );
}

#[test]
fn authored_starting_facilities_align_without_changing_deposit_geometry() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::ProductionFacility, resources::ResourceDeposit,
    };
    let mut app = default_headless_app();
    app.update();
    let world = app.world_mut();
    let facilities = world
        .query_filtered::<&Transform, With<ProductionFacility>>()
        .iter(world)
        .collect::<Vec<_>>();
    assert_eq!(facilities.len(), 2);
    for transform in facilities {
        let size = transform.scale.truncate() * 64.0;
        assert!((size - Vec2::splat(216.0)).length() < 0.001);
        let min = transform.translation.truncate() - size / 2.0;
        for edge in [min.x, min.y, min.x + 216.0, min.y + 216.0] {
            assert!((edge / 72.0 - (edge / 72.0).round()).abs() < 0.001);
        }
    }
    let deposits = world
        .query::<(&ResourceDeposit, &Transform)>()
        .iter(world)
        .collect::<Vec<_>>();
    assert_eq!(deposits.len(), 6);
    for (deposit, transform) in deposits {
        assert!((deposit.radius - 64.0).abs() < 0.001);
        assert!((transform.scale.truncate() - Vec2::splat(2.0)).length() < 0.001);
        let offset = transform.translation.truncate() - Vec2::splat(256.0);
        assert!((offset / 512.0 - (offset / 512.0).round()).length() < 0.001);
    }
}

#[test]
fn completed_facility_uses_the_same_art_as_the_starting_facility() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{ProductionFacility, StructureClearing},
        structure_sprites::StructureSprites,
    };

    let mut app = default_headless_app();
    let sprites = StructureSprites::load(app.world().resource::<AssetServer>());
    app.insert_resource(sprites);
    app.update();
    let world = app.world_mut();
    let starting = world
        .query_filtered::<(&OwnerSwarm, &Sprite), With<ProductionFacility>>()
        .iter(world)
        .find(|(owner, _)| world.get::<SwarmId>(owner.0) == Some(&SwarmId::PLAYER))
        .unwrap()
        .1
        .clone();

    let plan = common::spawn_planned_production_facility_at_cell(&mut app, IVec2::Y);
    let world = app.world_mut();
    let state = *world.get::<PlannedStructure>(plan).unwrap();
    let center = world.get::<Transform>(plan).unwrap().translation.truncate();
    world.entity_mut(plan).insert((
        state.with_work_remaining(0),
        StructureClearing::awaiting_validation(center + Vec2::X * 72.0),
    ));
    for _ in 0..16 {
        app.update();
        if app.world().get::<ProductionFacility>(plan).is_some() {
            break;
        }
    }

    assert!(
        app.world().get::<ProductionFacility>(plan).is_some(),
        "the finished plan must open as a Production Facility"
    );
    let built = app.world().get::<Sprite>(plan).unwrap();
    assert_eq!(built.image, starting.image);
    assert_eq!(
        built.color, starting.color,
        "both facilities must show the same artwork"
    );
}

#[test]
fn recovery_plan_has_the_starting_facility_footprint() {
    use top_down_2d_rts_prototype_nano_swarm::{nanobot::ProductionFacility, navigation::Obstacle};

    let mut app = default_headless_app();
    let (_, tuning) = TuningStore::load(TuningStore::default_path())
        .expect("the authored economy uses the shipped balance");
    let recovery_ticks = tuning.production.pressure_ticks + 300;
    app.insert_resource(tuning);
    app.update();
    let world = app.world_mut();
    let (facility, owner, starting) = world
        .query_filtered::<(Entity, &OwnerSwarm, &Transform), With<ProductionFacility>>()
        .iter(world)
        .find(|(_, owner, _)| world.get::<SwarmId>(owner.0) == Some(&SwarmId::PLAYER))
        .map(|(entity, owner, transform)| (entity, owner.0, Obstacle::structure(transform)))
        .expect("the player starts with a Production Facility");
    world
        .get_mut::<Structure>(facility)
        .unwrap()
        .paint_suspended = true;
    {
        let mut grid = world.resource_mut::<IntentGrid>();
        for x in 2..=5 {
            assert!(grid.paint(IVec2::new(x, 1), IntentKind::Defend, SwarmId::PLAYER));
        }
    }

    let mut plans = world.query::<(&PlannedStructure, &OwnerSwarm, &Transform)>();
    let planned = (0..recovery_ticks).find_map(|_| {
        app.update();
        plans
            .iter(app.world())
            .find(|(plan, plan_owner, _)| {
                plan.kind == PlannedKind::ProductionFacility && plan_owner.0 == owner
            })
            .map(|(_, _, transform)| Obstacle::structure(transform))
    });

    let Obstacle::Rectangle { half: starting, .. } = starting else {
        unreachable!("structures are rectangles")
    };
    let Some(Obstacle::Rectangle { half: planned, .. }) = planned else {
        panic!("unmet demand must plan a replacement Production Facility");
    };
    assert!(
        (planned - starting).length() < 0.001,
        "a planned facility spans {:?}, the starting one {:?}",
        planned * 2.0,
        starting * 2.0,
    );
}

#[test]
fn default_economy_loaded_bots_do_not_wait_for_clear_routes() {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{Cargo, ExtractProgress, HaulerLoading, WaitingForWork, WorkBlocked},
        navigation::Navigation,
    };
    let mut app = default_headless_app();
    app.world_mut().resource_mut::<Tuning>().logistics.bot_speed = 5.0;
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(Time::<Fixed>::from_duration(cadence));
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(cadence));
    let mut motion = HashMap::<Entity, (Vec2, u32)>::new();
    let mut observed = 0;
    let mut worst = (0, Entity::PLACEHOLDER, Vec2::ZERO);
    for _ in 0..3600 {
        app.update();
        let world = app.world_mut();
        let bodies: Vec<_> = world
            .query_filtered::<(Entity, &Transform), With<Nanobot>>()
            .iter(world)
            .map(|(e, t)| (e, t.translation.truncate()))
            .collect();
        let snapshots: Vec<_> = world
            .query_filtered::<(
                Entity,
                &Transform,
                &Cargo,
                &DirectMovementComponent,
                Has<HaulerLoading>,
                Has<ExtractProgress>,
                Has<WaitingForWork>,
                Has<WorkBlocked>,
            ), With<Nanobot>>()
            .iter(world)
            .map(|(e, t, c, m, l, x, w, b)| {
                (
                    e,
                    t.translation.truncate(),
                    c.amount,
                    m.interaction
                        .map_or(m.xy, |region| region.approach(t.translation.truncate())),
                    l || x || w || b,
                )
            })
            .collect();
        motion.retain(|e, _| snapshots.iter().any(|(other, ..)| e == other));
        for (entity, position, cargo, goal, working_or_blocked) in snapshots {
            let eligible = cargo > 0
                && !working_or_blocked
                && position.distance(goal) > 5.0
                && world.resource::<Navigation>().segment_clear(position, goal)
                && bodies
                    .iter()
                    .all(|(other, p)| *other == entity || p.distance(position) >= 80.0);
            let entry = motion.entry(entity).or_insert((position, 0));
            if eligible {
                observed += 1;
                entry.1 = if position.distance(entry.0) < 0.1 {
                    entry.1 + 1
                } else {
                    0
                };
                if entry.1 > worst.0 {
                    worst = (entry.1, entity, position);
                }
            } else {
                entry.1 = 0;
            }
            entry.0 = position;
        }
    }
    eprintln!(
        "default movement: samples={observed}, longest clear stop={}ticks",
        worst.0
    );
    assert!(
        observed > 100,
        "default economy must exercise unobstructed loaded travel"
    );
    assert!(
        worst.0 <= 15,
        "unobstructed loaded movement waited {} ticks (>250ms), bot {:?} at {:?}",
        worst.0,
        worst.1,
        worst.2
    );
}

#[test]
fn ai_battle_starts_with_equal_symmetric_economies() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::ProductionFacility;
    use top_down_2d_rts_prototype_nano_swarm::resources::ResourceDeposit;
    use top_down_2d_rts_prototype_nano_swarm::scenario_selection::{Scenario, ScenarioSelection};
    let mut app = default_headless_app();
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::AiBattle;
    app.insert_resource(selection);
    app.update();
    for side in [SwarmId::PLAYER, SwarmId(1)] {
        let counts = NanobotType::ALL.map(|kind| {
            app.world_mut()
                .query::<(&NanobotType, &SwarmMember)>()
                .iter(app.world())
                .filter(|(t, m)| **t == kind && m.0 == side)
                .count()
        });
        assert_eq!(counts, [4, 2, 3]);
        let owner = app
            .world_mut()
            .query::<(Entity, &SwarmId)>()
            .iter(app.world())
            .find(|(_, id)| **id == side)
            .unwrap()
            .0;
        assert_eq!(
            app.world_mut()
                .query::<(&ProductionFacility, &OwnerSwarm)>()
                .iter(app.world())
                .filter(|(_, o)| o.0 == owner)
                .count(),
            1
        );
        assert_eq!(
            app.world_mut()
                .query::<(&ResourceDeposit, &OwnerSwarm)>()
                .iter(app.world())
                .find(|(_, o)| o.0 == owner)
                .unwrap()
                .0
                .amount,
            72_000
        );
    }
    let grid = app.world().resource::<IntentGrid>();
    for side in [SwarmId::PLAYER, SwarmId(1)] {
        assert!(
            grid.iter_active_cells()
                .any(|(_, cell)| cell.has_owned(IntentKind::Defend, side)),
            "each side starts with an independently owned Defend intent"
        );
    }
}
