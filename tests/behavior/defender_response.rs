use std::collections::BTreeSet;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        DefenderResponse, OwnerSwarm, Structure, StructureKind, Swarm, SwarmId, SwarmMember,
        world_to_cell,
    },
};

#[path = "../common/mod.rs"]
mod common;

/// An app in which the player holds `cells`, after held ground is published.
fn held_app(cells: &[IVec2]) -> App {
    let mut app = common::sim_app_with_held_ground();
    let player = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    common::hold_cells(&mut app, player, cells);
    app.update();
    app
}

#[test]
fn worker_and_structure_threats_each_accept_one_response() {
    let threatened_cell = IVec2::new(2, 2);
    let mut app = held_app(&[threatened_cell]);
    let opponent = SwarmId(9);
    let opponent_entity = app.world_mut().spawn((Swarm {}, opponent)).id();

    let center = common::cell_world_center(threatened_cell);
    let hostile_nanobot = common::spawn_worker_at(&mut app, center + Vec2::new(-70.0, 0.0));
    app.world_mut()
        .entity_mut(hostile_nanobot)
        .insert(SwarmMember::new(opponent));
    let hostile_structure = app
        .world_mut()
        .spawn((
            Structure::new(StructureKind::Basic),
            OwnerSwarm(opponent_entity),
            Transform::from_translation((center + Vec2::new(70.0, 0.0)).extend(0.0)),
        ))
        .id();

    let defenders = [
        common::spawn_defender_at(&mut app, center + Vec2::new(-700.0, -120.0)),
        common::spawn_defender_at(&mut app, center + Vec2::new(-700.0, 0.0)),
        common::spawn_defender_at(&mut app, center + Vec2::new(-700.0, 120.0)),
    ];
    assert!(defenders.iter().all(|defender| {
        app.world()
            .entity(*defender)
            .get::<DefenderResponse>()
            .is_none()
    }));

    app.update();

    let responses = defenders
        .into_iter()
        .filter_map(|defender| {
            app.world()
                .entity(defender)
                .get::<DefenderResponse>()
                .map(|response| response.target)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        responses.len(),
        2,
        "one Defender should remain without a response after both Threats are covered",
    );
    assert_eq!(
        responses
            .iter()
            .filter(|target| **target == hostile_nanobot)
            .count(),
        1,
        "the hostile nanobot should accept exactly one response",
    );
    assert_eq!(
        responses
            .iter()
            .filter(|target| **target == hostile_structure)
            .count(),
        1,
        "the hostile structure should accept exactly one response",
    );
}

#[test]
fn hostile_defender_accepts_only_its_two_best_responders() {
    let cell = IVec2::new(2, 2);
    let mut app = held_app(&[cell]);
    let opponent = SwarmId(9);
    app.world_mut().spawn((Swarm {}, opponent));
    let center = common::cell_world_center(cell);
    let hostile = common::spawn_defender_at(&mut app, center);
    app.world_mut()
        .entity_mut(hostile)
        .insert(SwarmMember::new(opponent));
    let [farthest, nearer, nearest] = [-1_000.0, -850.0, -700.0]
        .map(|offset| common::spawn_defender_at(&mut app, center + Vec2::X * offset));

    app.update();

    let target = |entity: Entity| {
        app.world()
            .entity(entity)
            .get::<DefenderResponse>()
            .map(|response| response.target)
    };
    assert_eq!([target(nearest), target(nearer)], [Some(hostile); 2]);
    assert_eq!(target(farthest), None);
}

#[test]
fn response_coverage_pages_beyond_the_per_defender_candidate_bound() {
    let threatened_cell = IVec2::new(2, 2);
    let mut app = held_app(&[threatened_cell]);
    let opponent = SwarmId(9);
    app.world_mut().spawn((Swarm {}, opponent));
    let center = common::cell_world_center(threatened_cell);
    let threats = (0..129)
        .map(|index| {
            let entity =
                common::spawn_worker_at(&mut app, center + Vec2::new(index as f32 * 0.25, 0.0));
            app.world_mut()
                .entity_mut(entity)
                .insert(SwarmMember::new(opponent));
            entity
        })
        .collect::<BTreeSet<_>>();
    let defenders = (0..129)
        .map(|index| {
            common::spawn_defender_at(&mut app, center + Vec2::new(-200.0, index as f32 * 0.25))
        })
        .collect::<Vec<_>>();

    app.update();

    let responses = defenders
        .into_iter()
        .map(|defender| {
            app.world()
                .entity(defender)
                .get::<DefenderResponse>()
                .expect("every bounded page should produce a response")
                .target
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(responses, threats);
}

#[test]
fn responder_crosses_neutral_and_hostile_gaps_without_releasing_its_claim() {
    let start_cell = IVec2::ZERO;
    let threatened_cell = IVec2::new(3, 0);
    let mut app = held_app(&[threatened_cell]);
    let opponent = SwarmId(9);
    app.world_mut().spawn((Swarm {}, opponent));
    {
        let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
        grid.claim(start_cell, SwarmId::PLAYER);
        grid.claim(IVec2::new(2, 0), opponent);
    }
    let defender = common::spawn_defender_at(&mut app, common::cell_world_center(start_cell));
    let target = common::spawn_worker_at(&mut app, common::cell_world_center(threatened_cell));
    app.world_mut()
        .entity_mut(target)
        .insert(SwarmMember::new(opponent));

    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(target),
    );

    for _ in 0..180 {
        app.update();
    }

    let defender_cell = world_to_cell(
        app.world()
            .entity(defender)
            .get::<Transform>()
            .unwrap()
            .translation
            .truncate(),
    );
    assert_eq!(
        defender_cell,
        IVec2::new(2, 0),
        "the responder should cross neutral space and enter the hostile-owned gap",
    );
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(target),
        "crossing unheld space must not invalidate a target that remains in a Held Cell",
    );
}

#[test]
fn higher_danger_preempts_while_same_tier_response_stays_stable() {
    let threatened_cell = IVec2::new(2, 2);
    let mut app = held_app(&[threatened_cell]);
    let opponent = SwarmId(9);
    let opponent_entity = app.world_mut().spawn((Swarm {}, opponent)).id();
    let center = common::cell_world_center(threatened_cell);
    let structure = app
        .world_mut()
        .spawn((
            Structure::new(StructureKind::Basic),
            OwnerSwarm(opponent_entity),
            Transform::from_translation((center + Vec2::new(120.0, 0.0)).extend(0.0)),
        ))
        .id();
    let defender = common::spawn_defender_at(&mut app, center + Vec2::new(-700.0, 0.0));

    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(structure),
    );

    let first_worker = common::spawn_worker_at(&mut app, center + Vec2::new(80.0, 0.0));
    app.world_mut()
        .entity_mut(first_worker)
        .insert(SwarmMember::new(opponent));
    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(first_worker),
        "a hostile nanobot must preempt a structure response",
    );

    let closer_worker = common::spawn_worker_at(&mut app, center + Vec2::new(-180.0, 0.0));
    app.world_mut()
        .entity_mut(closer_worker)
        .insert(SwarmMember::new(opponent));
    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(first_worker),
        "a valid same-tier response must not churn toward a newer closer target",
    );

    let hostile_defender = common::spawn_defender_at(&mut app, center + Vec2::new(180.0, 0.0));
    app.world_mut()
        .entity_mut(hostile_defender)
        .insert(SwarmMember::new(opponent));
    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(hostile_defender),
        "a hostile Defender must preempt a lower-tier nanobot response",
    );
}

#[test]
fn existing_claim_crosses_diagonal_halo_but_halo_does_not_create_work() {
    let territory_cell = IVec2::new(2, 2);
    let mut app = held_app(&[territory_cell]);
    let opponent = SwarmId(9);
    app.world_mut().spawn((Swarm {}, opponent));
    let target = common::spawn_worker_at(&mut app, common::cell_world_center(territory_cell));
    app.world_mut()
        .entity_mut(target)
        .insert(SwarmMember::new(opponent));
    let defender = common::spawn_defender_at(
        &mut app,
        common::cell_world_center(territory_cell) + Vec2::new(-700.0, 0.0),
    );

    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(target),
    );

    let diagonal_halo_cell = territory_cell + IVec2::ONE;
    app.world_mut()
        .entity_mut(target)
        .get_mut::<Transform>()
        .unwrap()
        .translation = common::cell_world_center(diagonal_halo_cell).extend(0.0);
    app.update();
    assert_eq!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .map(|response| response.target),
        Some(target),
        "the existing response must survive a diagonal Pursuit Halo move",
    );

    let beyond_halo_cell = territory_cell + IVec2::splat(2);
    app.world_mut()
        .entity_mut(target)
        .get_mut::<Transform>()
        .unwrap()
        .translation = common::cell_world_center(beyond_halo_cell).extend(0.0);
    app.update();
    assert!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .is_none(),
        "pursuit must end beyond the one-cell halo",
    );

    let halo_only =
        common::spawn_worker_at(&mut app, common::cell_world_center(diagonal_halo_cell));
    app.world_mut()
        .entity_mut(halo_only)
        .insert(SwarmMember::new(opponent));
    app.update();
    assert!(
        app.world()
            .entity(defender)
            .get::<DefenderResponse>()
            .is_none(),
        "a hostile that starts in the halo must not originate response work",
    );
}

mod reach {
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::{GarrisonPost, StrongholdMember, TerritorySnapshot},
        tuning::Tuning,
    };

    use super::*;

    const THREAT: IVec2 = IVec2::new(2, 2);

    /// The player holds a row of twelve cells; an enemy Defender stands in
    /// the third.
    fn row_with_a_hostile_defender() -> (App, Entity) {
        let row = (0..12).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
        let mut app = held_app(&row);
        let opponent = SwarmId(9);
        app.world_mut().spawn((Swarm {}, opponent));
        let hostile = common::spawn_defender_at(&mut app, common::cell_world_center(THREAT));
        app.world_mut()
            .entity_mut(hostile)
            .insert(SwarmMember::new(opponent));
        (app, hostile)
    }

    /// A Defender standing in the Threat's cell, posted to `post`.
    fn posted_to(app: &mut App, post: IVec2) -> Entity {
        let defender = common::spawn_defender_at(app, common::cell_world_center(THREAT));
        app.world_mut()
            .entity_mut(defender)
            .insert(GarrisonPost { cell: post });
        defender
    }

    fn answers(app: &App, defender: Entity) -> bool {
        app.world().get::<DefenderResponse>(defender).is_some()
    }

    #[test]
    fn a_threat_is_answered_by_defenders_posted_within_three_cells_and_by_none_further_away() {
        let (mut app, _) = row_with_a_hostile_defender();
        let near = [IVec2::new(5, 2), IVec2::new(2, 2)].map(|post| posted_to(&mut app, post));
        let far = [IVec2::new(6, 2), IVec2::new(11, 2)].map(|post| posted_to(&mut app, post));
        app.update();
        assert!(near.iter().all(|&defender| answers(&app, defender)));
        assert!(
            far.iter().all(|&defender| !answers(&app, defender)),
            "posted beyond three cells they keep their posts, though they stand beside it"
        );
    }

    #[test]
    fn with_the_reach_at_a_large_value_every_defender_may_answer() {
        let (mut app, _) = row_with_a_hostile_defender();
        app.world_mut()
            .resource_mut::<Tuning>()
            .combat
            .threat_response_reach_cells = 1_000;
        // Four Defenders for two places: the nearest two answer, wherever
        // they are posted.
        let defenders = [11, 8, 6, 5].map(|column| posted_to(&mut app, IVec2::new(column, 2)));
        app.update();
        let answering = defenders
            .iter()
            .filter(|&&defender| answers(&app, defender))
            .count();
        assert_eq!(answering, 2);
    }

    #[test]
    fn a_called_defender_in_a_stronghold_within_reach_answers_and_one_called_further_away_does_not()
    {
        let (mut app, _) = row_with_a_hostile_defender();
        for cell in [IVec2::new(4, 2), IVec2::new(9, 2)] {
            app.world_mut().resource_scope(
                |world, mut strongholds: Mut<top_down_2d_rts_prototype_nano_swarm::nanobot::Strongholds>| {
                    strongholds
                        .set(
                            world.resource::<top_down_2d_rts_prototype_nano_swarm::nanobot::HeldGround>(),
                            SwarmId::PLAYER,
                            cell,
                            10,
                        )
                        .unwrap();
                },
            );
        }
        let in_reach = common::spawn_defender_at(&mut app, common::cell_world_center(THREAT));
        app.world_mut()
            .entity_mut(in_reach)
            .insert(StrongholdMember {
                cell: IVec2::new(4, 2),
            });
        let beyond = common::spawn_defender_at(&mut app, common::cell_world_center(THREAT));
        app.world_mut().entity_mut(beyond).insert(StrongholdMember {
            cell: IVec2::new(9, 2),
        });
        app.update();
        assert!(answers(&app, in_reach));
        assert!(!answers(&app, beyond));
    }

    fn hostile_worker_at(app: &mut App, cell: IVec2, owner: SwarmId) -> Entity {
        let worker = common::spawn_worker_at(app, common::cell_world_center(cell));
        app.world_mut()
            .entity_mut(worker)
            .insert(SwarmMember::new(owner));
        worker
    }

    #[test]
    fn a_lesser_threat_in_reach_is_answered_beside_a_greater_one_nobody_can_reach() {
        let row = (0..12).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
        let mut app = held_app(&row);
        let opponent = SwarmId(9);
        app.world_mut().spawn((Swarm {}, opponent));
        // A hostile Defender, the most dangerous Threat, stands nine cells from
        // the post; a hostile Worker stands beside it.
        let unreachable =
            common::spawn_defender_at(&mut app, common::cell_world_center(IVec2::new(11, 2)));
        app.world_mut()
            .entity_mut(unreachable)
            .insert(SwarmMember::new(opponent));
        let worker = hostile_worker_at(&mut app, THREAT, opponent);
        let defender = posted_to(&mut app, THREAT);
        app.update();
        assert_eq!(
            app.world()
                .get::<DefenderResponse>(defender)
                .map(|response| response.target),
            Some(worker),
            "the Worker beside the post is answered"
        );
    }

    #[test]
    fn more_threats_than_the_candidate_bound_out_of_reach_do_not_hide_one_in_reach() {
        let row = (0..16).map(|x| IVec2::new(x, 2)).collect::<Vec<_>>();
        let mut app = held_app(&row);
        let opponent = SwarmId(9);
        app.world_mut().spawn((Swarm {}, opponent));
        // The Defender stands in the first allocation region and is posted in
        // the second. 130 Workers stand beside it, twelve cells from its post.
        for _ in 0..130 {
            hostile_worker_at(&mut app, IVec2::new(1, 2), opponent);
        }
        let in_reach = hostile_worker_at(&mut app, IVec2::new(14, 2), opponent);
        let defender =
            common::spawn_defender_at(&mut app, common::cell_world_center(IVec2::new(1, 2)));
        app.world_mut().entity_mut(defender).insert(GarrisonPost {
            cell: IVec2::new(13, 2),
        });
        app.update();
        assert_eq!(
            app.world()
                .get::<DefenderResponse>(defender)
                .map(|response| response.target),
            Some(in_reach)
        );
    }

    #[test]
    fn a_threat_nobody_in_reach_can_answer_still_counts_toward_defender_demand() {
        let (mut app, _) = row_with_a_hostile_defender();
        let far = posted_to(&mut app, IVec2::new(11, 2));
        app.update();
        assert!(!answers(&app, far));
        assert_eq!(
            app.world()
                .resource::<TerritorySnapshot>()
                .threat_count(SwarmId::PLAYER),
            1
        );
    }

    #[test]
    fn a_responder_whose_threat_moves_out_of_reach_finishes_its_response() {
        let (mut app, hostile) = row_with_a_hostile_defender();
        let defender = posted_to(&mut app, IVec2::new(2, 2));
        app.update();
        assert!(answers(&app, defender));
        app.world_mut()
            .get_mut::<Transform>(hostile)
            .unwrap()
            .translation = common::cell_world_center(IVec2::new(9, 2)).extend(0.0);
        app.update();
        assert_eq!(
            app.world()
                .get::<DefenderResponse>(defender)
                .map(|response| response.target),
            Some(hostile),
            "it goes on answering the Threat that left its reach"
        );
    }
}
