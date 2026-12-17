//! Attacks: an order from a Stronghold sends the called Defenders standing in
//! it into a cell another swarm holds, as a Wave.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        AttackRefusal, Attacks, CombatPlugin, GarrisonPost, HeldGround, StrongholdMember,
        Strongholds, SwarmId, SwarmMember, WaveMember, world_to_cell,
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
    let opponent = common::hold_cells(&mut app, opponent_swarm, &[TARGET, DEEP]);
    common::claim_cells(&mut app, enemy, [TARGET, DEEP]);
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
