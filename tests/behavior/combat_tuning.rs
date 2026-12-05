use approx::assert_abs_diff_eq;
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::{
        Charge, Charger, ChargerPulseProgress, DefenderAttackCooldown, Health, Nanobot,
        NanobotBundle, NanobotType, OwnerSwarm, PowerNetworks, PowerStation, ResolvedCombatFact,
        Structure, StructureKind, Swarm, SwarmId, SwarmMember, WithinChargerRadius,
        charger_coverage_system, charger_pulse_system, defender_charge_drain_system,
        defender_combat_system, power_network_system, reconcile_charge_tuning,
        reconcile_combat_tuning, reconcile_power_tuning,
    },
    resources::{ResourceKind, ResourceLedger},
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
        Charge {
            current: 0.0,
            max: 1.0,
        },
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
fn combat_charge_and_power_reconcile_preserve_life_progress_and_material_custody() {
    let mut world = World::new();
    let old = Tuning::default();
    let mut new = old.clone();
    new.combat.nanobot_max_health = 200;
    new.combat.attack_interval_ticks = 60;
    new.charge.max_charge = 2.0;
    new.charge.pulse_interval_ticks = 300;
    new.power.power_station_capacity = 10;
    let charger = world
        .spawn((
            Charger::new(IVec2::ZERO),
            ChargerPulseProgress { ticks_elapsed: 75 },
        ))
        .id();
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
            Charge {
                current: 0.25,
                max: 1.0,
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
    reconcile_charge_tuning(&mut world, &old, &new);
    reconcile_power_tuning(&mut world, &old, &new);

    let health = world.get::<Health>(living).unwrap();
    assert_eq!((health.current, health.max), (50, 200));
    assert_eq!(world.get::<Health>(dead).unwrap().current, 0);
    assert_eq!(world.get::<Health>(fragile).unwrap().current, 1);
    assert_abs_diff_eq!(world.get::<Charge>(living).unwrap().current, 0.5);
    assert_abs_diff_eq!(world.get::<Charge>(living).unwrap().max, 2.0);
    assert_eq!(
        world
            .get::<DefenderAttackCooldown>(living)
            .unwrap()
            .ticks_remaining,
        30
    );
    assert_eq!(
        world
            .get::<ChargerPulseProgress>(charger)
            .unwrap()
            .ticks_elapsed,
        150
    );
    let buffer = world.get::<PowerStation>(station).unwrap();
    assert_eq!(
        (buffer.amount, buffer.capacity, buffer.free_space()),
        (90, 10, 0)
    );
}

#[test]
fn edited_pulse_interval_and_charge_cost_apply_and_empty_charge_never_damages() {
    let mut app = App::new();
    let mut tuning = Tuning::default();
    tuning.charge.drain_per_tick = 0.002;
    tuning.charge.pulse_interval_ticks = 2;
    tuning.charge.minerals_per_full_charge = 7.0;
    app.insert_resource(tuning)
        .init_resource::<ResourceLedger>()
        .init_resource::<PowerNetworks>()
        .add_systems(
            Update,
            (
                power_network_system,
                defender_charge_drain_system,
                charger_pulse_system,
                charger_coverage_system,
            )
                .chain(),
        );
    let owner = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
    app.world_mut().spawn((
        Charger::new(IVec2::ZERO),
        OwnerSwarm(owner),
        Structure::new(StructureKind::Basic),
        Transform::default(),
    ));
    let station = app
        .world_mut()
        .spawn((
            PowerStation {
                amount: 20,
                ..PowerStation::with_tuning(&Tuning::default())
            },
            OwnerSwarm(owner),
            Structure::new(StructureKind::Basic),
            Transform::from_xyz(0.0, -64.0, 0.0),
        ))
        .id();
    app.world_mut().resource_mut::<ResourceLedger>().add_for(
        SwarmId::PLAYER,
        ResourceKind::Minerals,
        20,
    );
    let charging = app
        .world_mut()
        .spawn((
            NanobotBundle {
                nanobot_type: NanobotType::Defender,
                ..default()
            },
            Transform::from_xyz(68.0, 0.0, 0.0),
            Charge {
                current: 0.5,
                max: 1.0,
            },
        ))
        .id();
    let empty = app
        .world_mut()
        .spawn((
            NanobotBundle {
                nanobot_type: NanobotType::Defender,
                ..default()
            },
            Transform::from_xyz(5_000.0, 0.0, 0.0),
            Charge {
                current: 0.0,
                max: 1.0,
            },
        ))
        .id();

    app.update();
    assert_abs_diff_eq!(
        app.world().get::<Charge>(charging).unwrap().current,
        0.498,
        epsilon = 1e-5
    );
    assert_eq!(app.world().get::<PowerStation>(station).unwrap().amount, 20);
    app.update();
    assert_abs_diff_eq!(app.world().get::<Charge>(charging).unwrap().current, 1.0);
    assert_eq!(
        app.world().get::<PowerStation>(station).unwrap().amount,
        16,
        "restoring 0.504 of a Charge at seven minerals each takes four whole minerals"
    );
    assert_eq!(
        app.world()
            .resource::<ResourceLedger>()
            .total_for(SwarmId::PLAYER, ResourceKind::Minerals),
        16
    );
    assert_eq!(app.world().get::<Health>(empty).unwrap().current, 100);
}

/// Damage of the first hit `attacker` lands on a stationary `target` after
/// both spawn 100 units apart in their own swarms.
fn first_hit_damage(attacker_charge: f32, target: impl Bundle) -> u32 {
    let mut app = App::new();
    let mut tuning = Tuning::default();
    tuning.combat.cadence_jitter = 0.0;
    app.insert_resource(tuning)
        .add_message::<ResolvedCombatFact>()
        .add_systems(Update, defender_combat_system);
    let victim = app
        .world_mut()
        .spawn((target, Transform::from_xyz(100.0, 0.0, 0.0)))
        .id();
    app.world_mut().spawn((
        NanobotBundle {
            nanobot_type: NanobotType::Defender,
            swarm_member: SwarmMember(SwarmId(1)),
            ..default()
        },
        Transform::default(),
        Charge {
            current: attacker_charge,
            max: 1.0,
        },
    ));
    for _ in 0..200 {
        app.update();
        let health = app.world().get::<Health>(victim).unwrap();
        if health.current < health.max {
            return health.max - health.current;
        }
    }
    panic!("the attacker never hit");
}

fn defender_target(charge: f32) -> impl Bundle {
    (
        NanobotBundle {
            nanobot_type: NanobotType::Defender,
            ..default()
        },
        Charge {
            current: charge,
            max: 1.0,
        },
    )
}

#[test]
fn any_charge_raises_attack_and_charge_and_charger_radius_raise_defense() {
    let base_attack = Tuning::default().combat.base_attack;
    let worker = || NanobotBundle::default();
    assert_eq!(first_hit_damage(0.0, worker()), base_attack as u32);
    assert_eq!(
        first_hit_damage(0.001, worker()),
        (base_attack * 1.5).round() as u32,
        "the smallest Charge gives the full attack bonus"
    );

    let defense = |charge: f32, within_radius: bool| {
        if within_radius {
            first_hit_damage(0.0, (defender_target(charge), WithinChargerRadius))
        } else {
            first_hit_damage(0.0, defender_target(charge))
        }
    };
    let expected = |defense: f32| (base_attack / (1.0 + defense / 10.0)).round() as u32;
    let base_defense = Tuning::default().combat.base_defense;
    assert_eq!(defense(0.0, false), expected(base_defense));
    assert_eq!(defense(1.0, false), expected(base_defense * 1.5));
    assert_eq!(defense(0.0, true), expected(base_defense * 1.5));
    assert_eq!(defense(1.0, true), expected(base_defense * 2.0));
}
