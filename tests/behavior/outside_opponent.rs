//! A Standard match whose Opponent Swarm an outside driver plays through
//! agent control.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    agent_control::{
        AgentControlCorePlugin, AgentControlHandle, AgentResponse, parse_request_line,
    },
    brush_policy::{CELLS, INPUT_BYTES, PLANES},
    claim::ClaimGrid,
    nanobot::SwarmId,
    reachability::SwarmReachabilityMap,
    scenario::{OPPONENT_CELL, PLAYER_CELL},
    scenario_selection::Scenario,
    session_lifecycle::StartScenario,
    strategic_runtime::{ControllerTelemetry, OutsideOpponent, StrategicController},
};

use crate::brush_policy::{claims, model, unfinished_match_app};

const OPPONENT: SwarmId = SwarmId(1);

/// A Standard match whose automatic swarms would play the fixture network,
/// with agent control, and with its Opponent Swarm left to an outside driver
/// when `outside` holds.
pub(crate) fn standard(outside: bool) -> (App, AgentControlHandle) {
    let mut app = unfinished_match_app(Scenario::Standard, 3, model());
    if outside {
        app.insert_resource(OutsideOpponent);
    }
    let (control, plugin) = AgentControlCorePlugin::channel(8);
    app.add_plugins(plugin);
    app.finish();
    app.cleanup();
    app.update();
    (app, control)
}

pub(crate) fn request(app: &mut App, control: &AgentControlHandle, line: &str) -> AgentResponse {
    let response = control
        .submit(parse_request_line(line.as_bytes()).unwrap())
        .unwrap();
    app.update();
    response.recv().unwrap()
}

fn apply(
    app: &mut App,
    control: &AgentControlHandle,
    method: &str,
    cell: IVec2,
    swarm: u32,
) -> AgentResponse {
    request(
        app,
        control,
        &format!(
            r#"{{"id":1,"method":"{method}","params":{{"x":{},"y":{},"swarm":{swarm}}}}}"#,
            cell.x, cell.y
        ),
    )
}

pub(crate) fn error_code(response: &AgentResponse) -> &str {
    &response.error.as_ref().expect("the request fails").code
}

/// The observation served for the Opponent Swarm, its tick, its session and
/// the Claim Grid cell of each board index.
struct Served {
    tick: u64,
    session: u64,
    input: Vec<u8>,
    cells: Vec<IVec2>,
}

fn observe(app: &mut App, control: &AgentControlHandle) -> Served {
    let response = request(
        app,
        control,
        r#"{"id":2,"method":"observation.get","params":{"swarm":1}}"#,
    );
    let result = response.result.expect("the observation is served");
    let hex = result["input"].as_str().unwrap();
    let input = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect();
    let board = &result["board"];
    let first = IVec2::new(
        board["first_cell"][0].as_i64().unwrap() as i32,
        board["first_cell"][1].as_i64().unwrap() as i32,
    );
    let step = board["step"].as_i64().unwrap() as i32;
    let side = board["side"].as_u64().unwrap() as usize;
    let cells = (0..CELLS)
        .map(|index| first + step * IVec2::new((index % side) as i32, (index / side) as i32))
        .collect();
    Served {
        tick: result["tick"].as_u64().unwrap(),
        session: result["session"].as_u64().unwrap(),
        input,
        cells,
    }
}

/// The Claim Grid cells at which `plane` shows in a served observation.
fn shown(served: &Served, plane: &str) -> Vec<IVec2> {
    let plane = PLANES.iter().position(|&it| it == plane).unwrap();
    (0..CELLS)
        .filter(|&index| served.input[plane * CELLS + index] > 0)
        .map(|index| served.cells[index])
        .collect()
}

fn opponent_profile(app: &App) -> (u64, u64) {
    let profiles = app.world().resource::<ControllerTelemetry>().profiles();
    let profile = &profiles[&OPPONENT.0];
    (profile.reviews, profile.edits)
}

fn outside_controllers(app: &mut App) -> Vec<bool> {
    let world = app.world_mut();
    let mut controllers = world.query::<&StrategicController>();
    controllers
        .iter(world)
        .map(StrategicController::is_outside)
        .collect()
}

#[test]
fn with_the_outside_opponent_the_strategic_controller_makes_no_edits_for_the_opponent_swarm() {
    let (mut app, control) = standard(true);
    assert_eq!(outside_controllers(&mut app), [true]);
    let player = claims(&app, SwarmId::PLAYER);
    let opponent = claims(&app, OPPONENT);
    for _ in 0..600 {
        app.update();
    }
    assert_eq!(claims(&app, OPPONENT), opponent);
    assert_eq!(claims(&app, SwarmId::PLAYER), player);
    let (reviews, edits) = opponent_profile(&app);
    assert!(reviews >= 19, "{reviews}");
    assert_eq!(edits, 0);

    // The driver sees the observation a model reads, from the Opponent Swarm's side.
    let served = observe(&mut app, &control);
    assert_eq!(served.input.len(), INPUT_BYTES);
    assert!(
        served.tick + 30 > 600 && served.tick <= 601,
        "{}",
        served.tick
    );
    assert_eq!(shown(&served, "OwnHome"), [OPPONENT_CELL]);
    assert_eq!(shown(&served, "HostileHome"), [PLAYER_CELL]);

    // A match started again from the menu is left to the driver as well.
    app.world_mut()
        .write_message(StartScenario(Scenario::Standard));
    for _ in 0..40 {
        app.update();
    }
    assert_eq!(outside_controllers(&mut app), [true]);
    let again = observe(&mut app, &control);
    assert!(again.session > served.session && again.tick < 40);
}

#[test]
fn an_edit_for_the_outside_opponent_obeys_the_write_rules_and_leaves_the_players_claims_alone() {
    let (mut app, control) = standard(true);
    let player = claims(&app, SwarmId::PLAYER);
    // The player holds its home cell and claims the one beside it without holding it yet.
    let claimed_not_held = IVec2::new(0, 1);
    assert!(player.contains(&(PLAYER_CELL.x, PLAYER_CELL.y)));
    assert!(player.contains(&(claimed_not_held.x, claimed_not_held.y)));

    // A claim on a cell the player holds is refused.
    let held = apply(&mut app, &control, "claim", PLAYER_CELL, 1);
    assert_eq!(error_code(&held), "cell_held_by_another");
    assert!(
        !app.world()
            .resource::<ClaimGrid>()
            .cell(PLAYER_CELL)
            .unwrap()
            .is_claimed_by(OPPONENT)
    );
    assert_eq!(claims(&app, SwarmId::PLAYER), player);

    // Claiming over the player's claim adds the opponent's own and releasing removes only that.
    let painted = apply(&mut app, &control, "claim", claimed_not_held, 1);
    assert_eq!(painted.result.unwrap()["changed"], true);
    let cell = app
        .world()
        .resource::<ClaimGrid>()
        .cell(claimed_not_held)
        .unwrap()
        .clone();
    assert!(cell.is_claimed_by(OPPONENT));
    assert_eq!(claims(&app, SwarmId::PLAYER), player);
    for _ in 0..30 {
        app.update();
    }
    let served = observe(&mut app, &control);
    assert!(shown(&served, "OwnClaim").contains(&claimed_not_held));
    assert_eq!(
        shown(&served, "RecentClaim"),
        [claimed_not_held],
        "the swarm's next observation shows the edit as its own"
    );
    let erased = apply(&mut app, &control, "release", claimed_not_held, 1);
    assert_eq!(erased.result.unwrap()["changed"], true);
    assert!(
        !app.world()
            .resource::<ClaimGrid>()
            .cell(claimed_not_held)
            .unwrap()
            .is_claimed_by(OPPONENT)
    );
    assert_eq!(claims(&app, SwarmId::PLAYER), player);

    // The write rules refuse ground the swarm cannot reach and cells off the map.
    let unreachable = {
        let world = app.world();
        let (grid, reachability) = (
            world.resource::<ClaimGrid>(),
            world.resource::<SwarmReachabilityMap>(),
        );
        (0..25)
            .flat_map(|y| (0..25).map(move |x| IVec2::new(x, y)))
            .find(|&cell| !reachability.contains(OPPONENT, cell, grid))
            .expect("rock leaves a cell the opponent cannot reach")
    };
    let refused = apply(&mut app, &control, "claim", unreachable, 1);
    assert_eq!(error_code(&refused), "unreachable_claim_cell");
    let off_map = apply(&mut app, &control, "claim", IVec2::new(-9999, 0), 1);
    assert_eq!(error_code(&off_map), "out_of_bounds");
    assert_eq!(claims(&app, SwarmId::PLAYER), player);

    // Naming the player's swarm claims as the player does.
    let flank = IVec2::new(2, 0);
    let own = apply(&mut app, &control, "claim", flank, 0);
    assert_eq!(own.result.unwrap()["changed"], true);
    assert!(claims(&app, SwarmId::PLAYER).contains(&(flank.x, flank.y)));
}

#[test]
fn claims_made_in_one_tick_keep_the_order_they_arrived_in() {
    let (mut app, control) = standard(true);
    let line = |id: u32, swarm: u32, cell: IVec2| {
        format!(
            r#"{{"id":{id},"method":"claim","params":{{"x":{},"y":{},"swarm":{swarm}}}}}"#,
            cell.x, cell.y
        )
    };
    // Cells in no row-major or id order, one swarm's claims interleaved with
    // another's.
    let edits = [
        (1, IVec2::new(3, 2)),
        (0, IVec2::new(5, 4)),
        (1, IVec2::new(1, 3)),
        (1, IVec2::new(2, 1)),
        (0, IVec2::new(4, 4)),
    ];
    let responses = edits
        .iter()
        .enumerate()
        .map(|(id, &(swarm, cell))| {
            let request = line(id as u32 + 10, swarm, cell);
            control
                .submit(parse_request_line(request.as_bytes()).unwrap())
                .unwrap()
        })
        .collect::<Vec<_>>();
    app.update();
    for response in responses {
        assert_eq!(response.recv().unwrap().result.unwrap()["changed"], true);
    }

    let grid = app.world().resource::<ClaimGrid>();
    for swarm in [0, 1] {
        let swarm = SwarmId(swarm);
        let arrived = edits
            .iter()
            .filter(|(by, _)| SwarmId(*by) == swarm)
            .map(|&(_, cell)| grid.claim_order(swarm, cell).unwrap())
            .collect::<Vec<_>>();
        assert!(
            arrived.windows(2).all(|pair| pair[0] < pair[1]),
            "{swarm:?}'s claims are ordered as they arrived: {arrived:?}"
        );
    }
}

#[test]
fn without_the_outside_opponent_an_edit_for_the_opponent_is_refused_and_its_controller_plays() {
    let (mut app, control) = standard(false);
    assert_eq!(outside_controllers(&mut app), [false]);
    let opponent = claims(&app, OPPONENT);
    let refused = apply(&mut app, &control, "claim", OPPONENT_CELL, 1);
    assert_eq!(error_code(&refused), "swarm_not_driven");
    let unserved = request(
        &mut app,
        &control,
        r#"{"id":3,"method":"observation.get","params":{"swarm":1}}"#,
    );
    assert_eq!(error_code(&unserved), "swarm_not_driven");
    for _ in 0..600 {
        app.update();
    }
    assert_ne!(claims(&app, OPPONENT), opponent);
    assert!(opponent_profile(&app).1 > 0);
}

#[test]
fn the_outside_opponent_returns_with_standard_after_other_scenarios_ignore_it() {
    let (mut app, control) = standard(true);
    assert_eq!(outside_controllers(&mut app), [true]);
    for (scenario, outside) in [
        (Scenario::AiBattle, vec![false, false]),
        (Scenario::Sandbox, vec![]),
        (Scenario::Standard, vec![true]),
    ] {
        app.world_mut().write_message(StartScenario(scenario));
        for _ in 0..40 {
            app.update();
        }
        assert_eq!(outside_controllers(&mut app), outside, "{scenario:?}");
        let refused = apply(&mut app, &control, "claim", OPPONENT_CELL, 1);
        let unserved = request(
            &mut app,
            &control,
            r#"{"id":4,"method":"observation.get","params":{"swarm":1}}"#,
        );
        if scenario == Scenario::Standard {
            assert!(refused.ok && unserved.ok, "{scenario:?}");
        } else {
            // A spectator session refuses every edit; any other names the swarm.
            let edit_error = if scenario == Scenario::AiBattle {
                "spectator_only"
            } else {
                "swarm_not_driven"
            };
            assert_eq!(error_code(&refused), edit_error, "{scenario:?}");
            assert_eq!(error_code(&unserved), "swarm_not_driven", "{scenario:?}");
        }
    }
}

#[test]
fn army_target_sets_a_swarms_target_and_state_reports_it() {
    let (mut app, control) = standard(true);
    let target = |app: &mut App, control: &AgentControlHandle, swarm: u64| {
        let state = request(app, control, r#"{"id":3,"method":"state.get"}"#)
            .result
            .unwrap();
        state["swarms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == swarm)
            .unwrap()["defender_target"]
            .clone()
    };
    for _ in 0..60 {
        app.update();
    }
    assert_eq!(target(&mut app, &control, 0), 16);
    assert_eq!(
        target(&mut app, &control, 1),
        12,
        "until its driver sets a target the game gives the plans' rule: four for each of the three cells it holds"
    );

    let set = request(
        &mut app,
        &control,
        r#"{"id":4,"method":"army.target","params":{"swarm":1,"count":40}}"#,
    );
    assert!(set.ok, "{set:?}");
    assert_eq!(target(&mut app, &control, 1), 40);
    assert_eq!(target(&mut app, &control, 0), 16, "only the named swarm");
    for _ in 0..90 {
        app.update();
    }
    assert_eq!(
        target(&mut app, &control, 1),
        40,
        "once its driver has set a target the game never writes it again"
    );

    let player = request(
        &mut app,
        &control,
        r#"{"id":5,"method":"army.target","params":{"swarm":0,"count":0}}"#,
    );
    assert!(player.ok, "{player:?}");
    assert_eq!(target(&mut app, &control, 0), 0);

    let unknown = request(
        &mut app,
        &control,
        r#"{"id":6,"method":"army.target","params":{"swarm":9,"count":1}}"#,
    );
    assert_eq!(error_code(&unknown), "unknown_swarm");
}
