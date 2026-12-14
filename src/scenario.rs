//! Authored default scenario for `cargo run`.
//!
//! Rotationally symmetric rock terrain shelters two economies and separates
//! a direct central approach from longer mineral-bearing flanks.

use bevy::{math::vec3, prelude::*};

use crate::{
    GAMEPLAY_SPRITE_Z,
    ai::{AiStateComponent, get_world_from_zone},
    ai_battle::{AiBattleConfig, AiBattleLayout},
    building::{Minerals, ProcessingFacility},
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Commitment, Health, Nanobot, NanobotBundle, NanobotType, OpponentSwarm, OwnerSwarm,
        PlannedKind, ProductionFacility, StrategicController, Swarm, SwarmBundle, SwarmId,
        SwarmMember, VelocityComponent,
    },
    reachability::{
        IntentWriteAction, ReachabilitySetupError, SwarmReachabilityMap, apply_reachable_intent,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    strategic_runtime::{ControllerTelemetry, DefaultController},
    structure_sprites::{POWER_STATION_TEXTURE, PRODUCTION_FACILITY_TEXTURE, StructureVisual},
};

mod layout;
mod map;
pub use layout::LayoutSetup;
pub use map::default_rock_geometry;
pub(crate) use map::{clamp_to_map, map_bounds, map_floor_mesh, rock_surface_mesh};

pub const PLAYER_CELL: IVec2 = IVec2::new(0, 0);
pub const PLAYER_BUILD_FLANK_CELL: IVec2 = IVec2::new(0, 1);
pub const PLAYER_DEFEND_CELL: IVec2 = IVec2::new(1, 1);
pub const PLAYER_DEPOSIT_CELL: IVec2 = IVec2::new(-1, -1);
pub const OPPONENT_CELL: IVec2 = IVec2::new(24, 24);
pub const OPPONENT_BUILD_FLANK_CELL: IVec2 = IVec2::new(24, 23);
pub const OPPONENT_DEFEND_CELL: IVec2 = IVec2::new(23, 23);
pub const OPPONENT_DEPOSIT_CELL: IVec2 = IVec2::new(25, 25);
pub const NEUTRAL_DEPOSIT_CELLS: [IVec2; 4] = [
    IVec2::new(0, 7),
    IVec2::new(24, 17),
    IVec2::new(6, 18),
    IVec2::new(18, 6),
];

/// Keeps the seed facility visibly separate from seed nanobots while remaining
/// close enough for the initial Worker crew to maintain it.
pub const SEED_FACILITY_OFFSET: Vec2 = Vec2::new(160.0, 0.0);
pub const OPPONENT_FACILITY_OFFSET: Vec2 = Vec2::new(-160.0, 0.0);

pub const PLAYER_START_WORKERS: u32 = 4;
pub const PLAYER_START_HAULERS: u32 = 2;
pub const PLAYER_START_DEFENDERS: u32 = 3;
pub const OPPONENT_START_WORKERS: u32 = 4;
pub const OPPONENT_START_HAULERS: u32 = 2;
pub const OPPONENT_START_DEFENDERS: u32 = 3;

pub const STARTING_DEPOSIT_AMOUNT: u32 = 72_000;
pub const STARTING_WORK_RADIUS: f32 = 64.0;

pub fn cell_origin(cell: IVec2) -> Vec2 {
    get_world_from_zone(cell)
}

pub fn paint_default_player_intent(
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
) -> Result<(), ReachabilitySetupError> {
    paint_initial_intents(
        grid,
        reachability,
        SwarmId::PLAYER,
        &[
            (PLAYER_DEPOSIT_CELL, IntentKind::Gather),
            (PLAYER_CELL, IntentKind::Build),
            (PLAYER_BUILD_FLANK_CELL, IntentKind::Build),
            (PLAYER_DEFEND_CELL, IntentKind::Defend),
        ],
    )
}

/// Paint the default opponent's independent Gather, Build, and Defend orders.
pub fn paint_default_opponent_intent(
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
) -> Result<(), ReachabilitySetupError> {
    paint_initial_intents(
        grid,
        reachability,
        owner,
        &[
            (OPPONENT_DEPOSIT_CELL, IntentKind::Gather),
            (OPPONENT_CELL, IntentKind::Build),
            (OPPONENT_BUILD_FLANK_CELL, IntentKind::Build),
            (OPPONENT_DEFEND_CELL, IntentKind::Defend),
        ],
    )
}

fn paint_initial_intents(
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    intents: &[(IVec2, IntentKind)],
) -> Result<(), ReachabilitySetupError> {
    validate_initial_intents(grid, reachability, owner, intents)?;
    for &(cell, kind) in intents {
        paint_initial_intent(grid, reachability, owner, cell, kind)?;
    }
    Ok(())
}

fn validate_initial_intents(
    grid: &IntentGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    intents: &[(IVec2, IntentKind)],
) -> Result<(), ReachabilitySetupError> {
    for &(cell, _) in intents {
        if !reachability.contains(owner, cell, grid) {
            return Err(ReachabilitySetupError::UnreachableInitialIntent { owner, cell });
        }
    }
    Ok(())
}

fn paint_initial_intent(
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    cell: IVec2,
    kind: IntentKind,
) -> Result<(), ReachabilitySetupError> {
    apply_reachable_intent(
        grid,
        reachability,
        owner,
        cell,
        kind,
        IntentWriteAction::Paint,
    )
    .map(|_| ())
    .map_err(|_| ReachabilitySetupError::UnreachableInitialIntent { owner, cell })
}

fn paint_economy(
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    owner: SwarmId,
    home: IVec2,
    deposit: IVec2,
    direction: i32,
) -> Result<(), ReachabilitySetupError> {
    let intents = economy_initial_intents(home, deposit, direction);
    paint_initial_intents(grid, reachability, owner, &intents)
}

fn economy_initial_intents(
    home: IVec2,
    deposit: IVec2,
    direction: i32,
) -> [(IVec2, IntentKind); 4] {
    [
        (deposit, IntentKind::Gather),
        (home, IntentKind::Build),
        (home + IVec2::Y * direction, IntentKind::Build),
        (home + IVec2::ONE * direction, IntentKind::Defend),
    ]
}

fn spawn_player_scenario(
    commands: &mut Commands<'_, '_>,
    textures: &HomeTextures,
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    setup: LayoutSetup,
    tuning: &crate::tuning::Tuning,
) -> Result<(), ReachabilitySetupError> {
    paint_economy(
        grid,
        reachability,
        SwarmId::PLAYER,
        setup.home,
        setup.home_deposit,
        1,
    )?;

    let player_pos = cell_origin(setup.home);
    let facility_pos = player_pos + SEED_FACILITY_OFFSET;
    let deposit_pos = cell_origin(setup.home_deposit);

    let swarm = commands
        .spawn(SwarmBundle {
            swarm: Swarm {},
            swarm_id: SwarmId::PLAYER,
            transform: Transform::from_translation(player_pos.extend(0.0)),
            global_transform: GlobalTransform::default(),
            visibility: Visibility::default(),
        })
        .id();

    // Nanobots are top-level entities (issue #38 /
    // ADR-0004). The swarm's `Transform` is purely an
    // ownership / spawn-origin marker; nothing moves it
    // after spawn, and the bot systems read world
    // `Transform.translation` directly. Parented bots
    // would land at `local_destination + swarm_pos` --
    // the cell center + (256, 256) offset that drove
    // the original "top-right corner / bottom-left
    // structure" bug.
    spawn_seed_nanobots(
        commands,
        player_pos - Vec2::new(36.0, 0.0),
        -1.0,
        SwarmId::PLAYER,
        &[
            (NanobotType::Worker, PLAYER_START_WORKERS),
            (NanobotType::Hauler, PLAYER_START_HAULERS),
            (NanobotType::Defender, PLAYER_START_DEFENDERS),
        ],
        tuning,
    );

    spawn_deposit(commands, Some(swarm), deposit_pos);
    for cell in setup.neutral_deposits {
        spawn_deposit(commands, None, cell_origin(cell));
    }
    spawn_home_power(commands, swarm, facility_pos, -1.0, textures, tuning);
    Ok(())
}

/// Preserve the opponent-side deposit when the map has no opponent swarm.
pub fn spawn_sandbox_resources(commands: &mut Commands<'_, '_>) {
    spawn_deposit(commands, None, cell_origin(OPPONENT_DEPOSIT_CELL));
}

fn spawn_opponent_scenario(
    commands: &mut Commands<'_, '_>,
    textures: &HomeTextures,
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    opponent_swarm_id: SwarmId,
    setup: LayoutSetup,
    tuning: &crate::tuning::Tuning,
) -> Result<(), ReachabilitySetupError> {
    let home = LayoutSetup::opposite(setup.home);
    let deposit = LayoutSetup::opposite(setup.home_deposit);
    paint_economy(grid, reachability, opponent_swarm_id, home, deposit, -1)?;

    let opponent_pos = cell_origin(home);
    let facility_pos = opponent_pos + OPPONENT_FACILITY_OFFSET;
    let deposit_pos = cell_origin(deposit);

    let opponent = commands
        .spawn((
            Swarm {},
            OpponentSwarm {},
            opponent_swarm_id,
            Transform::from_translation(opponent_pos.extend(0.0)),
            GlobalTransform::default(),
            Visibility::default(),
        ))
        .id();

    // Opponent seed nanobots are top-level (issue #38 /
    // ADR-0004); see the player seed comment for the
    // rationale. The same half-cell offset broke the
    // opponent economy in `cargo run` while the test
    // helper, which spawns top-level, hid the bug.
    spawn_seed_nanobots(
        commands,
        opponent_pos + Vec2::new(36.0, 0.0),
        1.0,
        opponent_swarm_id,
        &[
            (NanobotType::Worker, OPPONENT_START_WORKERS),
            (NanobotType::Hauler, OPPONENT_START_HAULERS),
            (NanobotType::Defender, OPPONENT_START_DEFENDERS),
        ],
        tuning,
    );

    spawn_deposit(commands, Some(opponent), deposit_pos);
    spawn_home_power(commands, opponent, facility_pos, 1.0, textures, tuning);
    Ok(())
}

/// Spawn the seed nanobots described by `seeds` as top-level
/// entities in a body-clear formation beside `world_pos`. Each bot carries a `Transform` whose
/// `translation` is the world position the rest of the simulation
/// reads (issue #38 / ADR-0004). The owning swarm is recorded on
/// each bot via `SwarmMember(swarm_id)`; the swarm's own
/// `Transform` is kept as a spawn-origin / ownership marker and is
/// not moved after this call.
fn spawn_seed_nanobots(
    commands: &mut Commands<'_, '_>,
    world_pos: Vec2,
    outward: f32,
    swarm_id: SwarmId,
    seeds: &[(NanobotType, u32)],
    tuning: &crate::tuning::Tuning,
) {
    let mut index = 0;
    for (kind, count) in seeds {
        for _ in 0..*count {
            let position = world_pos
                + Vec2::new(
                    outward * (index % 3) as f32 * 72.0,
                    -outward * ((index / 3) as f32 * 72.0 - 72.0),
                );
            index += 1;
            commands.spawn((
                NanobotBundle {
                    nanobot: Nanobot {},
                    nanobot_type: *kind,
                    velocity: VelocityComponent::default(),
                    ai_state: AiStateComponent::new(),
                    health: Health::with_tuning(tuning),
                    swarm_member: SwarmMember::new(swarm_id),
                },
                Commitment::Idle,
                Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
            ));
        }
    }
}

fn spawn_deposit(commands: &mut Commands<'_, '_>, owner: Option<Entity>, world_pos: Vec2) {
    let mut entity = commands.spawn((
        Minerals {},
        ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: STARTING_DEPOSIT_AMOUNT,
            capacity: STARTING_DEPOSIT_AMOUNT,
            radius: STARTING_WORK_RADIUS,
        },
        (
            Transform::from_translation(vec3(world_pos.x, world_pos.y, GAMEPLAY_SPRITE_Z))
                .with_scale(vec3(2., 2., 1.)),
        ),
    ));
    if let Some(owner) = owner {
        entity.insert(OwnerSwarm(owner));
    }
}

struct HomeTextures {
    facility: Handle<Image>,
    power_station: Handle<Image>,
}

/// Spawn the home Production Facility and the swarm's Root, a full Power
/// Station edge-adjacent to its footprint on the side `vertical` points to.
fn spawn_home_power(
    commands: &mut Commands<'_, '_>,
    owner: Entity,
    facility_pos: Vec2,
    vertical: f32,
    textures: &HomeTextures,
    tuning: &crate::tuning::Tuning,
) {
    let facility =
        spawn_production_facility(commands, owner, facility_pos, &textures.facility, tuning);
    let station_offset = PlannedKind::ProductionFacility.footprint_half_extent()
        + PlannedKind::PowerStation.footprint_half_extent();
    let station = PlannedKind::PowerStation.footprint_transform(
        (facility.translation.truncate() + Vec2::Y * vertical * station_offset)
            .extend(GAMEPLAY_SPRITE_Z),
    );
    let buffer = crate::nanobot::PowerStation::full(tuning);
    commands.spawn((
        crate::nanobot::Root,
        buffer,
        OwnerSwarm(owner),
        StructureVisual::completed(PlannedKind::PowerStation)
            .components(textures.power_station.clone(), station),
    ));
    commands.queue(move |world: &mut World| {
        let swarm = *world.get::<SwarmId>(owner).expect("home station owner");
        if let Some(mut ledger) = world.get_resource_mut::<ResourceLedger>() {
            ledger.add_for(swarm, buffer.kind, buffer.amount);
        }
    });
}

fn spawn_production_facility(
    commands: &mut Commands<'_, '_>,
    owner: Entity,
    world_pos: Vec2,
    texture: &Handle<Image>,
    tuning: &crate::tuning::Tuning,
) -> Transform {
    let transform =
        PlannedKind::ProductionFacility.footprint_transform(world_pos.extend(GAMEPLAY_SPRITE_Z));
    commands.spawn((
        ProductionFacility::with_tuning(tuning),
        ProcessingFacility {},
        OwnerSwarm(owner),
        StructureVisual::completed(PlannedKind::ProductionFacility)
            .components(texture.clone(), transform),
    ));
    transform
}

/// Authored setup and session policy stay together in the scenario definition.
pub struct ScenarioDefinition {
    pub rules: crate::session::SessionRules,
    opponent: bool,
    automatic_player: bool,
}

impl crate::scenario_selection::Scenario {
    pub fn definition(self) -> ScenarioDefinition {
        use crate::session::{OutcomeMode, SessionRules};
        match self {
            Self::Standard => ScenarioDefinition {
                rules: SessionRules::default(),
                opponent: true,
                automatic_player: false,
            },
            Self::Sandbox => ScenarioDefinition {
                rules: SessionRules {
                    scenario_name: "sandbox",
                    outcomes: OutcomeMode::Disabled,
                    ..default()
                },
                opponent: false,
                automatic_player: false,
            },
            Self::AiBattle => ScenarioDefinition {
                rules: SessionRules {
                    scenario_name: "ai_battle",
                    player_swarm: None,
                    outcomes: OutcomeMode::SwarmRelative,
                    record_statistics: true,
                },
                opponent: true,
                automatic_player: true,
            },
        }
    }
}

pub struct ScenarioPlugin;
impl Plugin for ScenarioPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::scenario_selection::ScenarioSelection>()
            .init_resource::<crate::session::SessionRules>()
            .init_resource::<crate::session::SimulationSeed>()
            .init_resource::<AiBattleConfig>()
            .init_resource::<crate::tuning::Tuning>()
            .add_systems(PreStartup, configure_session)
            .add_systems(
                PostStartup,
                configure_controllers.run_if(not(resource_exists::<
                    crate::session_lifecycle::SessionGeneration,
                >)),
            );
    }
}

fn configure_session(
    selection: Res<crate::scenario_selection::ScenarioSelection>,
    mut rules: ResMut<crate::session::SessionRules>,
) {
    *rules = session_rules(selection.current);
}

pub(crate) fn session_rules(
    scenario: crate::scenario_selection::Scenario,
) -> crate::session::SessionRules {
    scenario.definition().rules
}

pub(crate) fn scenario_layout(
    scenario: crate::scenario_selection::Scenario,
    ai_battle_layout: AiBattleLayout,
) -> LayoutSetup {
    LayoutSetup::for_layout(
        if scenario == crate::scenario_selection::Scenario::AiBattle {
            ai_battle_layout
        } else {
            AiBattleLayout::Standard
        },
    )
}

pub fn spawn_selected_scenario(
    scenario: crate::scenario_selection::Scenario,
    commands: &mut Commands<'_, '_>,
    assets: Option<&AssetServer>,
    grid: &mut IntentGrid,
    mut ids: ResMut<crate::nanobot::OpponentSwarmIdAlloc>,
    layout: AiBattleLayout,
    tuning: &crate::tuning::Tuning,
) -> Result<SwarmReachabilityMap, ReachabilitySetupError> {
    let setup = scenario_layout(scenario, layout);
    let opponent = scenario.definition().opponent.then(|| ids.next());
    let terrain = default_rock_geometry();
    let mut homes = vec![(SwarmId::PLAYER, cell_origin(setup.home))];
    if let Some(opponent) = opponent {
        homes.push((opponent, cell_origin(LayoutSetup::opposite(setup.home))));
    }
    let reachability = SwarmReachabilityMap::new(
        grid,
        terrain
            .iter()
            .map(|(rock, transform)| rock.obstacle(transform)),
        homes,
    )?;
    let player_intents = economy_initial_intents(setup.home, setup.home_deposit, 1);
    validate_initial_intents(grid, &reachability, SwarmId::PLAYER, &player_intents)?;
    if let Some(opponent) = opponent {
        let opponent_intents = economy_initial_intents(
            LayoutSetup::opposite(setup.home),
            LayoutSetup::opposite(setup.home_deposit),
            -1,
        );
        validate_initial_intents(grid, &reachability, opponent, &opponent_intents)?;
    }
    if let Some(opponent) = opponent {
        assert_eq!(
            ids.allocate(),
            opponent,
            "an opponent id reservation must remain stable until scenario commit"
        );
    }
    map::spawn_terrain_geometry(commands, terrain);
    let textures = HomeTextures {
        facility: assets
            .map(|assets| assets.load(PRODUCTION_FACILITY_TEXTURE))
            .unwrap_or_default(),
        power_station: assets
            .map(|assets| assets.load(POWER_STATION_TEXTURE))
            .unwrap_or_default(),
    };
    spawn_player_scenario(commands, &textures, grid, &reachability, setup, tuning)?;
    if scenario.definition().opponent {
        spawn_opponent_scenario(
            commands,
            &textures,
            grid,
            &reachability,
            opponent.expect("opponent scenario allocated an opponent swarm"),
            setup,
            tuning,
        )?;
    } else {
        spawn_sandbox_resources(commands);
    }
    Ok(reachability)
}

/// Give every automatically controlled swarm its controller.
#[allow(clippy::too_many_arguments)]
pub(crate) fn configure_controllers(
    mut commands: Commands,
    selection: Res<crate::scenario_selection::ScenarioSelection>,
    default: Option<Res<DefaultController>>,
    seed: Res<crate::session::SimulationSeed>,
    generation: Option<Res<crate::session_lifecycle::SessionGeneration>>,
    tuning: Res<crate::tuning::Tuning>,
    mut telemetry: Option<ResMut<ControllerTelemetry>>,
    swarms: Query<(Entity, &SwarmId, Has<OpponentSwarm>), With<Swarm>>,
) {
    let automatic_player = selection.current.definition().automatic_player;
    for (entity, &id, opponent) in &swarms {
        if opponent || automatic_player {
            let kind = default.as_ref().map(|default| default.0.clone());
            let seed = seed
                .0
                .wrapping_add(generation.as_ref().map_or(0, |g| g.0) << 8);
            let controller = StrategicController::new(id, kind.unwrap_or_default(), seed);
            if let Some(telemetry) = telemetry.as_deref_mut() {
                telemetry.check_balance(&controller, &tuning);
            }
            commands.entity(entity).insert(controller);
        }
    }
}

#[cfg(test)]
mod tests {
    use approx::assert_abs_diff_eq;

    use super::*;
    use crate::navigation::Obstacle;

    fn default_reachability(
        grid: &IntentGrid,
        homes: impl IntoIterator<Item = (SwarmId, IVec2)>,
    ) -> SwarmReachabilityMap {
        SwarmReachabilityMap::new(
            grid,
            default_rock_geometry()
                .into_iter()
                .map(|(rock, transform)| rock.obstacle(&transform)),
            homes
                .into_iter()
                .map(|(owner, home)| (owner, cell_origin(home))),
        )
        .unwrap()
    }

    #[test]
    fn invalid_initial_intent_leaves_the_grid_unchanged() {
        let mut grid = IntentGrid::new(8, 8);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::ZERO,
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
        )
        .unwrap();

        let result = paint_initial_intents(
            &mut grid,
            &reachability,
            SwarmId::PLAYER,
            &[
                (IVec2::new(-1, 0), IntentKind::Gather),
                (IVec2::new(1, 0), IntentKind::Build),
            ],
        );

        assert_eq!(
            result,
            Err(ReachabilitySetupError::UnreachableInitialIntent {
                owner: SwarmId::PLAYER,
                cell: IVec2::new(1, 0),
            })
        );
        assert!(grid.iter_active_cells().next().is_none());
    }

    #[test]
    fn default_player_intent_prepaints_gather_build_and_defend() {
        let mut grid = IntentGrid::new(64, 64);
        let reachability = default_reachability(&grid, [(SwarmId::PLAYER, PLAYER_CELL)]);
        paint_default_player_intent(&mut grid, &reachability).unwrap();

        let deposit_cell = grid.cell(PLAYER_DEPOSIT_CELL).unwrap();
        assert!(deposit_cell.has(IntentKind::Gather));
        assert!(!deposit_cell.has(IntentKind::Corridor));

        let facility_cell = grid.cell(PLAYER_CELL).unwrap();
        assert!(facility_cell.has(IntentKind::Build));
        assert!(!facility_cell.has(IntentKind::Corridor));

        assert!(
            grid.cell(PLAYER_BUILD_FLANK_CELL)
                .unwrap()
                .has(IntentKind::Build)
        );
        assert!(
            !grid
                .cell(PLAYER_BUILD_FLANK_CELL)
                .unwrap()
                .has(IntentKind::Defend)
        );
        assert!(
            !grid.cell(IVec2::new(1, 0)).unwrap().has(IntentKind::Defend),
            "removed player Defender flank cell must stay unpainted"
        );

        // Defend is prepainted on its own cell, distinct from
        // the facility's Build cell (see PLAYER_DEFEND_CELL).
        let defend_cell = grid.cell(PLAYER_DEFEND_CELL).unwrap();
        assert!(defend_cell.has(IntentKind::Defend));
        assert!(!defend_cell.has(IntentKind::Corridor));
    }

    #[test]
    fn default_player_intent_is_owned_by_player_swarm() {
        // The default player intent is the visible end of the
        // per-swarm ownership contract: an opponent worker
        // wandering into range must not see this cell as a
        // free gather cell. The owner stamp on the
        // prepainted cell is what enforces that.
        let mut grid = IntentGrid::new(64, 64);
        let reachability = default_reachability(&grid, [(SwarmId::PLAYER, PLAYER_CELL)]);
        paint_default_player_intent(&mut grid, &reachability).unwrap();

        let cell = grid.cell(PLAYER_DEPOSIT_CELL).unwrap();
        assert_eq!(
            cell.owners(IntentKind::Gather).collect::<Vec<_>>(),
            vec![SwarmId::PLAYER],
            "default player gather cell must be owned by SwarmId::PLAYER"
        );
        assert!(cell.has_owned(IntentKind::Gather, SwarmId::PLAYER));
        assert!(
            !cell.has_owned(IntentKind::Gather, SwarmId(1)),
            "opponent workers must NOT see the default player gather cell"
        );

        let facility_cell = grid.cell(PLAYER_CELL).unwrap();
        assert_eq!(
            facility_cell.owners(IntentKind::Build).collect::<Vec<_>>(),
            vec![SwarmId::PLAYER]
        );
        assert!(facility_cell.has_owned(IntentKind::Build, SwarmId::PLAYER));
        assert!(
            !facility_cell.has_owned(IntentKind::Build, SwarmId(1)),
            "opponent workers must NOT see default player Build intent"
        );

        let defend_cell = grid.cell(PLAYER_DEFEND_CELL).unwrap();
        assert_eq!(
            defend_cell.owners(IntentKind::Defend).collect::<Vec<_>>(),
            vec![SwarmId::PLAYER]
        );
        assert!(defend_cell.has_owned(IntentKind::Defend, SwarmId::PLAYER));
        assert!(
            !defend_cell.has_owned(IntentKind::Defend, SwarmId(1)),
            "opponent workers must NOT see default player Defend intent"
        );
    }

    #[test]
    fn default_opponent_intent_prepaints_gather_build_and_defend() {
        let mut grid = IntentGrid::new(64, 64);
        let opponent_id = SwarmId(7);
        let reachability = default_reachability(&grid, [(opponent_id, OPPONENT_CELL)]);
        paint_default_opponent_intent(&mut grid, &reachability, opponent_id).unwrap();

        let gather_cell = grid.cell(OPPONENT_DEPOSIT_CELL).unwrap();
        assert!(gather_cell.has(IntentKind::Gather));
        assert_eq!(
            gather_cell.owners(IntentKind::Gather).collect::<Vec<_>>(),
            vec![opponent_id]
        );

        let facility_cell = grid.cell(OPPONENT_CELL).unwrap();
        assert!(facility_cell.has(IntentKind::Build));
        assert_eq!(
            facility_cell.owners(IntentKind::Build).collect::<Vec<_>>(),
            vec![opponent_id]
        );

        let defend_cell = grid.cell(OPPONENT_DEFEND_CELL).unwrap();
        assert!(defend_cell.has(IntentKind::Defend));
        assert_eq!(
            defend_cell.owners(IntentKind::Defend).collect::<Vec<_>>(),
            vec![opponent_id]
        );
        assert_eq!(
            grid.cell(OPPONENT_BUILD_FLANK_CELL)
                .unwrap()
                .owners(IntentKind::Build)
                .collect::<Vec<_>>(),
            vec![opponent_id]
        );
        assert!(
            !grid
                .cell(OPPONENT_BUILD_FLANK_CELL)
                .unwrap()
                .has(IntentKind::Defend)
        );
        assert!(
            !grid
                .cell(IVec2::new(2, -1))
                .unwrap()
                .has(IntentKind::Defend),
            "removed opponent Defender flank cell must stay unpainted"
        );
    }

    #[test]
    fn default_scenario_assets_keep_the_authored_starting_layout() {
        let player_origin = cell_origin(PLAYER_CELL);
        let opponent_origin = cell_origin(OPPONENT_CELL);
        let player_facility = player_origin + SEED_FACILITY_OFFSET;
        let opponent_facility = opponent_origin + OPPONENT_FACILITY_OFFSET;

        assert_eq!(crate::nanobot::world_to_cell(player_facility), PLAYER_CELL);
        assert_eq!(
            crate::nanobot::world_to_cell(opponent_facility),
            OPPONENT_CELL
        );
        assert_abs_diff_eq!(player_facility.x - player_origin.x, 160.0, epsilon = 0.01);
        assert_abs_diff_eq!(player_facility.y, player_origin.y, epsilon = 0.01);
        assert_abs_diff_eq!(
            opponent_facility.x - opponent_origin.x,
            -160.0,
            epsilon = 0.01
        );
        assert_abs_diff_eq!(opponent_facility.y, opponent_origin.y, epsilon = 0.01);

        let player_deposit = cell_origin(PLAYER_DEPOSIT_CELL);
        let opponent_deposit = cell_origin(OPPONENT_DEPOSIT_CELL);
        assert_abs_diff_eq!(
            player_deposit.x - player_origin.x,
            -crate::ZONE_BLOCK_SIZE,
            epsilon = 0.01
        );
        assert_abs_diff_eq!(
            player_deposit.y - player_origin.y,
            -crate::ZONE_BLOCK_SIZE,
            epsilon = 0.01
        );
        assert_abs_diff_eq!(
            opponent_deposit.x - opponent_origin.x,
            crate::ZONE_BLOCK_SIZE,
            epsilon = 0.01
        );
        assert_abs_diff_eq!(
            opponent_deposit.y - opponent_origin.y,
            crate::ZONE_BLOCK_SIZE,
            epsilon = 0.01
        );
    }
}
