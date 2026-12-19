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
    claim::ClaimAction,
    claim::ClaimGrid,
    nanobot::{
        CombatPlugin, Filament, GarrisonPost, GatherPlugin, HaulPlugin, HeldCell, HeldGround,
        HeldGroundPlugin, MaintenancePlugin, NanobotPlugin, OpponentSwarmIdAlloc,
        PlannedStructurePlugin, PopulationDemandPlugin, ProductionPlugin, RegionalAllocationPlugin,
        Structure, SwarmId, configure_structure_lifecycle, world_to_cell,
    },
    reachability::{SwarmReachabilityMap, apply_reachable_claim},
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
    mut grid: ResMut<ClaimGrid>,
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
/// after `wither_ticks`, and Defenders that cost nothing to keep: these
/// matches have no income, and a Defender disbanded for want of upkeep would
/// change the posts the tests watch.
fn sandbox(wither_ticks: u32) -> App {
    sandbox_with_upkeep(wither_ticks, 0.0)
}

/// [`sandbox`] with Defenders costing `upkeep_per_minute`.
pub(crate) fn sandbox_with_upkeep(wither_ticks: u32, upkeep_per_minute: f32) -> App {
    let mut app = common::minimal_app();
    let (_, mut tuning) = TuningStore::load(TuningStore::default_path()).unwrap();
    tuning.filament.wither_ticks = wither_ticks;
    tuning.production.defender_upkeep_per_minute = upkeep_per_minute;
    app.insert_resource(tuning)
        .insert_resource(ClaimGrid::new(MAP_WIDTH as i32, MAP_HEIGHT as i32))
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
    configure_structure_lifecycle(&mut app);
    app.update();
    app
}

/// The player's paint, through the same reachability check as the brush.
fn paint(app: &mut App, cell: IVec2, action: ClaimAction) {
    let reachability = app.world().resource::<SwarmReachabilityMap>().clone();
    let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
    apply_reachable_claim(&mut grid, &reachability, SwarmId::PLAYER, cell, action)
        .expect("the player can paint the cell");
}

fn claim(app: &mut App, cell: IVec2) {
    paint(app, cell, ClaimAction::Claim);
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
fn two_claims_beside_the_start_are_each_held_and_posted_on() {
    const WEST: IVec2 = IVec2::new(-1, 0);
    let mut app = sandbox(3600);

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
        if garrison(&mut app, EAST) > 0 && garrison(&mut app, WEST) > 0 {
            full = true;
            break;
        }
        app.update();
    }
    assert!(
        full,
        "each held claim is a Border Cell and gets posted Defenders: east {}, west {}",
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
        assert!(!standing.is_empty(), "{cell} keeps its posted Defenders");
        assert!(
            standing.iter().all(|stands| *stands == cell),
            "the Defenders posted on {cell} stand in it: {standing:?}"
        );
    }
}

#[test]
fn a_wave_takes_a_cell_the_opponent_holds_with_two_defenders() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{Attacks, NanobotType, Strongholds};

    let mut app = sandbox(3600);
    // The opponent's Root stands in FAR_EAST, its Filaments reach into EAST,
    // and it claims both cells; its target of two keeps its two Defenders
    // posted on them. A Stronghold of 20 percent calls eight of the player's
    // forty Defenders.
    let opponent = common::spawn_opponent_swarm_with_nanobots(
        &mut app,
        common::cell_world_center(EAST),
        &[(NanobotType::Defender, 2)],
    );
    let enemy = *app.world().get::<SwarmId>(opponent).unwrap();
    app.world_mut()
        .resource_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderTargets>()
        .set(enemy, 2);
    common::claim_cells(&mut app, enemy, [FAR_EAST, EAST]);
    common::hold_cells(&mut app, opponent, &[FAR_EAST, EAST]);
    assert!(
        run_until(&mut app, 30, |app| {
            app.world().resource::<HeldGround>().is_held_by(EAST, enemy)
        }),
        "the opponent holds EAST"
    );
    for _ in 0..30 * SECONDS {
        if garrison(&mut app, EAST) + garrison(&mut app, FAR_EAST) == 2 {
            break;
        }
        app.update();
    }
    assert_eq!(
        garrison(&mut app, EAST) + garrison(&mut app, FAR_EAST),
        2,
        "the opponent's Defenders hold posts on its cells"
    );
    // The player's Defenders, standing on their start west of the home
    // Production Facility, whose footprint begins at x = 288.
    for index in 0..40 {
        common::spawn_defender_at(
            &mut app,
            common::cell_world_center(IVec2::ZERO)
                + Vec2::new(
                    (index % 6) as f32 * 30.0 - 180.0,
                    (index / 6) as f32 * 30.0 - 45.0,
                ),
        );
    }

    let home = IVec2::ZERO;
    app.world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            strongholds
                .set(world.resource::<HeldGround>(), SwarmId::PLAYER, home, 20)
                .expect("the player holds its home cell");
        });
    let standing = |app: &App| {
        app.world()
            .resource::<Strongholds>()
            .get(SwarmId::PLAYER, home)
            .map_or(0, |stronghold| stronghold.standing)
    };
    assert!(
        run_until(&mut app, 60, |app| standing(app) >= 8),
        "the Stronghold's Defenders stand in its cell: {}",
        standing(&app)
    );
    app.world_mut()
        .resource_scope(|world, mut attacks: Mut<Attacks>| {
            attacks
                .order(
                    world.resource::<Strongholds>(),
                    world.resource::<HeldGround>(),
                    SwarmId::PLAYER,
                    home,
                    EAST,
                )
                .expect("eight stand in the Stronghold and the opponent holds EAST");
        });
    let taken = run_until(&mut app, 300, |app| held(app, EAST) == live(false));
    // The Attack ends at the next fixed tick.
    for _ in 0..3 {
        app.update();
    }
    let counts = app.world().resource::<Attacks>().counts(SwarmId::PLAYER);
    assert!(
        taken,
        "the Wave clears the opponent from EAST, the swarm claims it and grows into it: {:?}, {counts:?}",
        held(&app, EAST)
    );
    assert_eq!(
        (counts.ordered, counts.won, counts.lost, counts.cancelled),
        (1, 1, 0, 0),
        "the Attack ends once the swarm holds the target"
    );
    assert!(
        app.world()
            .resource::<Attacks>()
            .get(SwarmId::PLAYER, home)
            .is_none()
    );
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
    // Filaments built ahead of the wire that joins them wither already.
    let connected = (0..60 * SECONDS).any(|_| {
        app.update();
        let filaments = filaments_in(&mut app, EAST);
        filaments.len() > 1
            && filaments
                .iter()
                .all(|filament| !app.world().get::<Structure>(*filament).unwrap().withering)
    });
    assert!(connected, "the cell's wire is all joined");
    let grown = filaments_in(&mut app, EAST);
    assert!(!grown.is_empty());

    paint(&mut app, EAST, ClaimAction::Release);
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

    paint(&mut app, EAST, ClaimAction::Release);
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
