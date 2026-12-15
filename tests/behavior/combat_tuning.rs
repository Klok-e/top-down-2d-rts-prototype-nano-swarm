use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::{
        DefenderAttackCooldown, Health, HeldGroundBuff, Nanobot, NanobotBundle, NanobotType,
        PowerStation, ResolvedCombatFact, SwarmId, SwarmMember, defender_combat_system,
        reconcile_combat_tuning, reconcile_power_tuning,
    },
    tuning::Tuning,
};

#[test]
fn combat_edits_change_existing_defender_reach_damage_and_attack_cadence() {
    let mut app = App::new();
    app.init_resource::<Tuning>()
        .add_message::<ResolvedCombatFact>()
        .add_systems(Update, defender_combat_system);
    let victim = app
        .world_mut()
        .spawn((
            NanobotBundle::default(),
            Transform::from_xyz(140.0, 0.0, 0.0),
        ))
        .id();
    app.world_mut().spawn((
        NanobotBundle {
            nanobot_type: NanobotType::Defender,
            swarm_member: SwarmMember(SwarmId(1)),
            ..default()
        },
        Transform::default(),
    ));
    let old = app.world().resource::<Tuning>().clone();
    for _ in 0..old.combat.attack_interval_ticks {
        app.update();
    }
    assert_eq!(app.world().get::<Health>(victim).unwrap().current, 100);

    let mut new = old.clone();
    new.combat.attack_range = 160.0;
    new.combat.base_attack = 24.0;
    new.combat.attack_interval_ticks = 4;
    new.combat.cadence_jitter = 0.0;
    app.insert_resource(new.clone());
    reconcile_combat_tuning(app.world_mut(), &old, &new);
    for _ in 0..new.combat.attack_interval_ticks {
        app.update();
        if app.world().get::<Health>(victim).unwrap().current < 100 {
            break;
        }
    }
    assert_eq!(app.world().get::<Health>(victim).unwrap().current, 76);

    let old = new.clone();
    new.combat.attack_interval_ticks = 8;
    app.insert_resource(new.clone());
    reconcile_combat_tuning(app.world_mut(), &old, &new);
    for _ in 0..6 {
        app.update();
    }
    assert_eq!(app.world().get::<Health>(victim).unwrap().current, 76);
    app.update();
    assert_eq!(app.world().get::<Health>(victim).unwrap().current, 52);

    let old = new.clone();
    new.combat.attack_interval_ticks = 1;
    app.insert_resource(new.clone());
    reconcile_combat_tuning(app.world_mut(), &old, &new);
    app.update();
    assert_eq!(app.world().get::<Health>(victim).unwrap().current, 28);
}

#[test]
fn combat_and_power_reconcile_preserve_life_progress_and_material_custody() {
    let mut world = World::new();
    let old = Tuning::default();
    let mut new = old.clone();
    new.combat.nanobot_max_health = 200;
    new.combat.attack_interval_ticks = 60;
    new.power.power_station_capacity = 10;
    let station = world
        .spawn(PowerStation {
            amount: 90,
            ..PowerStation::with_tuning(&old)
        })
        .id();
    let living = world
        .spawn((
            Nanobot {},
            Health {
                current: 25,
                max: 100,
            },
            DefenderAttackCooldown::new(20),
        ))
        .id();
    let dead = world
        .spawn((
            Nanobot {},
            Health {
                current: 0,
                max: 100,
            },
        ))
        .id();
    let fragile = world
        .spawn((
            Nanobot {},
            Health {
                current: 1,
                max: 1000,
            },
        ))
        .id();

    reconcile_combat_tuning(&mut world, &old, &new);
    reconcile_power_tuning(&mut world, &old, &new);

    let health = world.get::<Health>(living).unwrap();
    assert_eq!((health.current, health.max), (50, 200));
    assert_eq!(world.get::<Health>(dead).unwrap().current, 0);
    assert_eq!(world.get::<Health>(fragile).unwrap().current, 1);
    assert_eq!(
        world
            .get::<DefenderAttackCooldown>(living)
            .unwrap()
            .ticks_remaining,
        30
    );
    let buffer = world.get::<PowerStation>(station).unwrap();
    assert_eq!(
        (buffer.amount, buffer.capacity, buffer.free_space()),
        (90, 10, 0)
    );
}

#[derive(Clone, Copy)]
enum Target {
    Worker,
    Defender { buffed: bool },
}

/// Damage of the first hit an `attacker_buffed` Defender lands on a stationary
/// `target` after both spawn 100 units apart in their own swarms.
fn first_hit_damage(attacker_buffed: bool, target: Target) -> u32 {
    let mut app = App::new();
    let mut tuning = Tuning::default();
    tuning.combat.cadence_jitter = 0.0;
    app.insert_resource(tuning)
        .add_message::<ResolvedCombatFact>()
        .add_systems(Update, defender_combat_system);
    let victim = match target {
        Target::Worker => app
            .world_mut()
            .spawn((
                NanobotBundle::default(),
                Transform::from_xyz(100.0, 0.0, 0.0),
            ))
            .id(),
        Target::Defender { buffed } => {
            let victim = app
                .world_mut()
                .spawn((
                    NanobotBundle {
                        nanobot_type: NanobotType::Defender,
                        ..default()
                    },
                    Transform::from_xyz(100.0, 0.0, 0.0),
                ))
                .id();
            if buffed {
                app.world_mut().entity_mut(victim).insert(HeldGroundBuff);
            }
            victim
        }
    };
    let attacker = app
        .world_mut()
        .spawn((
            NanobotBundle {
                nanobot_type: NanobotType::Defender,
                swarm_member: SwarmMember(SwarmId(1)),
                ..default()
            },
            Transform::default(),
        ))
        .id();
    if attacker_buffed {
        app.world_mut().entity_mut(attacker).insert(HeldGroundBuff);
    }
    for _ in 0..200 {
        app.update();
        let health = app.world().get::<Health>(victim).unwrap();
        if health.current < health.max {
            return health.max - health.current;
        }
    }
    panic!("the attacker never hit");
}

#[test]
fn the_held_ground_buff_raises_attack_and_defense() {
    let base_attack = Tuning::default().combat.base_attack;
    let base_defense = Tuning::default().combat.base_defense;
    assert_eq!(first_hit_damage(false, Target::Worker), base_attack as u32);
    assert_eq!(
        first_hit_damage(true, Target::Worker),
        (base_attack * 1.5).round() as u32
    );

    let expected = |attack: f32, defense: f32| (attack / (1.0 + defense / 10.0)).round() as u32;
    assert_eq!(
        first_hit_damage(false, Target::Defender { buffed: false }),
        expected(base_attack, base_defense)
    );
    assert_eq!(
        first_hit_damage(false, Target::Defender { buffed: true }),
        expected(base_attack, base_defense * 1.5)
    );
    assert_eq!(
        first_hit_damage(true, Target::Defender { buffed: true }),
        expected(base_attack * 1.5, base_defense * 1.5)
    );
}
