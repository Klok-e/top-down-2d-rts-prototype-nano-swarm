//! Attacks: an order from a Stronghold sends the called Defenders standing in
//! it into a cell another swarm holds, as a Wave.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::{ClaimClass, ClaimGrid},
    nanobot::{
        AttackRefusal, Attacks, CombatPlugin, DefenderPosture, DefenderRoles, GarrisonPost,
        HeldGround, StrongholdMember, Strongholds, SwarmId, SwarmMember, WaveMember, world_to_cell,
    },
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

use common::HeldCellsFixture;

const PLAYER: SwarmId = SwarmId::PLAYER;
const ROW: [IVec2; 4] = [
    IVec2::new(0, 1),
    IVec2::new(1, 1),
    IVec2::new(2, 1),
    IVec2::new(3, 1),
];
/// The Stronghold, the end of the player's row.
const STRONGHOLD: IVec2 = ROW[3];
/// The first cell the opponent holds, east of the Stronghold, and the one
/// beyond it.
const TARGET: IVec2 = IVec2::new(4, 1);
const DEEP: IVec2 = IVec2::new(5, 1);

struct Scene {
    app: App,
    player: HeldCellsFixture,
    opponent: Option<HeldCellsFixture>,
    enemy: SwarmId,
}

/// The player holds and claims ROW with a Stronghold of `share` percent at
/// its east end, and the opponent holds and claims TARGET and DEEP.
fn scene(share: u32, combat: bool) -> Scene {
    scene_with(share, combat, &[TARGET, DEEP])
}

/// [`scene`], with the opponent holding and claiming `enemy_cells`.
fn scene_with(share: u32, combat: bool, enemy_cells: &[IVec2]) -> Scene {
    let mut app = common::sim_app_with_held_ground();
    app.insert_resource(ClaimGrid::new(32, 32));
    if combat {
        app.add_plugins(CombatPlugin);
    }
    app.world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = u32::MAX;
    let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
    let opponent_swarm = common::spawn_opponent_swarm_with_nanobots(&mut app, Vec2::ZERO, &[]);
    let enemy = *app.world().get::<SwarmId>(opponent_swarm).unwrap();
    let player = common::hold_cells(&mut app, swarm, &ROW);
    let opponent = common::hold_cells(&mut app, opponent_swarm, enemy_cells);
    common::claim_cells(&mut app, enemy, enemy_cells.iter().copied());
    common::claim_cells(&mut app, PLAYER, ROW);
    for _ in 0..12 {
        app.update();
    }
    let mut scene = Scene {
        app,
        player,
        opponent: Some(opponent),
        enemy,
    };
    assert_eq!(scene.set_stronghold(STRONGHOLD, share), Ok(()));
    scene
}

impl Scene {
    fn set_stronghold(
        &mut self,
        cell: IVec2,
        share: u32,
    ) -> Result<(), top_down_2d_rts_prototype_nano_swarm::nanobot::StrongholdRefusal> {
        self.app
            .world_mut()
            .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
                strongholds.set(world.resource::<HeldGround>(), PLAYER, cell, share)
            })
    }

    fn order(&mut self, target: IVec2) -> Result<(), AttackRefusal> {
        self.order_from(STRONGHOLD, target)
    }

    fn order_from(&mut self, from: IVec2, target: IVec2) -> Result<(), AttackRefusal> {
        self.app
            .world_mut()
            .resource_scope(|world, mut attacks: Mut<Attacks>| {
                attacks.order(
                    world.resource::<Strongholds>(),
                    world.resource::<HeldGround>(),
                    PLAYER,
                    from,
                    target,
                )
            })
    }

    fn advance(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.app.update();
        }
    }

    /// `count` of the Stronghold's called Defenders that never move, at
    /// `cell`.
    fn called_at(&mut self, cell: IVec2, count: usize) -> Vec<Entity> {
        (0..count)
            .map(|index| {
                let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
                let defender = common::spawn_stationary_defender_at(
                    &mut self.app,
                    common::cell_world_center(cell) + offset,
                    PLAYER,
                );
                self.app
                    .world_mut()
                    .entity_mut(defender)
                    .insert(StrongholdMember { cell: STRONGHOLD });
                defender
            })
            .collect()
    }

    /// [`Scene::called_at`] for Defenders that walk.
    fn walkers_called_at(&mut self, cell: IVec2, count: usize) -> Vec<Entity> {
        (0..count)
            .map(|index| {
                let offset = Vec2::new((index % 8) as f32 * 24.0 - 84.0, (index / 8) as f32 * 24.0);
                let defender = common::spawn_defender_at(
                    &mut self.app,
                    common::cell_world_center(cell) + offset,
                );
                self.app
                    .world_mut()
                    .entity_mut(defender)
                    .insert(StrongholdMember { cell: STRONGHOLD });
                defender
            })
            .collect()
    }

    fn wave(&mut self) -> Vec<Entity> {
        let world = self.app.world_mut();
        let mut members = world
            .query::<(Entity, &WaveMember, &SwarmMember)>()
            .iter(world)
            .filter(|(.., swarm)| swarm.0 == PLAYER)
            .map(|(entity, _, _)| entity)
            .collect::<Vec<_>>();
        members.sort();
        members
    }

    fn attack(&self) -> Option<top_down_2d_rts_prototype_nano_swarm::nanobot::Attack> {
        self.app
            .world()
            .resource::<Attacks>()
            .get(PLAYER, STRONGHOLD)
    }

    fn has<T: Component>(&self, entity: Entity) -> bool {
        self.app.world().get::<T>(entity).is_some()
    }
}

#[test]
fn an_attack_takes_only_the_called_defenders_standing_in_the_stronghold_and_the_posts_stay() {
    let mut scene = scene(50, false);
    let standing = scene.called_at(STRONGHOLD, 4);
    let walking = scene.called_at(ROW[0], 2);
    let posted = (0..3)
        .map(|index| {
            let defender = common::spawn_stationary_defender_at(
                &mut scene.app,
                common::cell_world_center(ROW[1]) + Vec2::X * (index as f32 * 24.0),
                PLAYER,
            );
            scene
                .app
                .world_mut()
                .entity_mut(defender)
                .insert(GarrisonPost { cell: ROW[1] });
            defender
        })
        .collect::<Vec<_>>();
    scene.advance(2);

    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);

    assert_eq!(scene.wave(), {
        let mut expected = standing.clone();
        expected.sort();
        expected
    });
    for &defender in &standing {
        assert!(
            !scene.has::<StrongholdMember>(defender),
            "a member of the Wave is out, not called"
        );
    }
    for &defender in &walking {
        assert!(
            scene.has::<StrongholdMember>(defender) && !scene.has::<WaveMember>(defender),
            "one still walking to the Stronghold stays behind"
        );
    }
    for &defender in &posted {
        assert!(
            scene.has::<GarrisonPost>(defender) && !scene.has::<WaveMember>(defender),
            "the ordinary posts stay"
        );
    }
    let attack = scene.attack().expect("the Attack is out");
    assert_eq!(
        (attack.target, attack.set_out, attack.alive),
        (TARGET, 4, 4)
    );
    assert_eq!(
        scene
            .app
            .world()
            .resource::<Attacks>()
            .counts(PLAYER)
            .ordered,
        1
    );
}

#[test]
fn a_second_order_from_the_same_stronghold_sends_the_defenders_now_standing_there_to_the_same_attack()
 {
    let mut scene = scene(50, false);
    let first = scene.called_at(STRONGHOLD, 3);
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    assert_eq!(scene.wave().len(), 3);

    // Defenders that arrive later wait in the Stronghold.
    let later = scene.called_at(STRONGHOLD, 2);
    scene.advance(5);
    assert_eq!(scene.wave().len(), 3, "they wait");
    for &defender in &later {
        assert!(scene.has::<StrongholdMember>(defender));
    }

    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    let wave = scene.wave();
    assert_eq!(wave.len(), 5);
    for defender in first.iter().chain(&later) {
        assert!(wave.contains(defender));
    }
    let attack = scene.attack().unwrap();
    assert_eq!(
        (attack.target, attack.set_out, attack.alive),
        (TARGET, 5, 5)
    );
    assert_eq!(
        scene
            .app
            .world()
            .resource::<Attacks>()
            .counts(PLAYER)
            .ordered,
        1,
        "a reinforcement is no new Attack"
    );
}

#[test]
fn an_order_is_refused_without_a_stronghold_a_hostile_target_or_a_defender_standing() {
    let mut scene = scene(20, false);
    assert_eq!(
        scene.order_from(ROW[0], TARGET),
        Err(AttackRefusal::NotAStronghold)
    );
    assert_eq!(
        scene.order(ROW[1]),
        Err(AttackRefusal::TargetNotHostile),
        "its own ground is no target"
    );
    assert_eq!(
        scene.order(IVec2::new(9, 9)),
        Err(AttackRefusal::TargetNotHostile),
        "nor is ground nobody holds"
    );
    assert_eq!(
        scene.order(TARGET),
        Err(AttackRefusal::NobodyStanding),
        "nobody stands in the Stronghold"
    );
    assert!(scene.attack().is_none(), "a refusal changes nothing");

    scene.called_at(STRONGHOLD, 2);
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    assert_eq!(
        scene.order(DEEP),
        Err(AttackRefusal::AttackUnderWay),
        "a Stronghold has one Attack at a time"
    );
}

#[test]
fn a_swarm_has_as_many_attacks_as_strongholds() {
    let mut scene = scene(20, false);
    assert_eq!(scene.set_stronghold(ROW[2], 20), Ok(()));
    scene.called_at(STRONGHOLD, 2);
    let beside = (0..3)
        .map(|index| {
            let defender = common::spawn_stationary_defender_at(
                &mut scene.app,
                common::cell_world_center(ROW[2]) + Vec2::X * (index as f32 * 24.0),
                PLAYER,
            );
            scene
                .app
                .world_mut()
                .entity_mut(defender)
                .insert(StrongholdMember { cell: ROW[2] });
            defender
        })
        .collect::<Vec<_>>();
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    assert_eq!(scene.order_from(ROW[2], DEEP), Ok(()));
    scene.advance(2);
    let attacks = scene.app.world().resource::<Attacks>();
    assert_eq!(attacks.of(PLAYER).count(), 2);
    assert_eq!(attacks.get(PLAYER, ROW[2]).unwrap().target, DEEP);
    assert_eq!(attacks.get(PLAYER, STRONGHOLD).unwrap().target, TARGET);
    for defender in beside {
        assert_eq!(
            scene
                .app
                .world()
                .get::<WaveMember>(defender)
                .unwrap()
                .stronghold,
            ROW[2]
        );
    }
    assert_eq!(attacks.counts(PLAYER).ordered, 2);
}

#[test]
fn a_wave_walks_to_its_target_and_fires_on_every_hostile_nanobot_there() {
    let mut scene = scene(50, true);
    let enemy = scene.enemy;
    let worker = common::spawn_worker_at(&mut scene.app, common::cell_world_center(TARGET));
    scene
        .app
        .world_mut()
        .entity_mut(worker)
        .insert(SwarmMember::new(enemy));
    let defenders = (0..4)
        .map(|index| {
            let defender = common::spawn_defender_at(
                &mut scene.app,
                common::cell_world_center(STRONGHOLD) + Vec2::new(index as f32 * 24.0 - 36.0, 0.0),
            );
            scene
                .app
                .world_mut()
                .entity_mut(defender)
                .insert(StrongholdMember { cell: STRONGHOLD });
            defender
        })
        .collect::<Vec<_>>();
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(600);
    assert!(
        scene
            .app
            .world()
            .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::Health>(worker)
            .is_none_or(|health| health.current == 0),
        "the hostile Worker in the target cell, which no Garrison of its holder would have fired on, is dead"
    );
    for defender in defenders {
        let position = scene
            .app
            .world()
            .get::<Transform>(defender)
            .unwrap()
            .translation
            .truncate();
        assert_eq!(
            world_to_cell(position),
            TARGET,
            "the Wave is in the target cell"
        );
    }
    let attack = scene.attack().unwrap();
    assert_eq!(attack.alive, 4, "the Wave never gives up by itself");
    assert!(scene.opponent.is_some() && scene.player.filaments.len() == 4);
}

#[test]
fn a_wave_that_loses_most_of_its_members_fights_on() {
    let mut scene = scene(50, false);
    let members = scene.called_at(STRONGHOLD, 10);
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    for &member in &members[..8] {
        scene.app.world_mut().despawn(member);
    }
    scene.advance(60);
    let attack = scene.attack().expect("the Attack is still out");
    assert_eq!(
        (attack.target, attack.set_out, attack.alive),
        (TARGET, 10, 2)
    );
    assert_eq!(scene.wave().len(), 2);
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.cancelled, counts.won, counts.lost), (0, 0, 0));
}

#[test]
fn a_wave_that_a_real_fight_reduces_to_a_few_members_fights_on() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Health;
    let mut scene = scene(50, true);
    let enemy = scene.enemy;
    // Ten members, eight of them weak, against hostile Defenders standing
    // among them as they set out.
    let members = scene.walkers_called_at(STRONGHOLD, 10);
    for &member in &members[..8] {
        scene
            .app
            .world_mut()
            .get_mut::<Health>(member)
            .unwrap()
            .current = 2;
    }
    for index in 0..4 {
        let defender = common::spawn_stationary_defender_at(
            &mut scene.app,
            common::cell_world_center(STRONGHOLD) + Vec2::new(index as f32 * 24.0 - 36.0, 24.0),
            enemy,
        );
        let mut health = scene.app.world_mut().get_mut::<Health>(defender).unwrap();
        health.current = 4_000;
        health.max = 4_000;
    }
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    for _ in 0..10_000 {
        scene.advance(1);
        let Some(attack) = scene.attack() else { break };
        if attack.alive < 5 {
            break;
        }
    }
    let attack = scene.attack().expect("the Attack is still out");
    assert!(
        (1..5).contains(&attack.alive),
        "a real fight left {} of 10",
        attack.alive
    );
    scene.advance(10);
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.cancelled, counts.won), (0, 0));
    for member in scene.wave() {
        assert_eq!(
            scene
                .app
                .world()
                .get::<WaveMember>(member)
                .unwrap()
                .returning_to,
            None,
            "the survivors do not return"
        );
    }
}

#[test]
fn a_cancel_at_a_target_ends_every_attack_of_the_swarm_there() {
    let mut scene = scene(20, false);
    assert_eq!(scene.set_stronghold(ROW[2], 20), Ok(()));
    scene.called_at(STRONGHOLD, 2);
    for index in 0..3 {
        let defender = common::spawn_stationary_defender_at(
            &mut scene.app,
            common::cell_world_center(ROW[2]) + Vec2::X * (index as f32 * 24.0),
            PLAYER,
        );
        scene
            .app
            .world_mut()
            .entity_mut(defender)
            .insert(StrongholdMember { cell: ROW[2] });
    }
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    assert_eq!(scene.order_from(ROW[2], TARGET), Ok(()));
    scene.advance(2);
    assert_eq!(
        scene.app.world().resource::<Attacks>().of(PLAYER).count(),
        2
    );
    assert_eq!(
        scene
            .app
            .world_mut()
            .resource_mut::<Attacks>()
            .cancel(PLAYER, TARGET),
        Ok(())
    );
    scene.advance(3);
    let attacks = scene.app.world().resource::<Attacks>();
    assert_eq!(attacks.of(PLAYER).count(), 0, "both ended");
    assert_eq!(attacks.counts(PLAYER).cancelled, 2);
}

#[test]
fn a_returning_wave_whose_stronghold_was_cleared_goes_to_the_nearest_live_ground() {
    let mut scene = scene(50, false);
    let members = scene.walkers_called_at(STRONGHOLD, 4);
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(5);
    assert_eq!(scene.wave().len(), 4);
    // The Wave is nearest the west end of the ground when its Stronghold goes.
    for &member in &members {
        scene
            .app
            .world_mut()
            .get_mut::<Transform>(member)
            .unwrap()
            .translation = common::cell_world_center(ROW[0]).extend(0.0);
    }
    scene
        .app
        .world_mut()
        .resource_mut::<Strongholds>()
        .clear(PLAYER, STRONGHOLD)
        .unwrap();
    scene.advance(3);
    assert!(scene.attack().is_none());
    for &member in &members {
        let returning = scene
            .app
            .world()
            .get::<WaveMember>(member)
            .map(|member| member.returning_to);
        assert!(
            matches!(returning, None | Some(Some(IVec2 { x: 0, y: 1 }))),
            "{returning:?}"
        );
        assert!(
            !scene.has::<StrongholdMember>(member),
            "no Stronghold calls it"
        );
    }
}

#[test]
fn an_attack_whose_members_are_all_dead_ends_as_lost() {
    let mut scene = scene(50, false);
    let members = scene.called_at(STRONGHOLD, 3);
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    for member in members {
        scene.app.world_mut().despawn(member);
    }
    scene.advance(2);
    assert!(scene.attack().is_none());
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!(
        (counts.ordered, counts.cancelled, counts.won, counts.lost),
        (1, 0, 0, 1)
    );
    assert_eq!(
        scene.order(TARGET),
        Err(AttackRefusal::NobodyStanding),
        "the Stronghold has none left to send"
    );
}

#[test]
fn when_no_other_swarm_holds_the_target_it_is_claimed_the_wave_stays_until_it_is_held_and_its_members_then_return()
 {
    let mut scene = scene_with(50, false, &[TARGET]);
    let members = scene.walkers_called_at(STRONGHOLD, 4);
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(600);
    let claimed = |scene: &Scene| {
        scene
            .app
            .world()
            .resource::<ClaimGrid>()
            .cell(TARGET)
            .is_some_and(|claims| claims.is_claimed_by(PLAYER))
    };
    assert!(!claimed(&scene), "another swarm holds it: no claim is made");

    // The opponent's ground in the target is gone.
    let opponent = scene.opponent.take().unwrap();
    for filament in opponent.filaments.into_values().flatten() {
        scene.app.world_mut().despawn(filament);
    }
    scene.advance(3);
    assert!(claimed(&scene), "the swarm claims the cell");
    assert!(scene.attack().is_some(), "the Wave stays until it holds it");
    assert_eq!(scene.wave().len(), 4);
    scene.advance(120);
    assert!(scene.attack().is_some() && scene.wave().len() == 4);
    for &member in &members {
        let position = scene
            .app
            .world()
            .get::<Transform>(member)
            .unwrap()
            .translation
            .truncate();
        assert_eq!(world_to_cell(position), TARGET, "it stays in the cell");
    }

    // The swarm's Filaments reach the target: it holds it.
    scene.player.extend(&mut scene.app, STRONGHOLD, TARGET);
    scene.advance(3);
    assert!(scene.attack().is_none(), "the Attack ends");
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!(
        (counts.ordered, counts.cancelled, counts.won, counts.lost),
        (1, 0, 1, 0)
    );
    let called_again = |scene: &Scene, member: Entity| {
        scene
            .app
            .world()
            .get::<StrongholdMember>(member)
            .map(|member| member.cell)
            == Some(STRONGHOLD)
    };
    for &member in &members {
        let returning = scene
            .app
            .world()
            .get::<WaveMember>(member)
            .map(|member| member.returning_to);
        assert!(
            returning == Some(Some(STRONGHOLD)) || called_again(&scene, member),
            "its members go back to the Stronghold: {returning:?}"
        );
    }
    scene.advance(900);
    for &member in &members {
        assert!(
            !scene.has::<WaveMember>(member),
            "arrived, it is out of the Wave"
        );
        assert_eq!(
            scene
                .app
                .world()
                .get::<StrongholdMember>(member)
                .map(|m| m.cell),
            Some(STRONGHOLD),
            "and called by the Stronghold again, waiting there"
        );
    }
}

#[test]
fn a_target_the_wire_cannot_reach_is_held_by_the_wave_until_the_attack_is_cancelled() {
    // DEEP shares no edge with the player's ground: claimed, it is no
    // candidate for the swarm's Filaments.
    let mut scene = scene_with(50, false, &[DEEP]);
    let members = scene.called_at(STRONGHOLD, 4);
    scene.advance(2);
    assert_eq!(scene.order(DEEP), Ok(()));
    scene.advance(2);
    let opponent = scene.opponent.take().unwrap();
    for filament in opponent.filaments.into_values().flatten() {
        scene.app.world_mut().despawn(filament);
    }
    scene.advance(1_200);
    assert!(
        scene
            .app
            .world()
            .resource::<ClaimGrid>()
            .cell(DEEP)
            .is_some_and(|claims| claims.is_claimed_by(PLAYER)),
        "the swarm claimed the target"
    );
    assert!(
        !scene
            .app
            .world()
            .resource::<HeldGround>()
            .is_held_by(DEEP, PLAYER),
        "and could not grow into it"
    );
    let attack = scene.attack().expect("the Wave holds the target");
    assert_eq!((attack.target, attack.alive), (DEEP, members.len() as u32));
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.won, counts.lost, counts.cancelled), (0, 0, 0));

    scene
        .app
        .world_mut()
        .resource_mut::<Attacks>()
        .cancel(PLAYER, DEEP)
        .unwrap();
    scene.advance(3);
    assert!(scene.attack().is_none(), "only a cancel ends it");
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.won, counts.lost, counts.cancelled), (0, 0, 1));
}

#[test]
fn cancelling_sends_the_wave_back_to_the_stronghold_where_it_waits() {
    let mut scene = scene(50, false);
    let members = scene.walkers_called_at(STRONGHOLD, 4);
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(600);
    assert_eq!(scene.wave().len(), 4);

    assert_eq!(
        scene
            .app
            .world_mut()
            .resource_mut::<Attacks>()
            .cancel(PLAYER, DEEP),
        Err(AttackRefusal::NoAttack),
        "no Attack is out at that cell"
    );
    assert_eq!(
        scene
            .app
            .world_mut()
            .resource_mut::<Attacks>()
            .cancel(PLAYER, TARGET),
        Ok(())
    );
    scene.advance(3);
    assert!(scene.attack().is_none(), "the Attack is over");
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!(
        (counts.ordered, counts.cancelled, counts.won, counts.lost),
        (1, 1, 0, 0)
    );
    for &member in &members {
        assert_eq!(
            scene
                .app
                .world()
                .get::<WaveMember>(member)
                .map(|m| m.returning_to),
            Some(Some(STRONGHOLD)),
            "it is out in the Wave until it arrives"
        );
    }
    scene.advance(900);
    for &member in &members {
        assert!(!scene.has::<WaveMember>(member));
        assert_eq!(
            scene
                .app
                .world()
                .get::<StrongholdMember>(member)
                .map(|m| m.cell),
            Some(STRONGHOLD),
            "it waits in the Stronghold, called"
        );
    }
    let stronghold = scene
        .app
        .world()
        .resource::<Strongholds>()
        .get(PLAYER, STRONGHOLD)
        .unwrap();
    assert_eq!((stronghold.called, stronghold.standing), (4, 4));
    assert_eq!(scene.order(TARGET), Ok(()), "it can attack again");
}

#[test]
fn clearing_a_share_cancels_its_attack_and_returns_everyone_to_the_ordinary_division() {
    let mut scene = scene(50, false);
    let walkers = scene.walkers_called_at(STRONGHOLD, 4);
    let waiting = scene.called_at(STRONGHOLD, 2);
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    assert_eq!(scene.wave().len(), 6);
    // Two more called Defenders arrive after the Attack set out.
    let later = scene.called_at(STRONGHOLD, 2);
    scene.advance(2);

    assert_eq!(
        scene
            .app
            .world_mut()
            .resource_mut::<Strongholds>()
            .clear(PLAYER, STRONGHOLD),
        Ok(())
    );
    scene.advance(3);
    assert!(scene.attack().is_none(), "its Attack is cancelled");
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.cancelled, counts.won, counts.lost), (1, 0, 0));
    for &defender in &later {
        assert!(
            !scene.has::<StrongholdMember>(defender),
            "no Stronghold calls it any more"
        );
    }
    // The Wave returns to live ground and then the next review posts it.
    scene.advance(900);
    for &defender in walkers.iter().chain(&waiting) {
        assert!(
            !scene.has::<WaveMember>(defender) && !scene.has::<StrongholdMember>(defender),
            "everyone is out of the Wave and uncalled"
        );
    }
    scene
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .combat
        .garrison_review_ticks = 1;
    scene.advance(2);
    for &defender in walkers.iter().chain(&waiting).chain(&later) {
        assert!(
            scene.has::<GarrisonPost>(defender),
            "the review posts it over the Border Cells"
        );
    }
}

#[test]
fn losing_the_strongholds_cell_cancels_its_attack() {
    let mut scene = scene(50, false);
    scene.called_at(STRONGHOLD, 3);
    scene.advance(2);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(2);
    assert_eq!(scene.wave().len(), 3);

    scene.player.release(&mut scene.app, STRONGHOLD);
    scene.advance(3);
    assert!(
        scene
            .app
            .world()
            .resource::<Strongholds>()
            .get(PLAYER, STRONGHOLD)
            .is_none()
    );
    assert!(scene.attack().is_none());
    let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
    assert_eq!((counts.cancelled, counts.won, counts.lost), (1, 0, 0));
    for member in scene.wave() {
        assert!(
            scene
                .app
                .world()
                .get::<WaveMember>(member)
                .unwrap()
                .returning_to
                .is_some(),
            "the Wave goes back to live ground"
        );
    }
}

/// The player's Defenders counted by role, as the state and the panel count them.
fn roles(scene: &mut Scene) -> DefenderRoles {
    let world = scene.app.world_mut();
    let mut roles = DefenderRoles::default();
    for (member, posture) in world.query::<(&SwarmMember, DefenderPosture)>().iter(world) {
        if member.0 == PLAYER {
            roles.count(posture.standing());
        }
    }
    roles
}

/// A Wave of `members` walkers holding TARGET after the opponent's ground
/// there is gone and the swarm has claimed it.
fn wave_holding_a_cleared_target(members: usize) -> (Scene, Vec<Entity>) {
    wave_holding_a_cleared_target_after(members, None)
}

/// [`wave_holding_a_cleared_target`] with the swarm's own claim on TARGET made
/// by `class` before the Attack is ordered.
fn wave_holding_a_cleared_target_after(
    members: usize,
    earlier: Option<ClaimClass>,
) -> (Scene, Vec<Entity>) {
    let mut scene = scene_with(50, false, &[TARGET]);
    let called = scene.walkers_called_at(STRONGHOLD, members);
    scene.advance(20);
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(600);
    let opponent = scene.opponent.take().unwrap();
    for filament in opponent.filaments.into_values().flatten() {
        scene.app.world_mut().despawn(filament);
    }
    // A claim on a cell another swarm holds is withdrawn, so the earlier claim
    // is made as the cell is cleared.
    if let Some(class) = earlier {
        scene
            .app
            .world_mut()
            .resource_mut::<ClaimGrid>()
            .claim_as(TARGET, PLAYER, class);
    }
    scene.advance(3);
    (scene, called)
}

fn claim_class(scene: &Scene) -> Option<ClaimClass> {
    scene
        .app
        .world()
        .resource::<ClaimGrid>()
        .claim_class(PLAYER, TARGET)
}

#[test]
fn a_second_order_from_a_stronghold_whose_wave_holds_a_cleared_target_sends_the_defenders_standing_there_to_join_it()
 {
    let (mut scene, _) = wave_holding_a_cleared_target(4);
    assert!(scene.attack().is_some());
    assert_eq!(scene.wave().len(), 4);
    scene.called_at(STRONGHOLD, 3);
    scene.advance(2);
    assert_eq!(
        scene.order(TARGET),
        Ok(()),
        "nobody holds the target, and the order still reinforces"
    );
    scene.advance(3);
    assert_eq!(scene.wave().len(), 7);
    assert_eq!(scene.attack().unwrap().set_out, 7);

    // Another target, and a Stronghold with no Attack at a cell nobody holds,
    // are refused as ever.
    assert_eq!(scene.order(DEEP), Err(AttackRefusal::AttackUnderWay));
    assert_eq!(scene.set_stronghold(ROW[2], 5), Ok(()));
    assert_eq!(
        scene.order_from(ROW[2], TARGET),
        Err(AttackRefusal::TargetNotHostile)
    );
}

#[test]
fn an_attack_that_is_lost_or_cancelled_releases_the_claim_it_made_and_a_claim_the_controller_made_stays()
 {
    for (cancel, by_hand) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut scene, members) = wave_holding_a_cleared_target(3);
        assert_eq!(
            claim_class(&scene),
            Some(ClaimClass::Attack),
            "the Attack made the claim"
        );
        if by_hand {
            scene
                .app
                .world_mut()
                .resource_mut::<ClaimGrid>()
                .claim(TARGET, PLAYER);
            assert_eq!(claim_class(&scene), Some(ClaimClass::Controller));
        }
        if cancel {
            scene
                .app
                .world_mut()
                .resource_mut::<Attacks>()
                .cancel(PLAYER, TARGET)
                .unwrap();
        } else {
            for member in members {
                scene
                    .app
                    .world_mut()
                    .get_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::Health>(member)
                    .unwrap()
                    .current = 0;
            }
        }
        scene.advance(3);
        assert!(scene.attack().is_none());
        let counts = scene.app.world().resource::<Attacks>().counts(PLAYER);
        assert_eq!(
            (counts.cancelled, counts.lost),
            (u32::from(cancel), u32::from(!cancel))
        );
        assert_eq!(
            claim_class(&scene).is_some(),
            by_hand,
            "cancel {cancel}, claimed by hand {by_hand}"
        );
        assert!(
            !scene
                .app
                .world()
                .resource::<ClaimGrid>()
                .is_refused(TARGET, PLAYER),
            "the controller released nothing"
        );
    }
}

#[test]
fn after_a_won_attack_the_members_are_returning_until_they_stand_in_the_stronghold_and_none_is_out_without_an_attack()
 {
    let (mut scene, members) = wave_holding_a_cleared_target(4);
    let out = roles(&mut scene);
    assert_eq!((out.wave, out.returning), (4, 0));
    assert_eq!(out.living(), 4);

    scene.player.extend(&mut scene.app, STRONGHOLD, TARGET);
    scene.advance(3);
    assert!(scene.attack().is_none(), "the Attack is won");
    let back = roles(&mut scene);
    assert_eq!(
        (back.wave, back.returning, back.living()),
        (0, 4, 4),
        "no Defender is out in a Wave without an Attack"
    );
    scene.advance(900);
    let home = roles(&mut scene);
    assert_eq!((home.wave, home.returning, home.stronghold), (0, 0, 4));
    drop(members);
}

#[test]
fn an_attack_that_took_over_an_automatic_claim_gives_it_back_when_it_is_lost_with_its_age() {
    for cancel in [false, true] {
        let (mut scene, members) =
            wave_holding_a_cleared_target_after(3, Some(ClaimClass::Automatic));
        let age = scene
            .app
            .world()
            .resource::<ClaimGrid>()
            .claim_age(PLAYER, TARGET)
            .unwrap();
        assert_eq!(claim_class(&scene), Some(ClaimClass::Attack));
        if cancel {
            scene
                .app
                .world_mut()
                .resource_mut::<Attacks>()
                .cancel(PLAYER, TARGET)
                .unwrap();
        } else {
            for member in members {
                scene
                    .app
                    .world_mut()
                    .get_mut::<top_down_2d_rts_prototype_nano_swarm::nanobot::Health>(member)
                    .unwrap()
                    .current = 0;
            }
        }
        scene.advance(3);
        assert!(scene.attack().is_none());
        assert_eq!(
            claim_class(&scene),
            Some(ClaimClass::Automatic),
            "cancel {cancel}"
        );
        assert_eq!(
            scene
                .app
                .world()
                .resource::<ClaimGrid>()
                .claim_age(PLAYER, TARGET),
            Some(age),
            "the swarm's own claim stands with its original age"
        );
    }
}

#[test]
fn a_reinforcing_order_in_the_tick_the_last_member_dies_keeps_the_attack_going() {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::Health;
    let (mut scene, members) = wave_holding_a_cleared_target(3);
    scene.called_at(STRONGHOLD, 3);
    scene.advance(2);
    for member in members {
        scene
            .app
            .world_mut()
            .get_mut::<Health>(member)
            .unwrap()
            .current = 0;
    }
    assert_eq!(scene.order(TARGET), Ok(()));
    scene.advance(3);
    let attack = scene.attack().expect("the reinforcements keep it alive");
    assert_eq!((attack.set_out, attack.alive), (6, 3));
    assert_eq!(
        scene.app.world().resource::<Attacks>().counts(PLAYER).lost,
        0
    );
}
