//! The Defender Target: Defender demand is the swarm's target, or its active
//! Threat count if that is greater, whatever ground the swarm holds.

use std::collections::BTreeSet;

use bevy::{prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    Presentation,
    brush_policy::BrushAction,
    build_app_with_presentation,
    claim::ClaimGrid,
    nanobot::{
        DefenderTargets, GarrisonPost, HeldGround, HeldGroundPlugin, NanobotType, PopulationDemand,
        PopulationDemandPlugin, SwarmId, SwarmMember, garrisoned_cells,
    },
    replay::MatchOrder,
    scenario_selection::{Scenario, ScenarioSelection},
    session::SessionRules,
    session_lifecycle::StartScenario,
    strategic_runtime::{
        BrushDecision, BrushDriver, ControllerKind, ControllerTelemetry, DefaultController,
        DriveBrush,
    },
    tuning::Tuning,
    ui::{NanoswarmUiSetupPlugin, scenario_menu::ScenarioMenu, tuning_panel::TuningEditor},
};

use crate::brush_policy::{model, unfinished_match_app};

#[path = "../common/mod.rs"]
mod common;

const OPPONENT: SwarmId = SwarmId(7);

fn defender_demand(app: &App, swarm: SwarmId) -> u32 {
    app.world()
        .resource::<PopulationDemand>()
        .desired_for(swarm, NanobotType::Defender)
}

fn target(app: &App, swarm: SwarmId) -> Option<u32> {
    app.world().resource::<DefenderTargets>().get(swarm)
}

#[test]
fn demand_is_the_target_whatever_ground_the_swarm_holds() {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins(HeldGroundPlugin);
    let start = app
        .world()
        .resource::<Tuning>()
        .combat
        .defender_target_start;
    assert_eq!(start, 16, "the shipped starting target");
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        start,
        "with no ground"
    );

    let cells = [IVec2::new(0, 1), IVec2::new(1, 1), IVec2::new(2, 1)];
    common::claim_cells(&mut app, SwarmId::PLAYER, cells);
    common::hold_cells(&mut app, player, &cells);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::new(3, 1)]);
    app.update();
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        start,
        "three held claims and a pending one ask for no more"
    );

    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(IVec2::new(1, 1), SwarmId::PLAYER);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), start);
}

#[test]
fn demand_follows_the_target_the_controller_sets() {
    let mut app = common::sim_app_with_population_demand();
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 40);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 40);
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 0);
    app.update();
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 0);
}

#[test]
fn the_active_threat_count_is_the_demand_when_it_exceeds_the_target() {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins(HeldGroundPlugin);
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    common::hold_cells(&mut app, player, &[IVec2::ZERO]);
    common::claim_cells(&mut app, SwarmId::PLAYER, [IVec2::ZERO]);
    app.update();
    app.update();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 2);
    for x in [64.0, 128.0, 192.0] {
        let hostile = common::spawn_worker_at(&mut app, Vec2::new(x, 64.0));
        app.world_mut()
            .entity_mut(hostile)
            .insert(SwarmMember::new(OPPONENT));
    }
    app.update();
    assert_eq!(
        defender_demand(&app, SwarmId::PLAYER),
        3,
        "three Threats in the Held Cell exceed a target of two"
    );
}

#[test]
fn a_swarm_gets_the_starting_target_when_it_appears_and_a_later_change_does_not_reach_it() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 9;
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(target(&app, SwarmId::PLAYER), Some(9));
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 9);

    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 30;
    app.update();
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(9),
        "a running swarm keeps its target"
    );
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    app.update();
    assert_eq!(
        target(&app, OPPONENT),
        Some(30),
        "a swarm that appears later starts at the new value"
    );
}

/// An app with the game's keyboard handling and a player swarm.
fn keyboard_app() -> App {
    let mut app = common::sim_app_with_population_demand();
    app.add_plugins((
        bevy::app::TaskPoolPlugin::default(),
        bevy::asset::AssetPlugin::default(),
        bevy::diagnostic::FrameCountPlugin,
    ))
    .init_asset::<Font>()
    .init_asset_loader::<bevy::text::FontLoader>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(NanoswarmUiSetupPlugin);
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(target(&app, SwarmId::PLAYER), Some(16));
    app
}

/// Press `keys` together for one frame.
fn press(app: &mut App, keys: &[KeyCode]) {
    {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for &key in keys {
            input.press(key);
        }
    }
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    for &key in keys {
        input.release(key);
    }
    input.clear();
}

#[test]
fn equals_and_minus_change_the_players_target_by_ten_and_with_shift_by_fifty() {
    let mut app = keyboard_app();
    common::record_orders(&mut app);
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(26));
    press(&mut app, &[KeyCode::Equal, KeyCode::ShiftLeft]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(76));
    press(&mut app, &[KeyCode::Minus]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(66));
    press(&mut app, &[KeyCode::Minus, KeyCode::ShiftRight]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(16));
    press(&mut app, &[KeyCode::NumpadAdd]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(26));
    press(&mut app, &[KeyCode::NumpadSubtract]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(16));
    assert_eq!(
        common::logged_orders(&app),
        [26, 76, 66, 16, 26, 16].map(MatchOrder::DefenderTarget),
        "a replay is given every press"
    );
}

#[test]
fn the_target_never_goes_below_zero() {
    let mut app = keyboard_app();
    press(&mut app, &[KeyCode::Minus]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(6));
    press(&mut app, &[KeyCode::Minus]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(0));
    press(&mut app, &[KeyCode::Minus, KeyCode::ShiftLeft]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(0));
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(10));
}

#[test]
fn the_keys_change_only_the_players_target() {
    let mut app = keyboard_app();
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    app.update();
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(26));
    assert_eq!(target(&app, OPPONENT), Some(16));
}

#[test]
fn the_keys_do_nothing_while_a_tuning_field_has_the_keyboard_or_with_no_player() {
    let mut app = keyboard_app();
    {
        let mut editor = app.world_mut().resource_mut::<TuningEditor>();
        editor.open = true;
        editor.focused = Some("rout_radius");
    }
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(16), "a field has focus");
    {
        let mut editor = app.world_mut().resource_mut::<TuningEditor>();
        editor.focused = None;
    }
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(26),
        "the panel alone does not"
    );

    app.world_mut().resource_mut::<SessionRules>().player_swarm = None;
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(26),
        "a spectator has no army"
    );
}

#[test]
fn the_keys_do_nothing_while_the_scenario_menu_is_open() {
    let mut app = keyboard_app();
    app.init_resource::<ScenarioMenu>();
    app.world_mut().resource_mut::<ScenarioMenu>().toggle();
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(16), "the menu is open");
    app.world_mut().resource_mut::<ScenarioMenu>().toggle();
    app.world_mut()
        .resource_mut::<ScenarioMenu>()
        .blocks_world_input = false;
    press(&mut app, &[KeyCode::Equal]);
    assert_eq!(target(&app, SwarmId::PLAYER), Some(26), "the menu is shut");
}

#[test]
fn a_restarted_match_resets_each_swarms_target_to_the_start_value() {
    // The opponent is left to a driver that sets no target, so that only the
    // start value gives it one.
    let mut app = standard_app(|app| {
        app.insert_resource(
            top_down_2d_rts_prototype_nano_swarm::strategic_runtime::OutsideOpponent,
        );
    });
    for _ in 0..3 {
        app.update();
    }
    for swarm in [SwarmId::PLAYER, SwarmId(1)] {
        assert!(target(&app, swarm).is_some(), "{swarm:?} has a target");
    }
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 99);
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set_by_driver(SwarmId(1), 99);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .defender_target_start = 25;
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(99),
        "the running match keeps its target"
    );

    app.world_mut()
        .write_message(StartScenario(Scenario::Standard));
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(target(&app, SwarmId::PLAYER), Some(25));
    let targets = app.world().resource::<DefenderTargets>();
    assert!(
        !targets.is_driven(SwarmId(1)),
        "a restart forgets that the driver set a target"
    );
    assert_ne!(targets.get(SwarmId(1)), Some(99));
}

/// A driver that makes no edits, as a trained driver outside the game may.
struct NoEdits;

impl DriveBrush for NoEdits {
    fn decide(&mut self, _: u64, decisions: Vec<BrushDecision>) -> Vec<Vec<BrushAction>> {
        vec![Vec::new(); decisions.len()]
    }
}

fn claimed_and_held(app: &App, swarm: SwarmId) -> usize {
    garrisoned_cells(
        app.world().resource::<ClaimGrid>(),
        app.world().resource::<HeldGround>(),
        swarm,
    )
    .len()
}

fn decisions(app: &App, swarm: SwarmId) -> u64 {
    app.world()
        .resource::<ControllerTelemetry>()
        .profiles()
        .get(&swarm.0)
        .map_or(0, |profile| profile.reviews)
}

/// Run `app` for `ticks` and check that at each decision of `swarm` its
/// target became four for each cell it claimed and held the tick before.
/// Returns the cells held and the target set at each decision.
fn targets_set_at_each_decision(
    app: &mut App,
    swarm: SwarmId,
    ticks: usize,
) -> BTreeSet<(usize, u32)> {
    let mut set = BTreeSet::new();
    let mut before = (decisions(app, swarm), claimed_and_held(app, swarm));
    let mut seen = 0;
    for _ in 0..ticks {
        app.update();
        let now = decisions(app, swarm);
        if now > before.0 {
            let expected = 4 * before.1 as u32;
            assert_eq!(target(app, swarm), Some(expected), "decision {now}");
            set.insert((before.1, expected));
            seen += 1;
        }
        before = (now, claimed_and_held(app, swarm));
    }
    assert!(seen >= 5, "{seen} decisions");
    set
}

fn standard_app(configure: impl FnOnce(&mut App)) -> App {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    let mut selection = ScenarioSelection::default();
    selection.current = Scenario::Standard;
    app.insert_resource(selection)
        .insert_resource(Tuning::default())
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));
    configure(&mut app);
    app.finish();
    app.cleanup();
    app
}

#[test]
fn a_scripted_plans_target_is_four_for_each_cell_it_claims_and_holds_at_each_decision() {
    let mut app = standard_app(|_| {});
    let opponent = SwarmId(1);
    let set = targets_set_at_each_decision(&mut app, opponent, 12_000);
    assert!(
        set.contains(&(3, 12)),
        "three cells claimed and held set 12: {set:?}"
    );
    assert!(
        set.contains(&(5, 20)),
        "five cells claimed and held set 20: {set:?}"
    );
    assert_eq!(
        target(&app, SwarmId::PLAYER),
        Some(16),
        "the swarm nobody scripts keeps its starting target"
    );
}

#[test]
fn a_swarm_whose_controller_never_sets_a_target_is_given_the_plans_rule() {
    let mut policy = unfinished_match_app(Scenario::Standard, 3, model());
    policy.finish();
    policy.cleanup();
    let set = targets_set_at_each_decision(&mut policy, SwarmId(1), 1_000);
    assert!(set.contains(&(3, 12)), "{set:?}");

    let mut driven = standard_app(|app| {
        app.insert_resource(DefaultController(ControllerKind::Driven))
            .insert_resource(BrushDriver::new(NoEdits));
    });
    let set = targets_set_at_each_decision(&mut driven, SwarmId(1), 1_000);
    assert!(set.contains(&(3, 12)), "{set:?}");
}

#[test]
fn a_target_set_on_a_scripted_swarm_is_replaced_by_its_plan_at_its_next_decision() {
    let mut app = standard_app(|_| {});
    let opponent = SwarmId(1);
    targets_set_at_each_decision(&mut app, opponent, 200);
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set_by_driver(opponent, 999);
    assert_eq!(target(&app, opponent), Some(999));
    let before = decisions(&app, opponent);
    while decisions(&app, opponent) == before {
        app.update();
    }
    assert_eq!(
        target(&app, opponent),
        Some(4 * claimed_and_held(&app, opponent) as u32),
        "the plan owns the target"
    );
}

#[test]
fn a_target_a_scenario_sets_in_its_own_setup_is_kept_when_the_swarm_appears() {
    let mut app = common::sim_app_with_population_demand();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 7);
    common::spawn_swarm_at(&mut app, Vec2::ZERO);
    app.update();
    assert_eq!(target(&app, SwarmId::PLAYER), Some(7));
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 7);
    app.world_mut().spawn((
        top_down_2d_rts_prototype_nano_swarm::nanobot::Swarm {},
        OPPONENT,
    ));
    assert_eq!(
        target(&app, OPPONENT),
        Some(16),
        "a swarm whose setup set none starts at the start value, before any tick"
    );
}

#[test]
fn lowering_the_target_removes_no_defender_and_the_surplus_stays_posted() {
    let mut app = common::sim_app_with_held_ground();
    app.add_plugins(PopulationDemandPlugin);
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = 1;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let (west, middle) = (IVec2::new(0, 1), IVec2::new(1, 1));
    common::hold_cells(&mut app, swarm, &[west, middle]);
    common::claim_cells(&mut app, SwarmId::PLAYER, [west, middle]);
    let defenders = (0..6)
        .map(|index| {
            common::spawn_stationary_defender_at(
                &mut app,
                common::cell_world_center(west) + Vec2::new(index as f32 * 24.0, 0.0),
                SwarmId::PLAYER,
            )
        })
        .collect::<Vec<_>>();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 6);
    for _ in 0..10 {
        app.update();
    }
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 2);
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(defender_demand(&app, SwarmId::PLAYER), 2);
    for defender in &defenders {
        assert!(
            app.world().get_entity(*defender).is_ok(),
            "no Defender is removed"
        );
        assert!(
            app.world().get::<GarrisonPost>(*defender).is_some(),
            "the surplus stays posted"
        );
    }
}
