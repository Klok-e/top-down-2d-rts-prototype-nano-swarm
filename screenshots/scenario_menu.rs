use crate::harness::{TestContext, TestFlow, rendered_zone};
use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    ai_battle::AiBattleLayout,
    nanobot::MatchOutcome,
    replay::{ReplayFile, ReplayPlayback, ReplaySettings},
    scenario_selection::{Scenario, ScenarioSelection},
    ui::scenario_menu::{MenuAction, MenuInputSet, ScenarioMenu},
};

/// Press a button of the open menu in this frame, after UI focus, at the same
/// boundary used by agent-control input.
fn press(world: &mut World, action: MenuAction) {
    let button = world
        .query::<(Entity, &MenuAction)>()
        .iter(world)
        .find_map(|(entity, of)| (*of == action).then_some(entity))
        .expect("the menu has the button");
    world
        .resource_mut::<Schedules>()
        .get_mut(PreUpdate)
        .unwrap()
        .add_systems(
            (move |mut buttons: Query<&mut Interaction>, mut pressed: Local<bool>| {
                if !*pressed {
                    *buttons.get_mut(button).unwrap() = Interaction::Pressed;
                    *pressed = true;
                }
            })
            .after(MenuInputSet::Keyboard)
            .before(MenuInputSet::Actions),
        );
}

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
        press(ctx.world, MenuAction::Start);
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
        claim::ClaimGrid,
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
                .resource::<ClaimGrid>()
                .iter_active_cells()
                .map(|(cell, _)| cell)
                .collect::<Vec<_>>();
            assert!(
                painted
                    .into_iter()
                    .any(|cell| rendered_zone(ctx.world, cell).second),
                "a spectator must see Swarm 1's claims"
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

/// Saving a replay from the menu, the list of replays with a broken file and
/// one of another build, and the end of a replay chosen from it.
pub fn replay_menu(ctx: &mut TestContext) -> TestFlow {
    let directory = std::env::temp_dir().join(format!("nano-swarm-replays-{}", std::process::id()));
    match ctx.frame {
        70 => {
            let mut settings = ctx.world.resource_mut::<ReplaySettings>();
            settings.directory = Some(directory);
            ctx.world.resource_mut::<ScenarioMenu>().toggle();
        }
        71 => press(ctx.world, MenuAction::SaveReplay),
        73 => return TestFlow::Screenshot("menu_replay_saved".into()),
        74 => {
            let saved = std::fs::read_dir(&directory)
                .unwrap()
                .next()
                .expect("the menu saved the match")
                .unwrap()
                .path();
            list_replays(&directory, &ReplayFile::load(&saved).unwrap());
            press(ctx.world, MenuAction::WatchReplays);
        }
        76 => return TestFlow::Screenshot("menu_replay_list".into()),
        77 => press(ctx.world, MenuAction::Replay(0)),
        78 => {
            std::fs::remove_dir_all(&directory).unwrap();
            assert!(ctx.world.contains_resource::<ReplayPlayback>());
        }
        200 => {
            assert!(ctx.world.resource::<ReplayPlayback>().ended());
            return TestFlow::Screenshot("replay_ended".into());
        }
        201 => ctx.world.resource_mut::<ScenarioMenu>().toggle(),
        203 => return TestFlow::Screenshot("menu_replay_ended".into()),
        204.. => return TestFlow::Exit,
        _ => {}
    }
    TestFlow::Continue
}

/// Twelve more files in `directory`, each older than the one before, beside the
/// one that holds `saved`.
fn list_replays(directory: &std::path::Path, saved: &ReplayFile) {
    let named = |outcome: &str| Some(outcome.to_string());
    let opponent = saved.controllers[1].clone();
    for index in 1..=12 {
        let mut file = ReplayFile {
            end_tick: 25 * 3600 - 977 * index,
            ..saved.clone()
        };
        match index {
            2 => file.outcome = named("victory"),
            4 => file.code_revision = "another".into(),
            5 => {
                file.scenario = Scenario::AiBattle;
                file.layout = AiBattleLayout::Flanks;
                file.controllers = vec![opponent.clone(), opponent.clone()];
                file.outcome = named("swarm_1_wins");
            }
            7 => {
                file.scenario = Scenario::Sandbox;
                file.controllers.truncate(1);
            }
            _ => {}
        }
        let text = match index {
            3 => file.to_text().chars().take(400).collect(),
            6 => "{\"format\": 9}".to_string(),
            _ => file.to_text(),
        };
        let path = directory.join(format!("match-{index}.nsreplay.json"));
        std::fs::write(&path, text).unwrap();
        std::fs::File::options()
            .append(true)
            .open(path)
            .unwrap()
            .set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(4_000 * index),
            )
            .unwrap();
    }
}
