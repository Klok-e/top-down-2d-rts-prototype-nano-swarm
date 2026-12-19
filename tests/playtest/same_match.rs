//! The long comparison with rendering: a Standard match drawn offscreen, with other frame
//! pacing, cosmetic entities and screenshot requests, must play the same in every run.

#[path = "../common/same_match.rs"]
mod harness;

use harness::{Churn, Mode, Pacing, Render, Run, push_match, report_agreement};

fn rendered(draw_every: u32, screenshot_every: u32) -> Render {
    Render::Offscreen {
        draw_every,
        screenshot_every,
    }
}

/// Needs a GPU: run it under the shared GPU lock,
/// `flock /tmp/opencode/nano-swarm-gpu.lock cargo test --test playtest same_match -- --ignored --nocapture`.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter and takes about 40 minutes for 25 minutes; run with `cargo test --test playtest same_match -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_between_rendered_runs() {
    let failures = report_agreement(
        &[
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
        120,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The simulation alone against the same match drawn. They differ from tick 757 (see the
/// maintenance log: "A rendered match differs from the simulation alone"), so this stays
/// ignored until that is found.
#[test]
#[ignore = "known to fail at tick 757 in `structures`; needs a GPU adapter; see docs/agents/maintenance.md"]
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
        ],
        120,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Presentation must not change the archetype of a simulation entity: that would change the
/// order queries visit it in, and with it the match. Between ticks, frames too short to hold
/// a fixed tick run every other schedule, and no entity with a simulation identity may move.
#[test]
#[ignore = "draws offscreen, so it needs a GPU adapter; run under the shared GPU lock with `cargo test --test playtest same_match -- --ignored --nocapture`"]
fn presentation_leaves_the_archetype_of_every_simulation_entity_alone() {
    let spec = push_match();
    let mode = Mode::new(
        "rendered",
        Pacing::Ticks(1),
        Churn::None,
        Render::Offscreen {
            draw_every: 1,
            screenshot_every: 0,
        },
    );
    let mut run = Run::new(mode, &spec);
    let mut moved = Vec::new();
    for tick in (30..=7_200).step_by(30) {
        run.advance_to(tick);
        for id in run.presentation_archetype_changes() {
            moved.push((tick, id));
        }
    }
    assert!(
        moved.is_empty(),
        "presentation changed the archetype of simulation entities (tick, identity): {:?}",
        &moved[..moved.len().min(12)]
    );
}
