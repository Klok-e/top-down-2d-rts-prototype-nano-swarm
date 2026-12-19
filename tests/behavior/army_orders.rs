//! Strongholds and Attacks ordered through agent control: for the player's
//! swarm as the player does, and for a swarm left to an outside driver.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    agent_control::{AgentControlHandle, AgentResponse},
    nanobot::{Attacks, MatchOutcome, Strongholds, SwarmId},
    scenario::OPPONENT_CELL,
};

use crate::outside_opponent::{error_code, request, standard};

#[path = "../common/mod.rs"]
mod common;

const PLAYER: SwarmId = SwarmId::PLAYER;
const OPPONENT: SwarmId = SwarmId(1);
/// The player's held cells at the start.
const HOME: IVec2 = IVec2::new(0, 0);
const BESIDE: IVec2 = IVec2::new(0, -1);
const CORNER: IVec2 = IVec2::new(-1, -1);

fn order(app: &mut App, control: &AgentControlHandle, method: &str, params: &str) -> AgentResponse {
    request(
        app,
        control,
        &format!(r#"{{"id":5,"method":"{method}","params":{params}}}"#),
    )
}

fn cell(cell: IVec2) -> String {
    format!("[{},{}]", cell.x, cell.y)
}

fn set(
    app: &mut App,
    control: &AgentControlHandle,
    swarm: u32,
    at: IVec2,
    share: u32,
) -> AgentResponse {
    order(
        app,
        control,
        "stronghold.set",
        &format!(r#"{{"swarm":{swarm},"cell":{},"share":{share}}}"#, cell(at)),
    )
}

#[test]
fn the_player_sets_and_clears_strongholds_and_shares_stay_within_a_hundred_percent() {
    let (mut app, control) = standard(false);
    let ok = set(&mut app, &control, 0, HOME, 50);
    assert_eq!(ok.result.unwrap()["share"], 50);
    assert_eq!(
        app.world()
            .resource::<Strongholds>()
            .get(PLAYER, HOME)
            .unwrap()
            .share,
        50
    );
    assert!(set(&mut app, &control, 0, BESIDE, 50).error.is_none());
    assert_eq!(
        error_code(&set(&mut app, &control, 0, CORNER, 5)),
        "shares_over_100"
    );
    assert_eq!(
        error_code(&set(&mut app, &control, 0, CORNER, 7)),
        "invalid_share"
    );
    assert_eq!(
        error_code(&set(&mut app, &control, 0, IVec2::new(9, 9), 5)),
        "cell_not_held"
    );

    let cleared = order(
        &mut app,
        &control,
        "stronghold.clear",
        &format!(r#"{{"swarm":0,"cell":{}}}"#, cell(BESIDE)),
    );
    assert!(cleared.error.is_none());
    assert!(
        app.world()
            .resource::<Strongholds>()
            .get(PLAYER, BESIDE)
            .is_none()
    );
    assert_eq!(
        error_code(&order(
            &mut app,
            &control,
            "stronghold.clear",
            &format!(r#"{{"swarm":0,"cell":{}}}"#, cell(BESIDE)),
        )),
        "not_a_stronghold"
    );
    assert!(
        set(&mut app, &control, 0, CORNER, 50).error.is_none(),
        "the share is free again"
    );

    // The state reports them.
    let state = request(
        &mut app,
        &control,
        r#"{"id":6,"method":"state.get","params":{}}"#,
    )
    .result
    .unwrap();
    let swarm = state["swarms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|swarm| swarm["id"] == 0)
        .expect("the player's swarm is in the state");
    let strongholds = swarm["ground"]["strongholds"].as_array().unwrap();
    assert_eq!(strongholds.len(), 2);
    assert!(
        strongholds
            .iter()
            .all(|stronghold| stronghold["share"] == 50)
    );
}

#[test]
fn an_attack_is_ordered_and_cancelled_through_agent_control() {
    let (mut app, control) = standard(true);
    assert!(set(&mut app, &control, 0, HOME, 20).error.is_none());
    let to_target = |from: IVec2, target: IVec2| {
        format!(
            r#"{{"swarm":0,"from":{},"target":{}}}"#,
            cell(from),
            cell(target)
        )
    };
    assert_eq!(
        error_code(&order(
            &mut app,
            &control,
            "attack.order",
            &to_target(BESIDE, OPPONENT_CELL)
        )),
        "not_a_stronghold"
    );
    assert_eq!(
        error_code(&order(
            &mut app,
            &control,
            "attack.order",
            &to_target(HOME, BESIDE)
        )),
        "target_not_hostile"
    );
    // A Stronghold nobody has reached yet has none to send.
    assert!(set(&mut app, &control, 0, CORNER, 5).error.is_none());
    assert_eq!(
        error_code(&order(
            &mut app,
            &control,
            "attack.order",
            &to_target(CORNER, OPPONENT_CELL)
        )),
        "nobody_standing"
    );
    assert_eq!(
        error_code(&order(
            &mut app,
            &control,
            "attack.cancel",
            &format!(r#"{{"swarm":0,"target":{}}}"#, cell(OPPONENT_CELL)),
        )),
        "no_attack"
    );

    for _ in 0..30 {
        app.update();
    }
    let ordered = order(
        &mut app,
        &control,
        "attack.order",
        &to_target(HOME, OPPONENT_CELL),
    );
    assert!(ordered.error.is_none(), "{:?}", ordered.error);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<Attacks>().target_of(PLAYER, HOME),
        Some(OPPONENT_CELL)
    );
    let cancelled = order(
        &mut app,
        &control,
        "attack.cancel",
        &format!(r#"{{"swarm":0,"target":{}}}"#, cell(OPPONENT_CELL)),
    );
    assert!(cancelled.error.is_none());
    for _ in 0..3 {
        app.update();
    }
    assert!(
        app.world()
            .resource::<Attacks>()
            .target_of(PLAYER, HOME)
            .is_none()
    );
    assert_eq!(
        app.world().resource::<Attacks>().counts(PLAYER).cancelled,
        1
    );
}

#[test]
fn a_swarm_left_to_an_outside_driver_is_ordered_too_and_another_is_not() {
    let (mut app, control) = standard(true);
    for _ in 0..30 {
        app.update();
    }
    assert!(
        set(&mut app, &control, 1, OPPONENT_CELL, 10)
            .error
            .is_none()
    );
    assert_eq!(
        app.world()
            .resource::<Strongholds>()
            .get(OPPONENT, OPPONENT_CELL)
            .unwrap()
            .share,
        10
    );

    let (mut app, control) = standard(false);
    assert_eq!(
        error_code(&set(&mut app, &control, 1, OPPONENT_CELL, 10)),
        "swarm_not_driven",
        "the opponent plays for itself"
    );
}

#[test]
fn no_army_order_is_taken_once_the_match_has_ended() {
    for (outside, swarm) in [(false, 0), (true, 1)] {
        let (mut app, control) = standard(outside);
        for _ in 0..30 {
            app.update();
        }
        let home = if swarm == 0 { HOME } else { OPPONENT_CELL };
        assert!(set(&mut app, &control, swarm, home, 10).error.is_none());
        app.insert_resource(MatchOutcome::Winner(SwarmId(swarm)));
        let target = cell(home + IVec2::X);
        let orders = [
            (
                "stronghold.set",
                format!(r#"{{"swarm":{swarm},"cell":{},"share":5}}"#, cell(home)),
            ),
            (
                "stronghold.clear",
                format!(r#"{{"swarm":{swarm},"cell":{}}}"#, cell(home)),
            ),
            (
                "attack.order",
                format!(
                    r#"{{"swarm":{swarm},"from":{},"target":{target}}}"#,
                    cell(home)
                ),
            ),
            (
                "attack.cancel",
                format!(r#"{{"swarm":{swarm},"target":{target}}}"#),
            ),
        ];
        for (method, params) in orders {
            let response = order(&mut app, &control, method, &params);
            assert_eq!(error_code(&response), "match_finished", "{method}");
        }
        assert!(
            app.world()
                .resource::<Strongholds>()
                .get(SwarmId(swarm), home)
                .is_some_and(|stronghold| stronghold.share == 10),
            "nothing changed"
        );
    }
}

fn odds(
    app: &mut App,
    control: &AgentControlHandle,
    from: IVec2,
    target: IVec2,
) -> serde_json::Value {
    let response = order(
        app,
        control,
        "attack.odds",
        &format!(
            r#"{{"swarm":0,"from":{},"target":{}}}"#,
            cell(from),
            cell(target)
        ),
    );
    response.result.expect("the odds are answered")
}

#[test]
fn the_odds_query_counts_the_hostile_defenders_within_the_reach_and_changes_nothing() {
    let (mut app, control) = standard(true);
    assert!(set(&mut app, &control, 0, HOME, 20).error.is_none());
    for _ in 0..30 {
        app.update();
    }
    let before = odds(&mut app, &control, HOME, OPPONENT_CELL);
    let reach = before["reach"].as_i64().unwrap() as i32;
    assert_eq!(reach, 3, "the Threat response reach");
    assert!(before["refusal"].is_null(), "{before}");
    let standing = app
        .world()
        .resource::<Strongholds>()
        .get(PLAYER, HOME)
        .unwrap()
        .standing;
    assert_eq!(before["set_out"], standing);
    assert!(standing > 0);

    // Two in the target's cell, one at the reach's corner, one a cell beyond
    // the reach, and one of the player's own beside the target.
    for at in [
        OPPONENT_CELL,
        OPPONENT_CELL,
        OPPONENT_CELL - IVec2::splat(reach),
        OPPONENT_CELL - IVec2::new(reach + 1, 0),
    ] {
        common::spawn_stationary_defender_at(&mut app, common::cell_world_center(at), OPPONENT);
    }
    common::spawn_stationary_defender_at(
        &mut app,
        common::cell_world_center(OPPONENT_CELL),
        PLAYER,
    );
    let after = odds(&mut app, &control, HOME, OPPONENT_CELL);
    assert_eq!(
        after["hostile_nearby"].as_u64().unwrap(),
        before["hostile_nearby"].as_u64().unwrap() + 3
    );
    let needed = |hostile: u64| (1.875 * hostile as f64).ceil() as u64;
    assert_eq!(
        after["needed"],
        needed(after["hostile_nearby"].as_u64().unwrap())
    );
    assert!(
        app.world()
            .resource::<Attacks>()
            .get(PLAYER, HOME)
            .is_none(),
        "asking sets nothing out"
    );
    // A cell the player holds is no target.
    assert_eq!(
        odds(&mut app, &control, HOME, BESIDE)["refusal"],
        "target_not_hostile"
    );
}

#[test]
fn the_odds_query_refuses_what_an_order_refuses_and_reports_no_one_set_out_without_a_stronghold() {
    let (mut app, control) = standard(true);
    assert!(set(&mut app, &control, 0, HOME, 20).error.is_none());
    for _ in 0..30 {
        app.update();
    }
    // A cell that is not a Stronghold: nobody would set out.
    let answer = odds(&mut app, &control, BESIDE, OPPONENT_CELL);
    assert_eq!(answer["refusal"], "not_a_stronghold");
    assert_eq!(answer["set_out"], 0);
    // A target nobody holds, and one outside the grid.
    for target in [IVec2::new(9, 9), IVec2::new(-5000, 5000)] {
        let answer = odds(&mut app, &control, HOME, target);
        assert_eq!(answer["refusal"], "target_not_hostile", "{target}");
        assert_eq!(answer["hostile_nearby"], 0, "{target}");
    }
    // The player's own cell is no target either.
    assert_eq!(
        odds(&mut app, &control, HOME, BESIDE)["refusal"],
        "target_not_hostile"
    );
}

/// A Standard match whose Opponent Swarm plays Expand, with no neutral
/// deposit for it to claim a line to: its line goes to the player's home.
fn expand_match() -> App {
    use top_down_2d_rts_prototype_nano_swarm::{
        Presentation,
        brush_policy::Plan,
        build_app_with_presentation,
        nanobot::OwnerSwarm,
        resources::ResourceDeposit,
        scenario_selection::{Scenario, ScenarioSelection},
        session::SimulationSeed,
        strategic_runtime::{ControllerKind, DefaultController},
        tuning::Tuning,
    };
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::Standard;
    app.insert_resource(selection)
        .insert_resource(Tuning::default())
        .insert_resource(SimulationSeed(3))
        .insert_resource(bevy::time::TimeUpdateStrategy::FixedTimesteps(1))
        .insert_resource(DefaultController(ControllerKind::Scripted(Plan::Expand)));
    app.finish();
    app.cleanup();
    app.update();
    let neutral: Vec<Entity> = {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, (With<ResourceDeposit>, Without<OwnerSwarm>)>()
            .iter(world)
            .collect()
    };
    for deposit in neutral {
        app.world_mut().despawn(deposit);
    }
    app
}

#[test]
fn a_scripted_plan_sets_a_stronghold_orders_the_attack_at_the_ready_count_and_cancels_below_half() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Health, NanobotType, SwarmMember, WaveMember,
    };
    let mut app = expand_match();
    let run = |app: &mut App, ticks: usize| {
        for _ in 0..ticks {
            app.update();
        }
    };
    // The plan attacks cell by cell, the enemy cells that touch its ground:
    // the player holds a cell beside the opponent's.
    let player = {
        let world = app.world_mut();
        world
            .query_filtered::<(Entity, &SwarmId), With<top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm>>()
            .iter(world)
            .find(|(_, id)| **id == PLAYER)
            .map(|(entity, _)| entity)
            .unwrap()
    };
    common::hold_cell(&mut app, player, OPPONENT_CELL + IVec2::new(-1, 0));
    run(&mut app, 90);
    let strongholds: Vec<_> = app.world().resource::<Strongholds>().of(OPPONENT).collect();
    assert_eq!(strongholds.len(), 1, "{strongholds:?}");
    assert_eq!(
        (strongholds[0].0, strongholds[0].1.share),
        (OPPONENT_CELL, 10),
        "the held cell nearest the player's home, with a tenth for the one cell it wants"
    );

    // The player has no Defender near its home, so the plan waits only for
    // three quarters of its share.
    let defenders: Vec<Entity> = {
        let world = app.world_mut();
        world
            .query::<(Entity, &NanobotType, &SwarmMember)>()
            .iter(world)
            .filter(|(_, kind, member)| **kind == NanobotType::Defender && member.0 == PLAYER)
            .map(|(entity, ..)| entity)
            .collect()
    };
    for defender in defenders {
        app.world_mut().despawn(defender);
    }
    // And the opponent has Defenders enough for a share of a few.
    for index in 0..24 {
        let defender = common::spawn_defender_at(
            &mut app,
            common::cell_world_center(OPPONENT_CELL)
                + Vec2::new(index as f32 * 12.0 - 140.0, -60.0),
        );
        app.world_mut().entity_mut(defender).insert(
            top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmMember(OPPONENT),
        );
    }
    let mut ordered = false;
    for _ in 0..900 {
        app.update();
        if app
            .world()
            .resource::<Attacks>()
            .target_of(OPPONENT, OPPONENT_CELL)
            .is_some()
        {
            ordered = true;
            break;
        }
    }
    assert!(ordered, "the plan ordered its Attack");
    let target = app
        .world()
        .resource::<Attacks>()
        .target_of(OPPONENT, OPPONENT_CELL)
        .unwrap();
    assert!(
        app.world()
            .resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>()
            .holder(target)
            .is_some_and(|holder| holder != OPPONENT)
    );

    // The Wave loses its members; the plan cancels at its next decision.
    run(&mut app, 5);
    let wave: Vec<Entity> = {
        let world = app.world_mut();
        world
            .query::<(Entity, &WaveMember, &SwarmMember)>()
            .iter(world)
            .filter(|(.., member)| member.0 == OPPONENT)
            .map(|(entity, ..)| entity)
            .collect()
    };
    assert!(wave.len() >= 3, "{} set out", wave.len());
    let killed = wave.len() / 2 + 1;
    for &member in &wave[..killed] {
        app.world_mut().get_mut::<Health>(member).unwrap().current = 0;
    }
    run(&mut app, 120);
    let counts = app.world().resource::<Attacks>().counts(OPPONENT);
    assert_eq!(
        (counts.cancelled, counts.lost),
        (1, 0),
        "the plan cancelled it with a member alive: {counts:?}"
    );
}
