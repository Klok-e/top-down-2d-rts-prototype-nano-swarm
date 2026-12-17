//! Offscreen evidence of the Objective and Muster markers and the status
//! panel, close and far, for a clear Objective, a contested one and one a
//! Wave is out against, as the player and as a spectator. The scene is a
//! Standard match: the player claims a cell east of its home, which a lone
//! Opponent Defender standing in it makes the Objective; once that Defender
//! is gone the Objective stays, clear. Then the Opponent holds it with a
//! Filament and Defenders stand in it, so that the claim calls the Muster,
//! it is published contested, and the gathered Muster waits for its odds,
//! then sets out as a Wave.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    GAMEPLAY_SPRITE_Z,
    ai::AiStateComponent,
    ai::get_world_from_zone,
    claim::ClaimGrid,
    fly_camera::CameraZoom2d,
    nanobot::{
        Commitment, DefenderRoles, DefenderRout, DefenderStanding, Filament, GarrisonPost, Health,
        MusterMember, Nanobot, NanobotBundle, NanobotType, Objective, Objectives, OwnerSwarm,
        PlannedKind, Structure, StructureKind, Swarm, SwarmId, SwarmMember, VelocityComponent,
        Wave, WaveMember, Waves,
    },
    objective_markers::{MarkerKind, ObjectiveMarker, ObjectiveState},
    session::SessionRules,
};

use crate::harness::{TestContext, TestFlow};

const OPPONENT: SwarmId = SwarmId(1);
/// The cell the player claims east of its home.
const EAST: IVec2 = IVec2::new(1, 0);
const CLOSE: f32 = 1.2;
const FAR: f32 = 12.0;
const MAP: f32 = 21.0;
/// Frames a step may wait for the match to reach its state.
const PATIENCE: u32 = 3600;

enum Step {
    WaitUntil(&'static str, fn(&mut World) -> bool),
    Act(fn(&mut World)),
    /// A picture named so, centred on the player's Objective and Muster Cell,
    /// or on the map when the scale is `MAP`.
    Shot(&'static str, f32),
}

#[derive(Resource)]
struct Script {
    index: usize,
    waited: u32,
    settle: u32,
}

fn steps() -> Vec<Step> {
    vec![
        Step::Act(claim_east),
        Step::WaitUntil("an Objective", |world| objective(world).is_some()),
        Step::Act(clear_the_objective),
        Step::WaitUntil("a clear Objective and the Garrisons posted", |world| {
            objective(world).is_some_and(|objective| !objective.contested) && settled(world)
        }),
        Step::Act(pause),
        Step::Shot("objective_markers_clear", CLOSE),
        Step::Shot("objective_markers_clear_far", FAR),
        Step::Act(|world| set_viewer(world, None)),
        Step::Shot("objective_markers_spectator", MAP),
        Step::Act(|world| set_viewer(world, Some(SwarmId::PLAYER))),
        Step::Act(contest_the_objective),
        Step::Act(unpause),
        Step::WaitUntil("a Muster gathered, short of its odds", |world| {
            objective(world).is_some_and(|objective| objective.contested)
                && wave_out(world).is_none()
                && roles(world).gathered >= 3
        }),
        Step::Act(pause),
        Step::Shot("objective_markers_contested", CLOSE),
        Step::Shot("objective_markers_contested_far", FAR),
        Step::Act(|world| set_viewer(world, None)),
        Step::Shot("objective_markers_contested_spectator", MAP),
        Step::Act(|world| set_viewer(world, Some(SwarmId::PLAYER))),
        Step::Act(relieve_the_objective),
        Step::Act(unpause),
        Step::WaitUntil("a Wave out against the Objective", |world| {
            wave_out(world).is_some()
        }),
        Step::Act(pause),
        Step::Shot("objective_markers_wave", CLOSE),
        Step::Shot("objective_markers_wave_far", FAR),
    ]
}

fn objective(world: &World) -> Option<Objective> {
    world.resource::<Objectives>().get(SwarmId::PLAYER)
}

/// The player's Wave, while one is out against its Objective.
fn wave_out(world: &World) -> Option<Wave> {
    let objective = objective(world)?;
    world
        .resource::<Waves>()
        .out(SwarmId::PLAYER)
        .filter(|wave| wave.objective == objective.cell)
}

/// The player's Defenders by what they are doing.
fn roles(world: &mut World) -> DefenderRoles {
    let objective = objective(world);
    let mut roles = DefenderRoles::default();
    for (kind, member, transform, mustering, out, routing) in world
        .query_filtered::<(
            &NanobotType,
            &SwarmMember,
            &Transform,
            Has<MusterMember>,
            Has<WaveMember>,
            Has<DefenderRout>,
        ), With<Nanobot>>()
        .iter(world)
    {
        if *kind == NanobotType::Defender && member.0 == SwarmId::PLAYER {
            roles.count(
                objective,
                DefenderStanding {
                    mustering,
                    out,
                    routing,
                    position: transform.translation.truncate(),
                },
            );
        }
    }
    roles
}

/// Whether every Defender of the player is on a post or in the Muster.
fn settled(world: &mut World) -> bool {
    let roles = roles(world);
    roles.garrison > 0
        && world
            .query_filtered::<(&NanobotType, &SwarmMember, Has<GarrisonPost>), With<Nanobot>>()
            .iter(world)
            .filter(|(kind, member, _)| {
                **kind == NanobotType::Defender && member.0 == SwarmId::PLAYER
            })
            .all(|(_, _, posted)| posted)
}

/// The player claims the cell east of its home, and a lone Opponent Defender
/// standing in it contests it, so that it becomes the Objective.
fn claim_east(world: &mut World) {
    world
        .resource_mut::<ClaimGrid>()
        .claim(EAST, SwarmId::PLAYER);
    spawn_defender(world, OPPONENT, get_world_from_zone(EAST));
}

/// The lone Opponent Defender leaves, so the Objective stays, clear, and the
/// player has Defenders to spare, as later in a match, so that a Reserve
/// gathers for it once the Garrisons are full.
fn clear_the_objective(world: &mut World) {
    let intruders = world
        .query::<(Entity, &SwarmMember, &Transform)>()
        .iter(world)
        .filter(|(_, member, transform)| {
            member.0 == OPPONENT
                && top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(
                    transform.translation.truncate(),
                ) == EAST
        })
        .map(|(entity, ..)| entity)
        .collect::<Vec<_>>();
    for intruder in intruders {
        world.despawn(intruder);
    }
    let mut objective = objective(world).expect("an Objective");
    objective.contested = false;
    world
        .resource_mut::<Objectives>()
        .set(SwarmId::PLAYER, Some(objective));
    // In the home cell's south-west corner, clear of the home structures.
    let home = get_world_from_zone(IVec2::ZERO) - Vec2::splat(170.0);
    for index in 0..20 {
        let offset = Vec2::new((index % 5) as f32, (index / 5) as f32) * 28.0;
        spawn_defender(world, SwarmId::PLAYER, home + offset);
    }
}

/// The Opponent holds the player's Objective with a Filament, so that the
/// claim calls the Muster, and three Opponent Defenders stand in it, which at
/// `wave_odds` 2.0 ask for six against the three the claim calls. The cell is
/// published contested at once rather than at the next planning review.
fn contest_the_objective(world: &mut World) {
    let mut objective = objective(world).expect("an Objective");
    let centre = get_world_from_zone(objective.cell);
    let opponent = world
        .query::<(Entity, &SwarmId, &Swarm)>()
        .iter(world)
        .find_map(|(entity, id, _)| (*id == OPPONENT).then_some(entity))
        .expect("the Opponent Swarm");
    world.spawn((
        Filament,
        OwnerSwarm(opponent),
        Structure::new(StructureKind::Filament),
        PlannedKind::Filament.footprint_transform(centre.extend(0.0)),
    ));
    for index in 0..3 {
        let offset = Vec2::new((index % 3) as f32 - 1.0, 0.0) * 60.0;
        spawn_defender(world, OPPONENT, centre + offset + Vec2::new(90.0, 60.0));
    }
    objective.contested = true;
    world
        .resource_mut::<Objectives>()
        .set(SwarmId::PLAYER, Some(objective));
}

/// The Opponent Defenders in the Objective leave, so the odds fall to what
/// the gathered Muster meets and it sets out.
fn relieve_the_objective(world: &mut World) {
    let defenders = world
        .query::<(Entity, &SwarmMember, &NanobotType, &Transform)>()
        .iter(world)
        .filter(|(_, member, kind, transform)| {
            member.0 == OPPONENT
                && **kind == NanobotType::Defender
                && top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(
                    transform.translation.truncate(),
                ) == EAST
        })
        .map(|(entity, ..)| entity)
        .collect::<Vec<_>>();
    for defender in defenders {
        world.despawn(defender);
    }
}

fn spawn_defender(world: &mut World, swarm: SwarmId, position: Vec2) {
    world.spawn((
        NanobotBundle {
            nanobot: Nanobot {},
            nanobot_type: NanobotType::Defender,
            velocity: VelocityComponent::default(),
            ai_state: AiStateComponent::new(),
            health: Health::default(),
            swarm_member: SwarmMember::new(swarm),
        },
        Commitment::Idle,
        Transform::from_translation(position.extend(GAMEPLAY_SPRITE_Z)),
    ));
}

fn set_viewer(world: &mut World, viewer: Option<SwarmId>) {
    world.resource_mut::<SessionRules>().player_swarm = viewer;
}

fn pause(world: &mut World) {
    world.resource_mut::<Time<Virtual>>().pause();
}

fn unpause(world: &mut World) {
    world.resource_mut::<Time<Virtual>>().unpause();
}

fn focus_camera(world: &mut World, scale: f32) {
    let centre = if scale == MAP {
        Vec2::splat(6144.0)
    } else {
        let objective = objective(world).expect("an Objective");
        // Between the two cells, clear of the status panel on the left.
        (get_world_from_zone(objective.cell) + get_world_from_zone(objective.muster)) / 2.0
            - Vec2::X * 150.0 * scale
    };
    for (mut transform, mut projection, mut zoom) in world
        .query_filtered::<(&mut Transform, &mut Projection, &mut CameraZoom2d), With<Camera2d>>()
        .iter_mut(world)
    {
        transform.translation.x = centre.x;
        transform.translation.y = centre.y;
        zoom.zoom = scale;
        if let Projection::Orthographic(orthographic) = &mut *projection {
            orthographic.scale = scale;
        }
    }
}

fn assert_shot(world: &mut World, name: &str) {
    let objective = objective(world).expect("an Objective");
    let viewer = world.resource::<SessionRules>().player_swarm;
    let wave_out = wave_out(world).is_some();
    let state = if wave_out {
        ObjectiveState::WaveOut
    } else if objective.contested {
        ObjectiveState::Contested
    } else {
        ObjectiveState::Clear
    };
    let markers = world
        .query::<&ObjectiveMarker>()
        .iter(world)
        .copied()
        .collect::<Vec<_>>();
    assert!(
        markers.contains(&ObjectiveMarker {
            swarm: SwarmId::PLAYER,
            kind: MarkerKind::Objective(state),
            cell: objective.cell,
        }),
        "{name}: {markers:?}"
    );
    assert!(
        markers.contains(&ObjectiveMarker {
            swarm: SwarmId::PLAYER,
            kind: MarkerKind::Muster,
            cell: objective.muster,
        }),
        "{name}: {markers:?}"
    );
    let opponent_objective = world.resource::<Objectives>().get(OPPONENT).is_some();
    assert_eq!(
        markers.iter().any(|marker| marker.swarm != SwarmId::PLAYER),
        viewer.is_none() && opponent_objective,
        "{name}: only a spectator sees the Opponent's markers"
    );
    let panel = world
        .query::<&Text>()
        .iter(world)
        .map(|text| text.0.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let wave_line = match state {
        ObjectiveState::Clear => None,
        ObjectiveState::Contested => Some("\n  Wave: gathering "),
        ObjectiveState::WaveOut => Some("\n  Wave: out, "),
    };
    if viewer.is_some() {
        assert_eq!(
            wave_line.map(|line| panel.contains(line)),
            wave_line.map(|_| true),
            "{name}: {panel}"
        );
        assert_eq!(
            wave_line.is_none(),
            !panel.contains("\n  Wave: "),
            "{name}: {panel}"
        );
    }
}

pub fn objective_markers(ctx: &mut TestContext) -> TestFlow {
    let world = &mut *ctx.world;
    if !world.contains_resource::<Script>() {
        world.insert_resource(Script {
            index: 0,
            waited: 0,
            settle: 0,
        });
    }
    let steps = steps();
    loop {
        let mut script = world.resource_mut::<Script>();
        let Some(step) = steps.get(script.index) else {
            return TestFlow::Exit;
        };
        match step {
            Step::WaitUntil(what, done) => {
                script.waited += 1;
                if script.waited >= PATIENCE {
                    let objective = objective(world);
                    let defenders = world
                        .query::<(
                            &NanobotType,
                            &SwarmMember,
                            &Transform,
                            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::GarrisonPost>,
                        )>()
                        .iter(world)
                        .filter(|(kind, ..)| **kind == NanobotType::Defender)
                        .map(|(_, member, transform, post)| {
                            (
                                member.0.0,
                                top_down_2d_rts_prototype_nano_swarm::nanobot::world_to_cell(
                                    transform.translation.truncate(),
                                ),
                                post.map(|post| post.cell),
                            )
                        })
                        .filter(|(swarm, cell, _)| *swarm == 0 || cell.x < 4)
                        .collect::<Vec<_>>();
                    panic!("waited too long for {what}: {objective:?}, Defenders {defenders:?}");
                }
                if !done(world) {
                    return TestFlow::Continue;
                }
                let mut script = world.resource_mut::<Script>();
                script.waited = 0;
                script.index += 1;
            }
            Step::Act(act) => {
                script.index += 1;
                act(world);
            }
            Step::Shot(name, scale) => {
                let settle = script.settle;
                if settle == 0 {
                    focus_camera(world, *scale);
                }
                let mut script = world.resource_mut::<Script>();
                script.settle += 1;
                if settle < 3 {
                    return TestFlow::Continue;
                }
                script.settle = 0;
                script.index += 1;
                assert_shot(world, name);
                return TestFlow::Screenshot((*name).to_string());
            }
        }
    }
}
