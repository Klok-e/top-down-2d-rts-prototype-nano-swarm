use crate::harness::{TestContext, TestFlow, rendered_zone};
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::MatchOutcome,
    scenario_selection::{Scenario, ScenarioSelection},
    ui::scenario_menu::{MenuAction, MenuInputSet, ScenarioMenu},
};

pub fn scenario_menu(ctx: &mut TestContext) -> TestFlow {
    if ctx.frame == 2 {
        ctx.world.resource_mut::<ScenarioMenu>().open = true;
        ctx.world.resource_mut::<ScenarioSelection>().next_launch = Scenario::Sandbox;
    }
    if ctx.frame < 5 {
        return TestFlow::Continue;
    }
    if ctx.frame <= 8 {
        assert!(ctx.world.resource::<Time<Virtual>>().is_paused());
    }
    if ctx.frame == 5 {
        return TestFlow::Screenshot("scenario_menu".into());
    }
    if ctx.frame == 6 {
        ctx.world.insert_resource(MatchOutcome::Draw);
        return TestFlow::Continue;
    }
    if ctx.frame == 7 {
        return TestFlow::Screenshot("scenario_menu_match_complete".into());
    }
    if ctx.frame == 8 {
        let start = ctx
            .world
            .query::<(Entity, &MenuAction)>()
            .iter(ctx.world)
            .find_map(|(entity, action)| (*action == MenuAction::Start).then_some(entity))
            .expect("start button exists");
        // Inject after UI focus, at the same boundary used by agent-control input.
        ctx.world
            .resource_mut::<Schedules>()
            .get_mut(PreUpdate)
            .unwrap()
            .add_systems(
                (move |mut buttons: Query<&mut Interaction>, mut pressed: Local<bool>| {
                    if !*pressed {
                        *buttons.get_mut(start).unwrap() = Interaction::Pressed;
                        *pressed = true;
                    }
                })
                .after(MenuInputSet::Keyboard)
                .before(MenuInputSet::Actions),
            );
        return TestFlow::Continue;
    }
    if ctx.frame == 9 {
        assert_eq!(
            ctx.world.resource::<ScenarioSelection>().current,
            Scenario::Sandbox
        );
        assert!(!ctx.world.resource::<ScenarioMenu>().open);
        return TestFlow::Screenshot("scenario_started_sandbox".into());
    }
    if ctx.frame < 10 {
        return TestFlow::Continue;
    }
    TestFlow::Exit
}

/// Swarm 0's home as the session frames it, then Swarm 1's home, whose orders
/// a spectator also sees.
pub fn ai_battle_spectator(ctx: &mut TestContext) -> TestFlow {
    use top_down_2d_rts_prototype_nano_swarm::{
        MainCamera,
        intent::IntentGrid,
        nanobot::{StrategicController, SwarmId},
        scenario::{OPPONENT_CELL, OPPONENT_DEPOSIT_CELL, cell_origin},
    };
    match ctx.frame {
        2 => {
            assert_eq!(
                ctx.world.resource::<ScenarioSelection>().current,
                Scenario::AiBattle
            );
            assert_eq!(
                ctx.world
                    .query::<(&SwarmId, &StrategicController)>()
                    .iter(ctx.world)
                    .count(),
                2
            );
            TestFlow::Screenshot("ai_battle_spectator".into())
        }
        3 => {
            let center = (cell_origin(OPPONENT_CELL) + cell_origin(OPPONENT_DEPOSIT_CELL)) / 2.0;
            let mut camera = ctx
                .world
                .query_filtered::<&mut Transform, With<MainCamera>>()
                .single_mut(ctx.world)
                .expect("one main camera");
            camera.translation = center.extend(camera.translation.z);
            TestFlow::Continue
        }
        5 => {
            let painted = ctx
                .world
                .resource::<IntentGrid>()
                .iter_active_cells()
                .map(|(cell, _)| cell)
                .collect::<Vec<_>>();
            assert!(
                painted
                    .into_iter()
                    .any(|cell| rendered_zone(ctx.world, cell).second != 0),
                "a spectator must see Swarm 1's orders"
            );
            TestFlow::Screenshot("ai_battle_spectator_swarm_1".into())
        }
        6.. => TestFlow::Exit,
        _ => TestFlow::Continue,
    }
}

/// Both spectator blocks with live demand and Production lines 90 seconds in,
/// then with blocked production.
pub fn ai_battle_status(ctx: &mut TestContext) -> TestFlow {
    use top_down_2d_rts_prototype_nano_swarm::nanobot::{
        Nanobot, NanobotType, OwnerSwarm, ProductionFacility, SwarmId, SwarmMember,
    };
    match ctx.frame {
        0..5400 => TestFlow::Continue,
        5400 => TestFlow::Screenshot("ai_battle_status".into()),
        5401 => {
            let haulers = ctx
                .world
                .query_filtered::<(Entity, &NanobotType, &SwarmMember), With<Nanobot>>()
                .iter(ctx.world)
                .filter(|(_, kind, member)| **kind == NanobotType::Hauler && member.0 == SwarmId(1))
                .map(|(entity, ..)| entity)
                .collect::<Vec<_>>();
            let facilities = ctx
                .world
                .query_filtered::<(Entity, &OwnerSwarm), With<ProductionFacility>>()
                .iter(ctx.world)
                .map(|(entity, owner)| (entity, *ctx.world.get::<SwarmId>(owner.0).unwrap()))
                .collect::<Vec<_>>();
            for entity in haulers {
                ctx.world.despawn(entity);
            }
            for (entity, swarm) in facilities {
                if swarm == SwarmId::PLAYER {
                    ctx.world.despawn(entity);
                } else {
                    let mut facility = ctx.world.get_mut::<ProductionFacility>(entity).unwrap();
                    facility.current_target = None;
                    facility.input_amount = 0;
                }
            }
            TestFlow::Screenshot("ai_battle_status_blocked".into())
        }
        _ => TestFlow::Exit,
    }
}
