//! Wall-clock time of every system of the fixed schedules, printed every
//! [`REPORT_TICKS`] ticks. It needs the `system-times` feature, which also gives
//! the systems their names.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use bevy::{
    ecs::schedule::{
        InternedScheduleLabel, NodeId, ScheduleBuildError, ScheduleBuildPass, ScheduleGraph,
        ScheduleLabel, SystemKey, SystemSetKey,
        graph::{Dag, DiGraph, Direction},
    },
    platform::hash::FixedHasher,
    prelude::*,
};
use indexmap::IndexSet;

const REPORT_TICKS: u32 = 600;
const REPORTED_SYSTEMS: usize = 30;

#[derive(Debug, Default)]
struct Times {
    since: Option<Instant>,
    systems: HashMap<String, Duration>,
    ticks: u32,
}

/// Adds a marker after each system, which charges it the time since the marker
/// before. The fixed schedules run on one thread in their only possible order, so
/// the markers leave that order alone.
#[derive(Debug)]
struct TimeSystems(Arc<Mutex<Times>>);

pub(crate) fn install(app: &mut App) {
    let times = Arc::new(Mutex::new(Times::default()));
    let labels: [InternedScheduleLabel; 3] = [
        FixedFirst.intern(),
        FixedUpdate.intern(),
        FixedLast.intern(),
    ];
    for label in labels {
        app.edit_schedule(label, |schedule| {
            schedule.add_build_pass(TimeSystems(times.clone()));
        });
    }
    app.add_systems(FixedPreUpdate, {
        let times = times.clone();
        move |time: Res<Time<Fixed>>| report(&mut times.lock().unwrap(), &time)
    });
}

fn report(times: &mut Times, time: &Time<Fixed>) {
    times.ticks += 1;
    if times.ticks < REPORT_TICKS {
        return;
    }
    let ticks = std::mem::take(&mut times.ticks);
    let milliseconds = |spent: Duration| spent.as_secs_f64() * 1000.0 / f64::from(ticks);
    let mut systems = times.systems.drain().collect::<Vec<_>>();
    systems.sort_by_key(|(_, spent)| std::cmp::Reverse(*spent));
    let total = milliseconds(systems.iter().map(|(_, spent)| *spent).sum());
    println!(
        "system times at {:.0} s: {total:.3} ms a tick",
        time.elapsed_secs()
    );
    for (name, spent) in systems.iter().take(REPORTED_SYSTEMS) {
        let spent = milliseconds(*spent);
        println!("{spent:8.3} ms {:5.1}%  {name}", 100.0 * spent / total);
    }
}

impl ScheduleBuildPass for TimeSystems {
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
        world: &mut World,
        graph: &mut ScheduleGraph,
        dependency: &mut Dag<SystemKey>,
    ) -> Result<(), ScheduleBuildError> {
        let mut order = Vec::new();
        let mut left = dependency.nodes().collect::<IndexSet<_>>();
        while !left.is_empty() {
            let next = left
                .iter()
                .copied()
                .find(|system| {
                    dependency
                        .neighbors_directed(*system, Direction::Incoming)
                        .all(|before| !left.contains(&before))
                })
                .expect("a schedule has no cycle");
            left.shift_remove(&next);
            order.push(next);
        }
        let marker = |graph: &mut ScheduleGraph, after: Option<String>| {
            let times = self.0.clone();
            graph.systems.insert(
                Box::new(IntoSystem::into_system(move || {
                    let now = Instant::now();
                    let mut times = times.lock().unwrap();
                    if let (Some(system), Some(since)) = (&after, times.since) {
                        let spent = now - since;
                        match times.systems.get_mut(system) {
                            Some(total) => *total += spent,
                            None => {
                                times.systems.insert(system.clone(), spent);
                            }
                        }
                    }
                    times.since = Some(Instant::now());
                })),
                Vec::new(),
            )
        };
        let mut previous = marker(graph, None);
        for system in order {
            let mut name = graph.systems[system].name().to_string();
            if let Some(short) = name.strip_prefix("top_down_2d_rts_prototype_nano_swarm::") {
                name = short.to_string();
            }
            dependency.add_edge(previous, system);
            previous = marker(graph, Some(name));
            dependency.add_edge(system, previous);
        }
        graph.systems.initialize(world);
        Ok(())
    }
}
