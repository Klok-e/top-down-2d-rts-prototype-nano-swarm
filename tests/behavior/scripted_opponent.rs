//! The scripted Expand plan plays the Opponent Swarm of Standard and both
//! swarms of AI Battle with no input from anyone.

use bevy::{prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    Presentation,
    brush_policy::Plan,
    build_app_with_presentation,
    claim::ClaimGrid,
    nanobot::{HeldGround, OwnerSwarm, SwarmId, world_to_cell},
    resources::ResourceDeposit,
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    strategic_runtime::StrategicController,
};

const FIVE_MINUTES: u32 = 5 * 60 * 60;

fn match_app(scenario: Scenario) -> App {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = scenario;
    app.insert_resource(selection)
        .insert_resource(SimulationSeed(1))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn held_cells(app: &App, swarm: SwarmId) -> usize {
    app.world().resource::<HeldGround>().held_cells(swarm).len()
}

/// The cells of the Resource Deposits no swarm has exclusive rights to.
fn neutral_deposit_cells(app: &mut App) -> Vec<IVec2> {
    let world = app.world_mut();
    world
        .query_filtered::<(&Transform, &ResourceDeposit), Without<OwnerSwarm>>()
        .iter(world)
        .map(|(transform, _)| world_to_cell(transform.translation.truncate()))
        .collect()
}

#[test]
fn the_expand_plan_is_the_default_controller_of_every_automatic_swarm() {
    for (scenario, swarms) in [(Scenario::Standard, 1), (Scenario::AiBattle, 2)] {
        let mut app = match_app(scenario);
        let world = app.world_mut();
        let plans = world
            .query::<&StrategicController>()
            .iter(world)
            .map(StrategicController::plan)
            .collect::<Vec<_>>();
        assert_eq!(plans, vec![Some(Plan::Expand); swarms], "{scenario:?}");
    }
}

#[test]
fn in_standard_the_opponent_claims_toward_a_neutral_deposit_and_holds_more_cells_after_five_minutes()
 {
    let mut app = match_app(Scenario::Standard);
    let opponent = SwarmId(1);
    let start_held = held_cells(&app, opponent);
    let start_claims = app
        .world()
        .resource::<ClaimGrid>()
        .claimed_by(opponent)
        .count();
    for _ in 0..FIVE_MINUTES {
        app.update();
    }
    let grid = app.world().resource::<ClaimGrid>();
    assert!(
        grid.claimed_by(opponent).count() > start_claims,
        "the opponent claims more cells than it started with"
    );
    assert!(
        held_cells(&app, opponent) > start_held,
        "the opponent holds more cells after five minutes ({start_held} at the start)"
    );
    let deposits = neutral_deposit_cells(&mut app);
    let grid = app.world().resource::<ClaimGrid>();
    assert!(
        deposits
            .iter()
            .any(|&cell| grid.is_claimed_by(cell, opponent)),
        "its line reaches a neutral deposit"
    );
}

#[test]
fn in_ai_battle_both_swarms_claim_and_hold_more_cells_after_five_minutes() {
    let mut app = match_app(Scenario::AiBattle);
    let swarms = [SwarmId::PLAYER, SwarmId(1)];
    let start = swarms.map(|swarm| held_cells(&app, swarm));
    for _ in 0..FIVE_MINUTES {
        app.update();
    }
    for (swarm, start) in swarms.into_iter().zip(start) {
        assert!(
            held_cells(&app, swarm) > start,
            "{swarm:?} holds more than the {start} cells it started with"
        );
    }
}
