//! The long comparison with rendering: a Standard match drawn offscreen, with other frame
//! pacing, cosmetic entities and screenshot requests, must play as the simulation alone does.

#[path = "../common/same_match.rs"]
mod harness;

use harness::{
    Churn, Mode, Pacing, Render, Run, View, player_facility, push_match, report_agreement,
    structure_under_fire_match,
};
use top_down_2d_rts_prototype_nano_swarm::nanobot::{ActiveCombatBolts, Structure};

fn rendered(draw_every: u32, screenshot_every: u32) -> Render {
    Render::Offscreen {
        draw_every,
        screenshot_every,
        view: View::Still,
    }
}

/// Needs a GPU: run it under the shared GPU lock,
/// `flock /tmp/opencode/nano-swarm-gpu.lock cargo test --test playtest same_match -- --ignored --nocapture`.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter and takes about 40 minutes for 25 minutes; run with `cargo test --test playtest same_match -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_between_the_simulation_alone_and_rendered_runs() {
    let failures = report_agreement(
        &[
            Mode::reference(),
            Mode::new(
                "rendered, 1 tick a frame, a frame drawn in 30",
                Pacing::Ticks(1),
                Churn::None,
                rendered(30, 0),
            ),
            Mode::new(
                "rendered, irregular frames, cosmetic entities, a frame drawn in 7",
                Pacing::Irregular(404),
                Churn::Entities(505),
                rendered(7, 0),
            ),
            Mode::new(
                "rendered, 2 ticks a frame, cosmetic entities, a screenshot every 90 frames",
                Pacing::Ticks(2),
                Churn::Entities(606),
                rendered(20, 90),
            ),
        ],
        30,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The viewer moves and zooms the camera throughout, so every effect that depends on what is
/// in view comes and goes while the match plays.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter and takes about 15 minutes for 25 minutes; run with `cargo test --test playtest same_match -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_however_the_viewer_moves_the_camera() {
    let failures = report_agreement(
        &[
            Mode::reference(),
            Mode::new(
                "rendered, irregular frames, the camera roams between far and close",
                Pacing::Irregular(707),
                Churn::None,
                Render::Offscreen {
                    draw_every: 30,
                    screenshot_every: 0,
                    view: View::Roaming(808),
                },
            ),
        ],
        30,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Presentation must not change the archetype of a simulation entity: that would change the
/// order queries visit it in, and with it the match. Between ticks, frames too short to hold
/// a fixed tick run every other schedule, and no entity with a simulation identity may move:
/// neither in a quiet match nor with structures under fire in a close view.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter; run under the shared GPU lock with `cargo test --test playtest same_match -- --ignored --nocapture`"]
fn presentation_leaves_the_archetype_of_every_simulation_entity_alone() {
    let mode = Mode::new("rendered", Pacing::Ticks(1), Churn::None, rendered(1, 0));
    let mut moved = Vec::new();
    let mut structure_hits = 0;
    let mut watch = |run: &mut Run, until: u64, every: usize| {
        for tick in (every as u64..=until).step_by(every) {
            run.advance_to(tick);
            for id in run.presentation_archetype_changes() {
                moved.push((tick, id));
            }
            let world = run.app().world();
            structure_hits += world
                .resource::<ActiveCombatBolts>()
                .iter()
                .filter(|bolt| world.get::<Structure>(bolt.target).is_some())
                .count();
        }
    };
    watch(&mut Run::new(mode.clone(), &push_match()), 7_200, 30);

    let mut fight = Run::new(mode, &structure_under_fire_match());
    let target = player_facility(fight.app().world_mut());
    fight.look_at(target, 2.0);
    watch(&mut fight, 600, 1);
    assert!(
        structure_hits > 10,
        "structures were hardly hit: {structure_hits}"
    );

    assert!(
        moved.is_empty(),
        "presentation changed the archetype of simulation entities (tick, identity): {:?}",
        &moved[..moved.len().min(12)]
    );
}
