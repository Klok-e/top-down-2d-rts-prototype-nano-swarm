#[path = "../tests/common/combat_scenes.rs"]
mod combat_scenes;

use std::time::{Duration, Instant};

use bevy::{prelude::*, time::TimeUpdateStrategy};
use combat_scenes::{Scene, Variant, headless_scene};
use criterion::{Criterion, Throughput};
use top_down_2d_rts_prototype_nano_swarm::{
    ZONE_BLOCK_SIZE,
    claim::ClaimGrid,
    growth::GrowthStatePlugin,
    nanobot::{
        CombatPlugin, Commitment, DefenderResponse, DirectMovementComponent, Filament, Health,
        HeldGround, HeldGroundPlugin, Nanobot, NanobotBundle, NanobotPlugin, NanobotSimulationSet,
        NanobotType, Objectives, OwnerSwarm, PlannedKind, RegionalAllocationPlugin,
        RegionalAllocationSet, ResolvedCombatFact, Structure, StructureKind, Swarm, SwarmId,
        SwarmMember, move_velocity_system, nav_cell_center, separation_system, world_to_cell,
    },
    navigation::CELL_WIDTH,
    resources::ResourceLedger,
    scenario::default_rock_geometry,
    structure_sprites::StructureSprites,
    tuning::Tuning,
};

const BOT_COUNT: usize = 5_000;
/// Held Cells each swarm holds through its Filaments, as a square block.
const HELD_CELLS_SIDE: i32 = 10;
const OPPONENT: SwarmId = SwarmId(11);
const WARMUP_FRAMES: usize = 60;
const ACCEPTANCE_SAMPLE_FRAMES: usize = 600;
const FRAME_P95_BUDGET: Duration = Duration::from_micros(16_700);
const ALLOCATION_P95_BUDGET: Duration = Duration::from_millis(2);
const SEPARATION_P95_BUDGET: Duration = Duration::from_millis(3);
const PROOF_ONLY_ENV: &str = "NANO_SWARM_ACCEPTANCE_PROOF_ONLY";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcceptanceScenario {
    ThreatResponse,
    /// The steady Threat response workload on the default rock geometry.
    ThreatResponseOnRockMap,
    UnengagedStaging,
    ExhaustedGather,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SystemSet)]
enum AcceptanceTimingSet {
    AllocationStart,
    ProjectEnd,
    InvalidateEnd,
    AllocationEnd,
}

#[derive(Debug, Default, Resource)]
struct AcceptanceTimings {
    allocation_started: Option<Instant>,
    allocation_stage_started: Option<Instant>,
    separation_started: Option<Instant>,
    allocation: Vec<Duration>,
    project: Vec<Duration>,
    invalidate: Vec<Duration>,
    acquire: Vec<Duration>,
    separation: Vec<Duration>,
}

fn start_allocation_timing(mut timings: ResMut<AcceptanceTimings>) {
    let started = Instant::now();
    timings.allocation_started = Some(started);
    timings.allocation_stage_started = Some(started);
}

fn finish_project_timing(mut timings: ResMut<AcceptanceTimings>) {
    let finished = Instant::now();
    let started = timings
        .allocation_stage_started
        .replace(finished)
        .expect("Project timing must start before it finishes");
    timings.project.push(finished.duration_since(started));
}

fn finish_invalidate_timing(mut timings: ResMut<AcceptanceTimings>) {
    let finished = Instant::now();
    let started = timings
        .allocation_stage_started
        .replace(finished)
        .expect("Invalidate timing must start before it finishes");
    timings.invalidate.push(finished.duration_since(started));
}

fn finish_allocation_timing(mut timings: ResMut<AcceptanceTimings>) {
    let finished = Instant::now();
    let stage_started = timings
        .allocation_stage_started
        .take()
        .expect("Acquire timing must start before it finishes");
    let allocation_started = timings
        .allocation_started
        .take()
        .expect("allocation timing must start before it finishes");
    timings.acquire.push(finished.duration_since(stage_started));
    timings
        .allocation
        .push(finished.duration_since(allocation_started));
}

fn start_separation_timing(mut timings: ResMut<AcceptanceTimings>) {
    timings.separation_started = Some(Instant::now());
}

fn finish_separation_timing(mut timings: ResMut<AcceptanceTimings>) {
    let started = timings
        .separation_started
        .take()
        .expect("separation timing must start before it finishes");
    timings.separation.push(started.elapsed());
}

fn add_acceptance_timing(app: &mut App) {
    app.init_resource::<AcceptanceTimings>()
        .configure_sets(
            FixedUpdate,
            AcceptanceTimingSet::AllocationStart
                .after(NanobotSimulationSet::Threat)
                .before(RegionalAllocationSet::Project),
        )
        .configure_sets(
            FixedUpdate,
            AcceptanceTimingSet::ProjectEnd
                .after(RegionalAllocationSet::Project)
                .before(RegionalAllocationSet::Invalidate),
        )
        .configure_sets(
            FixedUpdate,
            AcceptanceTimingSet::InvalidateEnd
                .after(RegionalAllocationSet::Invalidate)
                .before(RegionalAllocationSet::Acquire),
        )
        .configure_sets(
            FixedUpdate,
            AcceptanceTimingSet::AllocationEnd
                .after(RegionalAllocationSet::Acquire)
                .before(NanobotSimulationSet::Combat),
        )
        .add_systems(
            FixedUpdate,
            start_allocation_timing.in_set(AcceptanceTimingSet::AllocationStart),
        )
        .add_systems(
            FixedUpdate,
            finish_project_timing.in_set(AcceptanceTimingSet::ProjectEnd),
        )
        .add_systems(
            FixedUpdate,
            finish_invalidate_timing.in_set(AcceptanceTimingSet::InvalidateEnd),
        )
        .add_systems(
            FixedUpdate,
            finish_allocation_timing.in_set(AcceptanceTimingSet::AllocationEnd),
        )
        .add_systems(
            FixedUpdate,
            start_separation_timing
                .in_set(NanobotSimulationSet::Movement)
                .after(move_velocity_system)
                .before(separation_system),
        )
        .add_systems(
            FixedUpdate,
            finish_separation_timing
                .in_set(NanobotSimulationSet::Movement)
                .after(separation_system),
        );
}

fn app_with_bots(scenario: AcceptanceScenario) -> App {
    let mut app = App::new();
    app.add_plugins(bevy::time::TimePlugin)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_micros(
            16_667,
        )))
        .insert_resource(Time::<Fixed>::from_hz(60.0))
        .insert_resource(ClaimGrid::new(1000, 1000))
        .init_resource::<Tuning>()
        .init_resource::<ResourceLedger>()
        .insert_resource(StructureSprites::from_single_handle(Handle::default()))
        .add_plugins(NanobotPlugin::default())
        .add_plugins(CombatPlugin)
        .add_plugins(RegionalAllocationPlugin)
        .add_plugins((HeldGroundPlugin, GrowthStatePlugin));

    match scenario {
        // The player's block holds every cell the Nanobots start in, so each
        // hostile Defender is a Threat. The opponent holds no ground, or its
        // Reserve would leave for it.
        AcceptanceScenario::ThreatResponse | AcceptanceScenario::ThreatResponseOnRockMap => {}
        AcceptanceScenario::ExhaustedGather => {
            let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
            for y in -8..8 {
                for x in -8..8 {
                    grid.claim(IVec2::new(x, y), SwarmId::PLAYER);
                }
            }
        }
        AcceptanceScenario::UnengagedStaging => {
            // The opponent holds the cell (-1, 0) the player claims, which
            // makes it the Objective, so the Reserve gathers in the Muster
            // Cell (0, 0). No Garrison is owed.
            // No Wave can ever be big enough to set out.
            let combat = &mut app.world_mut().resource_mut::<Tuning>().combat;
            combat.garrison_size = 0;
            combat.wave_min = 1_000_000;
            combat.wave_cap = 1_000_000;
            let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
            grid.claim(IVec2::NEG_X, SwarmId::PLAYER);
            grid.claim(IVec2::ZERO, SwarmId::PLAYER);
            hold_one_cell(&mut app, OPPONENT, IVec2::NEG_X);
        }
    }

    lay_held_ground(&mut app, SwarmId::PLAYER, IVec2::ZERO);
    if !holds_no_opponent_ground(scenario) {
        lay_held_ground(&mut app, OPPONENT, IVec2::new(12, 12));
    }

    if scenario == AcceptanceScenario::ThreatResponseOnRockMap {
        for (rock, transform) in default_rock_geometry() {
            app.world_mut().spawn((rock, transform));
        }
    }

    for i in 0..BOT_COUNT {
        let x = (i % 100) as f32 * 40.0;
        let y = (i / 100) as f32 * 40.0;
        let bundle = NanobotBundle {
            nanobot_type: if scenario == AcceptanceScenario::ExhaustedGather {
                NanobotType::Worker
            } else {
                NanobotType::Defender
            },
            swarm_member: SwarmMember::new(
                if scenario != AcceptanceScenario::ExhaustedGather
                    && scenario != AcceptanceScenario::UnengagedStaging
                    && i % 2 == 1
                {
                    OPPONENT
                } else {
                    SwarmId::PLAYER
                },
            ),
            health: Health::full(u32::MAX / 2),
            ..Default::default()
        };
        app.world_mut()
            .spawn((bundle, Commitment::Idle, Transform::from_xyz(x, y, 0.0)));
    }
    app
}

/// Claims and Filaments that hold a block of `HELD_CELLS_SIDE` squared cells
/// from `corner`: one line along each row of cells, joined at alternate ends.
fn lay_held_ground(app: &mut App, swarm: SwarmId, corner: IVec2) {
    let owner = app
        .world_mut()
        .spawn((Swarm {}, swarm, Transform::default()))
        .id();
    let centre = |cell: IVec2| {
        ((cell.as_vec2() + Vec2::splat(0.5)) * ZONE_BLOCK_SIZE / CELL_WIDTH)
            .floor()
            .as_ivec2()
    };
    let mut path = Vec::new();
    for row in 0..HELD_CELLS_SIDE {
        let (from, to) = if row % 2 == 0 {
            (0, HELD_CELLS_SIDE - 1)
        } else {
            (HELD_CELLS_SIDE - 1, 0)
        };
        let start = centre(corner + IVec2::new(from, row));
        let end = centre(corner + IVec2::new(to, row));
        if let Some(&last) = path.last() {
            let last: IVec2 = last;
            path.extend((last.y + 1..start.y).map(|y| IVec2::new(last.x, y)));
        }
        let step = (end.x - start.x).signum();
        let mut x = start.x;
        loop {
            path.push(IVec2::new(x, start.y));
            if x == end.x {
                break;
            }
            x += step;
        }
    }
    let mut grid = app.world_mut().resource_mut::<ClaimGrid>();
    for dy in 0..HELD_CELLS_SIDE {
        for dx in 0..HELD_CELLS_SIDE {
            grid.claim(corner + IVec2::new(dx, dy), swarm);
        }
    }
    for cell in path {
        app.world_mut().spawn((
            Filament,
            OwnerSwarm(owner),
            Structure::new(StructureKind::Filament),
            PlannedKind::Filament.footprint_transform(nav_cell_center(cell).extend(0.0)),
        ));
    }
}

/// A lone Filament that holds `cell` for `swarm`, with the claim it needs.
fn hold_one_cell(app: &mut App, swarm: SwarmId, cell: IVec2) {
    let owner = app
        .world_mut()
        .spawn((Swarm {}, swarm, Transform::default()))
        .id();
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .claim(cell, swarm);
    app.world_mut().spawn((
        Filament,
        OwnerSwarm(owner),
        Structure::new(StructureKind::Filament),
        PlannedKind::Filament.footprint_transform(
            nav_cell_center(
                ((cell.as_vec2() + Vec2::splat(0.5)) * ZONE_BLOCK_SIZE / CELL_WIDTH)
                    .floor()
                    .as_ivec2(),
            )
            .extend(0.0),
        ),
    ));
}

fn holds_no_opponent_ground(scenario: AcceptanceScenario) -> bool {
    matches!(
        scenario,
        AcceptanceScenario::ThreatResponse
            | AcceptanceScenario::ThreatResponseOnRockMap
            | AcceptanceScenario::UnengagedStaging
    )
}

fn assert_warmed_load(app: &mut App, scenario: AcceptanceScenario) {
    let population = app
        .world_mut()
        .query_filtered::<Entity, With<Nanobot>>()
        .iter(app.world())
        .count();
    assert_eq!(population, BOT_COUNT, "benchmark warmup must preserve load");
    let ground = app.world().resource::<HeldGround>();
    let swarms = if holds_no_opponent_ground(scenario) {
        &[SwarmId::PLAYER][..]
    } else {
        &[SwarmId::PLAYER, OPPONENT]
    };
    for &swarm in swarms {
        let held = ground.held_cells(swarm);
        assert!(
            held.len() >= (HELD_CELLS_SIDE * HELD_CELLS_SIDE) as usize
                && held.iter().all(|(_, cut_off)| !cut_off),
            "each swarm holds its block of live ground: {swarm:?} {}",
            held.len()
        );
    }
    if matches!(
        scenario,
        AcceptanceScenario::ThreatResponse | AcceptanceScenario::ThreatResponseOnRockMap
    ) {
        let capacity = usize::from(
            app.world()
                .resource::<Tuning>()
                .combat
                .responders_per_defender_threat,
        );
        let claims = app
            .world_mut()
            .query::<&DefenderResponse>()
            .iter(app.world())
            .fold(std::collections::BTreeMap::new(), |mut claims, response| {
                *claims.entry(response.target).or_insert(0) += 1;
                claims
            });
        assert_eq!(
            claims.values().sum::<usize>(),
            BOT_COUNT / 2,
            "benchmark warmup must assign every player Defender a response",
        );
        assert!(
            claims.values().all(|&responders| responders <= capacity),
            "warmed responses must stay within each hostile Defender's capacity",
        );
    }
}

fn warmed_app(scenario: AcceptanceScenario) -> App {
    let mut app = app_with_bots(scenario);
    for _ in 0..WARMUP_FRAMES {
        app.update();
    }
    assert_warmed_load(&mut app, scenario);
    app
}

fn warmed_sparse_stranded_app() -> App {
    let mut app = app_with_bots(AcceptanceScenario::ExhaustedGather);
    let mut grid = ClaimGrid::new(1000, 1000);
    grid.claim(IVec2::new(400, 400), SwarmId::PLAYER);
    app.insert_resource(grid);
    for _ in 0..WARMUP_FRAMES {
        app.update();
    }
    app
}

fn p95(samples: &[Duration]) -> Duration {
    assert!(!samples.is_empty(), "p95 requires at least one sample");
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    let nearest_rank = (ordered.len() * 95).div_ceil(100);
    ordered[nearest_rank - 1]
}

fn duration_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn assert_within_budget(metric: &str, actual: Duration, budget: Duration) {
    assert!(
        actual <= budget,
        "{metric} p95 {:.4} ms exceeded ADR 0009 budget {:.4} ms",
        duration_ms(actual),
        duration_ms(budget),
    );
}

fn defender_acceptance_p95_proof(scenario: AcceptanceScenario, label: &str) {
    let mut app = app_with_bots(scenario);
    add_acceptance_timing(&mut app);
    for _ in 0..WARMUP_FRAMES {
        app.update();
    }
    assert_warmed_load(&mut app, scenario);

    {
        let mut timings = app.world_mut().resource_mut::<AcceptanceTimings>();
        timings.allocation.clear();
        timings.project.clear();
        timings.invalidate.clear();
        timings.acquire.clear();
        timings.separation.clear();
        timings.allocation.reserve(ACCEPTANCE_SAMPLE_FRAMES);
        timings.project.reserve(ACCEPTANCE_SAMPLE_FRAMES);
        timings.invalidate.reserve(ACCEPTANCE_SAMPLE_FRAMES);
        timings.acquire.reserve(ACCEPTANCE_SAMPLE_FRAMES);
        timings.separation.reserve(ACCEPTANCE_SAMPLE_FRAMES);
    }

    let mut frames = Vec::with_capacity(ACCEPTANCE_SAMPLE_FRAMES);
    for _ in 0..ACCEPTANCE_SAMPLE_FRAMES {
        let started = Instant::now();
        app.update();
        frames.push(started.elapsed());
    }

    let timings = app.world().resource::<AcceptanceTimings>();
    assert_eq!(
        timings.allocation.len(),
        ACCEPTANCE_SAMPLE_FRAMES,
        "each measured frame must execute one RegionalAllocation Project/Invalidate/Acquire pass",
    );
    assert_eq!(
        timings.separation.len(),
        ACCEPTANCE_SAMPLE_FRAMES,
        "each measured frame must execute one local-separation pass",
    );
    assert_eq!(
        (
            timings.project.len(),
            timings.invalidate.len(),
            timings.acquire.len(),
        ),
        (
            ACCEPTANCE_SAMPLE_FRAMES,
            ACCEPTANCE_SAMPLE_FRAMES,
            ACCEPTANCE_SAMPLE_FRAMES,
        ),
        "each measured allocation pass must include Project, Invalidate, and Acquire",
    );

    let frame_p95 = p95(&frames);
    let allocation_p95 = p95(&timings.allocation);
    let project_p95 = p95(&timings.project);
    let invalidate_p95 = p95(&timings.invalidate);
    let acquire_p95 = p95(&timings.acquire);
    let separation_p95 = p95(&timings.separation);
    println!(
        "acceptance_p95 {label} samples={} frame={:.4}ms/{:.4}ms regional_allocation_project_invalidate_acquire={:.4}ms/{:.4}ms project={:.4}ms invalidate={:.4}ms acquire={:.4}ms local_separation={:.4}ms/{:.4}ms",
        ACCEPTANCE_SAMPLE_FRAMES,
        duration_ms(frame_p95),
        duration_ms(FRAME_P95_BUDGET),
        duration_ms(allocation_p95),
        duration_ms(ALLOCATION_P95_BUDGET),
        duration_ms(project_p95),
        duration_ms(invalidate_p95),
        duration_ms(acquire_p95),
        duration_ms(separation_p95),
        duration_ms(SEPARATION_P95_BUDGET),
    );

    assert_within_budget("whole frame", frame_p95, FRAME_P95_BUDGET);
    assert_within_budget(
        "RegionalAllocation Project/Invalidate/Acquire fast path",
        allocation_p95,
        ALLOCATION_P95_BUDGET,
    );
    assert_within_budget("local separation", separation_p95, SEPARATION_P95_BUDGET);
}

fn unengaged_staging_edit_proof() {
    let mut app = app_with_bots(AcceptanceScenario::UnengagedStaging);
    add_acceptance_timing(&mut app);
    for _ in 0..WARMUP_FRAMES {
        app.update();
    }
    assert_warmed_load(&mut app, AcceptanceScenario::UnengagedStaging);
    {
        let mut timings = app.world_mut().resource_mut::<AcceptanceTimings>();
        timings.allocation.clear();
        timings.project.clear();
        timings.invalidate.clear();
        timings.acquire.clear();
        timings.separation.clear();
    }

    assert_eq!(
        app.world()
            .resource::<Objectives>()
            .get(SwarmId::PLAYER)
            .map(|objective| objective.muster),
        Some(IVec2::ZERO),
        "the Reserve gathers in the Muster Cell before the edit"
    );
    app.world_mut()
        .resource_mut::<ClaimGrid>()
        .release(IVec2::NEG_X, SwarmId::PLAYER);
    // The Objective ends at the next Filament planning review, after that
    // tick's staging; on the following tick the Reserve stages evenly over
    // the player's Held Cells.
    let mut reviewed = 0;
    while app
        .world()
        .resource::<Objectives>()
        .get(SwarmId::PLAYER)
        .is_some()
    {
        assert!(reviewed < 10, "erasing the claim ends the Objective");
        app.update();
        reviewed += 1;
    }
    let responses = app
        .world_mut()
        .query::<&DefenderResponse>()
        .iter(app.world())
        .count();
    assert_eq!(
        responses, 0,
        "with no Objective no Defender answers the opponent's Filament, which stands on ground nobody holds"
    );
    let started = Instant::now();
    app.update();
    let frame = started.elapsed();
    let allocation = app.world().resource::<AcceptanceTimings>().allocation[reviewed];
    let held = app
        .world()
        .resource::<HeldGround>()
        .held_cells(SwarmId::PLAYER)
        .len();
    let mut per_cell = std::collections::HashMap::<IVec2, usize>::new();
    for movement in app
        .world_mut()
        .query::<&DirectMovementComponent>()
        .iter(app.world())
    {
        *per_cell.entry(world_to_cell(movement.xy)).or_default() += 1;
    }
    assert_eq!(per_cell.len(), held, "every Held Cell stages Defenders");
    assert!(
        per_cell
            .values()
            .all(|&count| count.abs_diff(BOT_COUNT / held) <= 1),
        "ending the Objective must spread all 5,000 Reserve Defenders evenly over the Held Cells",
    );
    let mut assignments = app
        .world_mut()
        .query::<(Entity, &DirectMovementComponent)>()
        .iter(app.world())
        .map(|(entity, movement)| (entity.to_bits(), world_to_cell(movement.xy)))
        .collect::<Vec<_>>();
    assignments.sort_unstable_by_key(|(entity, _)| *entity);
    println!(
        "acceptance_edit unengaged_staging_retarget bots={} frame={:.4}ms/{:.4}ms regional_allocation_project_invalidate_acquire={:.4}ms/{:.4}ms",
        BOT_COUNT,
        duration_ms(frame),
        duration_ms(FRAME_P95_BUDGET),
        duration_ms(allocation),
        duration_ms(ALLOCATION_P95_BUDGET),
    );
    assert_within_budget("unengaged staging repaint frame", frame, FRAME_P95_BUDGET);
    assert_within_budget(
        "unengaged staging repaint allocation",
        allocation,
        ALLOCATION_P95_BUDGET,
    );

    app.update();
    let mut unchanged_assignments = app
        .world_mut()
        .query::<(Entity, &DirectMovementComponent)>()
        .iter(app.world())
        .map(|(entity, movement)| (entity.to_bits(), world_to_cell(movement.xy)))
        .collect::<Vec<_>>();
    unchanged_assignments.sort_unstable_by_key(|(entity, _)| *entity);
    assert_eq!(unchanged_assignments, assignments);
}

fn bench_battle() {
    const TICKS_AFTER_CONTACT: u32 = 600;
    const CONTACT_LIMIT: u32 = 3_600;
    let mut app = headless_scene(Scene::BenchBattle, Variant::Standard);
    let mut hits = app
        .world()
        .resource::<Messages<ResolvedCombatFact>>()
        .get_cursor();
    app.update(); // The time plugin establishes its fixed-step clock on the first update.
    let (contact_tick, contact_update) = (1..=CONTACT_LIMIT)
        .find_map(|tick| {
            let started = Instant::now();
            app.update();
            let elapsed = started.elapsed();
            hits.read(app.world().resource::<Messages<ResolvedCombatFact>>())
                .any(|fact| matches!(fact, ResolvedCombatFact::Hit(_)))
                .then_some((tick, elapsed))
        })
        .expect("bench_battle must make contact");

    let mut frames = Vec::with_capacity(TICKS_AFTER_CONTACT as usize + 1);
    frames.push(contact_update);
    for _ in 0..TICKS_AFTER_CONTACT {
        let started = Instant::now();
        app.update();
        frames.push(started.elapsed());
    }
    let end_tick = contact_tick + TICKS_AFTER_CONTACT;
    let fixed = app.world().resource::<Time<Fixed>>();
    assert_eq!(
        fixed.elapsed(),
        fixed.timestep() * end_tick,
        "bench_battle expects one fixed tick per update after initialization",
    );
    println!(
        "acceptance_p95 bench_battle contact_tick={contact_tick} end_tick={end_tick} samples={} frame={:.4}ms",
        frames.len(),
        duration_ms(p95(&frames)),
    );
}

fn swarm_acceptance(c: &mut Criterion) {
    let mut group = c.benchmark_group("swarm_acceptance_5000_bots");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(10));
    group.warm_up_time(Duration::from_secs(2));
    group.throughput(Throughput::Elements(BOT_COUNT as u64));

    let mut steady = warmed_app(AcceptanceScenario::ThreatResponse);
    group.bench_function("steady_threat_response_frame", |b| {
        b.iter(|| steady.update())
    });

    let mut rock_map = warmed_app(AcceptanceScenario::ThreatResponseOnRockMap);
    group.bench_function("steady_threat_response_default_rock_map_frame", |b| {
        b.iter(|| rock_map.update())
    });

    let mut staging = warmed_app(AcceptanceScenario::UnengagedStaging);
    group.bench_function("unengaged_staging_frame", |b| b.iter(|| staging.update()));

    let mut exhausted = warmed_app(AcceptanceScenario::ExhaustedGather);
    group.bench_function("exhausted_gather_frame", |b| b.iter(|| exhausted.update()));

    let mut sparse_stranded = warmed_sparse_stranded_app();
    group.bench_function("sparse_distant_gather_frame", |b| {
        b.iter(|| sparse_stranded.update())
    });

    group.finish();
}

fn main() {
    if std::env::args_os().any(|arg| arg == "bench_battle") {
        bench_battle();
        return;
    }

    defender_acceptance_p95_proof(
        AcceptanceScenario::ThreatResponse,
        "steady_threat_response_frame",
    );
    defender_acceptance_p95_proof(
        AcceptanceScenario::ThreatResponseOnRockMap,
        "steady_threat_response_default_rock_map_frame",
    );
    unengaged_staging_edit_proof();
    if std::env::var_os(PROOF_ONLY_ENV).is_some() {
        return;
    }
    bench_battle();

    let mut criterion = Criterion::default().configure_from_args();
    swarm_acceptance(&mut criterion);
    criterion.final_summary();
}
