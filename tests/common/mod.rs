//! Shared test helpers for the deterministic simulation test seams
//! introduced by issue #17.
//!
//! Every behavior/playtest integration file in this crate starts from a tiny
//! Bevy `App` assembled from the same handful of resources and systems. Before
//! this module landed that setup was duplicated across eleven files, and the
//! per-file `build_app` functions drifted apart in subtle ways (different grid
//! sizes, missing `ResourceLedger`, different `Tuning`).
//!
//! The helpers here are the canonical seams for future behaviour
//! tests:
//!
//! - [`sim_app`] and the `sim_app_with_*` builders start the same
//!   minimal Bevy `App`: `bevy::time::TimePlugin`, a default
//!   `Tuning`, an `IntentGrid`, a `SoftWorkSlots` resource, a
//!   `ResourceLedger`, the four shared movement systems chained in
//!   the order the rest of the plugin graph expects, plus any
//!   simulation plugin the test needs.
//! - [`cell_world_center`] turns an `IVec2` cell coordinate into
//!   the world position the auto-creation systems actually use, so
//!   tests pin placement the same way the systems do.
//! - The `spawn_*` helpers produce the entities each behaviour test
//!   cares about. They always use the project's default
//!   `ResourceKind::Minerals` and a `Transform` at the world
//!   position, so tests can compare ECS state without repeating
//!   spawn boilerplate.
//! - [`press_button`] simulates a single click on a `Button`
//!   entity by toggling its `Interaction` to `Pressed`, running one
//!   `app.update()`, then resetting to `None` and running another.
//!   UI tests that need to drive button clicks use this seam so
//!   the press/reset dance lives in one place.
//!
//! The module is `pub` and consumed by nested integration tests via
//! `#[path = "../common/mod.rs"] mod common;`. Each test file imports the
//! helpers it actually needs; nothing here is `pub` outside the test crate, so
//! the production crate stays free of test-only types.

#![allow(dead_code)]

use std::time::Duration;
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;

use bevy::{math::Vec2, prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    intent::{IntentGrid, IntentKind},
    nanobot::{
        ActionableProjection, Cargo, Charge, ChargePlugin, Charger, CombatPlugin, Commitment,
        DefenderEngagements, Filament, GatherPlugin, HaulPlugin, Health, LogisticsReservation,
        MaintenancePlugin, Nanobot, NanobotBundle, NanobotSimulationSet, NanobotType,
        NanobotVisual, OpponentSwarm, OwnerSwarm, PlannedStructure, PlannedStructurePlugin,
        PopulationDemandPlugin, PowerStation, ProductionFacility, ProductionPlugin,
        RegionalAllocationPlugin, ReturningToStockpile, SoftWorkSlots, Structure, StructureKind,
        Swarm, SwarmEliminationPlugin, SwarmId, SwarmMember, VelocityComponent,
        bot_debug_circle_system, defender_engagement_system, defender_retreat_system,
        idle_spread_system, initialize_nanobot_type_components, move_velocity_system,
        project_actionable_opportunities_system, separation_system, velocity_system,
        work_standing_system,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile, StockpileRole},
    structure_overlay::StructureOverlayPlugin,
    structure_sprites::StructureSprites,
    tactical_overlay::TacticalOverlayPlugin,
};

/// Default `IntentGrid` size for behaviour tests. The starter
/// map is 8 cells per side, which covers a 4096x4096 world
/// region -- enough for every test in the suite without forcing
/// the test to spell out its own grid size. Tests that need a
/// different shape can replace the resource after construction.
pub const DEFAULT_GRID_WIDTH: i32 = 8;
pub const DEFAULT_GRID_HEIGHT: i32 = 8;

/// Fixed ticks needed for the requested number of material pulses under the fixture's tuning.
pub fn material_pulse_ticks(world: &World, pulses: u32) -> u32 {
    pulses * world.resource::<Tuning>().logistics.material_work_ticks
}

pub fn spawn_rock_rectangle(app: &mut App, position: Vec2, half: Vec2) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::terrain::RockFormation;

    app.world_mut()
        .spawn((
            Transform::from_translation(position.extend(0.0)),
            RockFormation::Rectangle { half },
        ))
        .id()
}

/// Register deterministic fixed-tick movement and frame-driven debug drawing.
/// Simulation plugins order their work after `move_velocity_system`.
fn register_movement_systems(app: &mut App) {
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::CombatIdentityPlugin);
    app.init_resource::<DefenderEngagements>();
    app.add_observer(initialize_nanobot_type_components);
    app.configure_sets(
        FixedUpdate,
        (
            NanobotSimulationSet::Movement,
            NanobotSimulationSet::Threat,
            NanobotSimulationSet::Combat,
            NanobotSimulationSet::Maintenance,
        )
            .chain(),
    );
    app.add_systems(
        FixedUpdate,
        (
            defender_engagement_system,
            defender_retreat_system,
            move_velocity_system,
            separation_system,
            idle_spread_system,
            velocity_system,
            work_standing_system,
        )
            .chain()
            .in_set(NanobotSimulationSet::Movement),
    );
    app.add_systems(Update, bot_debug_circle_system);
}

/// Build the smallest Bevy `App` that can host the simulation
/// plugins: a time resource, the shipped `Tuning`, an
/// `IntentGrid`, and the two swarm-wide resources the autonomy
/// scoring and resource economy code read. No movement systems,
/// no plugins -- use this for tests that drive the pure scoring
/// helpers directly.
pub fn minimal_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        top_down_2d_rts_prototype_nano_swarm::scenario::ScenarioPlugin,
        bevy::time::TimePlugin,
        top_down_2d_rts_prototype_nano_swarm::navigation_runtime::NavigationPlugin,
    ));
    app.insert_resource(IntentGrid::new(DEFAULT_GRID_WIDTH, DEFAULT_GRID_HEIGHT));
    app.init_resource::<Tuning>();
    app.init_resource::<SoftWorkSlots>();
    app.init_resource::<ResourceLedger>();
    app.insert_resource(StructureSprites::from_single_handle(Handle::default()));
    app.insert_resource(top_down_2d_rts_prototype_nano_swarm::fixed_simulation_time());
    app.insert_resource(TimeUpdateStrategy::ManualDuration(
        top_down_2d_rts_prototype_nano_swarm::fixed_simulation_time().timestep(),
    ));
    // Prime real-time bookkeeping without running Startup. The first test update then
    // advances one full manual duration and still runs plugins' Startup systems.
    app.world_mut()
        .resource_mut::<Time<bevy::time::Real>>()
        .update_with_duration(Duration::ZERO);
    app
}

/// `minimal_app` + the actionable-work projection system. Tests using this
/// builder inspect the derived projection directly without movement or the
/// regional allocator changing the authored ECS state.
pub fn minimal_app_with_actionable_projection() -> App {
    let mut app = minimal_app();
    app.insert_resource(IntentGrid::new(32, 32))
        .init_resource::<ActionableProjection>()
        .add_systems(Update, project_actionable_opportunities_system);
    app
}

/// Build the smallest Bevy `App` that can host the simulation
/// plugins **and** drive a nanobot through movement: everything
/// [`minimal_app`] sets up plus the four shared movement systems.
/// No simulation plugin is registered; tests opt in via the
/// `sim_app_with_*` builders below.
pub fn sim_app_with_movement() -> App {
    let mut app = minimal_app();
    register_movement_systems(&mut app);
    app
}

/// Movement plus autonomous regional task selection.
pub fn sim_app() -> App {
    let mut app = sim_app_with_movement();
    app.add_plugins(RegionalAllocationPlugin);
    app
}

/// `sim_app` + the typed population-demand projection.
pub fn sim_app_with_population_demand() -> App {
    let mut app = sim_app();
    app.add_plugins(PopulationDemandPlugin);
    app
}

/// `sim_app` + deterministic Defender combat.
pub fn sim_app_with_combat() -> App {
    let mut app = sim_app();
    app.add_plugins(CombatPlugin);
    app
}

/// `sim_app` + the gather systems. The gather plugin is the
/// foundation for the Build, Haul, and Charge plugins because they
/// all chain after `move_velocity_system` and consume deposits and
/// stockpiles the gather plugin can populate.
pub fn sim_app_with_gather() -> App {
    let mut app = sim_app();
    app.add_plugins(GatherPlugin);
    app
}

/// `sim_app` + gather + haul. Use for any test that needs a hauler
/// to move resources between a deposit and a stockpile (or
/// charger).
pub fn sim_app_with_gather_haul() -> App {
    let mut app = sim_app_with_gather();
    app.add_plugins(HaulPlugin);
    app
}

/// `sim_app` + gather. After issue #29 the legacy `BuildPlugin`
/// is no longer registered, so this helper is just an alias for
/// [`sim_app_with_gather`]. It stays as a named entry point so
/// the maintenance test fixtures keep a stable "this app includes
/// the gather chain" seam as the test list evolves.
pub fn sim_app_with_build() -> App {
    sim_app_with_gather()
}

/// `sim_app` + gather + planned structure. The issue #29
/// regression tests use this builder to verify that Build paint
/// routes through `PlannedStructurePlugin` without any legacy
/// `BuildSite` auto-spawn path running. The helper intentionally
/// does NOT include the legacy `BuildPlugin`; the regression
/// suite asserts the planned-structure path is the only one
/// that produces a structure.
pub fn sim_app_with_build_planned() -> App {
    let mut app = sim_app_with_gather();
    app.add_plugins(PlannedStructurePlugin);
    app
}

/// `sim_app` + planned structure plugin. The planned-structure
/// foundation runs the auto-creation / claim / work lifecycle;
/// tests that exercise planned structures use this builder so
/// they can paint Build intent and observe a planned structure
/// emerge without the gather/haul/build chain running around
/// the same cells.
pub fn sim_app_with_planned() -> App {
    let mut app = sim_app();
    app.add_plugins(PlannedStructurePlugin);
    app
}

/// `sim_app` + gather + planned structure. The full Source
/// Stockpile flow for issue #23: painting Gather intent alone
/// does not create a completed Source Stockpile, but a Worker
/// assigned to a Gather-overlapped deposit causes a Planned
/// Source Stockpile to emerge, which a Worker (often the same
/// one) claims and builds into a physical Stockpile. Use this
/// builder for any test that exercises the plan-build-gather
/// flow without the rest of the production/maintenance chain.
pub fn sim_app_with_gather_planned() -> App {
    let mut app = sim_app();
    app.add_plugins(GatherPlugin);
    app.add_plugins(PlannedStructurePlugin);
    app
}

/// `sim_app` + build + maintenance. The maintenance plugin chains
/// after the build plugin so its work system can reset a
/// structure's buffer counter before the degradation system runs.
pub fn sim_app_with_maintenance() -> App {
    let mut app = sim_app_with_build();
    app.add_plugins(MaintenancePlugin);
    app
}

/// `sim_app` + gather + haul + charge: Defenders drain, operational Chargers
/// charge them within their radius, and Haulers stock Chargers.
pub fn sim_app_with_charge() -> App {
    let mut app = sim_app_with_gather_haul();
    app.add_plugins(ChargePlugin);
    app
}

/// `sim_app` + production. The production plugin is independent of
/// the per-role plugins; tests that exercise only the production
/// chain use this builder.
pub fn sim_app_with_production() -> App {
    let mut app = sim_app();
    app.add_plugins(PopulationDemandPlugin);
    app.add_plugins(ProductionPlugin);
    app
}

/// `sim_app` + production + planned structure. The issue #27
/// flow: demand creates a Planned Production Facility, a
/// Worker builds it, the completed facility then runs
/// through the existing production pick/work systems. Use
/// this builder for any test that exercises the
/// plan -> build -> production chain.
pub fn sim_app_with_production_planned() -> App {
    let mut app = sim_app();
    app.add_plugins(PopulationDemandPlugin);
    app.add_plugins(ProductionPlugin);
    app.add_plugins(PlannedStructurePlugin);
    app
}

/// `sim_app` + charge + planned structure: uncovered Defenders plan a Charger,
/// a Worker builds it, and the completed Charger charges Defenders within its
/// radius.
pub fn sim_app_with_charge_planned() -> App {
    let mut app = sim_app();
    app.add_plugins(GatherPlugin);
    app.add_plugins(HaulPlugin);
    app.add_plugins(ChargePlugin);
    app.add_plugins(PlannedStructurePlugin);
    app
}

/// Minimal simulation with real Nanobot cleanup and end-of-tick match outcomes.
pub fn sim_app_with_elimination() -> App {
    let mut app = minimal_app();
    app.add_plugins(SwarmEliminationPlugin).add_systems(
        FixedLast,
        top_down_2d_rts_prototype_nano_swarm::nanobot::nanobot_death_cleanup_system,
    );
    app
}

/// `sim_app` + structure overlay plugin. The overlay plugin is
/// independent of the per-role simulation plugins; this builder
/// is the canonical seam for any test that exercises
/// `StructureOverlay` and its spawn/update/visibility/cleanup systems.
pub fn sim_app_with_overlay() -> App {
    let mut app = sim_app();
    app.add_plugins(StructureOverlayPlugin);
    app
}

/// `sim_app` + the tactical overlay plugin. The tactical
/// overlay plugin is independent of the per-role simulation
/// plugins; this builder is the canonical seam for any test
/// that exercises `TacticalMarker` and the gather / cluster / spawn / update
/// / visibility systems.
pub fn sim_app_with_tactical() -> App {
    let mut app = sim_app();
    app.add_plugins(TacticalOverlayPlugin);
    app
}

/// World position of the centre of `cell` in the project's
/// coordinate system. Thin wrapper around the canonical
/// `ai::get_world_from_zone` so tests share the same formula
/// as the auto-creation systems; pinning "the BuildSite lives
/// at the cell's world center" stays in lock-step with
/// gameplay code.
pub fn cell_world_center(cell: IVec2) -> Vec2 {
    top_down_2d_rts_prototype_nano_swarm::ai::get_world_from_zone(cell)
}

/// Farthest from a Resource Deposit's center that a Source Stockpile planned
/// for it can stand: its placement ring plus the jitter and the whole-cell
/// snap along both axes.
pub const fn farthest_source_stockpile_distance(deposit_radius: f32) -> f32 {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{SOURCE_STOCKPILE_JITTER_AMPLITUDE, source_stockpile_ring_radius},
        navigation::CELL_WIDTH,
    };
    source_stockpile_ring_radius(deposit_radius)
        + std::f32::consts::SQRT_2 * (SOURCE_STOCKPILE_JITTER_AMPLITUDE + CELL_WIDTH / 2.0)
}

/// Return the generic presentation child owned by a nanobot gameplay root.
pub fn nanobot_visual_child(world: &World, root: Entity) -> Entity {
    world
        .get::<Children>(root)
        .expect("presented nanobot needs children")
        .iter()
        .find(|child| world.get::<NanobotVisual>(*child).is_some())
        .expect("presented nanobot needs a marked visual child")
}

/// Spawn an empty [`Swarm`] at `world_pos`. The marker carries no
/// nanobots; use [`spawn_swarm_with_nanobots`] when the test needs
/// a populated population, or call this builder and then add
/// children by hand.
///
/// The swarm is stamped with [`SwarmId::PLAYER`] so the
/// production chain can route new nanobots to the right owner.
pub fn spawn_swarm_at(app: &mut App, world_pos: Vec2) -> Entity {
    app.world_mut()
        .spawn((
            Swarm {},
            SwarmId::PLAYER,
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

fn player_swarm_entity(app: &mut App) -> Entity {
    let existing = {
        let world = app.world_mut();
        let mut query = world.query_filtered::<(Entity, &SwarmId), With<Swarm>>();
        query
            .iter(world)
            .find_map(|(entity, swarm)| (*swarm == SwarmId::PLAYER).then_some(entity))
    };
    existing.unwrap_or_else(|| {
        app.world_mut()
            .spawn((Swarm {}, SwarmId::PLAYER, Transform::default()))
            .id()
    })
}

/// Spawn one production facility on the completion tick for every nanobot type
/// for both the player and one Opponent Swarm. Returns the expected type/owner
/// pairs produced by one run of `production_facility_work_system`.
pub fn spawn_completed_facilities_for_all_nanobot_types(
    app: &mut App,
    opponent: SwarmId,
) -> Vec<(NanobotType, SwarmId)> {
    let player_swarm = app
        .world_mut()
        .spawn((Swarm {}, SwarmId::PLAYER, Transform::default()))
        .id();
    let opponent_swarm = app
        .world_mut()
        .spawn((Swarm {}, OpponentSwarm {}, opponent, Transform::default()))
        .id();
    let mut expected = Vec::new();
    for (owner, swarm, x) in [
        (player_swarm, SwarmId::PLAYER, -200.0),
        (opponent_swarm, opponent, 200.0),
    ] {
        for (index, kind) in NanobotType::ALL.into_iter().enumerate() {
            let mut facility = ProductionFacility::new();
            facility.current_target = Some(kind);
            facility.progress = Tuning::default().production.ticks_per_bot - 1;
            app.world_mut().spawn((
                facility,
                OwnerSwarm(owner),
                Transform::from_xyz(x, index as f32 * 100.0, 0.0),
            ));
            expected.push((kind, swarm));
        }
    }
    expected
}

/// Spawn a [`Swarm`] at `world_pos` with `counts` of each
/// [`NanobotType`] as top-level nanobots. Issue #38 / ADR-0004:
/// nanobots are top-level entities whose `Transform.translation`
/// is the world position the simulation reads, not a local
/// position parented to the swarm. The swarm entity itself is
/// kept as a spawn-origin / ownership marker; the bot systems
/// read the per-bot `SwarmMember` for ownership and the per-bot
/// `Transform` for world position. Each bot is a fresh
/// [`NanobotBundle`] with `Commitment::Idle` and a `Transform` at
/// `world_pos`, so it is immediately eligible for the autonomy
/// scoring path. Use for production and elimination tests that
/// need a known starting population.
pub fn spawn_swarm_with_nanobots(
    app: &mut App,
    world_pos: Vec2,
    counts: &[(NanobotType, u32)],
) -> Entity {
    let swarm = spawn_swarm_at(app, world_pos);
    {
        let world = app.world_mut();
        for (kind, n) in counts {
            for _ in 0..*n {
                world.spawn((
                    NanobotBundle {
                        nanobot: Nanobot {},
                        nanobot_type: *kind,
                        velocity: VelocityComponent::default(),
                        ai_state: Default::default(),
                        health: Health::default(),
                        swarm_member: SwarmMember::new(SwarmId::PLAYER),
                    },
                    Commitment::Idle,
                    Transform::from_translation(world_pos.extend(0.0)),
                ));
            }
        }
    }
    swarm
}

/// Spawn a Worker nanobot at `world_pos` with an idle commitment,
/// zero velocity, and a fresh `Health` component. Matches the
/// gather and build worker fixtures in the existing tests;
/// future tests that need additional components (Charge, etc.)
/// should call this helper and then `entity_mut(...).insert(...)`.
///
/// The worker is tagged as a member of the player swarm so the
/// per-swarm intent filter passes for any player-painted cell.
pub fn spawn_worker_at(app: &mut App, world_pos: Vec2) -> Entity {
    app.world_mut()
        .spawn((
            Nanobot {},
            NanobotType::Worker,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(SwarmId::PLAYER),
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

pub fn prepare_mineral_dropoff(
    app: &mut App,
    worker: Entity,
    deposit: Entity,
    source: Entity,
    amount: u32,
) {
    let mut reservation =
        LogisticsReservation::new(deposit, source, ResourceKind::Minerals, amount);
    reservation.source_remaining = 0;
    app.world_mut().entity_mut(worker).insert((
        ReturningToStockpile { stockpile: source },
        reservation,
        Cargo {
            kind: ResourceKind::Minerals,
            amount,
        },
    ));
}

/// Spawn a Defender nanobot at `world_pos` with full [`Health`]
/// and full [`Charge`]. The charge test fixtures start the
/// defender at full charge; tests that need a partially drained
/// defender mutate the component after the spawn.
pub fn spawn_defender_at(app: &mut App, world_pos: Vec2) -> Entity {
    app.world_mut()
        .spawn((
            Nanobot {},
            NanobotType::Defender,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            Charge::default(),
            SwarmMember::new(SwarmId::PLAYER),
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

pub fn spawn_stationary_defender_at(app: &mut App, position: Vec2, swarm: SwarmId) -> Entity {
    let defender = spawn_defender_at(app, position);
    app.world_mut()
        .entity_mut(defender)
        .insert(SwarmMember(swarm))
        .remove::<VelocityComponent>();
    defender
}

/// Spawn a full-Charge player Defender physically inside `cell`.
pub fn spawn_defender_in_cell(app: &mut App, cell: IVec2) -> Entity {
    spawn_defender_at(app, cell_world_center(cell))
}

/// Spawn `count` Defenders of `swarm` around `center`, within a Charger radius
/// of each other.
pub fn spawn_defender_group(
    app: &mut App,
    swarm: SwarmId,
    center: Vec2,
    count: usize,
) -> Vec<Entity> {
    (0..count)
        .map(|index| {
            let offset = Vec2::from_angle(index as f32) * 40.0;
            let defender = spawn_defender_at(app, center + offset);
            app.world_mut()
                .entity_mut(defender)
                .insert(SwarmMember::new(swarm));
            defender
        })
        .collect()
}

/// Spawn enough player Defenders around `center` to justify a Charger plan
/// when no Charger radius covers them.
pub fn spawn_uncovered_defenders(app: &mut App, center: Vec2) -> Vec<Entity> {
    let count = app
        .world()
        .resource::<Tuning>()
        .charge
        .charger_min_uncovered_defenders as usize;
    spawn_defender_group(app, SwarmId::PLAYER, center, count)
}

/// Spawn a Hauler nanobot at `world_pos` with an idle commitment,
/// zero velocity, and a fresh `Health` component. The hauler is
/// the only type that runs through the haul systems, so the
/// helper does not pre-seed a load.
pub fn spawn_hauler_at(app: &mut App, world_pos: Vec2) -> Entity {
    app.world_mut()
        .spawn((
            Nanobot {},
            NanobotType::Hauler,
            Commitment::Idle,
            VelocityComponent::default(),
            Health::default(),
            SwarmMember::new(SwarmId::PLAYER),
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

/// Scenario-relevant values for one mineral [`ResourceDeposit`].
/// No field defaults: amount, capacity, and eligibility geometry stay visible
/// in every test that relies on the fixture.
pub struct DepositFixture {
    pub world_pos: Vec2,
    pub amount: u32,
    pub capacity: u32,
    pub radius: f32,
}

pub fn spawn_deposit(app: &mut App, fixture: DepositFixture) -> Entity {
    app.world_mut()
        .spawn((
            ResourceDeposit {
                kind: ResourceKind::Minerals,
                amount: fixture.amount,
                capacity: fixture.capacity,
                radius: fixture.radius,
            },
            Transform::from_translation(fixture.world_pos.extend(0.0)),
        ))
        .id()
}

/// Spawn a [`Stockpile`] of `ResourceKind::Minerals` at
/// `world_pos` with the given `amount` and `capacity`. The
/// `radius` matches the default used by the gameplay code, so
/// hauler delivery distances are realistic.
pub fn spawn_stockpile(app: &mut App, world_pos: Vec2, amount: u32, capacity: u32) -> Entity {
    app.world_mut()
        .spawn((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount,
                capacity,
                radius: 32.0,
            },
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

pub fn spawn_owned_source(
    app: &mut App,
    owner: Entity,
    position: Vec2,
    amount: u32,
    capacity: u32,
) -> Entity {
    let source = spawn_stockpile(app, position, amount, capacity);
    app.world_mut()
        .entity_mut(source)
        .insert((OwnerSwarm(owner), StockpileRole::Source));
    source
}

pub fn spawn_charger_supply(app: &mut App, owner: Entity, position: Vec2) {
    let swarm = *app.world().get::<SwarmId>(owner).unwrap();
    spawn_owned_source(app, owner, position, 8, 8);
    let hauler = spawn_hauler_at(app, position + 100.0 * Vec2::Y);
    app.world_mut()
        .entity_mut(hauler)
        .insert(SwarmMember(swarm));
}

/// Spawn a [`Stockpile`] stamped [`StockpileRole::Sink`] at
/// `world_pos` -- the build-zone buffer a hauler fills in leg 2 and
/// drains in leg 3. Mirrors [`spawn_stockpile`] for the data shape;
/// only the role marker differs.
pub fn spawn_sink_stockpile(app: &mut App, world_pos: Vec2, amount: u32, capacity: u32) -> Entity {
    app.world_mut()
        .spawn((
            Stockpile {
                kind: ResourceKind::Minerals,
                amount,
                capacity,
                radius: 32.0,
            },
            StockpileRole::Sink,
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

/// Scenario-relevant state for a completed [`Charger`]. Supply and stale
/// condition have no defaults so tests that rely on either keep them visible.
pub struct ChargerFixture {
    pub cell: IVec2,
    pub ticks_since_maintained: u32,
}

/// Spawn a completed Charger from explicit condition state.
/// Ownership and Build paint remain separate because both are scenario
/// decisions rather than intrinsic Charger construction.
pub fn spawn_charger(app: &mut App, fixture: ChargerFixture) -> Entity {
    let charger = Charger::new(fixture.cell);
    let mut condition = Structure::new(StructureKind::Basic);
    condition.ticks_since_maintained = fixture.ticks_since_maintained;
    app.world_mut()
        .spawn((
            charger,
            condition,
            Transform::from_translation(cell_world_center(fixture.cell).extend(0.0)),
        ))
        .id()
}

/// Scenario-relevant ownership and paint around a completed Charger projected
/// as Maintenance work. Every validity input remains visible at the call site.
pub struct ProjectedChargerFixture {
    pub cell: IVec2,
    pub ticks_since_maintained: u32,
    pub owner: SwarmId,
    pub build_paint_owner: SwarmId,
}

/// Spawn the owning Swarm, authored Build paint, and completed Charger needed
/// for an actionable-projection scenario.
pub fn spawn_projected_charger(app: &mut App, fixture: ProjectedChargerFixture) -> Entity {
    let owner = app.world_mut().spawn((Swarm {}, fixture.owner)).id();
    app.world_mut().resource_mut::<IntentGrid>().paint(
        fixture.cell,
        IntentKind::Build,
        fixture.build_paint_owner,
    );
    let charger = spawn_charger(
        app,
        ChargerFixture {
            cell: fixture.cell,
            ticks_since_maintained: fixture.ticks_since_maintained,
        },
    );
    app.world_mut()
        .entity_mut(charger)
        .insert(OwnerSwarm(owner));
    charger
}

/// Spawn a completed, operational [`Charger`] in `cell`. Without
/// [`PowerPlugin`] it is powered. The charger lives at the cell's world centre, so
/// tests that assert "the charger is in the cell" can compare the
/// transform without doing the cell-to-world math themselves.
pub fn spawn_operational_charger_at(app: &mut App, cell: IVec2) -> Entity {
    spawn_charger(
        app,
        ChargerFixture {
            cell,
            ticks_since_maintained: 0,
        },
    )
}

/// Spawn a Charger owned by `swarm` on its owner's Build paint.
pub fn spawn_supplied_charger(app: &mut App, swarm: Entity, owner: SwarmId, cell: IVec2) -> Entity {
    let charger = spawn_operational_charger_at(app, cell);
    app.world_mut()
        .entity_mut(charger)
        .insert(OwnerSwarm(swarm));
    app.world_mut()
        .resource_mut::<IntentGrid>()
        .paint(cell, IntentKind::Build, owner);
    charger
}

/// Spawn an idle player-owned [`ProductionFacility`] at `world_pos`.
/// The input hopper is pre-filled (see [`fill_facility_input`]) so the facility can
/// run production cycles without standing up the full hauler
/// chain; the real game starts a facility empty and lets leg 3
/// fill it.
pub fn spawn_idle_facility_at(app: &mut App, world_pos: Vec2) -> Entity {
    let owner = player_swarm_entity(app);
    spawn_facility_at(app, owner, world_pos)
}

/// Spawn a fresh [`Structure`] of kind `StructureKind::Basic` at
/// `world_pos`. The structure starts at full health (used as the
/// baseline for degradation and maintenance tests).
pub fn spawn_structure_at(app: &mut App, world_pos: Vec2) -> Entity {
    app.world_mut()
        .spawn((
            Structure::new(StructureKind::Basic),
            Transform::from_translation(world_pos.extend(0.0)),
        ))
        .id()
}

/// Spawn a completed support structure with production-shaped ownership,
/// condition, and presentation components. Tests may choose a non-default
/// health value while sharing the same completed visual seam.
pub fn spawn_owned_completed_structure(
    app: &mut App,
    owner: Entity,
    kind: top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind,
    transform: Transform,
    health: Option<u32>,
) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{PLANNED_STRUCTURE_FOOTPRINT, completed_visual_color},
        structure_sprites::{StructureVisual, StructureVisualState},
    };

    let mut condition = Structure::new(StructureKind::Basic);
    if let Some(health) = health {
        condition.health = health;
    }
    let mut sprite = app
        .world()
        .resource::<StructureSprites>()
        .sprite(kind, StructureVisualState::Completed);
    sprite.color = completed_visual_color();
    sprite.custom_size = Some(Vec2::splat(PLANNED_STRUCTURE_FOOTPRINT));
    app.world_mut()
        .spawn((
            condition,
            OwnerSwarm(owner),
            StructureVisual::completed(kind),
            sprite,
            transform,
        ))
        .id()
}

/// Spawn a fresh [`PlannedStructure`] in `cell` for the Source
/// Stockpile demo kind. The test-only entry point mirrors what
/// the auto-creation system does so behaviour tests that
/// already have paint can skip the spawn tick. The planned
/// visual is included so tests that pin the visual flip can
/// compare colors against the same starting state the
/// production code produces.
pub fn spawn_planned_structure_at_cell(app: &mut App, cell: IVec2) -> Entity {
    spawn_planned_structure_of_kind_at_cell(
        app,
        cell,
        top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::SourceStockpile,
    )
}

/// Spawn a fresh [`PlannedStructure`] in `cell` of the given
/// `kind`. Use this when a test needs to drive the
/// build/claim flow for a kind other than the default
/// `SourceStockpile` (e.g. issue #26's Sink Stockpile). The
/// planned visual is included so tests that pin the visual
/// flip can compare colors against the same starting state
/// the production code produces.
pub fn spawn_planned_structure_of_kind_at_cell(
    app: &mut App,
    cell: IVec2,
    kind: top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind,
) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{PLANNED_STRUCTURE_FOOTPRINT, planned_visual_color},
        structure_sprites::{StructureVisual, StructureVisualState},
    };
    let center = cell_world_center(cell);
    if kind == top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::Filament {
        return app
            .world_mut()
            .spawn((
                PlannedStructure::new(kind, cell),
                kind.footprint_transform(center.extend(0.0)),
                Visibility::default(),
            ))
            .id();
    }
    let structure_sprites = app.world().resource::<StructureSprites>().clone();
    let mut sprite = structure_sprites.sprite(kind, StructureVisualState::Planned);
    sprite.color = planned_visual_color();
    sprite.custom_size = Some(Vec2::splat(PLANNED_STRUCTURE_FOOTPRINT));
    app.world_mut()
        .spawn((
            PlannedStructure::new(kind, cell),
            sprite,
            Transform::from_translation(center.extend(0.0)),
            StructureVisual::planned(kind),
        ))
        .id()
}

/// Spawn a fresh [`PlannedStructure`] of
/// [`top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::ProductionFacility`]
/// in `cell`. Use this when a test needs to drive the
/// build/claim flow for a planned Production Facility
/// without the auto-creation system (issue #27). The
/// planned visual is included so tests that pin the visual
/// flip can compare colors against the same starting state
/// the production code produces.
pub fn spawn_planned_production_facility_at_cell(app: &mut App, cell: IVec2) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{PLANNED_STRUCTURE_FOOTPRINT, PlannedKind, planned_visual_color},
        structure_sprites::{StructureVisual, StructureVisualState},
    };
    let center = cell_world_center(cell);
    let structure_sprites = app.world().resource::<StructureSprites>().clone();
    let mut sprite = structure_sprites.sprite(
        PlannedKind::ProductionFacility,
        StructureVisualState::Planned,
    );
    sprite.color = planned_visual_color();
    sprite.custom_size = Some(Vec2::splat(PLANNED_STRUCTURE_FOOTPRINT));
    let owner = player_swarm_entity(app);
    app.world_mut()
        .spawn((
            PlannedStructure::new(PlannedKind::ProductionFacility, cell),
            OwnerSwarm(owner),
            sprite,
            Transform::from_translation(center.extend(0.0)),
            StructureVisual::planned(PlannedKind::ProductionFacility),
        ))
        .id()
}

/// Spawn a fresh [`PlannedStructure`] of
/// [`top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::Charger`]
/// in `cell`. Use this when a test needs to drive the
/// build/claim flow for a planned Charger without the
/// auto-creation system (issue #28). The planned visual is
/// included so tests that pin the visual flip can compare
/// colors against the same starting state the
/// charger-auto-creation system produces.
pub fn spawn_planned_charger_at_cell(app: &mut App, cell: IVec2) -> Entity {
    spawn_planned_structure_of_kind_at_cell(
        app,
        cell,
        top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::Charger,
    )
}

/// Spawn an [`OpponentSwarm`] at `world_pos` with `counts` of each nanobot type.
///
/// Thin wrapper over the production
/// [`top_down_2d_rts_prototype_nano_swarm::nanobot::spawn_opponent_swarm`]
/// helper, which already allocates a fresh non-player
/// [`SwarmId`] and stamps every child with
/// `SwarmMember(swarm_id)` so the per-swarm intent filter
/// routes opponent paint to opponent workers only.
pub fn spawn_opponent_swarm_with_nanobots(
    app: &mut App,
    world_pos: Vec2,
    counts: &[(NanobotType, u32)],
) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{SeedNanobots, spawn_opponent_swarm};
    let seeds: Vec<SeedNanobots> = counts
        .iter()
        .map(|(kind, n)| SeedNanobots::new(*kind, *n))
        .collect();
    spawn_opponent_swarm(app.world_mut(), world_pos, &[], &seeds)
}

/// Spawn an idle [`ProductionFacility`] owned by `owner` at
/// `pos`. The owner marker is what tells the production
/// systems to use the owner's population demand. The input hopper is pre-filled.
pub fn spawn_facility_at(app: &mut App, owner: Entity, pos: Vec2) -> Entity {
    let entity = spawn_owned_facility(app, owner, pos, ProductionFacility::new());
    fill_facility_input(app, entity);
    entity
}

/// Spawn an idle facility with the app's tuned hopper capacity and the given
/// starting stock. The caller accounts for the starting minerals in the ledger.
pub fn spawn_facility_with_hopper(app: &mut App, owner: Entity, pos: Vec2, hopper: u32) -> Entity {
    let mut facility = ProductionFacility::with_tuning(app.world().resource::<Tuning>());
    facility.input_amount = hopper;
    spawn_owned_facility(app, owner, pos, facility)
}

fn spawn_owned_facility(
    app: &mut App,
    owner: Entity,
    pos: Vec2,
    facility: ProductionFacility,
) -> Entity {
    app.world_mut()
        .spawn((
            facility,
            OwnerSwarm(owner),
            Transform::from_translation(pos.extend(0.0)),
        ))
        .id()
}

/// Fill a facility's input hopper to capacity with minerals and
/// record the material in the [`ResourceLedger`]. This mirrors
/// what hauler delivery (logistics leg 3) does in the real game,
/// so a freshly-spawned facility can run production cycles in a
/// test without standing up the full hauler chain. Returns the
/// amount actually added (capacity minus whatever was already
/// in the hopper).
pub fn fill_facility_input(app: &mut App, facility: Entity) -> u32 {
    let owner = app
        .world()
        .entity(facility)
        .get::<OwnerSwarm>()
        .and_then(|owner| app.world().entity(owner.0).get::<SwarmId>())
        .copied()
        .expect("ProductionFacility must have a valid OwnerSwarm");
    let added = {
        let world = app.world_mut();
        let mut entity = world.entity_mut(facility);
        let mut f = entity
            .get_mut::<ProductionFacility>()
            .expect("fill_facility_input target must be a ProductionFacility");
        let room = f.input_free_space();
        f.input_amount = f.input_capacity;
        room
    };
    app.world_mut()
        .resource_mut::<ResourceLedger>()
        .add_for(owner, ResourceKind::Minerals, added);
    added
}

/// Simulate a single click on `button`. Toggles the
/// `Interaction` to `Pressed`, runs one `app.update()`, then
/// resets to `None` and runs another update so the system
/// that consumed the press also runs in the cleared state.
/// UI tests that need to drive a `Button` use this seam so
/// the press/reset dance lives in one place.
pub fn press_button(app: &mut App, button: Entity) {
    {
        let world = app.world_mut();
        let mut interaction = world
            .get_mut::<Interaction>(button)
            .expect("button must have Interaction");
        *interaction = Interaction::Pressed;
    }
    app.update();
    {
        let world = app.world_mut();
        let mut interaction = world
            .get_mut::<Interaction>(button)
            .expect("button must have Interaction");
        *interaction = Interaction::None;
    }
    app.update();
}

/// Spawn an empty completed Production Facility, the structure that keeps `owner` in the match.
pub fn spawn_home_facility(app: &mut App, owner: Entity) -> Entity {
    spawn_empty_completed_structure(
        app,
        owner,
        top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::ProductionFacility,
    )
}

/// Despawn the completed structures of the swarms that `doomed` selects, eliminating them.
pub fn destroy_structures(app: &mut App, doomed: impl Fn(SwarmId) -> bool) {
    let world = app.world_mut();
    let owned: Vec<(Entity, Entity)> = world
        .query_filtered::<(Entity, &OwnerSwarm), Or<(
            With<ProductionFacility>,
            With<Stockpile>,
            With<Charger>,
        )>>()
        .iter(world)
        .map(|(entity, owner)| (entity, owner.0))
        .collect();
    for (entity, owner) in owned {
        if world.get::<SwarmId>(owner).is_some_and(|id| doomed(*id)) {
            world.despawn(entity);
        }
    }
}

/// Spawn one empty completed structure owned by `owner`, without maintenance or production.
pub fn spawn_empty_completed_structure(
    app: &mut App,
    owner: Entity,
    kind: top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind,
) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind;
    let mut entity = app
        .world_mut()
        .spawn((OwnerSwarm(owner), Transform::default()));
    match kind {
        PlannedKind::ProductionFacility => {
            entity.insert(ProductionFacility::new());
        }
        PlannedKind::Charger => {
            entity.insert(Charger::new(IVec2::ZERO));
        }
        PlannedKind::PowerStation => {
            entity.insert(PowerStation::with_tuning(&Tuning::default()));
        }
        PlannedKind::Filament => {
            entity.insert(Filament);
        }
        PlannedKind::SourceStockpile | PlannedKind::SinkStockpile => {
            entity.insert((
                Stockpile {
                    kind: ResourceKind::Minerals,
                    amount: 0,
                    capacity: 100,
                    radius: 32.0,
                },
                if kind == PlannedKind::SourceStockpile {
                    StockpileRole::Source
                } else {
                    StockpileRole::Sink
                },
            ));
        }
    }
    entity.id()
}

/// Spawn a completed, standing Power Station owned by `owner` on the
/// navigation cell holding `position`, with `amount` minerals.
pub fn spawn_power_station(app: &mut App, owner: Entity, position: Vec2, amount: u32) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind;
    let station = PowerStation {
        amount,
        ..PowerStation::with_tuning(app.world().resource::<Tuning>())
    };
    app.world_mut()
        .spawn((
            station,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            PlannedKind::PowerStation.footprint_transform(position.extend(0.0)),
        ))
        .id()
}

/// Spawn a completed, standing Filament owned by `owner` on the navigation
/// cell holding `position`.
pub fn spawn_filament(app: &mut App, owner: Entity, position: Vec2) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind;
    app.world_mut()
        .spawn((
            Filament,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Filament),
            PlannedKind::Filament.footprint_transform(position.extend(0.0)),
        ))
        .id()
}

/// Spawn `owner`'s Root: a completed, full Power Station on the navigation
/// cell holding `position`.
pub fn spawn_root(app: &mut App, owner: Entity, position: Vec2) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{PlannedKind, Root};
    let tuning = app.world().resource::<Tuning>();
    let (station, condition) = (
        PowerStation::full(tuning),
        Structure::with_tuning(StructureKind::Root, tuning),
    );
    app.world_mut()
        .spawn((
            Root,
            station,
            condition,
            OwnerSwarm(owner),
            PlannedKind::PowerStation.footprint_transform(position.extend(0.0)),
        ))
        .id()
}

/// `sim_app` + Power Networks, held ground and Filament planning, so Roots
/// and Filaments hold ground and claims have an Objective.
pub fn sim_app_with_held_ground() -> App {
    let mut app = sim_app();
    app.add_plugins(top_down_2d_rts_prototype_nano_swarm::nanobot::PowerPlugin);
    app
}

/// The Root and Filaments that [`hold_cells`] spawned, with each Filament
/// under the Intent Grid cell it stands in.
pub struct HeldCellsFixture {
    pub owner: Entity,
    pub root: Entity,
    pub filaments: std::collections::HashMap<IVec2, Vec<Entity>>,
}

impl HeldCellsFixture {
    /// Remove the Filaments standing in `cell`, so it is no longer held and
    /// the cells beyond it are cut off.
    pub fn release(&mut self, app: &mut App, cell: IVec2) {
        for filament in self.filaments.remove(&cell).unwrap_or_default() {
            app.world_mut().despawn(filament);
        }
    }

    /// Lay Filaments from the centre of held `from` to the centre of `to`,
    /// which shares an edge with it, so the owner holds `to` as well.
    pub fn extend(&mut self, app: &mut App, from: IVec2, to: IVec2) {
        assert_eq!((to - from).abs().element_sum(), 1, "cells share an edge");
        self.lay(app, nav_centre(from), nav_centre(to));
    }

    fn lay(&mut self, app: &mut App, from: IVec2, to: IVec2) {
        use top_down_2d_rts_prototype_nano_swarm::nanobot::{nav_cell_center, world_to_cell};
        let step = (to - from).signum();
        let mut nav = from;
        while nav != to {
            nav += step;
            let position = nav_cell_center(nav);
            let filament = spawn_filament(app, self.owner, position);
            self.filaments
                .entry(world_to_cell(position))
                .or_default()
                .push(filament);
        }
    }
}

/// The navigation cell at the centre of Intent Grid `cell`.
fn nav_centre(cell: IVec2) -> IVec2 {
    use top_down_2d_rts_prototype_nano_swarm::navigation::CELL_WIDTH;
    (cell_world_center(cell) / CELL_WIDTH).floor().as_ivec2()
}

/// Spawn `owner`'s Root in `cells[0]`, below the cell's centre, and Filaments
/// along straight lines from it to that centre and between the centres of
/// edge-sharing cells, so `owner` holds every cell of `cells` as live ground
/// from the next published held ground. Each cell must share an edge with an
/// earlier one.
pub fn hold_cells(app: &mut App, owner: Entity, cells: &[IVec2]) -> HeldCellsFixture {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::nav_cell_center;
    let root_nav = nav_centre(cells[0]) - IVec2::new(0, 3);
    let mut fixture = HeldCellsFixture {
        owner,
        root: spawn_root(app, owner, nav_cell_center(root_nav)),
        filaments: std::collections::HashMap::new(),
    };
    fixture.lay(app, root_nav, nav_centre(cells[0]));
    for (index, &cell) in cells.iter().enumerate().skip(1) {
        let parent = cells[..index]
            .iter()
            .copied()
            .find(|parent| (cell - *parent).abs().element_sum() == 1)
            .expect("each held cell shares an edge with an earlier one");
        fixture.extend(app, parent, cell);
    }
    fixture
}

/// Paint `swarm`'s Defend claim on each of `cells`.
pub fn claim_cells(app: &mut App, swarm: SwarmId, cells: impl IntoIterator<Item = IVec2>) {
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    for cell in cells {
        grid.paint(cell, IntentKind::Defend, swarm);
    }
}

/// Hold intent cell `cell` for `owner` without laying the Filaments that
/// would reach it: a Root stands in the cell, one navigation cell in from its
/// south-west corner. Test scaffolding only: a swarm has one Root, and held
/// ground is current once a tick has run.
pub fn hold_cell(app: &mut App, owner: Entity, cell: IVec2) -> Entity {
    use top_down_2d_rts_prototype_nano_swarm::{
        ZONE_BLOCK_SIZE, nanobot::nav_cell_center, navigation::CELL_WIDTH,
    };
    let corner = (cell.as_vec2() * ZONE_BLOCK_SIZE / CELL_WIDTH)
        .ceil()
        .as_ivec2();
    spawn_root(app, owner, nav_cell_center(corner + IVec2::ONE))
}
