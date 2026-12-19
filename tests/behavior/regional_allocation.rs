use std::time::Duration;

use bevy::prelude::*;
use top_down_2d_rts_prototype_nano_swarm::{
    claim::ClaimGrid,
    nanobot::{
        ActionableOpportunity, ActionableProjection, AllocationCandidate, AllocationClock,
        AllocationRegion, CandidateBounds, Cargo, CategoryEligibility, CategoryValues,
        ExtractProgress, GatherAssignment, InteractionRegion, LeaseDecision, LogisticsReservation,
        MaterialWorkProgress, Nanobot, NanobotSimulationSet, OpportunityCategory,
        OpportunityTarget, PlannedKind, PlannedStructure, PlannedStructureProgress,
        RUNTIME_MAX_CANDIDATES, ReassignmentPolicy, RegionalLease, RegionalPressure, SwarmId,
        WorkBlocked, allocate_category_budget, allocate_regional_candidates,
        choose_bounded_candidate, choose_bounded_candidate_with_claims, evaluate_lease,
        maintain_regional_leases_system, outward_pull_budget,
        project_actionable_opportunities_system, region_fairness_sort_key,
        worker_planned_structure_work_system,
    },
    resources::ResourceKind,
};

#[path = "../common/mod.rs"]
mod common;

fn region(x: i32, y: i32) -> AllocationRegion {
    AllocationRegion { x, y }
}

fn haul_opportunity(
    region: AllocationRegion,
    cell: IVec2,
    available_work: u32,
) -> ActionableOpportunity {
    ActionableOpportunity {
        region,
        category: OpportunityCategory::Haul,
        target: OpportunityTarget::Haul {
            source: Entity::from_bits(1),
            sink: Entity::from_bits(2),
            kind: ResourceKind::Minerals,
        },
        cell,
        owner: None,
        available_work,
    }
}

#[test]
fn allocation_clock_advances_at_exact_deterministic_ten_hertz_boundaries() {
    let mut clock = AllocationClock::default();

    assert_eq!(clock.advance_by(Duration::from_millis(99)), 0);
    assert_eq!(clock.tick(), 0);
    assert_eq!(clock.advance_by(Duration::from_millis(1)), 1);
    assert_eq!(clock.advance_by(Duration::from_millis(250)), 2);
    assert_eq!(clock.tick(), 3);
    assert_eq!(clock.advance_by(Duration::from_millis(50)), 1);
    assert_eq!(clock.tick(), 4);
}

#[test]
fn minimum_activation_covers_all_four_categories_before_weighted_pressure() {
    let pressure = CategoryValues::new([100, 1, 1, 1]);

    let budget = allocate_category_budget(4, pressure);

    assert_eq!(budget.total(), 4);
    for category in [
        OpportunityCategory::Gather,
        OpportunityCategory::PlannedBuild,
        OpportunityCategory::Maintenance,
        OpportunityCategory::Haul,
    ] {
        assert_eq!(budget.get(category), 1);
    }
}

/// The runtime offers a Worker's region Planned Build work only while its
/// swarm has no upkeep a Worker could take, so gathering left in the pressure
/// then is gathering no Worker can take, and the only slot goes to building.
#[test]
fn one_worker_activates_planned_build_before_gather_no_worker_can_take() {
    let pressure = CategoryValues::new([100, 1, 0, 0]);

    let budget = allocate_category_budget(1, pressure);

    assert_eq!(budget.total(), 1);
    assert_eq!(budget.get(OpportunityCategory::PlannedBuild), 1);
    assert_eq!(budget.get(OpportunityCategory::Gather), 0);
}

#[test]
fn distant_valid_work_pulls_capacity_outward_within_the_bound() {
    let pressure = RegionalPressure {
        region: region(2, 0),
        categories: CategoryValues::new([0, 0, 0, 1]),
    };

    let in_range = outward_pull_budget(region(0, 0), 3, &[pressure], 2);
    let out_of_range = outward_pull_budget(region(0, 0), 3, &[pressure], 1);

    assert_eq!(in_range.categories.get(OpportunityCategory::Haul), 3);
    assert_eq!(out_of_range.categories.total(), 0);
}

#[test]
fn local_choice_obeys_region_candidate_owner_and_category_bounds() {
    let local = [haul_opportunity(region(0, 0), IVec2::ZERO, 1)];
    let far = [haul_opportunity(region(2, 0), IVec2::new(16, 0), 9)];
    let pull = outward_pull_budget(
        region(0, 0),
        1,
        &[RegionalPressure {
            region: region(0, 0),
            categories: CategoryValues::new([0, 0, 0, 1]),
        }],
        0,
    );
    let bot = AllocationCandidate {
        key: 7,
        region: region(0, 0),
        cell: IVec2::ZERO,
        owner: None,
        eligibility: CategoryEligibility::only(OpportunityCategory::Haul),
    };

    let decision = choose_bounded_candidate(
        bot,
        pull,
        [
            (region(2, 0), far.as_slice()),
            (region(0, 0), local.as_slice()),
        ],
        CandidateBounds {
            max_regions: 1,
            max_candidates: 1,
        },
    )
    .expect("local Haul work is eligible");

    assert_eq!(decision.opportunity.cell, IVec2::ZERO);
    assert_eq!(decision.regions_examined, 1);
    assert_eq!(decision.candidates_examined, 1);
}

#[test]
fn bounded_choice_falls_back_from_full_exact_claims_within_runtime_limit() {
    let work = (0..256)
        .map(|x| haul_opportunity(region(0, 0), IVec2::new(x, 0), 1))
        .collect::<Vec<_>>();
    let pull = outward_pull_budget(
        region(0, 0),
        1,
        &[RegionalPressure {
            region: region(0, 0),
            categories: CategoryValues::new([0, 0, 0, 1]),
        }],
        0,
    );
    let bot = AllocationCandidate {
        key: 7,
        region: region(0, 0),
        cell: IVec2::ZERO,
        owner: None,
        eligibility: CategoryEligibility::only(OpportunityCategory::Haul),
    };
    let mut examined_by_adapter = 0;

    let decision = choose_bounded_candidate_with_claims(
        bot,
        pull,
        [(region(0, 0), work.as_slice())],
        CandidateBounds {
            max_regions: 1,
            max_candidates: RUNTIME_MAX_CANDIDATES,
        },
        |opportunity| {
            examined_by_adapter += 1;
            (opportunity.cell.x == RUNTIME_MAX_CANDIDATES as i32 - 1).then_some(0)
        },
    )
    .expect("last bounded opportunity remains claimable");

    assert_eq!(
        decision.opportunity.cell.x,
        RUNTIME_MAX_CANDIDATES as i32 - 1
    );
    assert_eq!(decision.candidates_examined, RUNTIME_MAX_CANDIDATES);
    assert_eq!(examined_by_adapter, RUNTIME_MAX_CANDIDATES);
}

/// The job a Worker at the origin cell takes when Gather and Maintenance
/// work wait at the given cells of its own region.
fn worker_choice(gather: IVec2, maintenance: IVec2) -> OpportunityCategory {
    let opportunity = |category, target, cell| ActionableOpportunity {
        region: region(0, 0),
        category,
        target,
        cell,
        owner: None,
        available_work: 1,
    };
    let work = [
        opportunity(
            OpportunityCategory::Maintenance,
            OpportunityTarget::Maintenance {
                structure: Entity::from_bits(1),
            },
            maintenance,
        ),
        opportunity(
            OpportunityCategory::Gather,
            OpportunityTarget::Gather {
                deposit: Entity::from_bits(2),
                cell: gather,
            },
            gather,
        ),
    ];
    let pull = outward_pull_budget(
        region(0, 0),
        2,
        &[RegionalPressure {
            region: region(0, 0),
            categories: CategoryValues::new([1, 0, 1, 0]),
        }],
        0,
    );
    let worker = AllocationCandidate {
        key: 7,
        region: region(0, 0),
        cell: IVec2::ZERO,
        owner: None,
        eligibility: CategoryEligibility::worker(),
    };
    choose_bounded_candidate(
        worker,
        pull,
        [(region(0, 0), work.as_slice())],
        CandidateBounds {
            max_regions: 1,
            max_candidates: RUNTIME_MAX_CANDIDATES,
        },
    )
    .expect("both jobs are open to a Worker")
    .opportunity
    .category
}

#[test]
fn a_worker_takes_nearer_work_before_a_higher_ranked_job_farther_away() {
    assert_eq!(
        worker_choice(IVec2::new(1, 0), IVec2::new(0, 3)),
        OpportunityCategory::Gather
    );
}

#[test]
fn job_type_orders_work_at_the_same_distance() {
    assert_eq!(
        worker_choice(IVec2::new(1, 0), IVec2::new(0, 1)),
        OpportunityCategory::Maintenance
    );
}

#[test]
fn reassignment_burst_uses_percentage_with_a_small_floor() {
    let policy = ReassignmentPolicy {
        percentage_basis_points: 1_000,
        floor: 2,
    };

    assert_eq!(policy.limit(5), 2);
    assert_eq!(policy.limit(100), 10);
    assert_eq!(policy.limit(1), 1);
}

#[test]
fn regional_pass_uses_stable_bot_order_and_reassignment_limit() {
    let work = [haul_opportunity(region(0, 0), IVec2::ZERO, 1)];
    let candidates = [
        AllocationCandidate {
            key: 9,
            region: region(0, 0),
            cell: IVec2::ZERO,
            owner: None,
            eligibility: CategoryEligibility::all(),
        },
        AllocationCandidate {
            key: 2,
            region: region(0, 0),
            cell: IVec2::ZERO,
            owner: None,
            eligibility: CategoryEligibility::all(),
        },
    ];
    let pull = outward_pull_budget(
        region(0, 0),
        2,
        &[RegionalPressure {
            region: region(0, 0),
            categories: CategoryValues::new([0, 0, 0, 2]),
        }],
        0,
    );

    let decisions = allocate_regional_candidates(
        20,
        &candidates,
        pull,
        &[(region(0, 0), work.as_slice())],
        CandidateBounds {
            max_regions: 1,
            max_candidates: 1,
        },
        ReassignmentPolicy {
            percentage_basis_points: 0,
            floor: 1,
        },
    );

    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].candidate.key, 2);
}

#[test]
fn progress_renews_a_lease_and_no_progress_expires_it() {
    let opportunity = haul_opportunity(region(0, 0), IVec2::ZERO, 1);
    let mut lease = RegionalLease::new(
        opportunity.region,
        opportunity.category,
        opportunity.target,
        None,
        0,
        0,
        3,
    );

    assert_eq!(
        evaluate_lease(&mut lease, 2, 1, true, 3),
        LeaseDecision::Keep
    );
    assert_eq!(lease.expires_at_tick(), 5);
    assert_eq!(
        evaluate_lease(&mut lease, 4, 1, true, 3),
        LeaseDecision::Keep
    );
    assert_eq!(
        evaluate_lease(&mut lease, 5, 1, true, 3),
        LeaseDecision::RevokeNoProgress
    );
}

#[test]
fn unsupported_opportunity_revokes_lease_in_the_same_app_update() {
    let mut app = App::new();
    top_down_2d_rts_prototype_nano_swarm::nanobot::SimIdPlugin::ensure(&mut app);
    app.insert_resource(ClaimGrid::new(16, 16))
        .init_resource::<top_down_2d_rts_prototype_nano_swarm::navigation::Navigation>()
        .init_resource::<ActionableProjection>()
        .init_resource::<AllocationClock>()
        .init_resource::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>()
        .add_systems(
            Update,
            (
                project_actionable_opportunities_system,
                maintain_regional_leases_system,
            )
                .chain(),
        );
    let plan = app
        .world_mut()
        .spawn(PlannedStructure::new(
            PlannedKind::SinkStockpile,
            IVec2::ZERO,
        ))
        .id();
    app.update();

    let opportunity = app
        .world()
        .resource::<ActionableProjection>()
        .opportunities(region(0, 0))[0];
    let bot = app
        .world_mut()
        .spawn(RegionalLease::new(
            opportunity.region,
            opportunity.category,
            opportunity.target,
            None,
            0,
            0,
            3,
        ))
        .id();
    app.update();
    assert!(app.world().entity(bot).contains::<RegionalLease>());

    app.world_mut().despawn(plan);
    app.update();

    assert!(!app.world().entity(bot).contains::<RegionalLease>());
}

#[test]
fn supported_lease_without_motion_or_work_expires() {
    let (app, bot, _) = run_construction_lease(false, false);
    assert!(!app.world().entity(bot).contains::<RegionalLease>());
}

#[test]
fn a_blocked_worker_loses_its_lease_while_actual_construction_renews_it() {
    let (app, bot, plan) = run_construction_lease(true, true);
    assert_eq!(
        app.world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .construction_progress(),
        (0, 10)
    );
    assert!(
        !app.world().entity(bot).contains::<RegionalLease>(),
        "a blocked Worker's progress marker must not renew the lease"
    );

    let (app, bot, plan) = run_construction_lease(true, false);
    assert_eq!(
        app.world()
            .get::<PlannedStructure>(plan)
            .unwrap()
            .construction_progress(),
        (4, 10)
    );
    assert!(
        app.world().entity(bot).contains::<RegionalLease>(),
        "a Worker reducing the remaining construction work keeps the lease"
    );
}

#[test]
fn movement_toward_the_work_site_renews_the_lease() {
    let mut app = common::sim_app_with_movement();
    top_down_2d_rts_prototype_nano_swarm::nanobot::SimIdPlugin::ensure(&mut app);
    top_down_2d_rts_prototype_nano_swarm::nanobot::SimIdPlugin::ensure(&mut app);
    app.init_resource::<ActionableProjection>()
        .init_resource::<AllocationClock>()
        .insert_resource({
            let mut tuning = top_down_2d_rts_prototype_nano_swarm::tuning::Tuning::default();
            tuning.autonomy.lease_no_progress_ttl_ticks = 2;
            tuning
        })
        .add_systems(
            FixedUpdate,
            (
                project_actionable_opportunities_system,
                maintain_regional_leases_system,
            )
                .chain()
                .after(NanobotSimulationSet::Movement),
        );
    let site = Transform::from_xyz(700.0, 0.0, 0.0);
    let cell = IVec2::X;
    let plan = app
        .world_mut()
        .spawn((
            PlannedStructure::new(PlannedKind::SinkStockpile, cell),
            site,
        ))
        .id();
    let start = Vec2::new(100.0, 0.0);
    let bot = common::spawn_worker_at(&mut app, start);
    app.world_mut().entity_mut(bot).insert((
        InteractionRegion::structure(&site).movement_from(start),
        RegionalLease::new(
            AllocationRegion::for_cell(cell),
            OpportunityCategory::PlannedBuild,
            OpportunityTarget::PlannedBuild {
                structure: plan,
                kind: PlannedKind::SinkStockpile,
            },
            None,
            0,
            0,
            2,
        ),
    ));

    for _ in 0..8 {
        app.world_mut()
            .resource_mut::<AllocationClock>()
            .advance_by(Duration::from_millis(100));
        app.update();
    }

    assert!(app.world().get::<Transform>(bot).unwrap().translation.x > start.x);
    assert!(
        app.world().entity(bot).contains::<RegionalLease>(),
        "actual travel should keep the lease beyond its original deadline"
    );
}

#[test]
fn losing_a_deposit_clears_an_empty_gather_job_and_preserves_collected_minerals() {
    let mut app = common::minimal_app();
    app.init_resource::<ActionableProjection>()
        .init_resource::<AllocationClock>()
        .init_resource::<top_down_2d_rts_prototype_nano_swarm::tuning::Tuning>()
        .add_systems(Update, maintain_regional_leases_system);
    let deposit = common::spawn_deposit(
        &mut app,
        common::DepositFixture {
            world_pos: Vec2::ZERO,
            amount: 10,
            capacity: 10,
            radius: 32.0,
        },
    );
    let stockpile = common::spawn_stockpile(&mut app, Vec2::new(100.0, 0.0), 0, 10);
    let cell = IVec2::ZERO;
    let kind = ResourceKind::Minerals;
    let [empty, loaded] = [0, 1].map(|amount| {
        let bot = common::spawn_worker_at(&mut app, Vec2::new(0.0, 48.0));
        app.world_mut().entity_mut(bot).insert((
            RegionalLease::new(
                AllocationRegion::for_cell(cell),
                OpportunityCategory::Gather,
                OpportunityTarget::Gather { deposit, cell },
                Some(SwarmId::PLAYER),
                0,
                0,
                30,
            ),
            GatherAssignment::new(cell, deposit),
            ExtractProgress { collected: amount },
            Cargo { kind, amount },
            MaterialWorkProgress { ticks_elapsed: 10 },
            LogisticsReservation::new(deposit, stockpile, kind, 2),
        ));
        bot
    });
    app.update();
    assert!(app.world().entity(empty).contains::<RegionalLease>());

    app.world_mut().despawn(deposit);
    app.update();

    let empty = app.world().entity(empty);
    assert!(!empty.contains::<RegionalLease>());
    assert!(!empty.contains::<GatherAssignment>());
    assert!(!empty.contains::<ExtractProgress>());
    assert!(!empty.contains::<Cargo>());
    assert!(!empty.contains::<MaterialWorkProgress>());
    assert!(!empty.contains::<LogisticsReservation>());
    assert_eq!(
        app.world().get::<Cargo>(loaded),
        Some(&Cargo { kind, amount: 1 })
    );
}

fn run_construction_lease(working: bool, blocked: bool) -> (App, Entity, Entity) {
    let mut app = App::new();
    top_down_2d_rts_prototype_nano_swarm::nanobot::SimIdPlugin::ensure(&mut app);
    app.insert_resource(ClaimGrid::new(16, 16))
        .init_resource::<top_down_2d_rts_prototype_nano_swarm::navigation::Navigation>()
        .init_resource::<ActionableProjection>()
        .init_resource::<AllocationClock>()
        .insert_resource({
            let mut tuning = top_down_2d_rts_prototype_nano_swarm::tuning::Tuning::default();
            tuning.autonomy.lease_no_progress_ttl_ticks = 2;
            tuning
        })
        .add_systems(
            Update,
            (
                project_actionable_opportunities_system,
                maintain_regional_leases_system,
                worker_planned_structure_work_system,
            )
                .chain(),
        );
    let site = Transform::default();
    let plan = app
        .world_mut()
        .spawn((
            PlannedStructure::new(PlannedKind::SinkStockpile, IVec2::ZERO).with_work_budget(10),
            site,
        ))
        .id();
    app.update();
    let opportunity = app
        .world()
        .resource::<ActionableProjection>()
        .opportunities(region(0, 0))[0];
    let bot = app
        .world_mut()
        .spawn((
            Nanobot {},
            Transform::from_translation(
                InteractionRegion::structure(&site)
                    .approach(Vec2::X * 100.0)
                    .extend(0.0),
            ),
            RegionalLease::new(
                opportunity.region,
                opportunity.category,
                opportunity.target,
                None,
                0,
                0,
                2,
            ),
        ))
        .id();
    if working {
        app.world_mut()
            .entity_mut(bot)
            .insert(PlannedStructureProgress {
                cell: IVec2::ZERO,
                target: plan,
            });
    }
    if blocked {
        app.world_mut().entity_mut(bot).insert(WorkBlocked);
    }

    for _ in 0..4 {
        app.world_mut()
            .resource_mut::<AllocationClock>()
            .advance_by(Duration::from_millis(100));
        app.update();
    }

    (app, bot, plan)
}

#[test]
fn starved_region_moves_ahead_of_near_regions_after_bounded_wait() {
    let source = region(0, 0);
    let far = region(30, 0);
    let mut regions = (0..17).map(|x| region(x, 0)).collect::<Vec<_>>();
    regions.push(far);
    regions.sort_by_key(|candidate| {
        let age = if *candidate == far { 8 } else { 0 };
        region_fairness_sort_key(source, *candidate, age, 8)
    });

    assert_eq!(regions[0], far);
}
