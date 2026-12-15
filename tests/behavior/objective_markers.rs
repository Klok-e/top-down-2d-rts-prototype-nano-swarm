//! Markers on the Objective and the Muster Cell: a player sees only their own
//! swarm's, a spectator every swarm's, and each follows its Objective.

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    nanobot::{Objective, Objectives, SwarmId},
    objective_markers::{
        MarkerKind, ObjectiveMarker, ObjectiveMarkerLayerPlugin, ObjectiveMarkerMaterial,
        ObjectiveState,
    },
    session::SessionRules,
};

const OPPONENT: SwarmId = SwarmId(1);

fn objective(cell: IVec2, contested: bool) -> Objective {
    Objective {
        cell,
        contested,
        hostile_defenders: 0,
        muster: cell - IVec2::X,
    }
}

fn marker_app(viewer: Option<SwarmId>) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::asset::AssetPlugin::default(),
        ObjectiveMarkerLayerPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<ObjectiveMarkerMaterial>()
    .init_resource::<Objectives>()
    .insert_resource(SessionRules {
        player_swarm: viewer,
        ..SessionRules::default()
    });
    let mut objectives = app.world_mut().resource_mut::<Objectives>();
    objectives.set(SwarmId::PLAYER, Some(objective(IVec2::new(3, 2), false)));
    objectives.set(OPPONENT, Some(objective(IVec2::new(9, 8), true)));
    app.update();
    app
}

fn markers(app: &mut App) -> Vec<(ObjectiveMarker, Vec2)> {
    let mut markers = app
        .world_mut()
        .query::<(&ObjectiveMarker, &Transform)>()
        .iter(app.world())
        .map(|(marker, transform)| (*marker, transform.translation.truncate()))
        .collect::<Vec<_>>();
    markers.sort_by_key(|(marker, _)| (marker.swarm, marker.cell.x, marker.cell.y));
    markers
}

fn marker(swarm: SwarmId, kind: MarkerKind, cell: IVec2) -> ObjectiveMarker {
    ObjectiveMarker { swarm, kind, cell }
}

#[test]
fn a_player_sees_only_their_own_objective_and_muster_markers() {
    let mut app = marker_app(Some(SwarmId::PLAYER));
    let shown = markers(&mut app);
    assert_eq!(
        shown.iter().map(|(marker, _)| *marker).collect::<Vec<_>>(),
        [
            marker(SwarmId::PLAYER, MarkerKind::Muster, IVec2::new(2, 2)),
            marker(
                SwarmId::PLAYER,
                MarkerKind::Objective(ObjectiveState::Clear),
                IVec2::new(3, 2)
            ),
        ]
    );
    let cell_centre = |cell: IVec2| (cell.as_vec2() + Vec2::splat(0.5)) * 512.0;
    for (marker, position) in shown {
        assert_eq!(position, cell_centre(marker.cell), "{marker:?}");
    }
}

#[test]
fn a_spectator_sees_both_swarms_markers_and_the_contested_objective() {
    let mut app = marker_app(None);
    let shown = markers(&mut app)
        .into_iter()
        .map(|(marker, _)| marker)
        .collect::<Vec<_>>();
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown.contains(&marker(
        OPPONENT,
        MarkerKind::Objective(ObjectiveState::Contested),
        IVec2::new(9, 8)
    )));
    assert!(shown.contains(&marker(OPPONENT, MarkerKind::Muster, IVec2::new(8, 8))));
}

#[test]
fn markers_follow_their_objective_and_go_with_it() {
    let mut app = marker_app(Some(SwarmId::PLAYER));
    let first = marker_entities(&mut app);
    assert_eq!(first.len(), 2);
    app.world_mut()
        .resource_mut::<Objectives>()
        .set(SwarmId::PLAYER, Some(objective(IVec2::new(5, 5), true)));
    app.update();
    let shown = markers(&mut app)
        .into_iter()
        .map(|(marker, _)| marker)
        .collect::<Vec<_>>();
    assert_eq!(
        shown,
        [
            marker(SwarmId::PLAYER, MarkerKind::Muster, IVec2::new(4, 5)),
            marker(
                SwarmId::PLAYER,
                MarkerKind::Objective(ObjectiveState::Contested),
                IVec2::new(5, 5)
            ),
        ]
    );
    assert_eq!(
        marker_entities(&mut app),
        first,
        "the markers move on the entities that drew them"
    );

    app.world_mut()
        .resource_mut::<Objectives>()
        .set(SwarmId::PLAYER, None);
    app.update();
    assert!(markers(&mut app).is_empty());
    app.world_mut()
        .resource_mut::<Objectives>()
        .set(SwarmId::PLAYER, Some(objective(IVec2::new(1, 7), false)));
    app.update();
    assert_eq!(
        marker_entities(&mut app),
        first,
        "markers return on the entities spawned at startup, so a match's \
         entities do not depend on them"
    );
}

/// The entities carrying a marker, in order.
fn marker_entities(app: &mut App) -> Vec<Entity> {
    let mut entities = app
        .world_mut()
        .query_filtered::<Entity, With<ObjectiveMarker>>()
        .iter(app.world())
        .collect::<Vec<_>>();
    entities.sort_unstable();
    entities
}

#[test]
fn markers_beyond_the_startup_slots_spawn_no_entities() {
    let mut app = marker_app(None);
    let entities = app.world().entities().len();
    app.world_mut()
        .resource_mut::<Objectives>()
        .set(SwarmId(2), Some(objective(IVec2::new(14, 3), false)));
    app.update();
    assert_eq!(
        app.world().entities().len(),
        entities,
        "a third swarm's markers must not spawn entities during a match"
    );
    assert_eq!(markers(&mut app).len(), 4, "the startup slots stay in use");
}
