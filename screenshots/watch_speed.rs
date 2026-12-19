//! Offscreen evidence of an AI Battle watched at 4x with the match clock, and
//! of the clock while it is paused.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{ui::match_clock::MatchClockText, watch::WatchSpeed};

use crate::harness::{TestContext, TestFlow};

fn clock(world: &mut World) -> String {
    world
        .query_filtered::<&Text, With<MatchClockText>>()
        .single(world)
        .expect("one match clock")
        .0
        .clone()
}

pub fn watch_speed(ctx: &mut TestContext) -> TestFlow {
    match ctx.frame {
        0 => {
            ctx.world.resource_mut::<WatchSpeed>().run_at(4);
        }
        // Six hundred frames of a sixtieth of a second are ten seconds at 1x.
        600 => {
            let text = clock(ctx.world);
            assert!(
                text.starts_with("0:4") || text.starts_with("0:3"),
                "ten seconds at 4x: {text}"
            );
            assert!(text.contains("  4x"), "{text}");
            return TestFlow::Screenshot("watch_speed_4x".into());
        }
        601 => ctx.world.resource_mut::<WatchSpeed>().pause(),
        605 => {
            assert!(clock(ctx.world).ends_with("  paused"));
            return TestFlow::Screenshot("watch_speed_paused".into());
        }
        606 => return TestFlow::Exit,
        _ => {}
    }
    TestFlow::Continue
}
