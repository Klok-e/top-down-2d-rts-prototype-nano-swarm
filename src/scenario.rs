//! Authored default scenario for `cargo run`.
//!
//! Rotationally symmetric rock terrain shelters two economies and separates
//! a direct central approach from longer mineral-bearing flanks.

use std::collections::HashSet;

use bevy::{math::vec3, prelude::*};

use crate::{
    GAMEPLAY_SPRITE_Z,
    ai::{AiStateComponent, get_world_from_zone},
    ai_battle::{AiBattleConfig, AiBattleLayout},
    building::{Minerals, ProcessingFacility},
    intent::{IntentGrid, IntentKind},
    nanobot::{
        Commitment, Filament, Health, Nanobot, NanobotBundle, NanobotType, OpponentSwarm,
        OwnerSwarm, PlannedKind, ProductionFacility, StrategicController, Structure, StructureKind,
        Swarm, SwarmBundle, SwarmId, SwarmMember, VelocityComponent, footprint_cells,
        nav_cell_center, starting_filaments,
    },
    navigation::Obstacle,
    reachability::{
        IntentWriteAction, ReachabilitySetupError, SwarmReachabilityMap, apply_reachable_intent,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    strategic_runtime::{ControllerKind, ControllerTelemetry, DefaultController, OutsideOpponent},
    structure_sprites::{POWER_STATION_TEXTURE, PRODUCTION_FACILITY_TEXTURE, StructureVisual},
};

mod layout;
mod map;
pub use layout::LayoutSetup;
pub use map::default_rock_geometry;
pub(crate) use map::{clamp_to_map, map_bounds, map_floor_mesh, rock_surface_mesh};

pub const PLAYER_CELL: IVec2 = IVec2::new(0, 0);
pub const PLAYER_BUILD_FLANK_CELL: IVec2 = IVec2::new(0, 1);
pub const PLAYER_DEPOSIT_CELL: IVec2 = IVec2::new(-1, -1);
pub const OPPONENT_CELL: IVec2 = IVec2::new(24, 24);
pub const OPPONENT_BUILD_FLANK_CELL: IVec2 = IVec2::new(24, 23);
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

/// A swarm's authored start: its cells, its home structures, and the
/// Filaments that run from home to its home deposit's cell.
struct HomeStart {
    home: IVec2,
    deposit: IVec2,
    /// The second cell that starts with Build paint.
    flank: IVec2,
    /// The cell sharing an edge with both the home cell and the home
    /// deposit's cell that needs fewer starting Filaments.
    link: IVec2,
    facility: Transform,
    station: Transform,
    /// Navigation cells of the starting Filaments.
    filaments: Vec<IVec2>,
}

impl HomeStart {
    /// The start of the swarm at `home` whose flank lies `direction` rows
    /// away, around `rocks`.
    fn new(home: IVec2, deposit: IVec2, direction: i32, rocks: &[Obstacle]) -> Self {
        let facility_offset = if direction > 0 {
            SEED_FACILITY_OFFSET
        } else {
            OPPONENT_FACILITY_OFFSET
        };
        let facility = PlannedKind::ProductionFacility
            .footprint_transform((cell_origin(home) + facility_offset).extend(GAMEPLAY_SPRITE_Z));
        // The station shares the facility's footprint edge on the side away from
        // the flank.
        let station_offset = PlannedKind::ProductionFacility.footprint_half_extent()
            + PlannedKind::PowerStation.footprint_half_extent();
        let station = PlannedKind::PowerStation.footprint_transform(
            (facility.translation.truncate() - Vec2::Y * direction as f32 * station_offset)
                .extend(GAMEPLAY_SPRITE_Z),
        );
        let station_cells = footprint_cells(&station).collect::<Vec<_>>();
        let occupied = footprint_cells(&facility)
            .chain(station_cells.iter().copied())
            .collect::<HashSet<_>>();
        let terrain = rocks
            .iter()
            .copied()
            .chain([Obstacle::deposit(
                cell_origin(deposit),
                STARTING_WORK_RADIUS,
            )])
            .collect::<Vec<_>>();
        let (link, filaments) = [IVec2::new(deposit.x, home.y), IVec2::new(home.x, deposit.y)]
            .into_iter()
            .filter_map(|link| {
                let filaments =
                    starting_filaments(&occupied, &terrain, &station_cells, [home, link, deposit])?;
                Some((link, filaments))
            })
            .min_by_key(|(link, filaments)| (filaments.len(), link.y, link.x))
            .expect("starting Filaments run from home to the home deposit's cell");
        Self {
            home,
            deposit,
            flank: home + IVec2::Y * direction,
            link,
            facility,
            station,
            filaments,
        }
    }

    fn intents(&self) -> [(IVec2, IntentKind); 7] {
        let mut intents = [
            (self.deposit, IntentKind::Gather),
            (self.home, IntentKind::Build),
            (self.flank, IntentKind::Build),
            (self.home, IntentKind::Defend),
            (self.link, IntentKind::Defend),
            (self.deposit, IntentKind::Defend),
            (self.flank, IntentKind::Defend),
        ];
        intents.sort_by_key(|(cell, _)| (cell.y, cell.x));
        intents
    }
}

fn spawn_player_scenario(
    commands: &mut Commands<'_, '_>,
    textures: &HomeTextures,
    grid: &mut IntentGrid,
    reachability: &SwarmReachabilityMap,
    (setup, start): (LayoutSetup, &HomeStart),
    tuning: &crate::tuning::Tuning,
) -> Result<(), ReachabilitySetupError> {
    paint_initial_intents(grid, reachability, SwarmId::PLAYER, &start.intents())?;

    let player_pos = cell_origin(setup.home);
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
    spawn_home_structures(commands, swarm, start, textures, tuning);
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
    start: &HomeStart,
    tuning: &crate::tuning::Tuning,
) -> Result<(), ReachabilitySetupError> {
    paint_initial_intents(grid, reachability, opponent_swarm_id, &start.intents())?;

    let opponent_pos = cell_origin(start.home);
    let deposit_pos = cell_origin(start.deposit);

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
    spawn_home_structures(commands, opponent, start, textures, tuning);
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

/// Spawn the home Production Facility, a full Power Station sharing an edge
/// with it, and the starting Filaments. Starting structures are free.
fn spawn_home_structures(
    commands: &mut Commands<'_, '_>,
    owner: Entity,
    start: &HomeStart,
    textures: &HomeTextures,
    tuning: &crate::tuning::Tuning,
) {
    commands.spawn((
        ProductionFacility::with_tuning(tuning),
        ProcessingFacility {},
        OwnerSwarm(owner),
        StructureVisual::completed(PlannedKind::ProductionFacility)
            .components(textures.facility.clone(), start.facility),
    ));
    let buffer = crate::nanobot::PowerStation::full(tuning);
    commands.spawn((
        buffer,
        OwnerSwarm(owner),
        StructureVisual::completed(PlannedKind::PowerStation)
            .components(textures.power_station.clone(), start.station),
    ));
    for &cell in &start.filaments {
        commands.spawn((
            Filament,
            OwnerSwarm(owner),
            Structure::with_tuning(StructureKind::Filament, tuning),
            PlannedKind::Filament
                .footprint_transform(nav_cell_center(cell).extend(GAMEPLAY_SPRITE_Z)),
            Visibility::default(),
        ));
    }
    commands.queue(move |world: &mut World| {
        let swarm = *world.get::<SwarmId>(owner).expect("home station owner");
        if let Some(mut ledger) = world.get_resource_mut::<ResourceLedger>() {
            ledger.add_for(swarm, buffer.kind, buffer.amount);
        }
    });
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
    let rocks = terrain
        .iter()
        .map(|(rock, transform)| rock.obstacle(transform))
        .collect::<Vec<_>>();
    let player_start = HomeStart::new(setup.home, setup.home_deposit, 1, &rocks);
    let opponent_start = HomeStart::new(
        LayoutSetup::opposite(setup.home),
        LayoutSetup::opposite(setup.home_deposit),
        -1,
        &rocks,
    );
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
    validate_initial_intents(
        grid,
        &reachability,
        SwarmId::PLAYER,
        &player_start.intents(),
    )?;
    if let Some(opponent) = opponent {
        validate_initial_intents(grid, &reachability, opponent, &opponent_start.intents())?;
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
    spawn_player_scenario(
        commands,
        &textures,
        grid,
        &reachability,
        (setup, &player_start),
        tuning,
    )?;
    if scenario.definition().opponent {
        spawn_opponent_scenario(
            commands,
            &textures,
            grid,
            &reachability,
            opponent.expect("opponent scenario allocated an opponent swarm"),
            &opponent_start,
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
    outside: Option<Res<OutsideOpponent>>,
    seed: Res<crate::session::SimulationSeed>,
    generation: Option<Res<crate::session_lifecycle::SessionGeneration>>,
    tuning: Res<crate::tuning::Tuning>,
    mut telemetry: Option<ResMut<ControllerTelemetry>>,
    swarms: Query<(Entity, &SwarmId, Has<OpponentSwarm>), With<Swarm>>,
) {
    let automatic_player = selection.current.definition().automatic_player;
    let outside_opponent =
        outside.is_some() && selection.current == crate::scenario_selection::Scenario::Standard;
    for (entity, &id, opponent) in &swarms {
        if opponent || automatic_player {
            let kind = if opponent && outside_opponent {
                Some(ControllerKind::Outside)
            } else {
                default.as_ref().map(|default| default.0.clone())
            };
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

    /// The Standard map's link cells, which its layout chooses: each swarm's
    /// starting Filaments run through one from the home cell to the home
    /// deposit's cell.
    const PLAYER_LINK_CELL: IVec2 = IVec2::new(0, -1);
    const OPPONENT_LINK_CELL: IVec2 = IVec2::new(24, 25);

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

    fn rocks() -> Vec<Obstacle> {
        default_rock_geometry()
            .iter()
            .map(|(rock, transform)| rock.obstacle(transform))
            .collect()
    }

    fn player_start() -> HomeStart {
        HomeStart::new(PLAYER_CELL, PLAYER_DEPOSIT_CELL, 1, &rocks())
    }

    fn opponent_start() -> HomeStart {
        HomeStart::new(OPPONENT_CELL, OPPONENT_DEPOSIT_CELL, -1, &rocks())
    }

    fn painted_start(owner: SwarmId, start: &HomeStart) -> IntentGrid {
        let mut grid = IntentGrid::new(64, 64);
        let reachability = default_reachability(&grid, [(owner, start.home)]);
        paint_initial_intents(&mut grid, &reachability, owner, &start.intents()).unwrap();
        grid
    }

    #[test]
    fn the_link_cell_is_the_corner_neighbour_that_needs_fewer_starting_filaments() {
        let player = player_start();
        assert_eq!(player.link, PLAYER_LINK_CELL);
        let opponent = opponent_start();
        assert_eq!(opponent.link, OPPONENT_LINK_CELL);
        for start in [player, opponent] {
            let alternative = start.home + start.deposit - start.link;
            let occupied = footprint_cells(&start.facility)
                .chain(footprint_cells(&start.station))
                .collect::<HashSet<_>>();
            let terrain = rocks()
                .into_iter()
                .chain([Obstacle::deposit(
                    cell_origin(start.deposit),
                    STARTING_WORK_RADIUS,
                )])
                .collect::<Vec<_>>();
            let station = footprint_cells(&start.station).collect::<Vec<_>>();
            let other = starting_filaments(
                &occupied,
                &terrain,
                &station,
                [start.home, alternative, start.deposit],
            );
            assert!(other.is_none_or(|other| other.len() > start.filaments.len()));
        }
    }

    #[test]
    fn starting_filaments_run_from_home_through_the_link_into_the_deposit_cell() {
        for start in [player_start(), opponent_start()] {
            let cells = start
                .filaments
                .iter()
                .map(|&cell| crate::nanobot::world_to_cell(nav_cell_center(cell)))
                .collect::<HashSet<_>>();
            assert_eq!(
                cells,
                HashSet::from([start.home, start.link, start.deposit]),
                "{:?}",
                start.filaments
            );
            let station = footprint_cells(&start.station).collect::<Vec<_>>();
            let first = start.filaments[0];
            assert!(
                station
                    .iter()
                    .any(|cell| (*cell - first).abs().element_sum() == 1),
                "the first Filament shares an edge with the starting station"
            );
            assert!(
                start
                    .filaments
                    .windows(2)
                    .filter(|pair| (pair[0] - pair[1]).abs().element_sum() != 1)
                    .count()
                    <= 1,
                "two Grow paths, each four-connected"
            );
        }
    }

    #[test]
    fn the_player_starts_claiming_home_link_deposit_and_flank() {
        let start = player_start();
        let grid = painted_start(SwarmId::PLAYER, &start);
        let has = |cell, kind| {
            grid.cell(cell)
                .is_some_and(|paint| paint.has_owned(kind, SwarmId::PLAYER))
        };
        for cell in [
            PLAYER_CELL,
            PLAYER_LINK_CELL,
            PLAYER_DEPOSIT_CELL,
            PLAYER_BUILD_FLANK_CELL,
        ] {
            assert!(has(cell, IntentKind::Defend), "{cell} is claimed");
        }
        assert!(has(PLAYER_CELL, IntentKind::Build));
        assert!(has(PLAYER_BUILD_FLANK_CELL, IntentKind::Build));
        assert!(has(PLAYER_DEPOSIT_CELL, IntentKind::Gather));
        assert!(
            !has(IVec2::ONE, IntentKind::Defend),
            "the Defend cell diagonal to home is dropped"
        );
        assert_eq!(
            grid.iter_active_cells().count(),
            4,
            "nothing else is painted"
        );
        assert!(
            !grid
                .cell(PLAYER_CELL)
                .unwrap()
                .has_owned(IntentKind::Build, SwarmId(1)),
            "paint belongs to its swarm alone"
        );
    }

    #[test]
    fn the_starting_claims_are_ordered_by_row_then_column() {
        for (owner, start) in [
            (SwarmId::PLAYER, player_start()),
            (SwarmId(7), opponent_start()),
        ] {
            let grid = painted_start(owner, &start);
            let mut cells = [start.home, start.link, start.deposit, start.flank];
            cells.sort_by_key(|cell| grid.claim_order(owner, *cell));
            let by_position = {
                let mut sorted = cells;
                sorted.sort_by_key(|cell| (cell.y, cell.x));
                sorted
            };
            assert_eq!(cells, by_position);
        }
    }

    #[test]
    fn the_opponent_starts_claiming_its_mirrored_cells() {
        let opponent = SwarmId(7);
        let start = opponent_start();
        let grid = painted_start(opponent, &start);
        let owners = |cell, kind| {
            grid.cell(cell)
                .map(|paint| paint.owners(kind).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        for cell in [
            OPPONENT_CELL,
            OPPONENT_LINK_CELL,
            OPPONENT_DEPOSIT_CELL,
            OPPONENT_BUILD_FLANK_CELL,
        ] {
            assert_eq!(owners(cell, IntentKind::Defend), vec![opponent]);
        }
        assert_eq!(owners(OPPONENT_CELL, IntentKind::Build), vec![opponent]);
        assert_eq!(
            owners(OPPONENT_BUILD_FLANK_CELL, IntentKind::Build),
            vec![opponent]
        );
        assert_eq!(
            owners(OPPONENT_DEPOSIT_CELL, IntentKind::Gather),
            vec![opponent]
        );
        assert!(owners(IVec2::splat(23), IntentKind::Defend).is_empty());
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
