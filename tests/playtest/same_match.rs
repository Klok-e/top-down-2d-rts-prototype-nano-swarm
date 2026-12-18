//! The long comparison with rendering: a Standard match drawn offscreen, with
//! other frame pacing, cosmetic churn and screenshot requests, must play the
//! same as the simulation alone.

#[path = "../common/same_match.rs"]
mod same_match;

use same_match::{Churn, Mode, Pacing, Render, report_agreement};

/// Needs a GPU: run it under the shared GPU lock,
/// `flock /tmp/opencode/nano-swarm-gpu.lock cargo test --test playtest same_match -- --ignored --nocapture`.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter and takes about an hour for 25 minutes; run with `cargo test --test playtest same_match -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_between_the_simulation_alone_and_rendered_runs() {
    let rendered = |draw_every, screenshot_every| Render::Offscreen {
        draw_every,
        screenshot_every,
    };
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
                "rendered, irregular frames, churn, a frame drawn in 7",
                Pacing::Irregular(404),
                Churn::EntitiesAndMarks(505),
                rendered(7, 0),
            ),
            Mode::new(
                "rendered, 2 ticks a frame, churn, a screenshot every 90 frames",
                Pacing::Ticks(2),
                Churn::Entities(606),
                rendered(20, 90),
            ),
        ],
        120,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
