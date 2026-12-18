//! A swarm whose Defender Target is more than its income keeps builds no
//! Defender for a while after it disbands one, so it does not build Defenders only
//! to disband them. The sandbox's income keeps about 100 Defenders at 3 a
//! minute; after sixteen minutes the army is within a few of that.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    battle_statistics::BattleCounters,
    nanobot::{
        DefenderTargets, DefenderUpkeep, GatherQuotas, Health, Nanobot, NanobotType, SwarmId,
    },
};

use crate::held_ground_growth::sandbox_with_upkeep;

const SECONDS: usize = 60;
/// Defenders built beyond those lost in combat that two minutes may show: each
/// hold ends thirty seconds after a disbanding and lets one more be built, against
/// the twenty a swarm built to disband with no hold at all.
const BUILT_ALLOWANCE: i64 = 8;

fn living_defenders(app: &mut App) -> i64 {
    let world = app.world_mut();
    world
        .query_filtered::<(&NanobotType, &Health), With<Nanobot>>()
        .iter(world)
        .filter(|(kind, health)| **kind == NanobotType::Defender && health.current > 0)
        .count() as i64
}

#[test]
fn a_target_above_what_the_income_keeps_does_not_build_defenders_to_disband_them() {
    let mut app = sandbox_with_upkeep(3600, 3.0);
    app.init_resource::<BattleCounters>();
    app.world_mut()
        .resource_mut::<DefenderTargets>()
        .set(SwarmId::PLAYER, 400);
    // Settle: the army grows to what the income keeps and stops.
    for _ in 0..16 * 60 * SECONDS {
        app.update();
    }
    let account = |app: &App| {
        app.world()
            .resource::<DefenderUpkeep>()
            .account(SwarmId::PLAYER)
    };
    let lost = |app: &App| {
        app.world()
            .resource::<BattleCounters>()
            .totals_for(SwarmId::PLAYER)
            .defender_deaths as i64
    };
    let (living, disbanded, killed) = (
        living_defenders(&mut app),
        account(&app).disbanded,
        lost(&app),
    );
    for _ in 0..2 * SECONDS * 60 {
        app.update();
    }
    let disbanded_after = account(&app).disbanded - disbanded;
    let built =
        living_defenders(&mut app) - living + disbanded_after as i64 + (lost(&app) - killed);
    let economy = app
        .world()
        .resource::<GatherQuotas>()
        .economy(SwarmId::PLAYER)
        .unwrap();
    println!(
        "living {living}, built {built}, disbanded {disbanded_after}, killed {}, upkeep {}",
        lost(&app) - killed,
        economy.upkeep
    );
    assert!(
        economy.upkeep > 0.0 && living > 16,
        "{living} Defenders: {economy:?}"
    );
    assert!(
        built <= (lost(&app) - killed) + BUILT_ALLOWANCE,
        "built {built} Defenders in two minutes, lost {}",
        lost(&app) - killed
    );
    // Disbanding is not asserted: the army may still be falling to what the
    // income keeps, and what it disbands was built before debt first stood.
    let _ = (living, disbanded_after);
}
