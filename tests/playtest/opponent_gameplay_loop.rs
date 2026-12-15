#[path = "../common/mod.rs"]
mod common;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        CombatPlugin, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, ProductionFacility,
        SwarmEliminationPlugin, SwarmId, SwarmMember, nanobot_death_cleanup_system,
    },
    reachability::SwarmReachabilityMap,
    tuning::Tuning,
    ui::{
        FontsResource, FpsText, NanoswarmUiSetupPlugin,
        match_banner::{
            MatchBannerDismiss, MatchBannerRoot, MatchBannerText, setup_match_banner,
            update_match_banner_system,
        },
    },
};

fn install_empty_reachability(app: &mut App) {
    let reachability = {
        let grid = app.world().resource::<IntentGrid>();
        SwarmReachabilityMap::new(grid, [], [(SwarmId::PLAYER, Vec2::ZERO)])
            .expect("the empty strategic playtest map has a reachable player home")
    };
    app.insert_resource(reachability);
}

#[test]
fn uncovered_defenders_far_from_power_get_a_charger_and_lines_that_join_it_to_the_root() {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE,
        nanobot::{
            Charge, Charger, Filament, MaintenancePlugin, PlannedKind, PlannedStructure,
            PowerNetworks, PowerPlugin, PowerStation, configure_structure_paint, nav_cell_center,
        },
    };

    let mut app = common::sim_app_with_charge_planned();
    app.insert_resource(IntentGrid::new(16, 16))
        .add_plugins((MaintenancePlugin, PowerPlugin));
    configure_structure_paint(&mut app);
    let home = common::cell_world_center(IVec2::new(0, -3));
    let swarm = common::spawn_swarm_at(&mut app, home);
    install_empty_reachability(&mut app);
    for cell in [IVec2::ZERO, IVec2::X] {
        for kind in [IntentKind::Build, IntentKind::Defend] {
            app.world_mut()
                .resource_mut::<IntentGrid>()
                .paint(cell, kind, SwarmId::PLAYER);
        }
    }
    let station = common::spawn_root(&mut app, swarm, nav_cell_center(IVec2::ONE));
    let front = Vec2::new(ZONE_BLOCK_SIZE * 1.5, ZONE_BLOCK_SIZE / 2.0);
    for offset in [Vec2::new(-200.0, -150.0), Vec2::new(-200.0, 150.0)] {
        common::spawn_worker_at(&mut app, front + offset);
    }
    let charge = {
        let mut tuning = app.world_mut().resource_mut::<Tuning>();
        tuning.construction.work_ticks = 300;
        tuning.logistics.material_work_ticks = 24;
        tuning.charge.drain_per_tick = 0.1;
        tuning.charge.pulse_interval_ticks = 120;
        tuning.charge.max_charge = 360.0;
        Charge {
            current: 200.0,
            ..Charge::with_tuning(&tuning)
        }
    };
    let defenders = common::spawn_uncovered_defenders(&mut app, front);
    for &defender in &defenders {
        *app.world_mut().get_mut::<Charge>(defender).unwrap() = charge;
        // Kept at the front, away from their posts, so they stay uncovered.
        app.world_mut()
            .entity_mut(defender)
            .insert(top_down_2d_rts_prototype_nano_swarm::nanobot::Commitment::Working);
    }
    let planned = |app: &mut App, kind: PlannedKind| {
        let world = app.world_mut();
        world
            .query::<(Entity, &PlannedStructure)>()
            .iter(world)
            .filter(|(_, plan)| plan.kind == kind)
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>()
    };

    let charger = (0..120)
        .find_map(|_| {
            app.update();
            planned(&mut app, PlannedKind::Charger).first().copied()
        })
        .expect("Defenders outside every Charger radius must plan a Charger");
    let lines = (0..60)
        .map(|_| {
            app.update();
            planned(&mut app, PlannedKind::Filament)
        })
        .find(|lines| !lines.is_empty())
        .expect("a Charger no station powers must plan a line path");
    assert!(
        planned(&mut app, PlannedKind::PowerStation).is_empty(),
        "a path to the stocked station exists, so no station is planned"
    );

    let charges = |app: &App| {
        defenders
            .iter()
            .map(|&defender| app.world().get::<Charge>(defender).unwrap().current)
            .collect::<Vec<_>>()
    };
    let mut previous = charges(&app);
    for tick in 0..4000 {
        app.update();
        let current = charges(&app);
        if current.iter().zip(&previous).any(|(now, then)| now > then) {
            let world = app.world();
            assert!(world.get::<Charger>(charger).is_some());
            for &line in &lines {
                assert!(
                    world.get::<Filament>(line).is_some(),
                    "every planned line was built before the first pulse"
                );
            }
            assert!(world.resource::<PowerNetworks>().is_powered(charger));
            assert!(
                world.get::<PowerStation>(station).unwrap().amount
                    < world.resource::<Tuning>().power.power_station_capacity,
                "the Root pays for the Charge"
            );
            assert_eq!(
                planned(&mut app, PlannedKind::Filament).len(),
                0,
                "no lines were planned twice"
            );
            return;
        }
        assert_eq!(
            planned(&mut app, PlannedKind::Charger).len(),
            usize::from(app.world().get::<Charger>(charger).is_none()),
            "duplicate Charger plan at tick {tick}"
        );
        previous = current;
    }
    panic!(
        "no charging pulse; Charger built: {}",
        app.world().get::<Charger>(charger).is_some()
    );
}

fn enemy_nanobots_remain(app: &mut App, enemy: SwarmId) -> bool {
    app.world_mut()
        .query::<&SwarmMember>()
        .iter(app.world())
        .any(|member| member.0 == enemy)
}

#[test]
fn destroying_the_last_inactive_facility_wins_while_a_distant_worker_survives() {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{ChargePlugin, Structure, StructureKind},
        resources::{ResourceKind, ResourceLedger},
    };

    let mut app = common::sim_app();
    let cadence = Duration::from_secs_f64(1.0 / 60.0);
    app.insert_resource(IntentGrid::new(64, 64))
        .insert_resource(Time::<Fixed>::from_duration(cadence))
        .insert_resource(TimeUpdateStrategy::ManualDuration(cadence))
        .add_plugins((CombatPlugin, ChargePlugin, SwarmEliminationPlugin))
        .add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::PowerPlugin)
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.update();

    let home = common::cell_world_center(IVec2::ZERO);
    let own = common::spawn_swarm_with_nanobots(&mut app, home, &[(NanobotType::Defender, 8)]);
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        2_000,
    );
    common::spawn_supplied_charger(&mut app, own, SwarmId::PLAYER, IVec2::NEG_X);
    install_empty_reachability(&mut app);

    let worker_start = common::cell_world_center(IVec2::new(0, 12));
    let enemy = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        worker_start,
        &[(NanobotType::Worker, 1)],
    );
    let enemy_id = *app.world().get::<SwarmId>(enemy).unwrap();
    let target_cell = IVec2::new(6, 0);
    let target = common::cell_world_center(target_cell);
    // The enemy facility stands in a cell the player holds.
    common::hold_cells(&mut app, own, &[target_cell]);
    let facility = app
        .world_mut()
        .spawn((
            ProductionFacility::new(),
            Structure {
                paint_suspended: true,
                ..Structure::new(StructureKind::Basic)
            },
            OwnerSwarm(enemy),
            Transform::from_translation(target.extend(0.0)),
        ))
        .id();

    app.update();
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    for _ in 0..2_400 {
        app.update();
        if *app.world().resource::<MatchOutcome>() != MatchOutcome::InProgress {
            break;
        }
    }
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::Winner(SwarmId::PLAYER),
        "Defenders must finish through shared movement and combat within forty simulated seconds; facility health: {:?}",
        app.world()
            .get::<Structure>(facility)
            .map(|structure| structure.health)
    );
    assert!(app.world().get_entity(facility).is_err());
    assert!(
        enemy_nanobots_remain(&mut app, enemy_id),
        "destroying the last completed facility must resolve the match while the Worker survives"
    );
}

#[test]
fn mutual_final_combat_deaths_show_a_dismissible_draw_in_the_same_tick() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Health;
    let mut app = common::sim_app();
    app.add_plugins((CombatPlugin, SwarmEliminationPlugin))
        .add_systems(FixedLast, nanobot_death_cleanup_system)
        .insert_resource(FontsResource { font: default() })
        .add_systems(Startup, setup_match_banner)
        .add_systems(Update, update_match_banner_system);
    // Keep both first shots on the same tick so the test exercises mutual elimination.
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .attack_interval_ticks = 1;
    let center = common::cell_world_center(IVec2::ZERO);
    common::spawn_swarm_with_nanobots(
        &mut app,
        center - Vec2::X * 36.0,
        &[(NanobotType::Defender, 1)],
    );
    let opponent = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        center + Vec2::X * 36.0,
        &[(NanobotType::Defender, 1)],
    );
    let opponent_id = *app.world().get::<SwarmId>(opponent).unwrap();
    for mut health in app
        .world_mut()
        .query::<&mut Health>()
        .iter_mut(app.world_mut())
    {
        health.current = 1;
    }
    for owner in [SwarmId::PLAYER, opponent_id] {
        app.world_mut()
            .resource_mut::<IntentGrid>()
            .paint(IVec2::ZERO, IntentKind::Defend, owner);
    }
    app.update();
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<Nanobot>>()
            .iter(app.world())
            .count(),
        0,
        "both final Defenders must die through the real combat and cleanup systems"
    );
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Text, With<MatchBannerText>>()
            .single(app.world())
            .unwrap()
            .0,
        "DRAW\nBoth Swarms Eliminated"
    );
    assert!(
        app.world_mut()
            .query::<&Text>()
            .iter(app.world())
            .any(|text| text.0 == "Esc for menu")
    );
    let dismiss_button = app
        .world_mut()
        .query_filtered::<Entity, (With<Button>, With<MatchBannerDismiss>)>()
        .single(app.world())
        .expect("match outcome can be dismissed");
    common::press_button(&mut app, dismiss_button);
    assert_eq!(*app.world().resource::<MatchOutcome>(), MatchOutcome::Draw);
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Visibility, With<MatchBannerRoot>>()
            .single(app.world())
            .unwrap(),
        &Visibility::Hidden
    );
}

fn app_with_hud() -> App {
    use bevy::diagnostic::FrameCountPlugin;
    use top_down_2d_rts_prototype_nano_swarm::intent::BrushSelection;

    let mut app = common::minimal_app();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        FrameCountPlugin,
    ))
    .init_asset::<Font>()
    .init_asset_loader::<bevy::text::FontLoader>()
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<BrushSelection>()
    .add_plugins(NanoswarmUiSetupPlugin);
    app
}

fn hud_shows(app: &mut App, message: &str) -> bool {
    app.world_mut()
        .query::<(&Text, &Node)>()
        .iter(app.world())
        .any(|(text, node)| node.display != Display::None && text.0.contains(message))
}

#[test]
fn the_hud_counts_station_minerals_until_a_payment_or_the_station_collapses() {
    use bevy::ecs::system::RunSystemOnce;
    use top_down_2d_rts_prototype_nano_swarm::{
        ai_battle::AiBattleLayout,
        nanobot::{
            MaintenancePlugin, OpponentSwarmIdAlloc, PowerPlugin, PowerStation, Structure,
            production_facility_work_system,
        },
        scenario::spawn_selected_scenario,
        scenario_selection::Scenario,
    };
    let mut app = app_with_hud();
    app.init_resource::<OpponentSwarmIdAlloc>()
        .add_plugins((MaintenancePlugin, PowerPlugin))
        .add_systems(FixedUpdate, production_facility_work_system);
    app.world_mut().resource_mut::<Tuning>().power.power_per_bot = 3.0;
    app.world_mut()
        .run_system_once(
            |mut commands: Commands,
             mut grid: ResMut<IntentGrid>,
             ids: ResMut<OpponentSwarmIdAlloc>,
             tuning: Res<Tuning>| {
                spawn_selected_scenario(
                    Scenario::Sandbox,
                    &mut commands,
                    None,
                    &mut grid,
                    ids,
                    AiBattleLayout::Standard,
                    &tuning,
                )
                .unwrap();
            },
        )
        .unwrap();
    app.update();
    assert!(hud_shows(&mut app, "Minerals: 40\n"));
    assert!(hud_shows(&mut app, "Station minerals: 40"));

    let world = app.world_mut();
    let ticks = world.resource::<Tuning>().production.ticks_per_bot;
    let mut query = world.query::<&mut ProductionFacility>();
    let mut facility = query.single_mut(world).unwrap();
    facility.current_target = Some(NanobotType::Worker);
    facility.progress = ticks - 1;
    app.update();
    assert!(hud_shows(&mut app, "Minerals: 37\n"));
    assert!(hud_shows(&mut app, "Station minerals: 37"));
    app.update();
    assert!(hud_shows(&mut app, "Minerals: 37\n"));

    let world = app.world_mut();
    let maintenance = world.resource::<Tuning>().maintenance.clone();
    let mut stations = world.query_filtered::<&mut Structure, With<PowerStation>>();
    let mut station = stations.single_mut(world).unwrap();
    station.health = maintenance.degradation_per_step;
    station.ticks_since_maintained =
        maintenance.buffer_ticks + maintenance.degradation_interval_ticks - 1;
    app.update();
    assert_eq!(
        app.world_mut()
            .query_filtered::<(), With<PowerStation>>()
            .iter(app.world())
            .count(),
        0,
        "the station collapsed"
    );
    assert!(hud_shows(&mut app, "Minerals: 0\n"));
}

fn visible_combat_alert(app: &mut App) -> Option<BackgroundColor> {
    app.world_mut()
        .query::<(&Name, &Node, &BackgroundColor, Option<&Interaction>)>()
        .iter(app.world())
        .find_map(|(name, node, background, interaction)| {
            (name.as_str() == "Combat alert" && node.display != Display::None).then(|| {
                assert!(interaction.is_none(), "the combat alert is passive");
                *background
            })
        })
}

#[test]
fn swarm_hud_shows_distinct_graphical_combat_alerts_and_delivery_status() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        ActionableProjection, Health, PopulationDemandPlugin, TerritorySnapshot,
        population_demand_system, project_territory_snapshot_system,
    };

    let mut app = app_with_hud();
    app.init_resource::<ActionableProjection>()
        .init_resource::<TerritorySnapshot>()
        .add_plugins((CombatPlugin, SwarmEliminationPlugin, PopulationDemandPlugin))
        .add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::PowerPlugin)
        .add_systems(
            FixedUpdate,
            project_territory_snapshot_system.before(population_demand_system),
        )
        .add_systems(FixedLast, nanobot_death_cleanup_system);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .attack_interval_ticks = 1;
    let home = common::cell_world_center(IVec2::ZERO);
    let player = common::spawn_swarm_with_nanobots(&mut app, home, &[]);
    let worker = common::spawn_worker_at(&mut app, home);
    let opponent = common::spawn_opponent_swarm_with_nanobots(&mut app, home, &[]);
    common::spawn_home_facility(&mut app, opponent);
    let opponent_id = *app.world().get::<SwarmId>(opponent).unwrap();
    let intruder = common::spawn_defender_at(&mut app, home + Vec2::X * 160.0);
    app.world_mut()
        .entity_mut(intruder)
        .insert(SwarmMember::new(opponent_id));
    let mut producing = ProductionFacility::new();
    producing.current_target = Some(NanobotType::Hauler);
    let facility = app
        .world_mut()
        .spawn((
            producing,
            OwnerSwarm(player),
            top_down_2d_rts_prototype_nano_swarm::nanobot::Structure::new(
                top_down_2d_rts_prototype_nano_swarm::nanobot::StructureKind::Basic,
            ),
            Transform::from_translation((home + Vec2::Y * 256.0).extend(0.0)),
        ))
        .id();
    app.world_mut().resource_mut::<IntentGrid>().paint(
        IVec2::ZERO,
        IntentKind::Build,
        SwarmId::PLAYER,
    );
    // The Filaments up to the cell above also join the facility to the Root.
    common::hold_cells(&mut app, player, &[IVec2::ZERO, IVec2::Y]);

    app.update();
    app.update();
    let intrusion = visible_combat_alert(&mut app).expect("a hostile is inside player territory");
    assert!(!hud_shows(&mut app, "Hostiles in your territory"));
    assert!(hud_shows(&mut app, "Workers: 1 / 0"));
    assert!(hud_shows(&mut app, "Production: 1 Hauler"));
    let starting_health = app.world().get::<Health>(worker).unwrap().current;

    app.world_mut()
        .get_mut::<Transform>(intruder)
        .unwrap()
        .translation = (home + Vec2::X * 72.0).extend(0.0);
    app.update();
    assert!(app.world().get::<Health>(worker).unwrap().current < starting_health);
    let under_attack = visible_combat_alert(&mut app).expect("the player swarm took damage");
    assert_ne!(under_attack, intrusion);
    assert!(!hud_shows(&mut app, "Swarm under attack"));

    app.world_mut().get_mut::<Health>(worker).unwrap().current = 1;
    app.world_mut()
        .get_mut::<ProductionFacility>(facility)
        .unwrap()
        .current_target = None;
    app.update();
    assert!(app.world().get_entity(worker).is_err());
    assert_eq!(
        *app.world().resource::<MatchOutcome>(),
        MatchOutcome::InProgress
    );
    assert!(hud_shows(&mut app, "No nanobots remaining"));
    assert!(hud_shows(&mut app, "Production: no Haulers to deliver"));
    assert!(visible_combat_alert(&mut app).is_none());
}

#[test]
fn f3_shows_and_hides_the_fps_counter() {
    let mut app = app_with_hud();
    app.update();
    let counter = app
        .world_mut()
        .query_filtered::<Entity, With<FpsText>>()
        .single(app.world())
        .unwrap();
    assert_eq!(
        app.world().get::<Visibility>(counter),
        Some(&Visibility::Hidden)
    );

    for expected in [Visibility::Visible, Visibility::Hidden] {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F3);
        app.update();
        assert_eq!(app.world().get::<Visibility>(counter), Some(&expected));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset(KeyCode::F3);
    }
}
