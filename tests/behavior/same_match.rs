//! A match is a function of its orders: the same orders at the same fixed ticks
//! give the same simulation whatever the frame pacing, the cosmetic entities
//! that come and go around it, and whether it is drawn.
//!
//! The short test seeds two armies in contact in a Standard match, so combat,
//! targeting, movement among many bodies and the economy all take part within
//! a few seconds; the long runs, which play a whole Standard match, are ignored
//! tests (see `docs/agents/testing.md`).

#[path = "../common/same_match.rs"]
mod harness;

use std::time::Duration;

use bevy::prelude::*;
use harness::{
    Churn, Mode, Order, Pacing, Render, Run, compare_modes, contact_match, first_divergence,
    report_agreement,
};

use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::{
        AllocationClock, DefenderAttackCooldown, GatherQuotas, MaterialWorkProgress, Nanobot,
        ProductionFacility, SwarmId,
    },
    navigation::{Navigation, RouteGoal, RoutePriority},
    resources::ResourceDeposit,
};

/// Fixed ticks played: 25 seconds, in which the two armies meet and fight.
const SHORT_RUN_TICKS: u64 = 1500;
/// Ticks between checksum marks; `SAME_MATCH_MARK_EVERY=1` finds the exact tick of a difference.
fn mark_every() -> u64 {
    std::env::var("SAME_MATCH_MARK_EVERY")
        .ok()
        .and_then(|every| every.parse().ok())
        .unwrap_or(30)
}

fn modes_that_must_not_matter() -> Vec<Mode> {
    vec![
        Mode::new(
            "three ticks a frame",
            Pacing::Ticks(3),
            Churn::None,
            Render::Off,
        ),
        Mode::new(
            "watched at 4x",
            Pacing::Watched(4),
            Churn::None,
            Render::Off,
        ),
        Mode::new(
            "watched at 16x",
            Pacing::Watched(16),
            Churn::None,
            Render::Off,
        ),
        Mode::new(
            "irregular frames",
            Pacing::Irregular(11),
            Churn::None,
            Render::Off,
        ),
        Mode::new(
            "cosmetic entities coming and going",
            Pacing::Ticks(1),
            Churn::Entities(5),
            Render::Off,
        ),
        Mode::new(
            "irregular frames, cosmetic entities and components",
            Pacing::Irregular(23),
            Churn::EntitiesAndMarks(9),
            Render::Off,
        ),
    ]
}

#[test]
fn the_same_orders_play_the_same_match_in_every_pacing_and_churn_mode() {
    let spec = contact_match();
    let results = compare_modes(
        &spec,
        &Mode::reference(),
        &modes_that_must_not_matter(),
        SHORT_RUN_TICKS,
        mark_every(),
    );
    let divergences = results
        .iter()
        .filter_map(|(mode, divergence)| divergence.as_ref().map(|d| format!("{mode}: {d}")))
        .collect::<Vec<_>>();
    assert!(
        divergences.is_empty(),
        "modes that must not matter changed the match:\n{}",
        divergences.join("\n")
    );
}

#[test]
fn the_short_match_reaches_combat_so_the_comparison_means_something() {
    let mut run = Run::new(Mode::reference(), &contact_match());
    let trace = run.trace(SHORT_RUN_TICKS, mark_every());
    let nanobots = |checksum: &top_down_2d_rts_prototype_nano_swarm::sim_checksum::SimChecksum| {
        checksum
            .categories
            .iter()
            .find(|category| category.name == "nanobots")
            .map(|category| category.records)
            .unwrap()
    };
    let first = nanobots(&trace[0]);
    let last = nanobots(trace.last().unwrap());
    assert!(
        last < first,
        "the armies did not fight: {first} Nanobots at the start, {last} at the end"
    );
}

#[test]
fn two_runs_of_the_same_mode_agree_and_the_checksum_tells_runs_apart() {
    let spec = contact_match();
    let a = Run::new(Mode::reference(), &spec).trace(300, mark_every());
    let b = Run::new(Mode::reference(), &spec).trace(300, mark_every());
    assert_eq!(first_divergence(&a, &b), None);

    let mut other = spec.clone();
    other.orders.push((90, Order::Claim(IVec2::new(1, 0))));
    let c = Run::new(Mode::reference(), &other).trace(300, mark_every());
    let difference = first_divergence(&a, &c).expect("another order changes the match");
    assert!(difference.tick > 90, "{difference}");
}

/// State no other record shows until it decides something later.
#[test]
fn the_checksum_sees_the_clocks_and_windows_that_decide_later_ticks() {
    fn change_one<T: Component<Mutability = bevy::ecs::component::Mutable>>(
        world: &mut World,
        change: impl FnOnce(&mut T),
    ) {
        let mut query = world.query::<&mut T>();
        change(&mut query.iter_mut(world).next().unwrap());
    }
    type Change = fn(&mut World);
    let changes: [(&str, Change); 5] = [
        ("structures", |world| {
            change_one(world, |facility: &mut ProductionFacility| {
                facility.measured_lead_ticks = Some(123.5);
            });
        }),
        ("nanobots", |world| {
            let mut bots = world.query_filtered::<Entity, With<Nanobot>>();
            let bot = bots.iter(world).next().unwrap();
            world
                .entity_mut(bot)
                .insert(MaterialWorkProgress { ticks_elapsed: 7 });
        }),
        ("nanobots", |world| {
            let mut cooldowns = world.query::<&mut DefenderAttackCooldown>();
            let mut cooldown = cooldowns.single_mut(world).unwrap();
            let ticks_remaining = cooldown.ticks_remaining;
            *cooldown = default();
            cooldown.ticks_remaining = ticks_remaining;
        }),
        ("planning", |world| {
            world
                .resource_mut::<AllocationClock>()
                .advance_by(Duration::from_millis(1));
        }),
        ("planning", |world| {
            let deposit = world
                .query_filtered::<Entity, With<ResourceDeposit>>()
                .iter(world)
                .next()
                .unwrap();
            world
                .resource_mut::<GatherQuotas>()
                .record_turned_away(SwarmId(1), deposit);
        }),
    ];
    let mut run = Run::new(Mode::reference(), &contact_match());
    run.advance_to(60);
    // A shot already acquired, which the change takes back.
    let world = run.app().world_mut();
    let bot = world
        .query_filtered::<Entity, With<Nanobot>>()
        .iter(world)
        .next()
        .unwrap();
    world.entity_mut(bot).insert(DefenderAttackCooldown::new(9));
    for (index, (category, change)) in changes.into_iter().enumerate() {
        let before = run.checksum();
        change(run.app().world_mut());
        let (first, ..) = before
            .first_difference(&run.checksum())
            .unwrap_or_else(|| panic!("change {index} leaves the checksum alone"));
        assert_eq!(first, category, "change {index}");
    }

    // Two route requests that differ in nothing but their goal.
    let [near, far] = [900.0, 950.0].map(|x| {
        let mut run = Run::new(Mode::reference(), &contact_match());
        run.app().world().resource::<Navigation>().request(
            Vec2::ZERO,
            RouteGoal::Point(Vec2::new(x, 900.0)),
            SwarmId::PLAYER,
            false,
            RoutePriority::Routine,
        );
        run.checksum()
    });
    let (first, ..) = near.first_difference(&far).expect("the goals differ");
    assert_eq!(first, "navigation");
}

/// The long run, without a GPU. Marks every half second.
#[test]
#[ignore = "plays a 25-minute Standard match three times, about half an hour; run with `cargo test --test behavior same_match::long -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_in_every_simulation_only_mode() {
    let failures = report_agreement(
        &[
            Mode::reference(),
            Mode::new(
                "the reference again",
                Pacing::Ticks(1),
                Churn::None,
                Render::Off,
            ),
            Mode::new(
                "simulation only, 4 ticks a frame, cosmetic entities",
                Pacing::Ticks(4),
                Churn::Entities(101),
                Render::Off,
            ),
            Mode::new(
                "simulation only, irregular frames, cosmetic entities",
                Pacing::Irregular(202),
                Churn::Entities(303),
                Render::Off,
            ),
        ],
        30,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Cosmetic components added to and removed from Nanobots and structures between frames move
/// them between archetypes and so change the order queries visit them in: a loop that depends
/// on that order shows here.
#[test]
#[ignore = "plays a 25-minute Standard match twice, about ten minutes; run with `cargo test --test behavior same_match::long -- --ignored --nocapture` (SAME_MATCH_MINUTES shortens it)"]
fn long_a_standard_match_agrees_with_cosmetic_components_on_simulation_entities() {
    let failures = report_agreement(
        &[
            Mode::reference(),
            Mode::new(
                "simulation only, cosmetic components on Nanobots and structures",
                Pacing::Ticks(1),
                Churn::EntitiesAndMarks(303),
                Render::Off,
            ),
        ],
        30,
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
