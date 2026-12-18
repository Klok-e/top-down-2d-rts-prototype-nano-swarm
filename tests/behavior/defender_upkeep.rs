//! Defender upkeep: each living Defender costs minerals a minute, paid once a
//! second from the swarm's completed Stockpiles; what is not paid piles up as
//! debt, and each time it reaches a Defender's Build Cost one Defender is
//! disbanded.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    battle_statistics::BattleCounters,
    claim::ClaimGrid,
    nanobot::{
        DefenderResponse, DefenderTargets, DefenderUpkeep, GatherQuotas, Health,
        LogisticsReservation, Nanobot, NanobotType, PopulationDemand, SwarmId, WaveMember,
        nanobot_death_cleanup_system,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile},
    tuning::Tuning,
};

#[path = "../common/mod.rs"]
mod common;

const SECOND: usize = 60;

struct Scene {
    app: App,
    swarm: Entity,
}

impl Scene {
    /// A swarm with `per_minute` upkeep for each Defender.
    fn new(per_minute: f32) -> Self {
        let mut app = common::sim_app_with_population_demand();
        app.init_resource::<BattleCounters>()
            .add_systems(FixedLast, nanobot_death_cleanup_system);
        common::without_defender_demand(&mut app);
        app.world_mut()
            .resource_mut::<Tuning>()
            .production
            .defender_upkeep_per_minute = per_minute;
        let swarm = common::spawn_swarm_at(&mut app, Vec2::ZERO);
        Self { app, swarm }
    }

    /// A completed Stockpile of the swarm holding `amount`, counted in the
    /// swarm's ledger.
    fn stockpile(&mut self, position: Vec2, amount: u32) -> Entity {
        self.stockpile_of(position, amount, 1_000)
    }

    fn stockpile_of(&mut self, position: Vec2, amount: u32, capacity: u32) -> Entity {
        self.app
            .world_mut()
            .resource_mut::<ResourceLedger>()
            .add_for(SwarmId::PLAYER, ResourceKind::Minerals, amount);
        common::spawn_owned_source(&mut self.app, self.swarm, position, amount, capacity)
    }

    fn defenders(&mut self, count: usize) -> Vec<Entity> {
        common::spawn_defender_group(
            &mut self.app,
            SwarmId::PLAYER,
            Vec2::new(900.0, 900.0),
            count,
        )
    }

    fn seconds(&mut self, seconds: usize) {
        for _ in 0..seconds * SECOND {
            self.app.update();
        }
    }

    fn living(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<(&NanobotType, &Health), With<Nanobot>>()
            .iter(world)
            .filter(|(kind, health)| **kind == NanobotType::Defender && health.current > 0)
            .count()
    }

    fn amount(&self, stockpile: Entity) -> u32 {
        self.app.world().get::<Stockpile>(stockpile).unwrap().amount
    }

    fn account(&self) -> top_down_2d_rts_prototype_nano_swarm::nanobot::UpkeepAccount {
        self.app
            .world()
            .resource::<DefenderUpkeep>()
            .account(SwarmId::PLAYER)
    }

    fn ledger(&self) -> u32 {
        self.app
            .world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals)
    }

    fn totals(&self) -> top_down_2d_rts_prototype_nano_swarm::battle_statistics::BattleTotals {
        self.app
            .world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
    }

    /// Runs seconds until one more Defender is gone, and returns the ones
    /// that are.
    fn until_one_more_goes(&mut self, defenders: &[Entity]) -> Vec<Entity> {
        self.until_one_more_goes_holding(defenders, |_| {})
    }

    /// As [`Self::until_one_more_goes`], with `hold` applied before every tick.
    fn until_one_more_goes_holding(
        &mut self,
        defenders: &[Entity],
        hold: impl Fn(&mut World),
    ) -> Vec<Entity> {
        let before = defenders
            .iter()
            .filter(|entity| self.app.world().get_entity(**entity).is_ok())
            .count();
        for _ in 0..120 {
            for _ in 0..SECOND {
                hold(self.app.world_mut());
                self.app.update();
            }
            let living = defenders
                .iter()
                .filter(|entity| self.app.world().get_entity(**entity).is_ok())
                .count();
            if living < before {
                break;
            }
        }
        defenders
            .iter()
            .copied()
            .filter(|entity| self.app.world().get_entity(*entity).is_err())
            .collect()
    }
}

#[test]
fn with_the_key_at_zero_nothing_is_paid_and_nobody_disbands() {
    let mut scene = Scene::new(0.0);
    let stock = scene.stockpile(Vec2::new(0.0, 300.0), 100);
    scene.defenders(60);
    scene.seconds(30);

    assert_eq!(scene.amount(stock), 100);
    assert_eq!(scene.ledger(), 100);
    assert_eq!(scene.living(), 60);
    assert_eq!(scene.account(), Default::default());
    assert_eq!(scene.totals().defenders_disbanded, 0);
    let economy = scene
        .app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    assert_eq!(economy.upkeep, 0.0);
    assert_eq!(economy.spending_capacity, 0.0, "the army costs nothing");
}

#[test]
fn sixty_defenders_at_three_a_minute_cost_three_a_second_from_the_fullest_stockpile() {
    let mut scene = Scene::new(3.0);
    let fullest = scene.stockpile(Vec2::new(0.0, 300.0), 100);
    let other = scene.stockpile(Vec2::new(300.0, 0.0), 50);
    scene.defenders(60);
    scene.seconds(10);

    assert_eq!(scene.account().paid, 30);
    assert_eq!(scene.amount(fullest), 70);
    assert_eq!(scene.amount(other), 50, "the fullest pays first");
    assert_eq!(scene.ledger(), 120);
    assert_eq!(scene.account().debt, 0);
    assert_eq!(scene.living(), 60);
}

#[test]
fn equal_stockpiles_pay_from_the_lowest_identity_first() {
    let mut scene = Scene::new(3.0);
    let first = scene.stockpile(Vec2::new(0.0, 300.0), 60);
    let second = scene.stockpile(Vec2::new(300.0, 0.0), 60);
    scene.defenders(60);
    scene.seconds(1);

    assert_eq!(scene.amount(first), 57);
    assert_eq!(scene.amount(second), 60);
}

#[test]
fn minerals_in_a_facility_input_or_reserved_for_a_plan_are_not_touched() {
    let mut scene = Scene::new(3.0);
    let swarm = scene.swarm;
    let facility =
        common::spawn_facility_with_hopper(&mut scene.app, swarm, Vec2::new(900.0, 0.0), 50);
    scene.defenders(60);
    scene.seconds(5);

    assert_eq!(scene.account().paid, 0, "no Stockpile stands");
    assert!(scene.account().debt > 0);
    let hopper = scene
        .app
        .world()
        .get::<top_down_2d_rts_prototype_nano_swarm::nanobot::ProductionFacility>(facility)
        .unwrap()
        .input_amount;
    assert_eq!(hopper, 50);
}

#[test]
fn with_no_minerals_the_debt_grows_and_the_newest_idle_defender_disbands_then_the_next() {
    let mut scene = Scene::new(3.0);
    let defenders = scene.defenders(60);
    scene.seconds(3);
    assert_eq!(scene.account().debt, 9);
    assert_eq!(scene.living(), 60, "the debt is below a Defender's cost");

    let gone = scene.until_one_more_goes(&defenders);
    assert_eq!(gone, [defenders[59]], "the newest goes first");
    assert!(scene.account().debt < 10, "the debt fell by the cost");
    assert_eq!(scene.account().disbanded, 1);

    let gone = scene.until_one_more_goes(&defenders);
    assert_eq!(gone, [defenders[58], defenders[59]]);
    assert_eq!(scene.account().disbanded, 2);
}

#[test]
fn a_disbanded_defender_is_counted_as_disbanded_and_not_as_killed() {
    let mut scene = Scene::new(250.0);
    let defenders = scene.defenders(3);
    scene.until_one_more_goes(&defenders);

    let totals = scene.totals();
    assert_eq!(totals.defenders_disbanded, 1);
    assert_eq!(totals.deaths, 0);
    assert_eq!(totals.defender_deaths, 0);
}

#[test]
fn a_defender_out_in_a_wave_or_answering_a_threat_goes_only_when_no_other_is_left() {
    let mut scene = Scene::new(180.0);
    let defenders = scene.defenders(4);
    let target = scene.app.world_mut().spawn_empty().id();
    // The newest two are busy: one out in a Wave, one answering a Threat. The
    // allocation drops markers it has no Wave or Threat for, so each tick sets
    // them again.
    let (waving, answering) = (defenders[3], defenders[2]);
    let hold = move |world: &mut World| {
        for (entity, wave) in [(waving, true), (answering, false)] {
            if let Ok(mut entity) = world.get_entity_mut(entity) {
                if wave {
                    entity.insert(WaveMember {
                        stronghold: IVec2::ZERO,
                        returning_to: None,
                    });
                } else {
                    entity.insert(DefenderResponse { target });
                }
            }
        }
    };

    let gone = scene.until_one_more_goes_holding(&defenders, hold);
    assert_eq!(gone, [defenders[1]], "the newest idle Defender goes first");
    let gone = scene.until_one_more_goes_holding(&defenders, hold);
    assert!(gone.contains(&defenders[0]), "then the last idle one");
    assert!(
        !gone.contains(&waving) && !gone.contains(&answering),
        "{gone:?}"
    );
    let gone = scene.until_one_more_goes_holding(&defenders, hold);
    assert_eq!(gone.len(), 3, "only then a busy Defender: {gone:?}");
    assert!(gone.contains(&waving) || gone.contains(&answering));
}

#[test]
fn a_swarm_whose_income_cannot_keep_its_army_shrinks_to_what_the_income_keeps_and_holds() {
    // One mineral a second keeps two Defenders at 30 minerals a minute each.
    let mut scene = Scene::new(30.0);
    let stock = scene.stockpile(Vec2::new(0.0, 300.0), 0);
    scene.defenders(10);
    let mut settled = Vec::new();
    for second in 0..240 {
        scene.seconds(1);
        scene
            .app
            .world_mut()
            .get_mut::<Stockpile>(stock)
            .unwrap()
            .amount += 1;
        scene
            .app
            .world_mut()
            .resource_mut::<ResourceLedger>()
            .add_for(SwarmId::PLAYER, ResourceKind::Minerals, 1);
        if second >= 120 {
            settled.push(scene.living());
        }
    }
    assert!(
        settled.iter().all(|&living| living == settled[0]),
        "the army holds once settled: {settled:?}"
    );
    assert!(
        (2..=3).contains(&settled[0]),
        "an income of 1/s keeps about 2 Defenders at 30 a minute, not {}",
        settled[0]
    );
}

#[test]
fn a_swarm_with_no_worker_pays_upkeep_only_from_stock_above_a_workers_cost() {
    let worker_cost = Tuning::default().production.cycle_cost(NanobotType::Worker);
    for workers in [1, 0] {
        let mut scene = Scene::new(3.0);
        // The swarm has a Worker for the first second, then loses it or not.
        let worker = common::spawn_worker_at(&mut scene.app, Vec2::new(0.0, 600.0));
        let stock = scene.stockpile(Vec2::new(0.0, 300.0), worker_cost + 20);
        scene.defenders(60);
        scene.seconds(2);
        if workers == 0 {
            scene.app.world_mut().despawn(worker);
        }
        scene.seconds(28);
        if workers == 0 {
            assert_eq!(
                scene.amount(stock),
                worker_cost,
                "a Worker's cost is left to rebuild with"
            );
            assert_eq!(scene.account().paid, 20);
            assert!(scene.account().debt > 0, "the rest is debt as usual");
            assert_eq!(
                scene
                    .app
                    .world()
                    .resource::<DefenderUpkeep>()
                    .reserved_at(stock),
                0,
                "a Worker's cost comes before an upkeep reserve"
            );
        } else {
            assert!(
                scene.amount(stock) < worker_cost,
                "with a Worker it is all spent"
            );
        }
    }
}

#[test]
fn minerals_a_hauler_has_promised_are_not_touched() {
    let mut scene = Scene::new(3.0);
    let stock = scene.stockpile(Vec2::new(0.0, 300.0), 60);
    let destination = scene.app.world_mut().spawn_empty().id();
    scene.app.world_mut().spawn(LogisticsReservation::new(
        stock,
        destination,
        ResourceKind::Minerals,
        40,
    ));
    scene.defenders(60);
    scene.seconds(30);
    assert_eq!(scene.amount(stock), 40, "only the 20 unpromised were taken");
    assert_eq!(scene.account().paid, 20);
    assert!(scene.account().debt > 0);
}

#[test]
fn ten_seconds_of_upkeep_are_held_in_the_stockpiles_against_haulers() {
    let mut scene = Scene::new(3.0);
    let (first, second) = (
        scene.stockpile(Vec2::new(0.0, 300.0), 100),
        scene.stockpile(Vec2::new(300.0, 0.0), 10),
    );
    scene.defenders(60);
    scene.seconds(2);
    let upkeep = scene.app.world().resource::<DefenderUpkeep>();
    // 60 Defenders at 3 a minute for ten seconds: 30 minerals, from the fullest.
    assert_eq!(upkeep.reserved_at(first), 30);
    assert_eq!(upkeep.reserved_at(second), 0);
}

#[test]
fn turning_the_key_to_zero_clears_debt_and_the_hold_but_keeps_the_match_totals() {
    let mut scene = Scene::new(3.0);
    scene
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 400);
    scene.defenders(60);
    scene.seconds(5);
    assert!(scene.account().holds_the_army(), "a Defender was disbanded");
    let before = scene.account();
    assert!(before.disbanded > 0 && before.debt > 0);
    scene
        .app
        .world_mut()
        .resource_mut::<Tuning>()
        .production
        .defender_upkeep_per_minute = 0.0;
    scene.seconds(2);
    let after = scene.account();
    assert_eq!((after.debt, after.paid), (0, before.paid));
    assert_eq!(
        after.disbanded, before.disbanded,
        "counted since the match began"
    );
    assert!(!scene.account().holds_the_army());
    assert_eq!(
        demanded_defenders(&scene),
        400,
        "building is not held for ever"
    );
}

fn demanded_defenders(scene: &Scene) -> u32 {
    scene
        .app
        .world()
        .resource::<PopulationDemand>()
        .desired_for(SwarmId::PLAYER, NanobotType::Defender)
}

#[test]
fn the_hold_ends_thirty_seconds_after_the_last_disbanding_and_building_resumes() {
    let mut scene = Scene::new(3.0);
    scene
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 400);
    scene.defenders(60);
    scene.seconds(5);
    let living = scene.living() as u32;
    assert_eq!(
        demanded_defenders(&scene),
        living,
        "held at the living Defenders"
    );
    // Minerals arrive: no further Defender is disbanded and the hold runs out.
    scene.stockpile(Vec2::new(0.0, 300.0), 1_000);
    scene.seconds(2);
    assert_eq!(scene.account().debt, 0);
    assert_eq!(
        demanded_defenders(&scene),
        living,
        "still held for thirty seconds"
    );
    scene.seconds(20);
    assert_eq!(demanded_defenders(&scene), living, "held at 27 seconds");
    scene.seconds(15);
    assert_eq!(demanded_defenders(&scene), 400, "building resumes");
}

#[test]
fn the_first_defenders_owing_upkeep_before_any_stock_do_not_stop_defender_production() {
    let mut scene = Scene::new(3.0);
    scene
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 16);
    scene.defenders(3);
    scene.seconds(10);
    assert!(scene.account().debt > 0, "empty Stockpiles: upkeep is owed");
    assert!(!scene.account().holds_the_army());
    assert_eq!(demanded_defenders(&scene), 16);
}

#[test]
fn a_swarm_with_no_defender_is_never_held() {
    let mut scene = Scene::new(3.0);
    scene
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 400);
    let defenders = scene.defenders(60);
    scene.seconds(5);
    assert!(scene.account().holds_the_army());
    for defender in defenders {
        scene.app.world_mut().despawn(defender);
    }
    scene.seconds(2);
    assert!(!scene.account().holds_the_army());
    assert_eq!(demanded_defenders(&scene), 400);
}

/// The gathering a swarm at its Defender Target does for upkeep.
fn gathering_scene(per_minute: f32, source_amount: u32) -> Scene {
    let mut scene = Scene::new(per_minute);
    let swarm = scene.swarm;
    scene
        .app
        .world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(IVec2::ZERO, SwarmId::PLAYER);
    scene.app.world_mut().spawn((
        ResourceDeposit {
            kind: ResourceKind::Minerals,
            amount: 1_000,
            capacity: 1_000,
            radius: 32.0,
        },
        Transform::from_xyz(32.0, 32.0, 0.0),
    ));
    // An idle facility keeps the stock reachable for a consumer.
    common::spawn_facility_with_hopper(&mut scene.app, swarm, Vec2::new(2_000.0, 2_000.0), 0);
    scene.stockpile_of(Vec2::new(0.0, 300.0), source_amount, 60);
    scene.defenders(60);
    scene
        .app
        .world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 60);
    scene
}

#[test]
fn a_swarm_at_its_target_with_upkeep_to_pay_keeps_gathering_and_holds_its_army() {
    let mut idle = gathering_scene(0.0, 60);
    idle.seconds(2);
    let quota = |scene: &Scene| {
        scene
            .app
            .world()
            .resource::<GatherQuotas>()
            .economy(SwarmId::PLAYER)
            .unwrap()
    };
    assert_eq!(
        quota(&idle).gather_quota,
        0,
        "nothing to spend: storage full, idle"
    );

    let mut paying = gathering_scene(3.0, 60);
    paying.seconds(2);
    let economy = quota(&paying);
    assert!(
        (economy.upkeep - 3.0).abs() < 1e-3,
        "60 Defenders at 3 a minute cost 3 a second: {economy:?}"
    );
    assert!(economy.spending_capacity >= economy.upkeep);
    assert!(
        economy.reserve_target >= 30,
        "the reserve holds ten seconds of upkeep: {economy:?}"
    );
    assert!(economy.gather_quota > 0, "{economy:?}");
    assert_eq!(economy.gather_stop, None);
    assert_eq!(paying.living(), 60);
}
