#![allow(dead_code)]

//! Plays one match twice in modes that must not matter and finds where the two
//! results first differ.
//!
//! A match is a function of its scenario, seed, tuning and orders. This harness
//! feeds the same orders at the same fixed ticks to apps that differ in what
//! should not matter, compares the simulation checksum (`sim_checksum`) at marks
//! every few ticks, and reports the first tick and category at which two runs
//! differ.
//!
//! The things a mode can vary:
//!
//! - **Pacing**: how fixed ticks fall into frames, from one tick a frame to
//!   frames of fractions of a tick and several ticks.
//! - **Churn**: cosmetic entities spawned and despawned between frames, and
//!   cosmetic components added to and removed from simulation entities, as
//!   presentation does.
//! - **Rendering**: a simulation-only app, or the full app with offscreen
//!   presentation (needs a GPU), with frames drawn on some updates, and with
//!   screenshot requests.
//!
//! Orders apply only between frames, at the tick they name: the harness ends a
//! frame exactly at that tick. Marks are checked at fixed ticks the same way.

use std::time::Duration;

use bevy::{prelude::*, time::TimeUpdateStrategy};
use top_down_2d_rts_prototype_nano_swarm::{
    MainCamera, Presentation,
    ai::get_world_from_zone,
    build_app_with_presentation,
    claim::{ClaimAction, ClaimGrid},
    fly_camera::{CameraZoom2d, FlyCamera2d, set_camera_view},
    nanobot::{
        Attacks, Commitment, DefenderAttackCooldown, DefenderTargets, Health, HeldGround, Nanobot,
        NanobotType, OwnerSwarm, PlannedKind, ProductionFacility, SimId, Strongholds, Structure,
        Swarm, SwarmId, SwarmMember, VelocityComponent,
    },
    reachability::{SwarmReachabilityMap, apply_claim},
    scenario_selection::{Scenario, ScenarioSelection},
    session::SimulationSeed,
    sim_checksum::{CategoryChecksum, SimChecksum, nanobot_fields, sim_checksum},
    structure_sprites::StructureVisual,
    tuning::Tuning,
    watch::{WatchSpeed, WatchedSession},
};

/// An order of the player's swarm, given between two fixed ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Claim(IVec2),
    Release(IVec2),
    DefenderTarget(u32),
    Stronghold { cell: IVec2, share: u32 },
    ClearStronghold(IVec2),
    Attack { from: IVec2, target: IVec2 },
    CancelAttack(IVec2),
}

/// Applies `order` as the player's controls do. A refusal changes nothing.
pub fn apply_order(world: &mut World, order: Order) {
    let player = SwarmId::PLAYER;
    match order {
        Order::Claim(cell) | Order::Release(cell) => {
            let action = if matches!(order, Order::Claim(_)) {
                ClaimAction::Claim
            } else {
                ClaimAction::Release
            };
            world.resource_scope(|world, mut grid: Mut<ClaimGrid>| {
                let reachability = world.resource::<SwarmReachabilityMap>();
                let ground = world.get_resource::<HeldGround>();
                let _ = apply_claim(&mut grid, reachability, ground, player, cell, action);
            });
        }
        Order::DefenderTarget(count) => {
            world
                .resource_mut::<DefenderTargets>()
                .set_by_driver(player, count);
        }
        Order::Stronghold { cell, share } => {
            world.resource_scope(|world, mut strongholds: Mut<Strongholds>| {
                let ground = world.resource::<HeldGround>();
                let _ = strongholds.set(ground, player, cell, share);
            });
        }
        Order::ClearStronghold(cell) => {
            let _ = world.resource_mut::<Strongholds>().clear(player, cell);
        }
        Order::Attack { from, target } => {
            world.resource_scope(|world, mut attacks: Mut<Attacks>| {
                let strongholds = world.resource::<Strongholds>();
                let ground = world.resource::<HeldGround>();
                let _ = attacks.order(strongholds, ground, player, from, target);
            });
        }
        Order::CancelAttack(target) => {
            let _ = world.resource_mut::<Attacks>().cancel(player, target);
        }
    }
}

/// How the fixed ticks fall into frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// Every frame advances this many fixed ticks (1 to 4).
    Ticks(u32),
    /// Every frame lasts one fixed tick of a session watched at this speed, so it
    /// runs that many ticks.
    Watched(u32),
    /// Frames of a changing length from a fifth of a tick to nearly four,
    /// from this seed.
    Irregular(u64),
}

/// What presentation does to the world around the simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Churn {
    None,
    /// Cosmetic entities spawned and despawned between frames, from this seed.
    Entities(u64),
    /// Cosmetic entities, and a cosmetic component added to and removed from
    /// Nanobots and structures.
    EntitiesAndMarks(u64),
}

/// Whether the match is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Render {
    /// The simulation alone.
    Off,
    /// The full game app with offscreen presentation (needs a GPU), drawing one
    /// frame in this many, and asking for a screenshot every `screenshot_every`
    /// frames when that is not zero.
    Offscreen {
        draw_every: u32,
        screenshot_every: u32,
        view: View,
    },
}

/// What the viewer of a drawn match does with the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Still,
    /// Every half second it jumps and zooms: out over the whole map, half way, or close on a
    /// fighting Defender, another Nanobot or a structure, chosen from this seed.
    Roaming(u64),
}

#[derive(Debug, Clone)]
pub struct Mode {
    pub name: String,
    pub pacing: Pacing,
    pub churn: Churn,
    pub render: Render,
}

impl Mode {
    pub fn new(name: &str, pacing: Pacing, churn: Churn, render: Render) -> Self {
        Self {
            name: name.to_string(),
            pacing,
            churn,
            render,
        }
    }

    /// One fixed tick a frame, no churn, simulation only: the reference.
    pub fn reference() -> Self {
        Self::new("reference", Pacing::Ticks(1), Churn::None, Render::Off)
    }
}

/// What a match is made of besides its mode: seed, a scene to add at tick 0 and the orders.
#[derive(Clone)]
pub struct MatchSpec {
    pub seed: u64,
    pub setup: Option<fn(&mut World)>,
    pub orders: Vec<(u64, Order)>,
}

#[derive(Component)]
struct CosmeticEntity;

#[derive(Component)]
struct CosmeticMark;

/// The match, played in one mode.
pub struct Run {
    pub mode: Mode,
    app: App,
    orders: Vec<(u64, Order)>,
    next_order: usize,
    frame: u64,
    random: u64,
    cosmetic: Vec<Entity>,
    stepping: Duration,
}

impl Run {
    /// A Standard match of `spec` played in `mode`.
    pub fn new(mode: Mode, spec: &MatchSpec) -> Self {
        let presentation = match mode.render {
            Render::Off => Presentation::SimulationOnly,
            Render::Offscreen { .. } => Presentation::Offscreen {
                width: 320,
                height: 180,
            },
        };
        let mut app = build_app_with_presentation(presentation);
        let mut selection = ScenarioSelection::default();
        selection.current = Scenario::Standard;
        app.insert_resource(selection)
            .insert_resource(SimulationSeed(spec.seed))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
        while app.plugins_state() == bevy::app::PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        // The first update starts the clock and the session.
        app.update();
        if let Pacing::Watched(rate) = mode.pacing {
            app.insert_resource(WatchedSession);
            assert!(app.world_mut().resource_mut::<WatchSpeed>().run_at(rate));
            app.update();
        }
        if let Some(setup) = spec.setup {
            setup(app.world_mut());
        }
        let mut orders = spec.orders.clone();
        orders.sort_by_key(|(tick, _)| *tick);
        let random = match mode.pacing {
            Pacing::Irregular(seed) => seed,
            Pacing::Ticks(_) | Pacing::Watched(_) => 0,
        } ^ match mode.churn {
            Churn::Entities(seed) | Churn::EntitiesAndMarks(seed) => seed,
            Churn::None => 0,
        } ^ match mode.render {
            Render::Offscreen {
                view: View::Roaming(seed),
                ..
            } => seed,
            _ => 0,
        };
        Self {
            mode,
            app,
            orders,
            next_order: 0,
            frame: 0,
            random: random ^ 0x9E37_79B9_7F4A_7C15,
            cosmetic: Vec::new(),
            stepping: Duration::ZERO,
        }
    }

    pub fn app(&mut self) -> &mut App {
        &mut self.app
    }

    /// Completed fixed ticks of the match's clock.
    pub fn ticks(&self) -> u64 {
        let time = self.app.world().resource::<Time<Fixed>>();
        (time.elapsed().as_nanos() / time.timestep().as_nanos()) as u64
    }

    fn next_random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    /// Plays until `tick` fixed ticks have completed, giving each order at its tick.
    pub fn advance_to(&mut self, tick: u64) {
        while self.ticks() < tick {
            let now = self.ticks();
            while self
                .orders
                .get(self.next_order)
                .is_some_and(|(due, _)| *due <= now)
            {
                let (_, order) = self.orders[self.next_order];
                self.next_order += 1;
                apply_order(self.app.world_mut(), order);
            }
            let stop = self
                .orders
                .get(self.next_order)
                .map_or(tick, |(due, _)| (*due).min(tick));
            self.step(stop);
        }
    }

    /// One frame that ends no later than tick `stop`.
    fn step(&mut self, stop: u64) {
        let (timestep, overstep) = {
            let time = self.app.world().resource::<Time<Fixed>>();
            (time.timestep(), time.overstep())
        };
        let rate = match self.mode.pacing {
            Pacing::Watched(rate) => rate,
            _ => 1,
        };
        let remaining = (timestep * (stop - self.ticks()) as u32 - overstep) / rate;
        let wanted = match self.mode.pacing {
            Pacing::Ticks(count) => timestep * count,
            Pacing::Watched(_) => timestep,
            Pacing::Irregular(_) => {
                let fifths = 1 + self.next_random() % 19;
                timestep.mul_f64(fifths as f64 / 5.0)
            }
        };
        let frame_length = wanted.min(remaining).max(Duration::from_nanos(1));
        self.frame += 1;
        self.churn();
        self.app
            .insert_resource(TimeUpdateStrategy::ManualDuration(frame_length));
        if let Render::Offscreen {
            draw_every,
            screenshot_every,
            view,
        } = self.mode.render
        {
            if view != View::Still && self.frame.is_multiple_of(30) {
                self.roam();
            }
            if draw_every != 0 && self.frame.is_multiple_of(u64::from(draw_every)) {
                self.app
                    .world_mut()
                    .resource_mut::<top_down_2d_rts_prototype_nano_swarm::offscreen_frames::OffscreenFrames>()
                    .request();
            }
            if screenshot_every != 0 && self.frame.is_multiple_of(u64::from(screenshot_every)) {
                self.request_screenshot();
            }
        }
        let started = std::time::Instant::now();
        self.app.update();
        self.stepping += started.elapsed();
    }

    /// Wall-clock milliseconds the app's updates took for each fixed tick so far,
    /// the checksum and the churn left out.
    pub fn milliseconds_per_tick(&self) -> f64 {
        self.stepping.as_secs_f64() * 1000.0 / self.ticks().max(1) as f64
    }

    /// Point the camera at `position`, as the viewer of a drawn match may at any time.
    pub fn look_at(&mut self, position: Vec2, zoom: f32) {
        let world = self.app.world_mut();
        let (mut transform, mut projection, mut camera_zoom, mut movement) = world
            .query_filtered::<(
                &mut Transform,
                &mut Projection,
                &mut CameraZoom2d,
                &mut FlyCamera2d,
            ), With<MainCamera>>()
            .single_mut(world)
            .expect("a drawn match has one main camera");
        set_camera_view(
            &mut transform,
            &mut projection,
            &mut camera_zoom,
            &mut movement,
            position,
            Some(zoom),
        )
        .unwrap();
    }

    fn roam(&mut self) {
        const CLOSE: f32 = 2.0;
        let (choice, random) = (self.next_random() % 5, self.next_random());
        let world = self.app.world_mut();
        let mut subjects = world
            .query::<(
                &SimId,
                &Transform,
                Has<Nanobot>,
                Has<Structure>,
                Has<DefenderAttackCooldown>,
            )>()
            .iter(world)
            .filter(|(_, _, nanobot, structure, fighting)| match choice {
                3 => *structure,
                4 => *nanobot,
                _ => *fighting,
            })
            .map(|(id, transform, ..)| (id.value(), transform.translation.truncate()))
            .collect::<Vec<_>>();
        subjects.sort_unstable_by_key(|(id, _)| *id);
        let subject = (!subjects.is_empty())
            .then(|| subjects[random as usize % subjects.len()].1)
            .unwrap_or_default();
        let zoom = match choice {
            0 => 20.0,
            1 => 5.0,
            _ => CLOSE,
        };
        self.look_at(subject, zoom);
    }

    fn request_screenshot(&mut self) {
        use bevy::camera::RenderTarget;
        use bevy::render::view::screenshot::Screenshot;
        let world = self.app.world_mut();
        let target = world
            .query_filtered::<&RenderTarget, With<top_down_2d_rts_prototype_nano_swarm::MainCamera>>()
            .iter(world)
            .next()
            .cloned();
        if let Some(RenderTarget::Image(image)) = target {
            world.spawn(Screenshot::image(image.handle));
        }
    }

    fn churn(&mut self) {
        let (entities, marks) = match self.mode.churn {
            Churn::None => return,
            Churn::Entities(_) => (true, false),
            Churn::EntitiesAndMarks(_) => (true, true),
        };
        if entities {
            let spawn = self.next_random() % 6;
            for _ in 0..spawn {
                let id = self
                    .app
                    .world_mut()
                    .spawn((CosmeticEntity, Name::new("cosmetic")))
                    .id();
                self.cosmetic.push(id);
            }
            if self.cosmetic.len() > 3 {
                let despawn = self.next_random() % 5;
                for _ in 0..despawn {
                    if self.cosmetic.is_empty() {
                        break;
                    }
                    let index = (self.next_random() as usize) % self.cosmetic.len();
                    let id = self.cosmetic.swap_remove(index);
                    self.app.world_mut().despawn(id);
                }
            }
        }
        if marks {
            let toggle = self.next_random();
            let world = self.app.world_mut();
            let mut query = world.query_filtered::<(Entity, Has<CosmeticMark>), Or<(With<Nanobot>, With<Structure>)>>();
            let targets = query
                .iter(world)
                .enumerate()
                .filter(|(index, _)| ((*index as u64).wrapping_mul(0x9E37_79B9) ^ toggle) & 7 == 0)
                .map(|(_, (entity, marked))| (entity, marked))
                .collect::<Vec<_>>();
            for (entity, marked) in targets {
                if marked {
                    world.entity_mut(entity).remove::<CosmeticMark>();
                } else {
                    world.entity_mut(entity).insert(CosmeticMark);
                }
            }
        }
    }

    /// The archetype of every entity that carries a simulation identity, by identity.
    fn archetypes(&mut self) -> std::collections::BTreeMap<u64, usize> {
        let world = self.app.world_mut();
        let mut query = world.query::<(
            Entity,
            &top_down_2d_rts_prototype_nano_swarm::nanobot::SimId,
        )>();
        let entities = query
            .iter(world)
            .map(|(entity, id)| (entity, id.value()))
            .collect::<Vec<_>>();
        entities
            .into_iter()
            .map(|(entity, id)| (id, world.entity(entity).archetype().id().index()))
            .collect()
    }

    /// Runs one frame that ends just before the next fixed tick and returns the identities
    /// whose entity changed archetype in it: what presentation did to simulation entities.
    pub fn presentation_archetype_changes(&mut self) -> Vec<u64> {
        let (timestep, overstep) = {
            let time = self.app.world().resource::<Time<Fixed>>();
            (time.timestep(), time.overstep())
        };
        let before = self.archetypes();
        self.app.insert_resource(TimeUpdateStrategy::ManualDuration(
            (timestep * 9 / 10).saturating_sub(overstep),
        ));
        let tick = self.ticks();
        self.app.update();
        assert_eq!(self.ticks(), tick, "the frame holds no fixed tick");
        let after = self.archetypes();
        before
            .into_iter()
            .filter(|(id, archetype)| after.get(id).is_some_and(|now| now != archetype))
            .map(|(id, _)| id)
            .collect()
    }

    pub fn checksum(&mut self) -> SimChecksum {
        sim_checksum(self.app.world_mut())
    }

    /// The checksum at tick 0 and then at every `every` ticks up to `until`.
    pub fn trace(&mut self, until: u64, every: u64) -> Vec<SimChecksum> {
        let mut marks = vec![self.checksum()];
        let mut tick = 0;
        while tick < until {
            tick = (tick + every).min(until);
            self.advance_to(tick);
            marks.push(self.checksum());
        }
        marks
    }
}

/// Where two traces first differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    pub tick: u64,
    pub category: &'static str,
    pub left: CategoryChecksum,
    pub right: CategoryChecksum,
    /// What differs in detail, when it is known.
    pub detail: String,
}

impl std::fmt::Display for Divergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "first difference at tick {} in `{}`: {:016x} ({} records) against {:016x} ({} records)",
            self.tick,
            self.category,
            self.left.value,
            self.left.records,
            self.right.value,
            self.right.records
        )?;
        if !self.detail.is_empty() {
            write!(f, "\n    {}", self.detail)?;
        }
        Ok(())
    }
}

/// The first mark at which `left` and `right` differ, and the first category
/// that differs there.
pub fn first_divergence(left: &[SimChecksum], right: &[SimChecksum]) -> Option<Divergence> {
    for (left, right) in left.iter().zip(right) {
        assert_eq!(
            left.tick, right.tick,
            "the traces are marked at other ticks"
        );
        if left.total != right.total {
            let (category, l, r) = left
                .first_difference(right)
                .expect("a differing total has a differing category");
            return Some(Divergence {
                tick: left.tick,
                category,
                left: l,
                right: r,
                detail: String::new(),
            });
        }
    }
    None
}

/// The navigation requests that differ between two modes at `tick`: the first few.
pub fn explain_navigation(
    spec: &MatchSpec,
    left: &Mode,
    right: &Mode,
    tick: u64,
    every: u64,
) -> String {
    let requests = |mode: &Mode| {
        let mut run = Run::new(mode.clone(), spec);
        let marks = run.trace(tick, every);
        let last = marks.last().unwrap();
        let category = last
            .categories
            .iter()
            .find(|c| c.name == "navigation")
            .unwrap();
        eprintln!(
            "explain: tick {} navigation {:016x} ({} records)",
            last.tick, category.value, category.records
        );
        let navigation =
            run.app()
                .world()
                .resource::<top_down_2d_rts_prototype_nano_swarm::navigation::Navigation>();
        (
            navigation.request_fingerprint(),
            (navigation.work(), navigation.revision()),
        )
    };
    let ((left, left_work), (right, right_work)) = (requests(left), requests(right));
    let mut lines = vec![format!("{} requests against {}", left.len(), right.len())];
    lines.push(format!("work and revision {left_work:?}"));
    lines.push(format!("work and revision {right_work:?}"));
    for (a, b) in left.iter().zip(&right) {
        if a != b {
            lines.push(format!(
                "request {} (purpose {}, start {:?} {:?}, priority {}, made {}, served {}, state {:x}, goal {:x}) against {} (purpose {}, start {:?} {:?}, priority {}, made {}, served {}, state {:x}, goal {:x})",
                a[0], a[1], f32::from_bits(a[2] as u32), f32::from_bits(a[3] as u32), a[4], a[5], a[6], a[7], a[8],
                b[0], b[1], f32::from_bits(b[2] as u32), f32::from_bits(b[3] as u32), b[4], b[5], b[6], b[7], b[8],
            ));
            if lines.len() > 4 {
                break;
            }
        }
    }
    lines.join("\n    ")
}

/// Which Nanobots, and which of their fields, differ between two modes at `tick`: the first few.
pub fn explain_nanobots(
    spec: &MatchSpec,
    left: &Mode,
    right: &Mode,
    tick: u64,
    every: u64,
) -> String {
    let mut runs = [left, right].map(|mode| {
        let mut run = Run::new(mode.clone(), spec);
        run.trace(tick, every);
        run
    });
    let [left, right] = &mut runs;
    let (left_fields, right_fields) = (
        nanobot_fields(left.app().world_mut()),
        nanobot_fields(right.app().world_mut()),
    );
    let (left, right) = (left_fields, right_fields);
    let describe = |run: &mut Run, identity: u64| {
        let world = run.app().world_mut();
        let mut query = world.query::<(
            &top_down_2d_rts_prototype_nano_swarm::nanobot::SimId,
            &Transform,
            &top_down_2d_rts_prototype_nano_swarm::nanobot::NanobotType,
            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::DirectMovementComponent>,
            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::DefenderResponse>,
            &top_down_2d_rts_prototype_nano_swarm::nanobot::SwarmMember,
            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::GarrisonPost>,
            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::SkirmishMember>,
            Option<&top_down_2d_rts_prototype_nano_swarm::nanobot::StrongholdMember>,
        )>();
        query
            .iter(world)
            .find(|(id, ..)| id.value() == identity)
            .map(
                |(_, transform, kind, movement, response, member, post, party, stronghold)| {
                    format!(
                        "swarm {} {kind:?} at {:?} moving to {:?} stop {:?} response {} post {:?} party {:?} stronghold {:?}",
                        member.0.0,
                        transform.translation.truncate(),
                        movement.map(|m| m.xy),
                        movement.map(|m| m.stop_radius),
                        response.is_some(),
                        post.map(|post| post.cell),
                        party.map(|party| (party.front, party.target)),
                        stronghold.map(|stronghold| stronghold.cell),
                    )
                },
            )
            .unwrap_or_default()
    };
    let mut first_difference = None;
    let mut lines = Vec::new();
    for (index, (a, b)) in left.iter().zip(&right).enumerate() {
        if a.0 != b.0 {
            lines.push(format!("Nanobot {index}: identity {} against {}", a.0, b.0));
        } else if a.1 != b.1 {
            let names =
                a.1.iter()
                    .zip(&b.1)
                    .filter(|(x, y)| x != y)
                    .map(|(x, _)| x.0)
                    .collect::<Vec<_>>();
            lines.push(format!("Nanobot {} differs in {}", a.0, names.join(", ")));
            first_difference.get_or_insert(a.0);
        }
        if lines.len() >= 6 {
            break;
        }
    }
    if left.len() != right.len() {
        lines.push(format!("{} Nanobots against {}", left.len(), right.len()));
    }
    if let Some(identity) = first_difference {
        let [left, right] = &mut runs;
        lines.push(format!("left:  {}", describe(left, identity)));
        lines.push(format!("right: {}", describe(right, identity)));
    }
    lines.join("\n    ")
}

/// Plays `orders` in `reference` and in each other mode up to `until`, comparing
/// checksums every `every` ticks, and returns for each other mode the first
/// divergence from the reference, with the Nanobots that differ when it is in them.
pub fn compare_modes(
    spec: &MatchSpec,
    reference: &Mode,
    others: &[Mode],
    until: u64,
    every: u64,
) -> Vec<(String, Option<Divergence>)> {
    let baseline = Run::new(reference.clone(), spec).trace(until, every);
    others
        .iter()
        .map(|mode| {
            let trace = Run::new(mode.clone(), spec).trace(until, every);
            let divergence = first_divergence(&baseline, &trace)
                .map(|divergence| explained(spec, reference, mode, every, divergence));
            (mode.name.clone(), divergence)
        })
        .collect()
}

/// `divergence` with, when it is in the Nanobots or the navigation, what differs.
fn explained(
    spec: &MatchSpec,
    reference: &Mode,
    mode: &Mode,
    every: u64,
    mut divergence: Divergence,
) -> Divergence {
    divergence.detail = match divergence.category {
        "nanobots" => explain_nanobots(spec, reference, mode, divergence.tick, every),
        "navigation" => explain_navigation(spec, reference, mode, divergence.tick, every),
        _ => String::new(),
    };
    divergence
}

/// A mode played: its checksums, what a tick cost and the route requests it made.
pub struct Played {
    pub mode: Mode,
    pub trace: Vec<SimChecksum>,
    pub milliseconds_per_tick: f64,
    pub requests: Vec<[u64; 6]>,
}

/// The traces of `modes`, each played from the same match.
pub fn traces(spec: &MatchSpec, modes: &[Mode], until: u64, every: u64) -> Vec<Played> {
    modes
        .iter()
        .map(|mode| {
            let mut run = Run::new(mode.clone(), spec);
            top_down_2d_rts_prototype_nano_swarm::navigation::record_requests(true);
            let trace = run.trace(until, every);
            let requests = top_down_2d_rts_prototype_nano_swarm::navigation::take_request_log();
            top_down_2d_rts_prototype_nano_swarm::navigation::record_requests(false);
            Played {
                mode: mode.clone(),
                trace,
                milliseconds_per_tick: run.milliseconds_per_tick(),
                requests,
            }
        })
        .collect()
}

/// The orders of a played Standard match in which the player claims a road
/// north and then east along row 18, raises its Defender Target to 180, and
/// pushes Strongholds and Attacks along the row until it attacks the
/// opponent's home: 58 orders in 25 minutes, one batch a minute, as the
/// playtest `r4-push` gave them. The opponent plays itself.
pub fn push_orders() -> Vec<(u64, Order)> {
    vec![
        (0, Order::Claim(IVec2::new(0, 1))),
        (0, Order::Claim(IVec2::new(0, 2))),
        (0, Order::Claim(IVec2::new(0, 3))),
        (0, Order::Claim(IVec2::new(0, 4))),
        (0, Order::Claim(IVec2::new(0, 5))),
        (0, Order::Claim(IVec2::new(0, 6))),
        (0, Order::Claim(IVec2::new(0, 7))),
        (3600, Order::DefenderTarget(24)),
        (3600, Order::Claim(IVec2::new(0, 8))),
        (3600, Order::Claim(IVec2::new(0, 9))),
        (3600, Order::Claim(IVec2::new(0, 10))),
        (3600, Order::Claim(IVec2::new(0, 11))),
        (3600, Order::Claim(IVec2::new(0, 12))),
        (3600, Order::Claim(IVec2::new(0, 13))),
        (3600, Order::Claim(IVec2::new(0, 14))),
        (3600, Order::Claim(IVec2::new(0, 15))),
        (3600, Order::Claim(IVec2::new(0, 16))),
        (3600, Order::Claim(IVec2::new(0, 17))),
        (3600, Order::Claim(IVec2::new(0, 18))),
        (3600, Order::Claim(IVec2::new(1, 18))),
        (3600, Order::Claim(IVec2::new(2, 18))),
        (3600, Order::Claim(IVec2::new(3, 18))),
        (3600, Order::Claim(IVec2::new(4, 18))),
        (3600, Order::Claim(IVec2::new(5, 18))),
        (3600, Order::Claim(IVec2::new(6, 18))),
        (7200, Order::DefenderTarget(36)),
        (7200, Order::Claim(IVec2::new(7, 18))),
        (7200, Order::Claim(IVec2::new(8, 18))),
        (7200, Order::Claim(IVec2::new(9, 18))),
        (7200, Order::Claim(IVec2::new(10, 18))),
        (7200, Order::Claim(IVec2::new(11, 18))),
        (7200, Order::Claim(IVec2::new(12, 18))),
        (10800, Order::DefenderTarget(56)),
        (14400, Order::DefenderTarget(80)),
        (18000, Order::DefenderTarget(100)),
        (32400, Order::DefenderTarget(150)),
        (
            32400,
            Order::Stronghold {
                cell: IVec2::new(8, 18),
                share: 100,
            },
        ),
        (
            36000,
            Order::Stronghold {
                cell: IVec2::new(7, 18),
                share: 50,
            },
        ),
        (
            43200,
            Order::Attack {
                from: IVec2::new(7, 18),
                target: IVec2::new(8, 18),
            },
        ),
        (46800, Order::ClearStronghold(IVec2::new(7, 18))),
        (
            46800,
            Order::Stronghold {
                cell: IVec2::new(8, 18),
                share: 50,
            },
        ),
        (
            50400,
            Order::Attack {
                from: IVec2::new(8, 18),
                target: IVec2::new(9, 18),
            },
        ),
        (54000, Order::ClearStronghold(IVec2::new(8, 18))),
        (
            54000,
            Order::Stronghold {
                cell: IVec2::new(9, 18),
                share: 50,
            },
        ),
        (54000, Order::DefenderTarget(180)),
        (
            57600,
            Order::Attack {
                from: IVec2::new(9, 18),
                target: IVec2::new(10, 18),
            },
        ),
        (61200, Order::ClearStronghold(IVec2::new(9, 18))),
        (
            61200,
            Order::Stronghold {
                cell: IVec2::new(10, 18),
                share: 50,
            },
        ),
        (
            64800,
            Order::Attack {
                from: IVec2::new(10, 18),
                target: IVec2::new(11, 18),
            },
        ),
        (68400, Order::ClearStronghold(IVec2::new(10, 18))),
        (
            68400,
            Order::Stronghold {
                cell: IVec2::new(11, 18),
                share: 50,
            },
        ),
        (
            72000,
            Order::Attack {
                from: IVec2::new(11, 18),
                target: IVec2::new(14, 18),
            },
        ),
        (
            75600,
            Order::Attack {
                from: IVec2::new(11, 18),
                target: IVec2::new(24, 24),
            },
        ),
        (79200, Order::CancelAttack(IVec2::new(14, 18))),
        (
            79200,
            Order::Attack {
                from: IVec2::new(11, 18),
                target: IVec2::new(13, 18),
            },
        ),
        (82800, Order::ClearStronghold(IVec2::new(11, 18))),
        (
            82800,
            Order::Stronghold {
                cell: IVec2::new(13, 18),
                share: 50,
            },
        ),
        (
            86400,
            Order::Attack {
                from: IVec2::new(13, 18),
                target: IVec2::new(24, 24),
            },
        ),
    ]
}

/// The match of [`push_orders`].
pub fn push_match() -> MatchSpec {
    MatchSpec {
        seed: 0,
        setup: None,
        orders: push_orders(),
    }
}

const ARMY: usize = 24;

/// Two armies, one of each swarm, standing 160 units apart in the middle of the map.
fn two_armies_in_contact(world: &mut World) {
    let health = Health::with_tuning(world.resource::<Tuning>());
    let centre = get_world_from_zone(IVec2::new(12, 12));
    for (swarm, side) in [(SwarmId::PLAYER, -1.0), (SwarmId(1), 1.0)] {
        for index in 0..ARMY {
            let column = (index % 6) as f32;
            let row = (index / 6) as f32;
            let position = centre + Vec2::new(side * (80.0 + row * 28.0), (column - 2.5) * 28.0);
            spawn_defender(world, swarm, position, health);
        }
    }
}

/// A Standard match with two armies in contact from the start.
pub fn contact_match() -> MatchSpec {
    MatchSpec {
        seed: 7,
        setup: Some(two_armies_in_contact),
        orders: vec![
            (60, Order::DefenderTarget(40)),
            (120, Order::Claim(IVec2::new(1, 1))),
            (240, Order::Claim(IVec2::new(2, 2))),
            (360, Order::DefenderTarget(60)),
        ],
    }
}

fn spawn_defender(world: &mut World, swarm: SwarmId, position: Vec2, health: Health) {
    world.spawn((
        Nanobot {},
        NanobotType::Defender,
        Commitment::Idle,
        VelocityComponent::default(),
        health,
        SwarmMember::new(swarm),
        Transform::from_translation(position.extend(0.0)),
    ));
}

/// The player's Defenders standing around an opponent's Production Facility on the
/// player's own ground, which they shoot at.
fn enemy_facility_at_home(world: &mut World) {
    let tuning = world.resource::<Tuning>().clone();
    let health = Health::with_tuning(&tuning);
    let target = player_facility(world) + ENEMY_FACILITY_OFFSET;
    let opponent = world
        .query_filtered::<(Entity, &SwarmId), With<Swarm>>()
        .iter(world)
        .find_map(|(entity, swarm)| (*swarm == SwarmId(1)).then_some(entity))
        .expect("a Standard match has an opponent");
    world.spawn((
        ProductionFacility::with_tuning(&tuning),
        OwnerSwarm(opponent),
        StructureVisual::completed(PlannedKind::ProductionFacility).components(
            Handle::default(),
            PlannedKind::ProductionFacility.footprint_transform(target.extend(0.0)),
        ),
    ));
    for index in 0..8 {
        let around = Vec2::from_angle(index as f32 * std::f32::consts::FRAC_PI_4) * 90.0;
        spawn_defender(world, SwarmId::PLAYER, target + around, health);
    }
}

const ENEMY_FACILITY_OFFSET: Vec2 = Vec2::new(0.0, 160.0);

/// Where the player's first Production Facility stands.
pub fn player_facility(world: &mut World) -> Vec2 {
    let mut query = world.query::<(&ProductionFacility, &OwnerSwarm, &Transform)>();
    query
        .iter(world)
        .find(|(_, owner, _)| world.get::<SwarmId>(owner.0) == Some(&SwarmId::PLAYER))
        .map(|(_, _, transform)| transform.translation.truncate())
        .expect("the player starts with a Production Facility")
}

/// A Standard match in which a structure near the player's home is under fire from the start.
pub fn structure_under_fire_match() -> MatchSpec {
    MatchSpec {
        seed: 7,
        setup: Some(enemy_facility_at_home),
        orders: Vec::new(),
    }
}

/// The simulated minutes of a long run: 25, or `SAME_MATCH_MINUTES` for a shorter try.
pub fn long_run_ticks() -> u64 {
    let minutes = std::env::var("SAME_MATCH_MINUTES")
        .ok()
        .and_then(|minutes| minutes.parse::<u64>().ok())
        .unwrap_or(25);
    minutes * 60 * 60
}

/// Plays `modes` over `push_match()`, prints a table of each mode's last compared tick
/// and its result against the first mode, and returns the divergences.
pub fn report_agreement(modes: &[Mode], every: u64) -> Vec<String> {
    let until = long_run_ticks();
    let every = std::env::var("SAME_MATCH_MARK_EVERY")
        .ok()
        .and_then(|every| every.parse().ok())
        .unwrap_or(every);
    let spec = push_match();
    let played = traces(&spec, modes, until, every);
    let Played {
        mode: reference,
        trace: baseline,
        milliseconds_per_tick: reference_cost,
        requests: reference_requests,
    } = &played[0];
    println!(
        "{:<58} {:>10}  {:>8}  result",
        "mode", "last tick", "ms/tick"
    );
    println!(
        "{:<58} {:>10}  {:>8.3}  reference",
        reference.name,
        baseline.last().map_or(0, |mark| mark.tick),
        reference_cost
    );
    let mut failures = Vec::new();
    for Played {
        mode,
        trace,
        milliseconds_per_tick: cost,
        requests,
    } in &played[1..]
    {
        let divergence = first_divergence(baseline, trace)
            .map(|divergence| explained(&spec, &reference.clone(), mode, every, divergence));
        let result = divergence
            .as_ref()
            .map_or("agrees at every mark".to_string(), |d| d.to_string());
        println!(
            "{:<58} {:>10}  {:>8.3}  {}",
            mode.name,
            trace.last().map_or(0, |mark| mark.tick),
            cost,
            result
        );
        if divergence.is_some()
            && let Some(at) = reference_requests
                .iter()
                .zip(requests)
                .position(|(a, b)| a != b)
        {
            println!(
                "    the route requests first differ at the {at}th: reference {:?} against {:?}\n    before it: {:?}",
                &reference_requests[at..(at + 3).min(reference_requests.len())],
                &requests[at..(at + 3).min(requests.len())],
                &reference_requests[at.saturating_sub(2)..at],
            );
        }
        if let Some(divergence) = divergence {
            failures.push(format!("{}: {divergence}", mode.name));
        }
    }
    failures
}
