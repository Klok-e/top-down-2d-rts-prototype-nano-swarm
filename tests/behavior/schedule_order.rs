//! The fixed simulation schedule has one possible order, so nothing else an app adds
//! to it, such as the hitch recorder of a drawn app, can decide which of two
//! simulation systems runs first or where their commands are applied.

use std::{any::TypeId, collections::HashSet, sync::Mutex};

use bevy::{
    ecs::{
        schedule::{
            NodeId, ScheduleBuildError, ScheduleBuildPass, ScheduleGraph, ScheduleLabel, SystemKey,
            SystemSetKey,
            graph::{Dag, DiGraph, Direction},
        },
        system::System,
    },
    platform::hash::FixedHasher,
    prelude::*,
};
use indexmap::IndexSet;
use top_down_2d_rts_prototype_nano_swarm::{
    Presentation, build_app_with_presentation, perf::HitchRecorderPlugin,
};

/// The systems whose order the dependencies leave open, as the sets of systems that could
/// each run next.
static OPEN: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());

#[derive(Debug)]
struct FindOpenOrder;

impl ScheduleBuildPass for FindOpenOrder {
    type EdgeOptions = ();

    fn add_dependency(&mut self, _: NodeId, _: NodeId, _: Option<&()>) {}

    fn collapse_set(
        &mut self,
        _: SystemSetKey,
        _: &IndexSet<SystemKey, FixedHasher>,
        _: &DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        std::iter::empty()
    }

    fn build(
        &mut self,
        _: &mut World,
        graph: &mut ScheduleGraph,
        dependency: &mut Dag<SystemKey>,
    ) -> Result<(), ScheduleBuildError> {
        let mut left = dependency.nodes().collect::<HashSet<_>>();
        while !left.is_empty() {
            let ready = left
                .iter()
                .copied()
                .filter(|system| {
                    dependency
                        .neighbors_directed(*system, Direction::Incoming)
                        .all(|before| !left.contains(&before))
                })
                .collect::<Vec<_>>();
            if ready.len() > 1 {
                let mut names = ready
                    .iter()
                    .map(|system| graph.systems[*system].name().to_string())
                    .collect::<Vec<_>>();
                names.sort();
                OPEN.lock().unwrap().push(names);
            }
            for system in ready {
                left.remove(&system);
            }
        }
        Ok(())
    }
}

fn simulation_app(add: impl FnOnce(&mut App)) -> App {
    let mut app = build_app_with_presentation(Presentation::SimulationOnly);
    add(&mut app);
    app.finish();
    app.cleanup();
    app
}

fn order(app: &mut App, label: impl ScheduleLabel) -> Vec<TypeId> {
    let world = app.world_mut();
    let mut schedule = world.resource_mut::<Schedules>().remove(label).unwrap();
    schedule.initialize(world).unwrap();
    schedule
        .systems()
        .unwrap()
        .map(|(_, system)| System::type_id(&**system))
        .collect()
}

/// Names need `--features bevy/debug`.
#[test]
fn the_fixed_simulation_has_one_possible_order() {
    let mut app = simulation_app(|_| {});
    for label in [
        FixedFirst.intern(),
        FixedUpdate.intern(),
        FixedLast.intern(),
    ] {
        app.edit_schedule(label, |schedule| {
            schedule.add_build_pass(FindOpenOrder);
        });
        order(&mut app, label);
    }
    let open = std::mem::take(&mut *OPEN.lock().unwrap());
    assert!(open.is_empty(), "order left open between: {open:#?}");
}

#[test]
fn the_hitch_recorder_leaves_the_order_of_the_simulation_alone() {
    let plain = order(&mut simulation_app(|_| {}), FixedUpdate);
    let mut recorded = simulation_app(|app| {
        app.add_plugins(HitchRecorderPlugin);
    });
    let recorded = order(&mut recorded, FixedUpdate);
    let simulation = plain.iter().copied().collect::<HashSet<_>>();
    assert!(
        recorded.len() > plain.len(),
        "the recorder measures nothing"
    );
    let recorded = recorded
        .into_iter()
        .filter(|system| simulation.contains(system))
        .collect::<Vec<_>>();
    assert!(plain == recorded, "the recorder reordered the simulation");
}
