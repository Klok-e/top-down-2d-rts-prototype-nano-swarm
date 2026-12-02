use std::collections::HashSet;

use super::*;

const OWN: SwarmId = SwarmId(1);
const ENEMY: SwarmId = SwarmId(2);

struct Arena {
    grid: IntentGrid,
    reachability: SwarmReachabilityMap,
    terrain: Vec<Obstacle>,
    swarms: Vec<SwarmState>,
    bots: Vec<BotState>,
    structures: Vec<StructureState>,
    deposits: Vec<DepositState>,
    charge: ChargeTuning,
}

impl Arena {
    fn new(homes: &[(SwarmId, IVec2)], terrain: Vec<Obstacle>) -> Self {
        let grid = IntentGrid::new(16, 16);
        let swarms: Vec<_> = homes
            .iter()
            .map(|&(id, home)| SwarmState {
                id,
                home: center(home),
                income: 0.0,
                banked: 0,
                production_idle: false,
                gather_quota: 0,
                demand: [0; NanobotType::COUNT],
            })
            .collect();
        let reachability = SwarmReachabilityMap::new(
            &grid,
            terrain.iter().copied(),
            swarms.iter().map(|swarm| (swarm.id, swarm.home)),
        )
        .unwrap();
        Self {
            grid,
            reachability,
            terrain,
            swarms,
            bots: Vec::new(),
            structures: Vec::new(),
            deposits: Vec::new(),
            charge: ChargeTuning::default(),
        }
    }

    fn at_home() -> Self {
        Self::new(&[(OWN, IVec2::ZERO)], Vec::new())
    }

    fn observation(&self, tick: u64) -> Observation<'_> {
        Observation {
            tick,
            finished: false,
            grid: &self.grid,
            reachability: &self.reachability,
            terrain: &self.terrain,
            swarms: &self.swarms,
            bots: &self.bots,
            structures: &self.structures,
            deposits: &self.deposits,
            charge: &self.charge,
            bot_speed: ZONE_BLOCK_SIZE / 5.0,
        }
    }

    fn review(
        &mut self,
        controller: &mut Controller,
        tuning: &StrategyTuning,
        tick: u64,
    ) -> Decision {
        let decision = controller.decide(tuning, &self.observation(tick));
        for edit in &decision.edits {
            match edit.action {
                IntentEditAction::Paint => {
                    self.grid.paint(edit.cell, edit.kind, controller.owner())
                }
                IntentEditAction::Erase => {
                    self.grid.erase(edit.cell, edit.kind, controller.owner())
                }
            };
        }
        decision
    }

    fn has(&self, owner: SwarmId, cell: IVec2, kind: IntentKind) -> bool {
        self.grid
            .cell(cell)
            .is_some_and(|intent| intent.has_owned(kind, owner))
    }

    fn defenders(&mut self, owner: SwarmId, cell: IVec2, count: usize) {
        let first_id = self.bots.len();
        self.bots.extend((0..count).map(|index| BotState {
            id: (first_id + index) as u64,
            owner,
            kind: NanobotType::Defender,
            position: center(cell),
            health: 100,
            max_health: 100,
            charge: self.charge.max_charge,
            available: true,
        }));
    }
}

fn center(cell: IVec2) -> Vec2 {
    (cell.as_vec2() + Vec2::splat(0.5)) * ZONE_BLOCK_SIZE
}

fn deposit(id: u64, cell: IVec2, exclusive: Option<SwarmId>) -> DepositState {
    DepositState {
        id,
        exclusive,
        position: center(cell),
        radius: 64.0,
        amount: 100,
        capacity: 100,
    }
}

fn structure(id: u64, cell: IVec2, kind: StructureKind) -> StructureState {
    StructureState {
        id,
        owner: OWN,
        kind,
        planned: false,
        center: center(cell),
        half: Vec2::splat(40.0),
        operational: true,
        condition: 1.0,
        minerals: 0,
    }
}

#[test]
fn reviews_reconcile_own_paint_even_where_foreign_paint_overlaps() {
    let mut arena = Arena::at_home();
    let shared_stale = IVec2::new(5, 5);
    let foreign_only = IVec2::new(6, 5);
    let own_mine = IVec2::X;
    for (cell, owner) in [
        (shared_stale, OWN),
        (shared_stale, ENEMY),
        (foreign_only, ENEMY),
        (own_mine, ENEMY),
    ] {
        arena.grid.paint(cell, IntentKind::Gather, owner);
    }
    arena.deposits.push(deposit(1, own_mine, Some(OWN)));

    let mut controller = Controller::new(OWN);
    let decision = arena.review(&mut controller, &StrategyTuning::default(), 1);
    let erased_gather: Vec<_> = decision
        .edits
        .iter()
        .filter(|edit| edit.kind == IntentKind::Gather && edit.action == IntentEditAction::Erase)
        .map(|edit| edit.cell)
        .collect();
    assert_eq!(erased_gather, [shared_stale]);
    assert!(!arena.has(OWN, shared_stale, IntentKind::Gather));
    assert!(arena.has(OWN, own_mine, IntentKind::Gather));
    for cell in [shared_stale, foreign_only, own_mine] {
        assert!(arena.has(ENEMY, cell, IntentKind::Gather));
    }
}

#[test]
fn finished_matches_do_not_review_even_when_requested() {
    let arena = Arena::at_home();
    let mut controller = Controller::new(OWN);
    let tuning = StrategyTuning::default();
    controller.request_review();
    let observation = Observation {
        finished: true,
        ..arena.observation(1)
    };
    assert!(controller.due(&tuning, observation.tick));
    assert_eq!(
        controller.decide(&tuning, &observation),
        Decision::default()
    );
}

#[test]
fn forced_review_restarts_the_regular_review_period() {
    let arena = Arena::at_home();
    let mut controller = Controller::new(OWN);
    let tuning = StrategyTuning {
        review_period_ticks: 10,
        ..Default::default()
    };
    assert!(controller.due(&tuning, 1));
    assert!(
        controller
            .decide(&tuning, &arena.observation(1))
            .explanation
            .is_some()
    );
    assert!(!controller.due(&tuning, 10));
    assert!(controller.due(&tuning, 11));
    assert_eq!(
        controller.decide(&tuning, &arena.observation(3)),
        Decision::default()
    );
    controller.request_review();
    assert!(controller.due(&tuning, 3));
    assert!(
        controller
            .decide(&tuning, &arena.observation(3))
            .explanation
            .is_some()
    );
    assert!(!controller.due(&tuning, 12));
    assert!(controller.due(&tuning, 13));
}

#[test]
fn home_mine_and_owned_building_footprints_keep_their_support_paint() {
    let mut arena = Arena::at_home();
    let mine = IVec2::new(3, -2);
    let source = mine + IVec2::Y;
    let facility = IVec2::new(-3, 2);
    let sink = IVec2::new(-3, -2);
    let charger = IVec2::new(5, 3);
    let plan = IVec2::new(5, -3);
    arena.deposits.push(deposit(11, mine, Some(OWN)));
    arena
        .deposits
        .push(deposit(12, mine + IVec2::X, Some(ENEMY)));
    arena.structures.extend([
        StructureState {
            center: center(facility) + Vec2::X * ZONE_BLOCK_SIZE / 2.0,
            ..structure(1, facility, StructureKind::Facility)
        },
        structure(2, source, StructureKind::Source),
        structure(3, sink, StructureKind::Sink),
        structure(4, charger, StructureKind::Charger),
        StructureState {
            planned: true,
            operational: false,
            center: center(plan) + Vec2::X * ZONE_BLOCK_SIZE / 2.0,
            ..structure(5, plan, StructureKind::Charger)
        },
    ]);
    let mut controller = Controller::new(OWN);
    let tuning = StrategyTuning {
        build_room_cells: 0,
        ..Default::default()
    };
    let required = [
        (mine, IntentKind::Gather),
        (source, IntentKind::Gather),
        (facility, IntentKind::Build),
        (facility + IVec2::X, IntentKind::Build),
        (sink, IntentKind::Build),
        (charger, IntentKind::Defend),
        (plan, IntentKind::Defend),
        (plan + IVec2::X, IntentKind::Defend),
    ];
    arena.review(&mut controller, &tuning, 1);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [11]);
    assert!(!arena.has(OWN, mine + IVec2::X, IntentKind::Gather));
    arena.structures[0].planned = true;
    arena.structures[0].operational = false;
    arena.review(&mut controller, &tuning, 1 + tuning.review_period_ticks);
    for (cell, kind) in required {
        assert!(arena.has(OWN, cell, kind), "missing {kind:?} at {cell}");
    }
}

#[test]
fn required_paint_does_not_cross_a_wall_separating_the_swarms() {
    let own_home = IVec2::new(-2, 0);
    let enemy_home = IVec2::new(2, 0);
    let mut arena = Arena::new(
        &[(OWN, own_home), (ENEMY, enemy_home)],
        vec![Obstacle::Rectangle {
            center: Vec2::ZERO,
            half: Vec2::new(48.0, 10.0 * ZONE_BLOCK_SIZE),
        }],
    );
    arena.structures.extend([
        structure(1, own_home, StructureKind::Charger),
        structure(2, enemy_home, StructureKind::Charger),
    ]);
    assert!(!arena.reachability.contains(OWN, enemy_home, &arena.grid));
    assert!(arena.reachability.contains(ENEMY, enemy_home, &arena.grid));
    let decision = arena.review(&mut Controller::new(OWN), &StrategyTuning::default(), 1);
    assert!(arena.has(OWN, own_home, IntentKind::Defend));
    assert!(!arena.has(OWN, enemy_home, IntentKind::Defend));
    assert!(
        decision
            .edits
            .iter()
            .filter(|edit| edit.action == IntentEditAction::Paint)
            .all(|edit| arena.reachability.contains(OWN, edit.cell, &arena.grid))
    );
}

#[test]
fn mine_corridor_connects_home_around_a_rock() {
    let home = IVec2::new(-3, 0);
    let mine = IVec2::new(3, 0);
    let mut arena = Arena::new(
        &[(OWN, home)],
        vec![Obstacle::Rectangle {
            center: center(IVec2::ZERO),
            half: Vec2::new(256.0, 650.0),
        }],
    );
    arena.deposits.push(deposit(1, mine, Some(OWN)));
    let tuning = StrategyTuning {
        initial_territory: 40,
        ..Default::default()
    };
    arena.review(&mut Controller::new(OWN), &tuning, 1);
    assert!(arena.has(OWN, home, IntentKind::Corridor));
    assert!(!arena.has(OWN, IVec2::ZERO, IntentKind::Corridor));
    let mut seen = HashSet::from([home]);
    let mut frontier = vec![home];
    while let Some(cell) = frontier.pop() {
        for offset in (-1..=1).flat_map(|x| (-1..=1).map(move |y| IVec2::new(x, y))) {
            let next = cell + offset;
            if arena.has(OWN, next, IntentKind::Corridor) && seen.insert(next) {
                frontier.push(next);
            }
        }
    }
    assert!(arena.has(OWN, mine, IntentKind::Gather));
    assert!(
        seen.iter()
            .any(|cell| (*cell - mine).abs().max_element() == 1),
        "the mine must touch the connected Corridor: {seen:?}"
    );
}

#[test]
fn banked_expansion_waits_for_saturation_at_the_mine_target() {
    let mut arena = Arena::at_home();
    let home = IVec2::NEG_X;
    let neutral = IVec2::new(5, 0);
    arena
        .deposits
        .extend([deposit(1, home, Some(OWN)), deposit(2, neutral, None)]);
    let tuning = StrategyTuning {
        early_expansion_ticks: 0,
        expansion_mines: 1,
        ..Default::default()
    };
    arena.swarms[0].banked = tuning.claim_bank;
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1]);
    assert!(!arena.has(OWN, neutral, IntentKind::Gather));

    arena.swarms[0].gather_quota = crate::nanobot::gather_worker_slots(arena.deposits[0].radius);
    arena.review(&mut controller, &tuning, 1 + tuning.review_period_ticks);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1, 2]);
    assert!(arena.has(OWN, neutral, IntentKind::Gather));
}

#[test]
fn replacing_an_exhausted_mine_reconciles_its_corridor_in_the_same_review() {
    let mut arena = Arena::at_home();
    let old = 5 * IVec2::X;
    let retained = 5 * IVec2::NEG_X;
    let replacement = 5 * IVec2::NEG_Y;
    let old_corridor = old - IVec2::X;
    arena.grid.paint(old_corridor, IntentKind::Corridor, ENEMY);
    arena.deposits.extend([
        deposit(1, old, Some(OWN)),
        deposit(2, retained, Some(OWN)),
        deposit(3, replacement, None),
    ]);
    let tuning = StrategyTuning {
        early_expansion_ticks: 0,
        expansion_mines: 2,
        ..Default::default()
    };
    arena.swarms[0].banked = tuning.claim_bank;
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1, 2]);
    assert!(arena.has(OWN, old_corridor, IntentKind::Corridor));

    arena.deposits[0].amount = 0;
    arena.review(&mut controller, &tuning, 1 + tuning.review_period_ticks);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [2, 3]);
    assert!(arena.has(OWN, retained, IntentKind::Gather));
    assert!(arena.has(OWN, replacement, IntentKind::Gather));
    assert!(!arena.has(OWN, old, IntentKind::Gather));
    assert!(!arena.has(OWN, old_corridor, IntentKind::Corridor));
    assert!(arena.has(ENEMY, old_corridor, IntentKind::Corridor));
}

#[test]
fn build_room_preserves_the_base_site_as_the_bank_changes() {
    let mut arena = Arena::at_home();
    let site = 2 * IVec2::X;
    arena.grid.paint(site, IntentKind::Build, OWN);
    arena
        .structures
        .push(structure(1, IVec2::ZERO, StructureKind::Facility));
    let tuning = StrategyTuning {
        build_room_cells: 1,
        ..Default::default()
    };
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert!(arena.has(OWN, site, IntentKind::Build));

    arena.swarms[0].banked = tuning.bank_high;
    arena.review(&mut controller, &tuning, 1 + tuning.review_period_ticks);
    let build: HashSet<_> = arena
        .grid
        .iter_active_cells()
        .filter_map(|(cell, intent)| intent.has_owned(IntentKind::Build, OWN).then_some(cell))
        .collect();
    assert_eq!(build, HashSet::from([IVec2::ZERO, site]));
}

#[test]
fn frontline_claims_a_held_deposit_before_economic_expansion_is_allowed() {
    let mut arena = Arena::new(&[(OWN, IVec2::ZERO), (ENEMY, IVec2::new(6, 0))], Vec::new());
    let home_mine = IVec2::NEG_X;
    let neutral = IVec2::new(2, 0);
    arena.grid.paint(IVec2::ZERO, IntentKind::Defend, OWN);
    arena
        .structures
        .push(structure(5, IVec2::ZERO, StructureKind::Charger));
    arena
        .deposits
        .extend([deposit(1, home_mine, Some(OWN)), deposit(2, neutral, None)]);
    arena.defenders(ENEMY, neutral, 1);
    let tuning = StrategyTuning {
        charger_reach_cells: 1,
        expansion_mines: 1,
        review_period_ticks: 1,
        ..Default::default()
    };
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1]);
    arena.defenders(OWN, IVec2::X, 4);
    arena.review(&mut controller, &tuning, 2);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1]);
    arena.review(&mut controller, &tuning, 3);
    assert_eq!(controller.claimed_mines().collect::<Vec<_>>(), [1, 2]);
    assert!(arena.has(OWN, neutral, IntentKind::Gather));
}

#[test]
fn frontline_advances_with_local_superiority_and_falls_back_when_outnumbered() {
    let target = 5 * IVec2::X;
    let edge = 3 * IVec2::X;
    let mut arena = Arena::new(&[(OWN, IVec2::ZERO), (ENEMY, target)], Vec::new());
    arena.grid.paint(IVec2::ZERO, IntentKind::Defend, OWN);
    arena.structures.extend([
        structure(1, IVec2::ZERO, StructureKind::Charger),
        StructureState {
            owner: ENEMY,
            ..structure(2, target, StructureKind::Facility)
        },
    ]);
    arena.defenders(OWN, IVec2::ZERO, 1);
    arena.defenders(ENEMY, 2 * IVec2::X, 3);
    let tuning = StrategyTuning {
        charger_reach_cells: 2,
        review_period_ticks: 1,
        ..Default::default()
    };
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert!(!arena.has(OWN, edge, IntentKind::Defend));

    arena.defenders(OWN, IVec2::ZERO, 4);
    arena.review(&mut controller, &tuning, 2);
    assert!(arena.has(OWN, edge, IntentKind::Defend));
    assert!(!arena.has(OWN, edge + IVec2::X, IntentKind::Defend));

    arena.bots.truncate(4);
    arena.review(&mut controller, &tuning, 3);
    assert!(!arena.has(OWN, edge, IntentKind::Defend));
    assert!(arena.has(OWN, IVec2::ZERO, IntentKind::Defend));
}

#[test]
fn frontline_strikes_from_supply_and_withdraws_when_the_charge_window_ends() {
    let target = IVec2::new(5, 0);
    let mut arena = Arena::new(&[(OWN, IVec2::ZERO), (ENEMY, target)], Vec::new());
    arena.charge.max_charge = 100.0;
    arena.charge.low_threshold = 20.0;
    arena.charge.drain_per_tick = 1.0;
    arena.grid.paint(IVec2::ZERO, IntentKind::Defend, OWN);
    arena.structures.extend([
        structure(1, IVec2::ZERO, StructureKind::Charger),
        StructureState {
            owner: ENEMY,
            ..structure(2, target, StructureKind::Facility)
        },
    ]);
    arena.defenders(OWN, IVec2::X, 6);
    arena.defenders(ENEMY, target, 2);
    let tuning = StrategyTuning {
        charger_reach_cells: 1,
        strike_fight_ticks: 10,
        review_period_ticks: 1,
        ..Default::default()
    };
    let mut controller = Controller::new(OWN);
    arena.review(&mut controller, &tuning, 1);
    assert!(arena.has(OWN, IVec2::X, IntentKind::Defend));
    assert!(!arena.has(OWN, target, IntentKind::Defend));

    let strike = arena.review(&mut controller, &tuning, 2);
    assert!(
        strike.explanation.as_deref().unwrap().contains("Striking"),
        "{strike:?}"
    );
    assert!(arena.has(OWN, target, IntentKind::Defend));
    assert!(arena.has(OWN, IVec2::ZERO, IntentKind::Defend));
    arena.review(&mut controller, &tuning, 50);
    assert!(arena.has(OWN, target, IntentKind::Defend));

    arena.review(&mut controller, &tuning, 83);
    assert!(!arena.has(OWN, target, IntentKind::Defend));
    assert!(arena.has(OWN, IVec2::X, IntentKind::Defend));
}
