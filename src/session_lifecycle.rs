//! Fresh scenario sessions inside the persistent application shell.

use bevy::{
    ecs::system::{SystemParam, SystemState},
    prelude::*,
};

use crate::{
    MainCamera,
    claim::ClaimGrid,
    fly_camera::{CameraZoom2d, FlyCamera2d, set_camera_view},
    nanobot::{
        Nanobot, OpponentSwarmIdAlloc, PlannedStructure, ProductionFacility, Structure, Swarm,
    },
    reachability::SwarmReachabilityMap,
    resources::{ResourceDeposit, ResourceLedger, Stockpile},
    scenario_selection::{Scenario, ScenarioSelection},
    session::SessionRules,
    ui::scenario_menu::{MenuInputSet, ScenarioMenu},
};

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartScenario(pub Scenario);

/// Leave the session and play this file as `--replay` does.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StartReplay(pub crate::replay::ReplayFile);

/// Changes whenever a fresh session replaces the simulation state.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionGeneration(pub u64);

/// A system's own state that starts again with each session, as a match must not
/// depend on the one played before it.
#[derive(SystemParam)]
pub struct SessionLocal<'w, 's, T: Default + Send + 'static> {
    value: Local<'s, T>,
    generation: Local<'s, u64>,
    session: Option<Res<'w, SessionGeneration>>,
}

impl<T: Default + Send + 'static> SessionLocal<'_, '_, T> {
    /// The state this session has built up.
    pub fn of_session(&mut self) -> &mut T {
        let session = self.session.as_ref().map_or(0, |session| session.0);
        if *self.generation != session {
            *self.generation = session;
            *self.value = T::default();
        }
        &mut self.value
    }
}

/// Entities whose lifetime belongs to the current match, including their children.
#[derive(Component, Default)]
pub struct SessionEntity;

pub struct SessionLifecyclePlugin;
impl Plugin for SessionLifecyclePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SessionGeneration>()
            .add_message::<StartScenario>()
            .add_message::<StartReplay>()
            .register_required_components::<Nanobot, SessionEntity>()
            .register_required_components::<Swarm, SessionEntity>()
            .register_required_components::<PlannedStructure, SessionEntity>()
            .register_required_components::<ProductionFacility, SessionEntity>()
            .register_required_components::<Structure, SessionEntity>()
            .register_required_components::<Stockpile, SessionEntity>()
            .register_required_components::<crate::nanobot::Filament, SessionEntity>()
            .register_required_components::<crate::nanobot::OwnerSwarm, SessionEntity>()
            .register_required_components::<ResourceDeposit, SessionEntity>()
            .register_required_components::<crate::terrain::RockFormation, SessionEntity>()
            .register_required_components::<crate::terrain_presentation::RockSurfaceRoot, SessionEntity>()
            .register_required_components::<crate::structure_overlay::StructureOverlay, SessionEntity>()
            .register_required_components::<crate::structure_overlay::ConditionOverlay, SessionEntity>()
            .register_required_components::<crate::structure_overlay::CancelledPlanVisual, SessionEntity>()
            .register_required_components::<crate::tactical_overlay::TacticalMarker, SessionEntity>()
            .add_systems(PostStartup, start_initial_session)
            .add_systems(PreUpdate, process_start_requests.after(MenuInputSet::Actions));
    }
}

fn start_initial_session(world: &mut World) {
    let scenario = world.resource::<ScenarioSelection>().current;
    if let Err(error) = populate_session(world, scenario) {
        error!("Cannot start scenario: {error}");
        world.resource_mut::<ScenarioSelection>().error = Some(error.to_string());
        if world
            .get_resource::<crate::battle_statistics::BattleStatisticsConfig>()
            .is_some_and(|config| config.headless)
        {
            world.write_message(AppExit::error());
        }
    }
}

fn process_start_requests(world: &mut World) {
    let request = world
        .resource_mut::<Messages<StartScenario>>()
        .drain()
        .last();
    let replay = world
        .resource_mut::<Messages<StartReplay>>()
        .drain()
        .last()
        .map(|StartReplay(file)| file);
    let Some(scenario) = replay
        .as_ref()
        .map(|file| file.scenario)
        .or(request.map(|StartScenario(scenario)| scenario))
    else {
        return;
    };
    world.flush();
    crate::replay::save_unfinished(world);
    crate::replay::leave(world);
    if let Some(file) = replay {
        crate::replay::install(world, file);
    }
    let entities: Vec<_> = world
        .query_filtered::<Entity, With<SessionEntity>>()
        .iter(world)
        .collect();
    for entity in entities {
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
    world.flush();
    world.resource_mut::<ClaimGrid>().reset_session();
    world.insert_resource(ResourceLedger::default());
    world.insert_resource(OpponentSwarmIdAlloc::default());
    crate::nanobot::reset_session(world);
    crate::growth::reset_session(world);
    crate::navigation_runtime::reset_session(world);
    world.remove_resource::<SwarmReachabilityMap>();
    world.resource_mut::<SessionGeneration>().0 += 1;

    crate::watch::end_session(world);
    // The real clock and agent transport clock remain process-scoped.
    let timestep = world.resource::<Time<Fixed>>().timestep();
    world.insert_resource(Time::<Fixed>::from_duration(timestep));
    let max_delta = world.resource::<Time<Virtual>>().max_delta();
    world.insert_resource(Time::<Virtual>::from_max_delta(max_delta));
    world.insert_resource(Time::<()>::default());
    if let Some(mut keys) = world.get_resource_mut::<ButtonInput<KeyCode>>() {
        keys.reset_all();
    }
    if let Some(mut buttons) = world.get_resource_mut::<ButtonInput<MouseButton>>() {
        buttons.reset_all();
    }
    if let Some(mut wheels) = world.get_resource_mut::<Messages<bevy::input::mouse::MouseWheel>>() {
        wheels.clear();
    }
    if let Err(error) = populate_session(world, scenario) {
        world.resource_mut::<ScenarioSelection>().error = Some(error.to_string());
        return;
    }
    if let Some(mut menu) = world.get_resource_mut::<ScenarioMenu>() {
        menu.finish_scenario_start();
    }
}

fn populate_session(
    world: &mut World,
    scenario: Scenario,
) -> Result<(), crate::reachability::ReachabilitySetupError> {
    {
        let mut selection = world.resource_mut::<ScenarioSelection>();
        selection.current = scenario;
        selection.error = None;
    }
    let ai_battle = world.resource::<crate::ai_battle::AiBattleConfig>().clone();
    let replay = world
        .get_resource::<crate::replay::ReplayPlayback>()
        .map(|playback| playback.file().end_tick);
    world.insert_resource::<SessionRules>(crate::scenario::session_rules(
        scenario,
        replay.is_some(),
    ));
    if scenario == Scenario::AiBattle || replay.is_some() {
        world.insert_resource(crate::watch::WatchedSession);
    }
    if let Some(end_tick) = replay {
        world.insert_resource(crate::watch::MatchLength(end_tick));
    }
    world.insert_resource(crate::strategic_runtime::ControllerTelemetry::default());
    let mut state = SystemState::<(
        Commands,
        Option<Res<AssetServer>>,
        ResMut<ClaimGrid>,
        ResMut<OpponentSwarmIdAlloc>,
        Res<crate::tuning::Tuning>,
    )>::new(world);
    let (mut commands, assets, mut grid, ids, tuning) = state.get_mut(world);
    let reachability = crate::scenario::spawn_selected_scenario(
        scenario,
        &mut commands,
        assets.as_deref(),
        &mut grid,
        ids,
        ai_battle.layout,
        &tuning,
    )?;
    state.apply(world);
    crate::nanobot::publish_held_ground(world);
    frame_home(
        world,
        crate::scenario::scenario_layout(scenario, ai_battle.layout),
    );
    world.insert_resource(reachability);
    world
        .run_system_cached(crate::scenario::configure_controllers)
        .expect("scenario controllers initialize");
    world.flush();
    crate::strategic_runtime::warm_policies(world);
    crate::battle_statistics::start_session(world);
    crate::replay::start_recording(world);
    Ok(())
}

fn frame_home(world: &mut World, layout: crate::scenario::LayoutSetup) {
    let home = crate::scenario::cell_origin(layout.home);
    let deposit = crate::scenario::cell_origin(layout.home_deposit);
    let center = (home + deposit) / 2.0;
    for (mut transform, mut projection, mut zoom, mut movement) in world
        .query_filtered::<(
            &mut Transform,
            &mut Projection,
            &mut CameraZoom2d,
            &mut FlyCamera2d,
        ), With<MainCamera>>()
        .iter_mut(world)
    {
        movement.home = center;
        movement.fit_start = true;
        set_camera_view(
            &mut transform,
            &mut projection,
            &mut zoom,
            &mut movement,
            center,
            Some(crate::DEFAULT_CAMERA_ZOOM),
        )
        .expect("main camera uses an orthographic projection");
    }
}
