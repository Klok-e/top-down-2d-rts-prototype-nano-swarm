//! Skirmish Parties: each Front Cell keeps a small party out in the hostile
//! cell beside it, and the swarm takes the cell once the party has emptied it.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        Attacks, CombatPlugin, DefenderResponse, Health, HeldGround, SkirmishMember,
        SkirmishParties, Structure, SwarmId, SwarmMember, WaveMember, world_to_cell,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

use common::HeldCellsFixture;

const PLAYER: SwarmId = SwarmId::PLAYER;
/// The player's Front Cell, and the cells the opponent holds beside it.
const FRONT: IVec2 = IVec2::new(3, 1);
const EAST: IVec2 = IVec2::new(4, 1);
const NORTH: IVec2 = IVec2::new(3, 2);
/// A cell between EAST and NORTH.
const CORNER: IVec2 = IVec2::new(4, 2);
const REVIEW_TICKS: u32 = 20;

struct Scene {
    app: App,
    player: HeldCellsFixture,
    opponent: HeldCellsFixture,
    enemy: SwarmId,
}

/// The player holds and claims FRONT alone, or `player_cells` in [`scene_holding`]; the opponent holds and claims
/// `enemy_cells`, a chain from the first. Posts are reviewed every
/// [`REVIEW_TICKS`].
fn scene(combat: bool, enemy_cells: &[IVec2]) -> Scene {
    scene_holding(combat, &[FRONT], enemy_cells)
}

fn scene_holding(combat: bool, player_cells: &[IVec2], enemy_cells: &[IVec2]) -> Scene {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    if combat {
        app.add_plugins(CombatPlugin);
    }
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = REVIEW_TICKS;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let enemy = *app.world().get::<SwarmId>(opponent_swarm).unwrap();
    let player = common::hold_cells(&mut app, swarm, player_cells);
    let opponent = common::hold_cells(&mut app, opponent_swarm, enemy_cells);
    common::claim_cells(&mut app, enemy, enemy_cells.iter().copied());
    common::claim_cells(&mut app, PLAYER, player_cells.iter().copied());
    for _ in 0..12 {
        app.update();
    }
    Scene {
        app,
        player,
        opponent,
        enemy,
    }
}

impl Scene {
    fn advance(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.app.update();
        }
    }

    /// `count` Defenders of `swarm` in `cell`: ones that never move, or that walk.
    fn defenders(
        &mut self,
        swarm: SwarmId,
        cell: IVec2,
        count: usize,
        walking: bool,
    ) -> Vec<Entity> {
        (0..count)
            .map(|index| {
                let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
                let at = common::cell_world_center(cell) + offset;
                if walking {
                    let defender = common::spawn_defender_at(&mut self.app, at);
                    self.app
                        .world_mut()
                        .entity_mut(defender)
                        .insert(SwarmMember(swarm));
                    defender
                } else {
                    common::spawn_stationary_defender_at(&mut self.app, at, swarm)
                }
            })
            .collect()
    }

    /// The living members of `swarm`'s Skirmish Parties.
    fn party(&mut self, swarm: SwarmId) -> Vec<Entity> {
        let world = self.app.world_mut();
        let mut members = world
            .query::<(Entity, &SkirmishMember, &SwarmMember, &Health)>()
            .iter(world)
            .filter(|(_, _, member, health)| member.0 == swarm && health.current > 0)
            .map(|(entity, ..)| entity)
            .collect::<Vec<_>>();
        members.sort();
        members
    }

    fn target(&self, swarm: SwarmId, front: IVec2) -> Option<IVec2> {
        self.app
            .world()
            .resource::<SkirmishParties>()
            .target_of(swarm, front)
    }

    fn holder(&self, cell: IVec2) -> Option<SwarmId> {
        self.app.world().resource::<HeldGround>().holder(cell)
    }

    fn claimed(&self, cell: IVec2) -> bool {
        self.app
            .world()
            .resource::<ClaimGrid>()
            .is_claimed_by(cell, PLAYER)
    }

    fn cell_of(&self, entity: Entity) -> IVec2 {
        world_to_cell(
            self.app
                .world()
                .get::<Transform>(entity)
                .unwrap()
                .translation
                .truncate(),
        )
    }
}

#[test]
fn a_front_cell_keeps_a_tenth_of_its_defenders_out_rounded_up_and_always_one_at_home() {
    for (defenders, party) in [(20, 2), (21, 3), (4, 1), (2, 1), (1, 0)] {
        let mut scene = scene(false, &[EAST]);
        scene.defenders(PLAYER, FRONT, defenders, false);
        scene.advance(REVIEW_TICKS as usize + 5);
        assert_eq!(
            scene.party(PLAYER).len(),
            party,
            "{defenders} Defenders in the Front Cell"
        );
    }
}

/// A Front Cell of forty Defenders (a party of four) beside an enemy cell
/// holding `hostile` Defenders, after a review.
fn forty_beside(hostile: usize, walking: bool) -> Scene {
    let mut scene = scene(false, &[EAST]);
    scene.defenders(PLAYER, FRONT, 40, walking);
    let enemy = scene.enemy;
    scene.defenders(enemy, EAST, hostile, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    scene
}

#[test]
fn a_party_does_not_set_out_into_a_cell_where_it_would_be_outnumbered_and_its_defenders_stay_posted()
 {
    let scene = &mut forty_beside(30, false);
    assert_eq!(scene.party(PLAYER).len(), 0, "four against thirty");
    assert_eq!(scene.target(PLAYER, FRONT), None);
    // Its Defenders stay where they are posted, the Front Cell.
    let world = scene.app.world_mut();
    let at_home = world
        .query::<(&SwarmMember, &Transform)>()
        .iter(world)
        .filter(|(member, transform)| {
            member.0 == PLAYER && world_to_cell(transform.translation.truncate()) == FRONT
        })
        .count();
    assert_eq!(at_home, 40);
}

#[test]
fn a_party_sets_out_against_up_to_two_hostile_defenders_for_each_member_and_not_against_more() {
    for (hostile, sent) in [(0, 4), (4, 4), (8, 4), (9, 0), (30, 0)] {
        let scene = &mut forty_beside(hostile, false);
        assert_eq!(
            scene.party(PLAYER).len(),
            sent,
            "{hostile} hostile Defenders"
        );
    }
}

#[test]
fn defenders_out_in_a_wave_or_a_party_do_not_make_a_stack() {
    // Thirty hostile Defenders in the cell, all out in a party: nobody
    // stands guard there.
    let mut scene = scene(false, &[EAST]);
    scene.defenders(PLAYER, FRONT, 40, false);
    let enemy = scene.enemy;
    let members = scene.defenders(enemy, EAST, 30, false);
    for member in members {
        scene.app.world_mut().entity_mut(member).insert(WaveMember {
            stronghold: EAST,
            returning_to: None,
        });
    }
    scene.advance(REVIEW_TICKS as usize + 5);
    assert_eq!(scene.party(PLAYER).len(), 4);
}

#[test]
fn a_party_out_in_a_cell_that_fills_with_defenders_is_called_home() {
    let mut scene = forty_beside(2, true);
    let party = scene.party(PLAYER);
    assert_eq!(party.len(), 4);
    // The enemy fills its cell: thirty Defenders stand in it.
    let enemy = scene.enemy;
    scene.defenders(enemy, EAST, 30, false);
    scene.advance(3 * REVIEW_TICKS as usize);
    assert!(scene.party(PLAYER).is_empty(), "the party is called home");
    assert_eq!(scene.target(PLAYER, FRONT), None);
    // The members are marked no more and belong to the Front Cell as before,
    // posted or called, which is what takes them home.
    for member in party {
        assert!(scene.app.world().get::<SkirmishMember>(member).is_none());
    }
}

#[test]
fn a_party_out_is_not_recalled_until_the_hostile_count_passes_a_quarter_more_than_it_sets_out_against()
 {
    // Four set out against up to eight. Ten would be refused, so seed the
    // party against two and raise the count to ten, then eleven.
    let mut scene = forty_beside(2, false);
    assert_eq!(scene.party(PLAYER).len(), 4);
    let enemy = scene.enemy;
    scene.defenders(enemy, EAST, 8, false);
    scene.advance(2 * REVIEW_TICKS as usize);
    assert_eq!(scene.party(PLAYER).len(), 4, "ten against four stays");
    scene.defenders(enemy, EAST, 1, false);
    scene.advance(2 * REVIEW_TICKS as usize);
    assert!(
        scene.party(PLAYER).is_empty(),
        "eleven against four goes home"
    );
}

#[test]
fn the_choice_to_send_a_party_is_the_same_on_every_run() {
    let run = || {
        let mut scene = forty_beside(3, false);
        let party = scene.party(PLAYER);
        (party, scene.target(PLAYER, FRONT))
    };
    assert_eq!(run(), run());
}

#[test]
fn a_dead_member_is_replaced_at_the_next_review() {
    let mut scene = scene(false, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    let party = scene.party(PLAYER);
    assert_eq!(party.len(), 2);
    scene
        .app
        .world_mut()
        .get_mut::<Health>(party[0])
        .unwrap()
        .current = 0;
    scene.advance(REVIEW_TICKS as usize + 5);
    let now = scene.party(PLAYER);
    assert_eq!(now.len(), 2, "the dead are replaced");
    assert!(!now.contains(&party[0]));
    assert!(now.contains(&party[1]), "the survivor stays out");
}

#[test]
fn a_wave_standing_in_the_front_cell_is_not_drawn_on() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{StrongholdMember, Strongholds};
    let mut scene = scene(false, &[EAST]);
    // A Wave of ten, made by a real order, stands in the Front Cell: its
    // Stronghold's one called Defender sets out, and nine more join it.
    scene
        .app
        .world_mut()
        .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
            strongholds
                .set(world.resource::<HeldGround>(), PLAYER, FRONT, 5)
                .unwrap();
        });
    let wave = scene.defenders(PLAYER, FRONT, 10, false);
    scene
        .app
        .world_mut()
        .entity_mut(wave[0])
        .insert(StrongholdMember { cell: FRONT });
    scene.advance(3);
    scene
        .app
        .world_mut()
        .resource_scope(|world, mut attacks: Mut<Attacks>| {
            attacks
                .order(
                    world.resource::<Strongholds>(),
                    world.resource::<HeldGround>(),
                    PLAYER,
                    FRONT,
                    EAST,
                )
                .unwrap();
        });
    scene.advance(3);
    for &member in &wave[1..] {
        scene.app.world_mut().entity_mut(member).insert(WaveMember {
            stronghold: FRONT,
            returning_to: None,
        });
    }
    scene.defenders(PLAYER, FRONT, 20, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    for &member in &wave {
        assert_eq!(scene.cell_of(member), FRONT, "the Wave stands in the cell");
        assert!(scene.app.world().get::<WaveMember>(member).is_some());
    }
    assert_eq!(
        scene.party(PLAYER).len(),
        2,
        "a tenth of the twenty, not of the thirty"
    );
}

#[test]
fn a_defender_away_from_its_cell_is_neither_counted_nor_picked() {
    let mut scene = scene(false, &[EAST]);
    let defenders = scene.defenders(PLAYER, FRONT, 20, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    let party = scene.party(PLAYER);
    assert_eq!(party.len(), 2);
    // Sixteen of the others go away, answering a Threat elsewhere: four
    // stand in the cell, the two members among them, so one is out.
    let away = defenders
        .iter()
        .copied()
        .filter(|defender| !party.contains(defender))
        .take(16)
        .collect::<Vec<_>>();
    for &defender in &away {
        scene
            .app
            .world_mut()
            .get_mut::<Transform>(defender)
            .unwrap()
            .translation = common::cell_world_center(IVec2::new(2, 1)).extend(0.0);
    }
    scene.advance(3 * REVIEW_TICKS as usize);
    let now = scene.party(PLAYER);
    assert_eq!(now.len(), 1, "a tenth of the four standing in the cell");
    assert!(away.iter().all(|defender| !now.contains(defender)));
}

#[test]
fn the_party_goes_to_the_hostile_neighbour_with_the_fewest_defenders_and_stays_while_it_is_hostile_held()
 {
    let mut scene = scene(false, &[EAST, CORNER, NORTH]);
    scene.defenders(scene.enemy, EAST, 1, false);
    scene.defenders(scene.enemy, NORTH, 3, false);
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(REVIEW_TICKS as usize + 5);
    assert_eq!(scene.target(PLAYER, FRONT), Some(EAST));
    // More hostile Defenders move in, to three against the party of two,
    // short of a quarter more: the party keeps its target.
    scene.defenders(scene.enemy, EAST, 2, false);
    scene.advance(3 * REVIEW_TICKS as usize);
    assert_eq!(scene.target(PLAYER, FRONT), Some(EAST));
    assert_eq!(scene.party(PLAYER).len(), 2);
}

#[test]
fn the_party_fires_on_a_worker_a_hauler_and_a_structure_in_its_target() {
    let mut scene = scene(true, &[EAST]);
    let enemy = scene.enemy;
    let centre = common::cell_world_center(EAST);
    let worker = common::spawn_worker_at(&mut scene.app, centre + Vec2::new(40.0, 30.0));
    let hauler = common::spawn_hauler_at(&mut scene.app, centre + Vec2::new(40.0, -30.0));
    for entity in [worker, hauler] {
        scene
            .app
            .world_mut()
            .entity_mut(entity)
            .insert(SwarmMember(enemy));
    }
    let wire = scene.opponent.filaments[&EAST][0];
    let before = scene.app.world().get::<Structure>(wire).unwrap().health;
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(1_500);
    let dead = |scene: &Scene, entity| {
        scene
            .app
            .world()
            .get::<Health>(entity)
            .is_none_or(|health| health.current == 0)
    };
    assert!(dead(&scene, worker), "the Worker");
    assert!(dead(&scene, hauler), "the Hauler");
    let after = scene
        .app
        .world()
        .get::<Structure>(wire)
        .map(|structure| structure.health);
    assert!(after.is_none_or(|after| after < before), "the wire");
}

#[test]
fn the_defending_swarm_answers_the_party_as_a_threat() {
    let mut scene = scene(true, &[EAST]);
    let enemy = scene.enemy;
    // Two hostile Defenders, as many as the party of two.
    let defenders = scene.defenders(enemy, EAST, 2, false);
    scene.defenders(PLAYER, FRONT, 20, true);
    let mut answered = false;
    for _ in 0..2_000 {
        scene.advance(1);
        let party = scene.party(PLAYER);
        answered |= defenders.iter().any(|&defender| {
            scene
                .app
                .world()
                .get::<DefenderResponse>(defender)
                .is_some_and(|response| party.contains(&response.target))
        });
        if answered {
            break;
        }
    }
    assert!(answered, "a hostile Defender in a Held Cell is a Threat");
}

#[test]
fn with_no_hostile_defender_left_the_party_destroys_the_wire_the_cell_is_claimed_and_the_party_goes_home_once_it_is_held()
 {
    let mut scene = scene(true, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(REVIEW_TICKS as usize + 5);
    let party = scene.party(PLAYER);
    assert_eq!(party.len(), 2);
    let mut taken = 0;
    for tick in 0..6_000 {
        scene.advance(1);
        if scene.holder(EAST).is_none() {
            taken = tick;
            break;
        }
    }
    assert!(taken > 0, "the wire is destroyed and nobody holds the cell");
    scene.advance(5);
    assert!(scene.claimed(EAST), "the swarm claims the cell");
    assert_eq!(
        scene.app.world().resource::<Attacks>().of(PLAYER).count(),
        0
    );
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!(counts.ordered, 0, "no Attack is ordered");
    scene.advance(300);
    assert_eq!(
        scene.party(PLAYER).len(),
        2,
        "the party stays until the cell is held"
    );
    for &member in &party {
        assert_eq!(scene.cell_of(member), EAST);
    }

    // The swarm's wire reaches the cell: it holds it, and the party goes home.
    scene.player.extend(&mut scene.app, FRONT, EAST);
    scene.advance(5);
    assert_eq!(scene.holder(EAST), Some(PLAYER));
    scene.advance(REVIEW_TICKS as usize);
    assert!(
        scene
            .target(PLAYER, FRONT)
            .is_none_or(|target| target != EAST)
    );
    assert!(scene.party(PLAYER).is_empty(), "the party is no longer out");
    scene.advance(900);
    for &member in &party {
        assert!(
            scene.app.world().get::<SkirmishMember>(member).is_none(),
            "and back at its post"
        );
    }
}

#[test]
fn a_cell_the_player_released_is_not_claimed_by_a_party_and_releasing_a_claim_sends_it_home() {
    // Refused to the swarm's Automatic Claims as the cell empties.
    let mut scene = scene(true, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(REVIEW_TICKS as usize + 5);
    assert!(scene.target(PLAYER, FRONT).is_some());
    {
        let mut grid = scene.app.world_mut().resource_mut::<ClaimGrid>();
        grid.claim(EAST, PLAYER);
        grid.release(EAST, PLAYER);
    }
    scene.opponent.release(&mut scene.app, EAST);
    scene.advance(10);
    assert_eq!(scene.holder(EAST), None);
    assert!(!scene.claimed(EAST), "a party does not claim it");
    assert!(scene.target(PLAYER, FRONT).is_none(), "and goes home");
    assert!(scene.party(PLAYER).is_empty());

    // Released after the claim.
    let mut scene = self::scene(true, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(REVIEW_TICKS as usize + 5);
    scene.opponent.release(&mut scene.app, EAST);
    scene.advance(5);
    assert!(scene.claimed(EAST));
    assert!(scene.target(PLAYER, FRONT).is_some());
    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .release(EAST, PLAYER);
    scene.advance(5);
    assert!(scene.target(PLAYER, FRONT).is_none(), "the party goes home");
    assert!(scene.party(PLAYER).is_empty());
}

#[test]
fn a_front_cell_on_cut_off_ground_sends_no_party() {
    let mut scene = scene(false, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    assert_eq!(scene.party(PLAYER).len(), 2, "on live ground it sends two");
    // The swarm's larger network of wire lies elsewhere: FRONT is cut off.
    let far = [IVec2::new(10, 10), IVec2::new(11, 10)];
    let owner = scene.player.owner;
    common::claim_cells(&mut scene.app, PLAYER, far);
    let _far_wire = common::hold_cells(&mut scene.app, owner, &far);
    scene.advance(REVIEW_TICKS as usize + 5);
    let ground = scene.app.world().resource::<HeldGround>();
    assert_eq!(ground.cell(FRONT).map(|cell| cell.cut_off), Some(true));
    assert!(
        scene.party(PLAYER).is_empty(),
        "a cut-off Front Cell sends none"
    );
}

#[test]
fn every_swarm_skirmishes_by_the_same_rule() {
    let mut scene = scene(false, &[EAST]);
    let enemy = scene.enemy;
    scene.defenders(enemy, EAST, 20, false);
    scene.defenders(PLAYER, FRONT, 2, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    // The opponent's party of two meets two Defenders and sets out; the
    // player's party of one is outnumbered by twenty and does not.
    assert_eq!(scene.target(enemy, EAST), Some(FRONT));
    assert_eq!(scene.party(enemy).len(), 2);
    assert_eq!(scene.party(PLAYER).len(), 0);
}

#[test]
fn a_party_whose_front_cell_is_lost_goes_home_while_it_is_out() {
    let mut scene = scene(false, &[EAST]);
    scene.defenders(PLAYER, FRONT, 20, false);
    scene.advance(REVIEW_TICKS as usize + 5);
    assert_eq!(scene.party(PLAYER).len(), 2);
    scene.player.release(&mut scene.app, FRONT);
    scene.advance(3);
    assert!(scene.target(PLAYER, FRONT).is_none());
    assert!(
        scene.party(PLAYER).is_empty(),
        "the members are marked no more"
    );
}

#[test]
fn an_emptied_target_the_swarm_cannot_claim_ends_the_party_and_none_is_sent_while_nobody_holds_it()
{
    use top_down_2d_rts_prototype_nano_swarm::{
        nanobot::AutomaticClaims, navigation::Obstacle, reachability::SwarmReachabilityMap,
    };
    let mut scene = scene(false, &[EAST, CORNER, NORTH]);
    // Rock fills EAST, which the swarm's own map does not reach, while NORTH
    // keeps FRONT a Front Cell. NORTH holds more Defenders, so EAST is chosen.
    let centre = common::cell_world_center(EAST);
    common::spawn_rock_rectangle(&mut scene.app, centre, Vec2::splat(257.0));
    let reachability = SwarmReachabilityMap::new(
        scene.app.world().resource::<ClaimGrid>(),
        [Obstacle::Rectangle {
            center: centre,
            half: Vec2::splat(257.0),
        }],
        [(PLAYER, common::cell_world_center(FRONT))],
    )
    .unwrap();
    scene.app.insert_resource(reachability);
    let enemy = scene.enemy;
    scene.defenders(enemy, NORTH, 3, false);
    scene.defenders(PLAYER, FRONT, 20, true);
    scene.advance(REVIEW_TICKS as usize + 5);
    assert_eq!(scene.target(PLAYER, FRONT), Some(EAST));
    scene.opponent.release(&mut scene.app, EAST);
    scene.advance(5);
    assert_ne!(
        scene.target(PLAYER, FRONT),
        Some(EAST),
        "the party at EAST ends"
    );
    assert!(
        scene
            .party(PLAYER)
            .iter()
            .all(|&member| scene.cell_of(member) != EAST),
        "nobody is stuck in the cell"
    );
    scene.advance(5 * REVIEW_TICKS as usize);
    assert_ne!(
        scene.target(PLAYER, FRONT),
        Some(EAST),
        "and none is sent while nobody holds the cell: the party goes to NORTH"
    );
    assert!(!scene.claimed(EAST));
    assert_eq!(
        scene.app.world().resource::<AutomaticClaims>().made(PLAYER),
        0
    );
}
