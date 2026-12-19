//! `harness = false` screenshot test binary, driven by `libtest-mimic`.
//!
//! Offscreen GPU-rendered visual tests live here, separate from headless
//! `tests/` cargo targets. Each trial drives deterministic `app.update()`
//! iterations without creating a desktop window or winit event loop. See
//! `docs/agents/testing.md` -> "Screenshot evidence".
//!
//! Each test is a callback `fn(&mut TestContext) -> TestFlow` (see
//! `harness.rs`). To add a test: write the `fn` in a module under
//! `screenshots/`, then add a `Trial::test("name", || run(your_fn))`
//! line to the `tests![...]` list in [`main`].
//!
//! Screenshot tests are ignored by default so normal test runs avoid GPU
//! setup. Run them with:
//!
//! ```bash
//! cargo test --test screenshots -- --ignored          # all
//! cargo test --test screenshots -- --ignored smoke     # filter by name
//! cargo test --test screenshots -- --list              # list all
//! ```

#![recursion_limit = "256"]

use std::path::Path;

use libtest_mimic::{Arguments, Conclusion, Failed, Trial};

mod background_terrain;
mod blocked_claims;
mod border_garrisons;
mod brush_feedback;
mod build_zone_placement;
mod combat_presentation;
mod combat_scenes;
mod construction_access;
mod construction_lifecycle;
mod default_map;
mod deposit_presentation;
mod exterior_work;
mod fill_indicators;
mod growth;
mod growth_at_once;
mod harness;
mod held_ground_buff;
mod held_ground_look;
mod held_ground_network;
mod local_avoidance;
mod long_match_look;
mod match_banner;
mod nanobot_presentation;
mod navigation_geometry;
mod opponent_gameplay_loop;
mod physical_logistics;
mod production_exits;
mod regional_allocation;
mod scenario_menu;
mod smoke;
mod stronghold_controls;
mod t31_look;
mod tuning_panel;
mod watch_speed;
mod zone_binary_overlay;

use harness::{TestContext, TestFlow, regression, run_screenshot_test};

/// Wraps a screenshot callback in the `Result<(), Failed>` shape
/// `libtest-mimic`'s [`Trial::test`] expects. The artifact path is
/// discarded on success; failure carries the harness error message.
fn run(f: fn(&mut TestContext) -> TestFlow) -> Result<(), Failed> {
    run_screenshot_test(f).map_err(Failed::from).map(|_| ())
}

fn run_with_validation(
    f: fn(&mut TestContext) -> TestFlow,
    validate: fn(&Path) -> Result<(), String>,
) -> Result<(), Failed> {
    let path = run_screenshot_test(f).map_err(Failed::from)?;
    validate(&path).map_err(Failed::from)
}

fn main() -> std::process::ExitCode {
    let mut args = Arguments::from_args();

    // Trials share GPU and artifact paths. Keep execution serial even though
    // no main-thread window/event-loop constraint remains.
    args.test_threads = Some(1);

    // Each test is ignored so default run skips GPU setup. `--ignored` runs
    // only ignored tests, matching standard `cargo test` convention.
    let tests = vec![
        Trial::test("ai_battle_spectator", || {
            harness::run_screenshot_test_for_scenario(
                scenario_menu::ai_battle_spectator,
                top_down_2d_rts_prototype_nano_swarm::scenario_selection::Scenario::AiBattle,
            )
            .map(|_| ())
            .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("ai_battle_status", || {
            harness::run_screenshot_test_for_scenario(
                scenario_menu::ai_battle_status,
                top_down_2d_rts_prototype_nano_swarm::scenario_selection::Scenario::AiBattle,
            )
            .map(|_| ())
            .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("match_victory_banner", || run(match_banner::victory_banner))
            .with_ignored_flag(true),
        Trial::test("match_defeat_banner", || run(match_banner::defeat_banner))
            .with_ignored_flag(true),
        Trial::test("match_draw_banner", || run(match_banner::draw_banner)).with_ignored_flag(true),
        Trial::test("hud_attack_and_wipeout", || {
            run(match_banner::hud_attack_and_wipeout)
        })
        .with_ignored_flag(true),
        Trial::test("hud_defender_production", || {
            run(match_banner::hud_defender_production)
        })
        .with_ignored_flag(true),
        Trial::test("hud_defender_target", || {
            run(match_banner::hud_defender_target)
        })
        .with_ignored_flag(true),
        Trial::test("scenario_menu", || run(scenario_menu::scenario_menu)).with_ignored_flag(true),
        Trial::test("replay_menu", || run(scenario_menu::replay_menu)).with_ignored_flag(true),
        Trial::test("tuning_panel", || {
            harness::run_screenshot_test_at_size(tuning_panel::tuning_panel, (800, 600))
                .map(|_| ())
                .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("deposit_presentation", || {
            run_with_validation(
                deposit_presentation::deposit_presentation,
                deposit_presentation::validate_deposit_presentation,
            )
        })
        .with_ignored_flag(true),
        Trial::test("default_map", || run(default_map::default_map)).with_ignored_flag(true),
        Trial::test("held_ground_network", || {
            harness::run_screenshot_test_for_scenario(
                held_ground_network::held_ground_network,
                top_down_2d_rts_prototype_nano_swarm::scenario_selection::Scenario::AiBattle,
            )
            .map(|_| ())
            .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("startup_formations", || {
            harness::run_screenshot_test_before_simulation(local_avoidance::startup_formations)
                .map(|_| ())
                .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("production_exit", || run(production_exits::production_exit))
            .with_ignored_flag(true),
        Trial::test("construction_clearing", || {
            run(construction_lifecycle::construction_clearing)
        })
        .with_ignored_flag(true),
        Trial::test("construction_cancellation", || {
            run(construction_lifecycle::construction_cancellation)
        })
        .with_ignored_flag(true),
        Trial::test("local_avoidance", || run(local_avoidance::local_avoidance))
            .with_ignored_flag(true),
        Trial::test(
            "harness_screenshot_requests_pause_and_resume",
            regression::screenshot_requests_pause_and_resume,
        )
        .with_ignored_flag(true),
        Trial::test(
            "harness_callback_limit_fails",
            regression::callback_limit_fails,
        )
        .with_ignored_flag(true),
        Trial::test(
            "harness_zero_readback_budget_fails_before_pump",
            regression::zero_readback_budget_fails_before_pump,
        )
        .with_ignored_flag(true),
        Trial::test(
            "harness_temporary_output_cleanup_is_raii",
            regression::temporary_output_cleanup_is_raii,
        )
        .with_ignored_flag(true),
        Trial::test(
            "harness_callback_panic_fails",
            regression::callback_panic_fails,
        )
        .with_ignored_flag(true),
        Trial::test(
            "harness_missing_screenshot_fails",
            regression::missing_screenshot_fails,
        )
        .with_ignored_flag(true),
        Trial::test("background_terrain", || {
            run_with_validation(
                background_terrain::background_terrain,
                background_terrain::validate_background_terrain,
            )
        })
        .with_ignored_flag(true),
        Trial::test("brush_feedback", || run(brush_feedback::brush_feedback))
            .with_ignored_flag(true),
        Trial::test("combat_presentation", || {
            run(combat_presentation::combat_presentation)
        })
        .with_ignored_flag(true),
        Trial::test("nanobot_combat_death", || {
            run(combat_presentation::nanobot_combat_death)
        })
        .with_ignored_flag(true),
        Trial::test("support_structure_combat_presentation", || {
            run(combat_presentation::support_structure_combat_presentation)
        })
        .with_ignored_flag(true),
        Trial::test("combat_scene_battle", || run(combat_scenes::battle)).with_ignored_flag(true),
        Trial::test("combat_scene_battle_reduced", || {
            run(combat_scenes::battle_reduced)
        })
        .with_ignored_flag(true),
        Trial::test("combat_scene_skirmish", || run(combat_scenes::skirmish))
            .with_ignored_flag(true),
        Trial::test("combat_motion_144_hz", || {
            run(combat_scenes::rendered_motion)
        })
        .with_ignored_flag(true),
        Trial::test("construction_access", || {
            run(construction_access::construction_access)
        })
        .with_ignored_flag(true),
        Trial::test("build_zone_placement", || {
            run(build_zone_placement::build_zone_placement)
        })
        .with_ignored_flag(true),
        Trial::test("stronghold_menu", || {
            run(stronghold_controls::stronghold_menu)
        })
        .with_ignored_flag(true),
        Trial::test("stronghold_attack", || {
            run(stronghold_controls::stronghold_attack)
        })
        .with_ignored_flag(true),
        Trial::test("stronghold_targeting", || {
            run(stronghold_controls::stronghold_targeting)
        })
        .with_ignored_flag(true),
        Trial::test("border_garrisons", || {
            run(border_garrisons::border_garrisons)
        })
        .with_ignored_flag(true),
        Trial::test("held_ground_buff", || {
            run(held_ground_buff::held_ground_buff)
        })
        .with_ignored_flag(true),
        Trial::test("exterior_work", || run(exterior_work::exterior_work)).with_ignored_flag(true),
        Trial::test("navigation_geometry", || {
            run(navigation_geometry::navigation_geometry)
        })
        .with_ignored_flag(true),
        Trial::test("nanobot_presentation", || {
            run(nanobot_presentation::nanobot_presentation)
        })
        .with_ignored_flag(true),
        Trial::test("fill_indicators", || run(fill_indicators::fill_indicators))
            .with_ignored_flag(true),
        Trial::test("growth", || {
            run_with_validation(growth::growth, growth::compose_strip)
        })
        .with_ignored_flag(true),
        Trial::test("watch_speed", || {
            harness::run_screenshot_test_for_scenario(
                watch_speed::watch_speed,
                top_down_2d_rts_prototype_nano_swarm::scenario_selection::Scenario::AiBattle,
            )
            .map(|_| ())
            .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("blocked_claims", || run(blocked_claims::blocked_claims))
            .with_ignored_flag(true),
        Trial::test("growth_at_once", || run(growth_at_once::growth_at_once))
            .with_ignored_flag(true),
        Trial::test("long_match_ground", || {
            run_with_validation(
                long_match_look::long_match_ground,
                long_match_look::validate_long_match_ground,
            )
        })
        .with_ignored_flag(true),
        Trial::test("claims_at_map_edge", || {
            run_with_validation(
                long_match_look::claims_at_map_edge,
                long_match_look::validate_claims_at_map_edge,
            )
        })
        .with_ignored_flag(true),
        Trial::test("interior_dimming", || {
            run_with_validation(
                long_match_look::interior_dimming,
                long_match_look::validate_interior_dimming,
            )
        })
        .with_ignored_flag(true),
        Trial::test("first_frame", || {
            run_with_validation(
                long_match_look::first_frame,
                long_match_look::validate_first_frame,
            )
        })
        .with_ignored_flag(true),
        Trial::test("still_ground", || {
            run_with_validation(
                held_ground_look::still_ground,
                held_ground_look::validate_still_ground,
            )
        })
        .with_ignored_flag(true),
        Trial::test("held_ground_look_quiet", || {
            run(held_ground_look::look_quiet)
        })
        .with_ignored_flag(true),
        Trial::test("held_ground_look_middle", || {
            run(held_ground_look::look_middle)
        })
        .with_ignored_flag(true),
        Trial::test("held_ground_look_strong", || {
            run(held_ground_look::look_strong)
        })
        .with_ignored_flag(true),
        Trial::test("dying_ground", || run(t31_look::dying_ground)).with_ignored_flag(true),
        Trial::test("border_fight", || run(t31_look::border_fight)).with_ignored_flag(true),
        Trial::test("planned_wire", || run(t31_look::planned_wire)).with_ignored_flag(true),
        Trial::test("smoke", || run(smoke::smoke)).with_ignored_flag(true),
        Trial::test("physical_logistics", || {
            run(physical_logistics::physical_logistics)
        })
        .with_ignored_flag(true),
        Trial::test("restart_refill", || {
            harness::run_screenshot_test_for_scenario(
                physical_logistics::restart_refill,
                top_down_2d_rts_prototype_nano_swarm::scenario_selection::Scenario::Sandbox,
            )
            .map(|_| ())
            .map_err(Failed::from)
        })
        .with_ignored_flag(true),
        Trial::test("opponent_gameplay_loop", || {
            run(opponent_gameplay_loop::opponent_gameplay_loop)
        })
        .with_ignored_flag(true),
        Trial::test("regional_allocation", || {
            run(regional_allocation::regional_allocation)
        })
        .with_ignored_flag(true),
        Trial::test("zone_binary_overlay", || {
            run_with_validation(
                zone_binary_overlay::zone_binary_overlay,
                zone_binary_overlay::validate_zone_binary_overlay,
            )
        })
        .with_ignored_flag(true),
    ];

    let conclusion: Conclusion = libtest_mimic::run(&args, tests);
    conclusion.exit_code()
}
