//! Integration tests for issue #21: Planned Structure foundation.
//!
//! Each test isolates one behaviour so a failure points at a single
//! acceptance bullet. The slice is "foundation + one demo kind":
//! the demo kind is Source Stockpile, the lifecycle is visible
//! planning, one-worker reservation, worker-time progress, and
//! completion into a real `Stockpile`. V1 build work consumes no
//! minerals, so the resource ledger stays flat across the build.

use bevy::{math::Vec2, prelude::*};
use top_down_2d_rts_prototype_nano_swarm::tuning::Tuning;
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    nanobot::{
        Commitment, Health, OwnerSwarm, PlannedStructure, PlannedStructureClaim,
        PlannedStructureProgress, Swarm, SwarmId, completed_visual_color,
        nanobot_death_cleanup_system, planned_visual_color,
    },
    resources::{ResourceKind, ResourceLedger, Stockpile},
    structure_sprites::{StructureVisual, StructureVisualState},
};

#[path = "../common/mod.rs"]
mod common;

/// Shipped construction work plus bounded claim and exterior-approach time.
fn plan_completion_tick_budget() -> u32 {
    Tuning::default().construction.work_ticks + 120
}

fn build_app() -> App {
    common::sim_app_with_planned()
}

#[test]
fn build_paint_alone_stays_empty_across_repeated_ticks() {
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    app.world_mut().resource_mut::<ClaimGrid>().claim(
        cell,
        top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER,
    );

    for _ in 0..5 {
        app.update();
    }

    let world = app.world_mut();
    let count = world.query::<&PlannedStructure>().iter(world).count();
    assert_eq!(count, 0, "Build paint alone must remain construction-inert");
}

#[test]
fn planned_structure_not_emerged_for_gather_only_cell() {
    // Build intent is the demand layer for the planned-structure
    // foundation. A Gather-only cell does not express
    // construction demand, so no PlannedStructure emerges.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    app.world_mut().resource_mut::<ClaimGrid>().claim(
        cell,
        top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmId::PLAYER,
    );

    for _ in 0..3 {
        app.update();
    }

    let world = app.world_mut();
    let mut q = world.query::<&PlannedStructure>();
    let count = q.iter(world).count();
    assert_eq!(
        count, 0,
        "Gather-only cell must not spawn a PlannedStructure"
    );
}

#[test]
fn player_worker_ignores_enemy_owned_planned_structure() {
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let enemy_swarm = app
        .world_mut()
        .spawn((
            Swarm {},
            SwarmId(1),
            Transform::from_translation(center.extend(0.0)),
        ))
        .id();
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    app.world_mut()
        .entity_mut(planned)
        .insert(OwnerSwarm(enemy_swarm));
    let worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    app.update();

    let world = app.world_mut();
    assert!(
        world
            .entity(worker)
            .get::<PlannedStructureClaim>()
            .is_none(),
        "player Worker must not claim enemy-owned PlannedStructure"
    );
    let planned_state = world.entity(planned).get::<PlannedStructure>().unwrap();
    assert!(
        planned_state.active_worker().is_none(),
        "enemy-owned PlannedStructure must remain unclaimed by player Worker"
    );
}

#[test]
fn idle_worker_claims_one_unclaimed_planned_structure() {
    // Acceptance: "A Worker can claim one unclaimed Planned
    // Structure." An idle worker placed in a Build cell with
    // a single planned structure must receive a claim and
    // become the planned structure's `active_worker`.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    for _ in 0..40 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(planned)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let claim = world
        .entity(worker)
        .get::<PlannedStructureClaim>()
        .expect("idle worker must claim the planned structure");
    assert_eq!(claim.target, planned);
    let planned_state = world.entity(planned).get::<PlannedStructure>().unwrap();
    assert_eq!(
        planned_state.active_worker(),
        Some(worker),
        "planned structure must record the worker as active_worker"
    );
}

#[test]
fn only_one_worker_can_claim_a_planned_structure() {
    // Acceptance: "Other Workers do not work on an already
    // claimed Planned Structure." Two idle workers and one
    // planned structure: only one worker ends up with a
    // claim; the other stays idle.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let worker_a = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);
    let worker_b = common::spawn_worker_at(&mut app, center - Vec2::X * 68.0);

    for _ in 0..40 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(planned)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }

    let world = app.world();
    let planned_state = world.entity(planned).get::<PlannedStructure>().unwrap();
    let active = planned_state
        .active_worker()
        .expect("the planned structure must be claimed");
    assert!(
        active == worker_a || active == worker_b,
        "the active worker must be one of the two idle workers"
    );
    let claim_count_a = world
        .entity(worker_a)
        .get::<PlannedStructureClaim>()
        .is_some();
    let claim_count_b = world
        .entity(worker_b)
        .get::<PlannedStructureClaim>()
        .is_some();
    let claim_count = (claim_count_a as u32) + (claim_count_b as u32);
    assert_eq!(
        claim_count, 1,
        "exactly one worker must hold the claim; got a={} b={}",
        claim_count_a, claim_count_b
    );
}

#[test]
fn surviving_worker_finishes_plan_after_claiming_worker_dies() {
    let mut app = build_app();
    app.add_systems(FixedLast, nanobot_death_cleanup_system);
    let cell = IVec2::ZERO;
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let workers = [
        common::spawn_worker_at(&mut app, center + Vec2::X * 68.0),
        common::spawn_worker_at(&mut app, center - Vec2::X * 68.0),
    ];

    for _ in 0..40 {
        app.update();
        if app
            .world()
            .get::<PlannedStructure>(planned)
            .is_some_and(|plan| plan.active_worker().is_some())
        {
            break;
        }
    }
    let claiming_worker = app
        .world()
        .entity(planned)
        .get::<PlannedStructure>()
        .unwrap()
        .active_worker()
        .expect("one Worker claims the plan");
    assert!(workers.contains(&claiming_worker));
    app.world_mut()
        .entity_mut(claiming_worker)
        .get_mut::<Health>()
        .unwrap()
        .current = 0;

    for _ in 0..plan_completion_tick_budget() {
        app.update();
    }

    assert!(app.world().get_entity(claiming_worker).is_err());
    assert!(
        app.world()
            .entity(planned)
            .get::<PlannedStructure>()
            .is_none(),
        "a dead claim holder releases the plan for a surviving Worker",
    );
    assert!(app.world().entity(planned).get::<Stockpile>().is_some());
}

#[test]
fn replacement_worker_finishes_plan_after_live_claim_is_revoked() {
    let mut app = build_app();
    let cell = IVec2::ZERO;
    let center = common::cell_world_center(cell);
    let replacement = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);
    let former_claimant =
        common::spawn_worker_at(&mut app, center + Vec2::splat(10.0 * ZONE_BLOCK_SIZE));
    app.world_mut()
        .entity_mut(former_claimant)
        .insert(Commitment::Working);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    {
        let mut state = *app
            .world()
            .entity(planned)
            .get::<PlannedStructure>()
            .unwrap();
        assert!(state.try_claim(former_claimant));
        app.world_mut().entity_mut(planned).insert(state);
    }

    for _ in 0..plan_completion_tick_budget() {
        app.update();
    }

    assert!(app.world().get_entity(former_claimant).is_ok());
    assert!(app.world().get_entity(replacement).is_ok());
    let remaining = app
        .world()
        .entity(planned)
        .get::<PlannedStructure>()
        .copied();
    let replacement_claim = app
        .world()
        .entity(replacement)
        .get::<PlannedStructureClaim>()
        .copied();
    let former_claim = app
        .world()
        .entity(former_claimant)
        .get::<PlannedStructureClaim>()
        .copied();
    assert!(
        remaining.is_none(),
        "a live Worker without matching claim markers must release the plan; remaining={remaining:?}, replacement_claim={replacement_claim:?}, former_claim={former_claim:?}",
    );
    assert!(app.world().entity(planned).get::<Stockpile>().is_some());
}

#[test]
fn claimed_planned_structure_is_skipped_by_other_workers() {
    // Acceptance: "Other Workers do not work on an already
    // claimed Planned Structure." A second worker that wakes
    // up after the first has already claimed must NOT take
    // the same planned structure. We model the late claim by
    // stamping the reservation manually and then running the
    // claim system on a second idle worker.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    // Pre-claim the planned structure with both sides of the reservation. The
    // test focuses on the "skip claimed" half of the contract.
    let claiming_worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);
    {
        let world = app.world_mut();
        let mut state = *world.entity(planned).get::<PlannedStructure>().unwrap();
        assert!(state.try_claim(claiming_worker));
        world.entity_mut(planned).insert(state);
        world
            .entity_mut(claiming_worker)
            .insert(PlannedStructureClaim {
                cell,
                target: planned,
            });
    }
    // Late worker that tries to claim after the first.
    let late_worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    for _ in 0..3 {
        app.update();
    }

    let world = app.world();
    let late_claim = world.entity(late_worker).get::<PlannedStructureClaim>();
    assert!(
        late_claim.is_none(),
        "late worker must not be able to claim a planned structure that is already reserved"
    );
    let late_progress = world.entity(late_worker).get::<PlannedStructureProgress>();
    assert!(
        late_progress.is_none(),
        "late worker must not be in progress on a reserved planned structure"
    );
    let planned_state = world.entity(planned).get::<PlannedStructure>().unwrap();
    assert_eq!(
        planned_state.active_worker(),
        Some(claiming_worker),
        "reservation must be preserved across later claim attempts"
    );
}

#[test]
fn worker_time_advances_build_progress() {
    // Acceptance: "Worker time advances build progress." A
    // worker that has arrived at a planned structure must
    // see the `work_remaining` counter drop by 1 each tick
    // it spends in the working state.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    // Place the worker inside the planned structure's stop
    // threshold so the arrive system promotes it to progress
    // on the same tick the claim system fires.
    let _worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    // 1 tick for claim + arrive (worker is already at the
    // cell center), then DEFAULT ticks to consume the budget.
    let total_ticks = plan_completion_tick_budget() as usize;
    for _ in 0..total_ticks {
        app.update();
    }

    let world = app.world_mut();
    // The planned structure is either still in flight (work
    // remaining > 0) or has been promoted (no PlannedStructure
    // component on the entity). Both are valid post-build
    // states; the contract is "work_remaining decreases while
    // a worker is in the progress state".
    let still_planned = world.entity(planned).get::<PlannedStructure>().copied();
    if let Some(state) = still_planned {
        assert!(
            state.available_work() < Tuning::default().construction.work_ticks,
            "work_remaining must decrease as the worker spends time; got {}",
            state.available_work()
        );
    }
}

#[test]
fn completion_replaces_planned_with_stockpile() {
    // Acceptance: "Completion replaces the Planned Structure
    // with the appropriate completed structure for the demo
    // kind." A planned structure that reaches 0 work
    // remaining is replaced with a `Stockpile` carrying
    // the Source Stockpile demo shape, and the visual flips
    // to the completed color.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let _worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    // 1 tick for claim + arrive, then the work budget, then
    // a buffer. The build should be done well before the loop
    // ends.
    let total_ticks = plan_completion_tick_budget() as usize;
    for _ in 0..total_ticks {
        app.update();
    }

    let world = app.world_mut();
    let planned_after = world.entity(planned).get::<PlannedStructure>();
    assert!(
        planned_after.is_none(),
        "PlannedStructure must be removed on completion"
    );
    let stockpile = world
        .entity(planned)
        .get::<Stockpile>()
        .expect("completion must replace PlannedStructure with a Stockpile");
    assert_eq!(stockpile.kind, ResourceKind::Minerals);
    assert_eq!(stockpile.amount, 0);
    let sprite = world
        .entity(planned)
        .get::<Sprite>()
        .expect("completed structure must carry a Sprite for the visual flip");
    assert_eq!(
        sprite.color,
        completed_visual_color(),
        "completed visual must use the completed color"
    );
}

#[test]
fn a_plan_without_a_build_cost_completes_without_minerals() {
    // The default tuning sets no Build Cost, so the build needs no
    // material source and leaves the resource ledger untouched.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let _planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let _worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    let total_ticks = plan_completion_tick_budget() as usize;
    for _ in 0..total_ticks {
        app.update();
    }

    let ledger = app.world().resource::<ResourceLedger>();
    assert!(ledger.is_empty(), "a free build must not touch the ledger");
    assert_eq!(ledger.total(ResourceKind::Minerals), 0);
    let world = app.world_mut();
    let mut q = world.query::<&Stockpile>();
    assert_eq!(
        q.iter(world).count(),
        1,
        "exactly one completed Stockpile must exist after the build"
    );
}

#[test]
fn idle_worker_in_build_cell_with_planned_idles_when_far() {
    // A worker placed far from the planned structure is
    // claimed, walks toward it, and only when it arrives does
    // progress start. This pins the "worker time advances"
    // contract: the planned structure is NOT decremented
    // during travel.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    // Place the worker one cell away so it has to walk.
    let far_pos = center + Vec2::new(ZONE_BLOCK_SIZE * 2.0, 0.0);
    let _worker = common::spawn_worker_at(&mut app, far_pos);

    // 1 tick for claim. The worker is now moving but has not
    // arrived. The planned structure's work_remaining must
    // still equal the full budget.
    app.update();
    let world = app.world();
    let planned_state = world.entity(planned).get::<PlannedStructure>().unwrap();
    assert_eq!(
        planned_state.available_work(),
        Tuning::default().construction.work_ticks,
        "work_remaining must not decrease before the worker arrives"
    );
}

#[test]
fn demand_spawned_planned_structure_preserves_swarm_ownership() {
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let swarm = common::spawn_swarm_at(&mut app, center);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    app.world_mut()
        .entity_mut(planned)
        .insert(OwnerSwarm(swarm));
    let _worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    let total_ticks = plan_completion_tick_budget() as usize;
    for _ in 0..total_ticks {
        app.update();
    }
    let world = app.world_mut();
    let owner_after = world
        .query::<&OwnerSwarm>()
        .iter(world)
        .next()
        .expect("OwnerSwarm must be preserved on the completed structure");
    assert_eq!(owner_after.0, swarm, "completed structure keeps ownership");
}

#[test]
fn manually_seeded_planned_structure_can_be_unowned() {
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let planned_entity = common::spawn_planned_structure_at_cell(&mut app, cell);

    app.update();

    let world = app.world_mut();
    let has_owner = world.entity(planned_entity).get::<OwnerSwarm>().is_some();
    assert!(!has_owner, "unowned demand fixtures remain unowned");
    let swarm_count = world.query::<&Swarm>().iter(world).count();
    assert_eq!(swarm_count, 0);
}

#[test]
fn planned_structure_visual_flip_is_observable_via_sprite_color() {
    // Acceptance: "Planned Structures are visibly distinct
    // from completed structures." The Sprite color is the
    // visual hook the test pins. The planned color and the
    // completed color must differ, and the same entity must
    // transition from one to the other on completion.
    let mut app = build_app();
    let cell = IVec2::new(0, 0);
    let center = common::cell_world_center(cell);
    let planned = common::spawn_planned_structure_at_cell(&mut app, cell);
    let _worker = common::spawn_worker_at(&mut app, center + Vec2::X * 68.0);

    // Capture the planned visual before the build runs.
    app.update();
    let pre_entity = app.world().entity(planned);
    let pre_color = pre_entity
        .get::<Sprite>()
        .map(|s| s.color)
        .expect("PlannedStructure must carry a Sprite for the visual");
    assert_eq!(pre_color, planned_visual_color());
    assert_eq!(
        pre_entity.get::<StructureVisual>(),
        Some(&StructureVisual {
            kind: top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::SourceStockpile,
            state: StructureVisualState::Planned,
        })
    );

    // Drive the build to completion.
    let total_ticks = plan_completion_tick_budget() as usize;
    for _ in 0..total_ticks {
        app.update();
    }
    let post_entity = app.world().entity(planned);
    let post_color = post_entity
        .get::<Sprite>()
        .map(|s| s.color)
        .expect("completed structure must still carry a Sprite");
    assert_eq!(post_color, completed_visual_color());
    assert_eq!(
        post_entity.get::<StructureVisual>(),
        Some(&StructureVisual {
            kind: top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::SourceStockpile,
            state: StructureVisualState::Completed,
        })
    );
    assert_ne!(
        pre_color, post_color,
        "the visual must flip from planned to completed on promotion"
    );
}

#[test]
fn every_kind_preserves_aligned_authored_rectangle_through_completion() {
    use top_down_2d_rts_prototype_nano_swarm::{nanobot::PlannedKind, navigation::align_structure};
    for kind in PlannedKind::ALL {
        let mut app = common::sim_app_with_planned();
        let cell = IVec2::new(-1, 0);
        let entity = common::spawn_planned_structure_of_kind_at_cell(&mut app, cell, kind);
        // Requested 128x192 becomes 144x216. Even X width puts its center on a boundary.
        let transform = align_structure(
            Transform::from_xyz(-155.0, 110.0, 0.0).with_scale(Vec3::new(2.0, 3.0, 1.0)),
        );
        assert!((transform.translation.truncate() - Vec2::new(-144.0, 108.0)).length() < 0.001);
        app.world_mut().entity_mut(entity).insert(transform);
        {
            let mut state = app.world_mut().get_mut::<PlannedStructure>(entity).unwrap();
            *state = state.with_work_remaining(1);
        }
        let worker = common::spawn_worker_at(&mut app, Vec2::new(-36.0, 108.0));
        for _ in 0..100 {
            app.update();
            if app.world().get::<PlannedStructure>(entity).is_none() {
                break;
            }
        }
        let completed = app.world().entity(entity);
        assert!(
            completed.get::<PlannedStructure>().is_none(),
            "{kind:?} failed to complete; worker {worker:?}"
        );
        let actual = completed.get::<Transform>().unwrap();
        assert!(
            (actual.translation - transform.translation).length() < 0.001,
            "{kind:?} moved"
        );
        assert!(
            (actual.scale - transform.scale).length() < 0.001,
            "{kind:?} resized"
        );
        if kind == PlannedKind::Filament {
            assert!(
                completed.get::<Sprite>().is_none(),
                "lines use procedural art"
            );
        } else {
            let size =
                completed.get::<Sprite>().unwrap().custom_size.unwrap() * actual.scale.truncate();
            assert!(
                (size - Vec2::new(144.0, 216.0)).length() < 0.001,
                "{kind:?}: {size}"
            );
        }
    }
}

#[test]
fn finished_construction_does_not_recruit_another_worker_while_access_is_pending() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Nanobot, NanobotType, StructureClearing, SwarmMember, worker_planned_structure_claim_system,
    };
    let mut app = App::new();
    app.add_systems(Update, worker_planned_structure_claim_system);
    let site = app
        .world_mut()
        .spawn((
            PlannedStructure::new(
                top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind::SinkStockpile,
                IVec2::ZERO,
            )
            .with_work_remaining(0),
            StructureClearing::awaiting_validation(Vec2::new(108.0, 36.0)),
            Transform::from_xyz(36.0, 36.0, 0.0),
        ))
        .id();
    let worker = app
        .world_mut()
        .spawn((
            Nanobot {},
            NanobotType::Worker,
            SwarmMember::new(SwarmId::PLAYER),
            Transform::from_xyz(108.0, 36.0, 0.0),
        ))
        .id();

    app.update();

    assert!(app.world().get::<PlannedStructureClaim>(worker).is_none());
    assert!(
        app.world()
            .get::<PlannedStructure>(site)
            .unwrap()
            .active_worker()
            .is_none()
    );
}

#[test]
fn a_worker_takes_the_filaments_of_the_earliest_claimed_cell_first_however_far() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind;
    const FAR: IVec2 = IVec2::new(0, 0);
    const NEAR: IVec2 = IVec2::new(3, 0);
    for (claims, first) in [([FAR, NEAR], FAR), ([NEAR, FAR], NEAR)] {
        let mut app = build_app();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        for cell in claims {
            app.world_mut()
                .resource_mut::<ClaimGrid>()
                .claim(cell, SwarmId::PLAYER);
        }
        let mut plan_in = |cell| {
            let plan = common::spawn_planned_structure_of_kind_at_cell(
                &mut app,
                cell,
                PlannedKind::Filament,
            );
            app.world_mut().entity_mut(plan).insert(OwnerSwarm(swarm));
            plan
        };
        let (far, near) = (plan_in(FAR), plan_in(NEAR));
        common::spawn_worker_at(&mut app, common::cell_world_center(NEAR));
        for _ in 0..40 {
            app.update();
        }
        let active = |plan| {
            app.world()
                .get::<PlannedStructure>(plan)
                .and_then(PlannedStructure::active_worker)
        };
        let (taken, other) = if first == FAR {
            (far, near)
        } else {
            (near, far)
        };
        assert!(active(taken).is_some(), "claimed in the order {claims:?}");
        assert!(active(other).is_none(), "claimed in the order {claims:?}");
    }
}

#[test]
fn within_the_earliest_claimed_cell_a_worker_takes_the_nearest_filament() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::PlannedKind;
    const CELL: IVec2 = IVec2::ZERO;
    let (west, east) = (Vec2::new(100.0, 256.0), Vec2::new(400.0, 256.0));
    for (spawned, worker_at) in [
        ([west, east], east),
        ([east, west], east),
        ([west, east], west),
    ] {
        let mut app = build_app();
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(CELL, SwarmId::PLAYER);
        let plans = spawned.map(|at| {
            let plan = common::spawn_planned_structure_of_kind_at_cell(
                &mut app,
                CELL,
                PlannedKind::Filament,
            );
            let mut entity = app.world_mut().entity_mut(plan);
            entity.insert(OwnerSwarm(swarm));
            entity.get_mut::<Transform>().unwrap().translation = at.extend(0.0);
            plan
        });
        common::spawn_worker_at(&mut app, worker_at + Vec2::new(0.0, 60.0));
        for _ in 0..40 {
            app.update();
        }
        let taken = plans
            .into_iter()
            .zip(spawned)
            .filter(|(plan, _)| {
                app.world()
                    .get::<PlannedStructure>(*plan)
                    .and_then(PlannedStructure::active_worker)
                    .is_some()
            })
            .map(|(_, at)| at)
            .collect::<Vec<_>>();
        assert_eq!(taken, [worker_at], "spawned {spawned:?}");
    }
}
