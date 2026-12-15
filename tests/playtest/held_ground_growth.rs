//! Scripted Sandbox playtests through player paint: a claim grows into a Held
//! Cell, claims beside the start each get a Garrison once held, a claim on a
//! cell the Opponent Swarm holds with a Garrison is taken by a Wave, an erased
//! claim withers away unless repainted in time, and a one-cell-wide line of
//! ground that is cut withers until the swarm rejoins it.

use std::collections::HashSet;

use bevy::{asset::AssetPlugin, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::{
    MAP_HEIGHT, MAP_WIDTH,
    ai::AiPlugin,
    ai_battle::AiBattleLayout,
    intent::{IntentGrid, IntentKind},
    nanobot::{
        CombatPlugin, Filament, GarrisonPost, GatherPlugin, HaulPlugin, HeldCell, HeldGround,
        HeldGroundPlugin, MaintenancePlugin, NanobotPlugin, OpponentSwarmIdAlloc,
        PlannedStructurePlugin, PopulationDemandPlugin, ProductionPlugin, RegionalAllocationPlugin,
        SwarmId, configure_structure_paint, world_to_cell,
    },
    reachability::{IntentWriteAction, SwarmReachabilityMap, apply_reachable_intent},
    scenario::spawn_selected_scenario,
    scenario_selection::Scenario,
    tuning::{Tuning, TuningStore},
};

#[path = "../common/mod.rs"]
mod common;

const EAST: IVec2 = IVec2::new(1, 0);
const FAR_EAST: IVec2 = IVec2::new(2, 0);
const END: IVec2 = IVec2::new(3, 0);
const SECONDS: u32 = 60;

fn spawn_sandbox(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut grid: ResMut<IntentGrid>,
    ids: ResMut<OpponentSwarmIdAlloc>,
    tuning: Res<Tuning>,
) {
    let reachability = spawn_selected_scenario(
        Scenario::Sandbox,
        &mut commands,
        Some(&asset_server),
        &mut grid,
        ids,
        AiBattleLayout::Standard,
        &tuning,
    )
    .expect("the Sandbox scenario is reachable");
    commands.insert_resource(reachability);
}

/// A Sandbox match on the shipped balance, with Filaments withering away
/// after `wither_ticks`.
fn sandbox(wither_ticks: u32) -> App {
    let mut app = common::minimal_app();
    let (_, mut tuning) = TuningStore::load(TuningStore::default_path()).unwrap();
    tuning.filament.wither_ticks = wither_ticks;
    app.insert_resource(tuning)
        .insert_resource(IntentGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32))
        .add_plugins(TaskPoolPlugin::default())
        .add_plugins(AssetPlugin::default())
        .init_asset::<Image>()
        .init_resource::<OpponentSwarmIdAlloc>()
        .add_plugins((
            NanobotPlugin::default(),
            GatherPlugin,
            HaulPlugin,
            PlannedStructurePlugin,
            MaintenancePlugin,
            ProductionPlugin,
            HeldGroundPlugin,
            CombatPlugin,
            RegionalAllocationPlugin,
            PopulationDemandPlugin,
            AiPlugin,
        ))
        .add_systems(Startup, spawn_sandbox);
    configure_structure_paint(&mut app);
    app.update();
    app
}

/// The player's paint, through the same reachability check as the brush.
fn paint(app: &mut App, cell: IVec2, action: IntentWriteAction) {
    let reachability = app.world().resource::<SwarmReachabilityMap>().clone();
    let mut grid = app.world_mut().resource_mut::<IntentGrid>();
    apply_reachable_intent(
        &mut grid,
        &reachability,
        SwarmId::PLAYER,
        cell,
        IntentKind::Defend,
        action,
    )
    .expect("the player can paint the cell");
}

fn claim(app: &mut App, cell: IVec2) {
    paint(app, cell, IntentWriteAction::Paint);
}

fn held(app: &App, cell: IVec2) -> Option<HeldCell> {
    app.world().resource::<HeldGround>().cell(cell)
}

fn live(cut_off: bool) -> Option<HeldCell> {
    Some(HeldCell {
        holder: SwarmId::PLAYER,
        cut_off,
    })
}

/// Run until `done` or for at most `seconds` of simulated time.
fn run_until(app: &mut App, seconds: u32, done: impl Fn(&App) -> bool) -> bool {
    for _ in 0..seconds * SECONDS {
        if done(app) {
            return true;
        }
        app.update();
    }
    done(app)
}

fn filaments_in(app: &mut App, cell: IVec2) -> HashSet<Entity> {
    let world = app.world_mut();
    world
        .query_filtered::<(Entity, &Transform), With<Filament>>()
        .iter(world)
        .filter(|(_, transform)| world_to_cell(transform.translation.truncate()) == cell)
        .map(|(entity, _)| entity)
        .collect()
}

/// Living Defenders posted to the Garrison of `cell`.
fn garrison(app: &mut App, cell: IVec2) -> usize {
    let world = app.world_mut();
    world
        .query::<&GarrisonPost>()
        .iter(world)
        .filter(|post| post.cell == cell)
        .count()
}

#[test]
fn two_claims_beside_the_start_are_each_held_with_a_garrison() {
    const WEST: IVec2 = IVec2::new(-1, 0);
    let mut app = sandbox(3600);
    let garrison_size = app.world().resource::<Tuning>().combat.garrison_size as usize;

    claim(&mut app, EAST);
    claim(&mut app, WEST);

    assert!(
        run_until(&mut app, 240, |app| {
            held(app, EAST) == live(false) && held(app, WEST) == live(false)
        }),
        "Filaments grow into both claims: {:?}, {:?}",
        held(&app, EAST),
        held(&app, WEST)
    );
    let mut full = false;
    for _ in 0..240 * SECONDS {
        if garrison(&mut app, EAST) == garrison_size && garrison(&mut app, WEST) == garrison_size {
            full = true;
            break;
        }
        app.update();
    }
    assert!(
        full,
        "each claimed cell gets a full Garrison: east {}, west {}",
        garrison(&mut app, EAST),
        garrison(&mut app, WEST)
    );
    for _ in 0..30 * SECONDS {
        app.update();
    }
    for cell in [EAST, WEST] {
        let world = app.world_mut();
        let standing = world
            .query::<(&GarrisonPost, &Transform)>()
            .iter(world)
            .filter(|(post, _)| post.cell == cell)
            .map(|(_, transform)| world_to_cell(transform.translation.truncate()))
            .collect::<Vec<_>>();
        assert_eq!(
            standing,
            vec![cell; garrison_size],
            "the Garrison of {cell} stands in it"
        );
    }
}

#[test]
fn a_wave_takes_a_claimed_cell_the_opponent_holds_with_a_garrison() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{NanobotType, Waves};

    let mut app = sandbox(3600);
    let garrison_size = app.world().resource::<Tuning>().combat.garrison_size as usize;
    // The opponent's Root stands in FAR_EAST, its Filaments reach into EAST,
    // and it claims both cells, so its eight Defenders garrison them.
    let opponent = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        common::cell_world_center(EAST),
        &[(NanobotType::Defender, 8)],
    );
    let enemy = *app.world().get::<SwarmId>(opponent).unwrap();
    common::claim_cells(&mut app, enemy, [FAR_EAST, EAST]);
    common::hold_cells(&mut app, opponent, &[FAR_EAST, EAST]);
    assert!(
        run_until(&mut app, 30, |app| {
            app.world().resource::<HeldGround>().is_held_by(EAST, enemy)
        }),
        "the opponent holds EAST"
    );
    for _ in 0..30 * SECONDS {
        if garrison(&mut app, EAST) == garrison_size {
            break;
        }
        app.update();
    }
    assert_eq!(
        garrison(&mut app, EAST),
        garrison_size,
        "a full Garrison guards EAST"
    );
    // The player's Reserve, standing on its start west of the home
    // Production Facility, whose footprint begins at x = 288.
    for index in 0..24 {
        common::spawn_defender_at(
            &mut app,
            common::cell_world_center(IVec2::ZERO)
                + Vec2::new(
                    (index % 6) as f32 * 30.0 - 180.0,
                    (index / 6) as f32 * 30.0 - 45.0,
                ),
        );
    }

    claim(&mut app, EAST);
    let taken = run_until(&mut app, 300, |app| held(app, EAST) == live(false));
    let counts = app.world().resource::<Waves>().counts(SwarmId::PLAYER);
    assert!(
        taken,
        "the player holds EAST: {:?}, Waves {counts:?}",
        held(&app, EAST)
    );
    assert!(counts.set_out >= 1, "a Wave took it: {counts:?}");
}

#[test]
fn a_claim_grows_into_a_held_cell() {
    let mut app = sandbox(3600);
    assert_eq!(held(&app, EAST), None);

    claim(&mut app, EAST);

    assert!(
        run_until(&mut app, 90, |app| held(app, EAST) == live(false)),
        "Filaments grow into the claim and hold it"
    );
}

#[test]
fn an_erased_claim_withers_and_is_removed_unless_repainted_in_time() {
    let wither_ticks = 20 * SECONDS;
    let mut app = sandbox(wither_ticks);
    claim(&mut app, EAST);
    assert!(run_until(&mut app, 90, |app| held(app, EAST) == live(false)));
    let grown = filaments_in(&mut app, EAST);
    assert!(!grown.is_empty());

    paint(&mut app, EAST, IntentWriteAction::Erase);
    run_until(&mut app, 1, |_| false);
    assert_eq!(held(&app, EAST), live(true), "its Filaments wither at once");
    run_until(&mut app, 10, |_| false);
    claim(&mut app, EAST);
    run_until(&mut app, 1, |_| false);
    assert_eq!(
        held(&app, EAST),
        live(false),
        "repainted in time, it lives again"
    );
    assert_eq!(filaments_in(&mut app, EAST), grown);

    paint(&mut app, EAST, IntentWriteAction::Erase);
    run_until(&mut app, 19, |_| false);
    assert_eq!(held(&app, EAST), live(true));
    run_until(&mut app, 2, |_| false);
    assert!(
        filaments_in(&mut app, EAST).is_disjoint(&grown),
        "withered Filaments are removed"
    );
    assert_eq!(held(&app, EAST), None);
}

#[test]
fn a_cut_one_cell_wide_line_withers_until_the_swarm_rejoins_it() {
    let mut app = sandbox(3600);
    for cell in [EAST, FAR_EAST, END] {
        claim(&mut app, cell);
    }
    assert!(
        run_until(&mut app, 240, |app| [EAST, FAR_EAST, END]
            .iter()
            .all(|&cell| held(app, cell) == live(false))),
        "the line grows cell by cell"
    );
    let end = filaments_in(&mut app, END);

    for filament in filaments_in(&mut app, FAR_EAST) {
        app.world_mut().despawn(filament);
    }
    run_until(&mut app, 1, |_| false);
    assert_eq!(
        held(&app, END),
        live(true),
        "the ground beyond the cut withers"
    );

    assert!(
        run_until(&mut app, 55, |app| held(app, END) == live(false)),
        "the swarm regrows the cut cell and rejoins the line in time"
    );
    assert!(end.is_subset(&filaments_in(&mut app, END)));
}
