//! A claim on a cell another swarm holds is refused; a claim whose cell
//! another swarm later takes stays, pending.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::{ClaimAction, ClaimGrid},
    nanobot::{Filament, HeldGround, OwnerSwarm, SwarmId},
    reachability::{ClaimWriteError, SwarmReachabilityMap, apply_claim},
};

#[path = "../common/mod.rs"]
mod common;

const PLAYER: SwarmId = SwarmId::PLAYER;
const OWN: [IVec2; 2] = [IVec2::new(0, 1), IVec2::new(1, 1)];
const HOSTILE: IVec2 = IVec2::new(4, 1);
const FREE: IVec2 = IVec2::new(2, 1);

fn scene() -> (App, common::HeldCellsFixture, common::HeldCellsFixture) {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let player = common::hold_cells(&mut app, swarm, &OWN);
    let opponent = common::hold_cells(&mut app, opponent_swarm, &[HOSTILE]);
    common::claim_cells(&mut app, PLAYER, OWN);
    for _ in 0..12 {
        app.update();
    }
    (app, player, opponent)
}

fn write(
    app: &mut App,
    swarm: SwarmId,
    cell: IVec2,
    action: ClaimAction,
) -> Result<bool, ClaimWriteError> {
    let reachability = SwarmReachabilityMap::new(
        app.world().resource::<ClaimGrid>(),
        [],
        [(PLAYER, Vec2::ZERO), (SwarmId(1), Vec2::ZERO)],
    )
    .expect("the open map is reachable");
    let ground = app.world().resource::<HeldGround>().clone();
    apply_claim(
        &mut app.world_mut().resource_mut::<ClaimGrid>(),
        &reachability,
        Some(&ground),
        swarm,
        cell,
        action,
    )
}

#[test]
fn a_claim_on_a_cell_another_swarm_holds_is_refused() {
    let (mut app, _player, _opponent) = scene();
    assert_eq!(
        write(&mut app, PLAYER, HOSTILE, ClaimAction::Claim),
        Err(ClaimWriteError::HeldByAnother)
    );
    assert!(
        !app.world()
            .resource::<ClaimGrid>()
            .cell(HOSTILE)
            .unwrap()
            .is_claimed_by(PLAYER)
    );
    // Free ground and the swarm's own cells are claimed as before, and a
    // release is always allowed.
    assert_eq!(write(&mut app, PLAYER, FREE, ClaimAction::Claim), Ok(true));
    assert_eq!(
        write(&mut app, PLAYER, OWN[0], ClaimAction::Release),
        Ok(true)
    );
    assert_eq!(
        write(&mut app, PLAYER, OWN[0], ClaimAction::Claim),
        Ok(true)
    );
}

#[test]
fn a_claim_whose_cell_another_swarm_later_takes_is_withdrawn_and_sends_nobody() {
    let (mut app, player, mut opponent) = scene();
    opponent.extend(&mut app, HOSTILE, IVec2::new(3, 1));
    common::claim_cells(&mut app, PLAYER, [IVec2::new(3, 1)]);
    for _ in 0..300 {
        app.update();
    }
    let cell = IVec2::new(3, 1);
    assert_eq!(
        app.world().resource::<HeldGround>().holder(cell),
        Some(SwarmId(1))
    );
    assert!(
        !app.world()
            .resource::<ClaimGrid>()
            .cell(cell)
            .unwrap()
            .is_claimed_by(PLAYER),
        "the claim is withdrawn once the cell is held by another swarm"
    );
    let world = app.world_mut();
    let mut filaments = world.query_filtered::<(&OwnerSwarm, &Transform), With<Filament>>();
    let sent = filaments
        .iter(world)
        .filter(|(owner, transform)| {
            owner.0 == player.owner
                && top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(
                    transform.translation.truncate(),
                ) == cell
        })
        .count();
    assert_eq!(sent, 0, "no Filament of the claimant goes there");
}

#[test]
fn a_cell_a_wave_of_the_claimant_keeps_after_a_win_keeps_its_claim() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::WaveMember;
    let (mut app, mut player, mut opponent) = scene();
    // The Wave wins the cell: the opponent loses it, the claimant's ground
    // reaches it, and a member of the Wave stands in it.
    opponent.release(&mut app, HOSTILE);
    for (from, to) in [
        (OWN[1], FREE),
        (FREE, IVec2::new(3, 1)),
        (IVec2::new(3, 1), HOSTILE),
    ] {
        player.extend(&mut app, from, to);
    }
    common::claim_cells(&mut app, PLAYER, [FREE, IVec2::new(3, 1), HOSTILE]);
    let member = common::spawn_defender_in_cell(&mut app, HOSTILE);
    app.world_mut().entity_mut(member).insert(WaveMember {
        stronghold: OWN[1],
        returning_to: None,
    });
    for _ in 0..300 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<HeldGround>().holder(HOSTILE),
        Some(PLAYER)
    );
    assert!(
        app.world()
            .resource::<ClaimGrid>()
            .cell(HOSTILE)
            .unwrap()
            .is_claimed_by(PLAYER),
        "the claim on a cell its own swarm holds is not withdrawn"
    );
}
