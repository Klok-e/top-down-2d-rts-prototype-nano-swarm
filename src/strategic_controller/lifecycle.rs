use super::{
    economy::{
        ClaimReason, EconomyPlan, choose_claim, observe_contested, plan_economy, threatened_deposit,
    },
    frontline::FrontlineReview,
    growth::SurplusGrowth,
    materialize::{intent_edits, materialize_plan, materialize_withdrawal, world_to_intent_cell},
    strategy::{generate_candidates, validate_plan},
    *,
};

#[derive(Debug, Default)]
pub(super) struct PlannerState {
    tuning_review_requested: bool,
    last_review_tick: Option<u64>,
    work_window_start_tick: Option<u64>,
    work_used: usize,
    cleanup_cursor: Option<IVec2>,
    unreachable_cleanup_cursor: Option<IVec2>,
    last_grid_revision: Option<u64>,
    retained_covered_movement: bool,
    covered_stall_grace_used: bool,
    current: Option<IntentPlan>,
    denied_deposits: BTreeSet<(u64, SwarmId)>,
    growth: SurplusGrowth,
}

#[derive(Debug)]
pub(super) struct WorkBudget {
    pub(super) used: usize,
    call_start: usize,
    limit: usize,
    pub(super) exhausted: bool,
}

impl WorkBudget {
    pub(super) fn planning(already_used: usize) -> Self {
        Self {
            used: already_used,
            call_start: already_used,
            limit: PLANNING_WORK_BUDGET - EDIT_WORK_RESERVE,
            exhausted: false,
        }
    }

    fn release_edit_reserve(&mut self, plan_work: usize) {
        const { assert!(2 * MAX_PLAN_CELLS <= EDIT_WORK_RESERVE) };
        self.limit = PLANNING_WORK_BUDGET;
        assert!(
            self.spend(plan_work),
            "plan edits must fit in the edit reserve"
        );
    }

    pub(super) fn spend(&mut self, amount: usize) -> bool {
        if self.used.saturating_add(amount) > self.limit {
            self.exhausted = true;
            false
        } else {
            self.used += amount;
            true
        }
    }

    pub(super) fn remaining(&self) -> usize {
        self.limit.saturating_sub(self.used)
    }

    pub(super) fn optional_probe(
        &mut self,
        max_work: usize,
        probe: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        let limit = self.used.saturating_add(max_work);
        // Leave planning room for required paint after a full optional probe.
        if self.limit.saturating_sub(limit) < max_work {
            return false;
        }
        self.probe_until(limit, probe)
    }

    pub(super) fn bounded_probe(
        &mut self,
        max_work: usize,
        probe: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        self.probe_until(self.limit.min(self.used.saturating_add(max_work)), probe)
    }

    fn use_growth_reserve(&mut self, reserve: usize, grow: impl FnOnce(&mut Self) -> bool) -> bool {
        // An exhausted review can still use allowance held back for growth and edits.
        let mut growth_budget = Self {
            limit: (self.used + reserve).min(PLANNING_WORK_BUDGET - EDIT_WORK_RESERVE),
            exhausted: false,
            ..*self
        };
        let changed = grow(&mut growth_budget);
        self.used = growth_budget.used;
        changed
    }

    fn probe_until(&mut self, limit: usize, probe: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.exhausted || limit <= self.used {
            return false;
        }
        let mut probe_budget = Self { limit, ..*self };
        let result = probe(&mut probe_budget);
        self.used = probe_budget.used;
        result
    }

    fn call_work(&self) -> usize {
        self.used.saturating_sub(self.call_start)
    }
}

impl Controller {
    pub fn new(owner: SwarmId) -> Self {
        Self {
            owner,
            state: PlannerState::default(),
        }
    }

    pub fn request_tuning_review(&mut self) {
        self.state.tuning_review_requested = true;
    }

    pub fn owner(&self) -> SwarmId {
        self.owner
    }

    #[cfg(test)]
    pub(super) fn current_objective(&self) -> Option<Objective> {
        self.state.current.as_ref().map(|plan| plan.objective)
    }

    pub(crate) fn retained_mine_cells(&self) -> impl Iterator<Item = (u64, [IVec2; 2])> + '_ {
        self.state.current.iter().flat_map(|plan| {
            plan.owned_deposits
                .iter()
                .map(|mine| (mine.id, [mine.gather_cell, mine.build_cell]))
        })
    }

    pub fn decide(&mut self, tuning: &AutonomyTuning, state: &GameState<'_>) -> Decision {
        if state.finished {
            return Decision::idle("match finished");
        }
        self.state.decide(self.owner, tuning, state)
    }
}

impl PlannerState {
    fn adjust_retained_growth(
        &mut self,
        owner: SwarmId,
        state: &GameState<'_>,
        reserve: usize,
        mines_clear: Option<bool>,
        budget: &mut WorkBudget,
    ) -> Option<Vec<IntentEdit>> {
        let current = self.current.as_ref()?;
        let shrinking = self.growth.should_shrink(state.tick);
        if !shrinking && (!self.growth.ready(state.tick) || current.mine_defense.is_some()) {
            return None;
        }
        let mut retained = current.clone();
        let previous_growth = Arc::clone(self.growth.attached_cells());
        let changed = budget.use_growth_reserve(reserve, |budget| {
            let may_expand = !shrinking
                && mines_clear.unwrap_or_else(|| {
                    budget.bounded_probe(reserve / 4, |budget| {
                        threatened_deposit(&current.owned_deposits, owner, state, budget)
                            == Some(None)
                    })
                });
            (shrinking || may_expand)
                && self
                    .growth
                    .apply(&mut retained, owner, state, budget, true, may_expand)
        });
        if !changed {
            return None;
        }
        budget.release_edit_reserve(current.desired.len() + retained.desired.len());
        let edits = intent_edits(
            owner,
            state,
            Some(&current.desired),
            &retained,
            &previous_growth,
            &mut self.cleanup_cursor,
            &mut self.unreachable_cleanup_cursor,
            budget,
        );
        self.current = Some(retained);
        Some(edits)
    }

    fn describe_active_plan(&self, reason: &str) -> String {
        let Some(plan) = &self.current else {
            return reason.to_string();
        };
        let mut explanation = format!(
            "{reason}, the active objective is to {}",
            plan.objective.label()
        );
        plan.append_context(&mut explanation);
        explanation
    }

    fn decide(
        &mut self,
        owner: SwarmId,
        tuning: &AutonomyTuning,
        state: &GameState<'_>,
    ) -> Decision {
        if self
            .last_grid_revision
            .is_some_and(|revision| state.grid.revision() < revision)
        {
            self.cleanup_cursor = None;
            self.unreachable_cleanup_cursor = None;
        }
        self.last_grid_revision = Some(state.grid.revision());
        let mineral_ready = state.swarms.iter().any(|swarm| {
            swarm.id == owner && swarm.minerals as f32 >= tuning.strategy_readiness_supply_target
        });
        let idle = state
            .supply
            .as_ref()
            .and_then(|supply| supply.economies.get(&owner))
            .is_some_and(|economy| economy.idle_full_production)
            && mineral_ready;
        let operational_facility = state.structures.iter().any(|structure| {
            structure.owner == owner
                && structure.kind == StructureKind::Facility
                && structure.operational
        });
        self.growth.observe(idle, state.tick);
        self.growth
            .observe_support(mineral_ready && operational_facility, state.tick);
        let window_start = state.tick - state.tick % WORK_WINDOW_TICKS;
        if self.work_window_start_tick != Some(window_start) {
            self.work_window_start_tick = Some(window_start);
            self.work_used = 0;
        }
        let mut budget = WorkBudget::planning(self.work_used);
        let validation = match self
            .current
            .as_ref()
            .map(|plan| validate_plan(plan, owner, state, &mut budget))
            .transpose()
        {
            Ok(validation) => validation.unwrap_or_default(),
            Err(()) => {
                self.work_used = budget.used;
                return Decision {
                    edits: Vec::new(),
                    explanation:
                        "planning allowance exhausted while validating the current Intent Plan; deferred until the next review window"
                            .to_string(),
                    reviewed: false,
                    work_units: budget.call_work(),
                };
            }
        };
        let PlanValidation {
            unreachable_paint,
            lost_deposit,
            invalidation,
            can_reuse_economic_paint,
            attack_progressed,
            covered_attack,
            covered_attack_movement,
        } = validation;
        let invalidated = invalidation.is_some() || lost_deposit.is_some();
        let tuning_review = std::mem::take(&mut self.tuning_review_requested);
        let regular_review = tuning_review
            || self.last_review_tick.is_none_or(|last| {
                state.tick < last
                    || state.tick.saturating_sub(last)
                        >= tuning.controller_review_period_ticks.max(1)
            });
        let tracked_movement = self.retained_covered_movement || covered_attack_movement;
        let stall_grace = !tuning_review
            && invalidation.is_none()
            && covered_attack
            && tracked_movement
            && !attack_progressed
            && !self.covered_stall_grace_used;
        if !regular_review && invalidation.is_none() && lost_deposit.is_none() {
            self.retained_covered_movement = tracked_movement;
            self.work_used = budget.used;
            return Decision {
                edits: Vec::new(),
                explanation: "current Intent Plan remains between reviews".to_string(),
                reviewed: false,
                work_units: budget.call_work(),
            };
        }

        let current = self.current.as_ref();
        let growth_reserve = self.growth.reserve(state.tick, current);
        budget.limit -= growth_reserve;
        let withdrawal = current
            .filter(|_| can_reuse_economic_paint)
            .and_then(|plan| materialize_withdrawal(plan, state, &mut budget));
        let mut incumbent_front = None;
        let mut denied_deposits = None;
        let mut claim = None;
        let mut mines_clear = None;
        let (plan, mut explanation) = 'review: {
            let Some((mut economy, mut expansion)) =
                plan_economy(owner, state, current, &mut budget)
            else {
                self.tuning_review_requested |= tuning_review;
                let reason = if budget.exhausted {
                    "planning allowance exhausted while reviewing owned Resource Deposits"
                } else {
                    "owned Resource Deposit support would exceed available paint"
                };
                break 'review with_fallback(withdrawal, reason);
            };
            mines_clear = Some(economy.threatened.is_none());
            let home_candidate = PlanCandidate::hold_home(world_to_intent_cell(expansion.home));
            if let Some((deposit, _)) = economy.threatened {
                let mut held = home_candidate.clone();
                let frontline = current.and_then(|plan| {
                    held.objective = plan.objective;
                    held.attack = plan.attack;
                    held.protected_home = plan.protected_home;
                    let mut front = plan.frontline.clone()?;
                    front.holding = true;
                    Some(front)
                });
                let defend = |economy: &EconomyPlan, budget: &mut WorkBudget| {
                    materialize_plan(
                        &held,
                        economy,
                        frontline.as_ref(),
                        current,
                        self.growth.attached_cells(),
                        owner,
                        state,
                        tuning,
                        budget,
                    )
                };
                let fallback = defend(&economy, &mut budget);
                let explanation =
                    format!("selected temporary paint to defend owned Resource Deposit {deposit}");
                if fallback.is_none() {
                    break 'review with_fallback(
                        None,
                        "could not review temporary mine defense within the current allowance",
                    );
                }
                if observe_contested(&mut expansion, &mut economy, owner, state, &mut budget)
                    .is_none()
                    || choose_claim(
                        expansion,
                        &mut economy,
                        tuning,
                        owner,
                        state,
                        &mut budget,
                        ClaimReason::Economy,
                    )
                    .is_none()
                    || economy.expansion.as_ref().is_none_or(|claim| {
                        claim
                            .replacement
                            .as_ref()
                            .is_some_and(|mine| mine.retires == deposit)
                    })
                {
                    break 'review (fallback, explanation);
                }
                let with_claim = defend(&economy, &mut budget);
                if with_claim.is_some() {
                    claim = economy.expansion;
                }
                break 'review (with_claim.or(fallback), explanation);
            }
            let materialize_home = |economy: &EconomyPlan, budget: &mut WorkBudget| {
                materialize_plan(
                    &home_candidate,
                    economy,
                    None,
                    current,
                    self.growth.attached_cells(),
                    owner,
                    state,
                    tuning,
                    budget,
                )
            };
            let mut fallback = if invalidated || current.is_none() {
                materialize_home(&economy, &mut budget).or(withdrawal)
            } else {
                None
            };
            if budget.exhausted
                || observe_contested(&mut expansion, &mut economy, owner, state, &mut budget)
                    .is_none()
            {
                break 'review with_fallback(
                    fallback,
                    "planning allowance exhausted while observing neutral Resource Deposits",
                );
            }
            let mut reviewed_denials = self
                .denied_deposits
                .iter()
                .take_while(|_| budget.spend(1))
                .filter(|claim| economy.enemy_gather_claims.contains(claim))
                .copied()
                .collect();
            let mut candidates = generate_candidates(
                tuning,
                owner,
                state,
                &economy,
                &mut reviewed_denials,
                &mut budget,
            );
            let candidate_count = candidates.len();
            if budget.exhausted
                || !budget
                    .spend(candidate_count.saturating_mul(candidate_count.ilog2() as usize + 1))
            {
                break 'review with_fallback(
                    fallback,
                    "planning allowance exhausted while comparing objectives",
                );
            }
            candidates.sort_by(|left, right| {
                left.objective
                    .priority()
                    .cmp(&right.objective.priority())
                    .then_with(|| left.score.total_cmp(&right.score))
            });
            let front_review = candidates
                .iter()
                .any(|candidate| candidate.attack_target.is_some())
                .then(|| FrontlineReview::observe(current, owner, state, &mut budget))
                .flatten();
            let current_raid = current
                .map(|plan| plan.objective)
                .filter(|objective| objective.needs_ready_force());
            let incumbent_index = current_raid.and_then(|objective| {
                candidates
                    .iter()
                    .enumerate()
                    .rev()
                    .take_while(|_| budget.spend(1))
                    .find_map(|(index, candidate)| {
                        (candidate.objective == objective).then_some(index)
                    })
            });
            if let Some(index) = incumbent_index {
                incumbent_front = front_review.as_ref().and_then(|review| {
                    review.approach(&candidates[index], true, owner, state, &mut budget)
                });
            }
            let mut secured_mine = None;
            let mut assess_candidate = |index, candidate: &PlanCandidate| {
                if candidate.objective == Objective::HoldHome {
                    return Some(None);
                }
                if budget.exhausted
                    || matches!(candidate.objective, Objective::DenyDeposit(id) if secured_mine == Some(id))
                {
                    return None;
                }
                let front = if Some(index) == incumbent_index {
                    incumbent_front.clone()?
                } else {
                    front_review
                        .as_ref()?
                        .approach(candidate, false, owner, state, &mut budget)?
                };
                if let Objective::DenyDeposit(id) = candidate.objective
                    && front.secured
                    && current.is_some_and(|plan| plan.objective == candidate.objective)
                {
                    secured_mine = Some(id);
                    return None;
                }
                Some(Some(front))
            };
            let (best_index, best_front) = candidates
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, candidate)| {
                    assess_candidate(index, candidate).map(|front| (index, front))
                })
                .expect("the home economy is eligible");
            let best = &candidates[best_index];

            let progressing_attack = attack_progressed && !tuning_review;
            let retained = current
                .filter(|plan| plan.objective.priority() == best.objective.priority())
                .and_then(|plan| {
                    candidates[..=best_index].iter().enumerate().rev().find_map(
                        |(index, candidate)| {
                            if candidate.objective != plan.objective {
                                return None;
                            }
                            let normal_retention = progressing_attack
                                || invalidation.is_none()
                                    && (stall_grace
                                        || best.score
                                            <= candidate.score
                                                + candidate.score.abs()
                                                    * (tuning.controller_switch_margin - 1.0)
                                                + tuning.controller_switch_bias);
                            if !normal_retention && !candidate.objective.needs_ready_force() {
                                return None;
                            }
                            let frontline = if index == best_index {
                                best_front.clone()
                            } else {
                                assess_candidate(index, candidate)?
                            };
                            let waiting = frontline
                                .as_ref()
                                .is_some_and(|front| front.shortfall_since.is_some());
                            (normal_retention || waiting).then_some((candidate, frontline))
                        },
                    )
                });
            if let Some(id) = secured_mine {
                incumbent_front = None;
                for (deposit, enemy) in &economy.enemy_deposits {
                    if !budget.spend(1) {
                        break;
                    }
                    if deposit.id == id {
                        reviewed_denials.insert((id, *enemy));
                        break;
                    }
                }
            }
            let (selected, mut frontline, explanation) = if let Some((retained, frontline)) =
                retained
            {
                let label = retained.objective.label();
                let explanation = if frontline
                    .as_ref()
                    .is_some_and(|front| front.last_withdrawal == Some(state.tick))
                {
                    format!("withdrew toward support during {label}")
                } else if frontline
                    .as_ref()
                    .is_some_and(|front| front.shortfall_since.is_some())
                {
                    format!("held {label} while the raid force recovers")
                } else if progressing_attack {
                    format!("retained {label}; attack is progressing")
                } else if stall_grace {
                    format!("retained {label}; covered attack is in its stall grace review")
                } else {
                    format!("retained viable {label}; no alternative was clearly better")
                };
                (retained, frontline, explanation)
            } else {
                let label = best.objective.label();
                let explanation = if invalidation.is_some() {
                    format!("selected {label} after urgent review")
                } else if current.is_some() {
                    format!("selected {label} because it is clearly better than the current plan")
                } else {
                    format!("selected {label} from economic, support, and combat alternatives")
                };
                (best, best_front, explanation)
            };
            if attack_progressed
                && covered_attack
                && let Some(frontline) = &mut frontline
            {
                frontline.record_progress(state.tick);
            }

            if budget.exhausted {
                break 'review with_fallback(
                    if current.is_some_and(|plan| plan.frontline.is_some()) {
                        None
                    } else {
                        fallback
                    },
                    "planning allowance exhausted while reviewing the Frontline",
                );
            }
            denied_deposits = Some(reviewed_denials);

            let replace_invalid_plan = invalidated
                || current_raid.is_some_and(|objective| {
                    objective.priority() >= selected.objective.priority()
                        && incumbent_front.is_none()
                });
            // Finish a plan without the optional claim before spending the
            // remaining allowance on the combined plan.
            if current.is_some()
                && replace_invalid_plan
                && fallback
                    .as_ref()
                    .is_none_or(|plan| plan.objective != selected.objective)
                && let Some(plan) = materialize_plan(
                    selected,
                    &economy,
                    frontline.as_ref(),
                    current,
                    self.growth.attached_cells(),
                    owner,
                    state,
                    tuning,
                    &mut budget,
                )
            {
                fallback = Some(plan);
            }
            if budget.exhausted {
                break 'review with_fallback(
                    fallback,
                    "planning allowance exhausted during paint fulfillment",
                );
            }
            let stall_expansion = if frontline
                .as_ref()
                .is_some_and(|front| front.can_claim_after_stall(state.tick))
                && expansion.may_claim_after_stall(&economy)
            {
                Some(expansion)
            } else {
                if choose_claim(
                    expansion,
                    &mut economy,
                    tuning,
                    owner,
                    state,
                    &mut budget,
                    ClaimReason::Economy,
                )
                .is_none()
                {
                    break 'review with_fallback(
                        fallback,
                        "planning allowance exhausted while reviewing a new Resource Deposit claim",
                    );
                }
                None
            };

            let mut plan = if economy.expansion.is_none()
                && fallback
                    .as_ref()
                    .is_some_and(|plan| plan.objective == selected.objective)
            {
                fallback.take()
            } else {
                materialize_plan(
                    selected,
                    &economy,
                    frontline.as_ref(),
                    current,
                    self.growth.attached_cells(),
                    owner,
                    state,
                    tuning,
                    &mut budget,
                )
            };
            if plan.is_none() {
                let reason = if budget.exhausted {
                    "planning allowance exhausted during paint fulfillment"
                } else {
                    "coordinated paint could not be fulfilled within the review limits"
                };
                break 'review with_fallback(fallback, reason);
            }
            if let Some(expansion) = stall_expansion {
                let accepted = budget.probe_until(budget.limit, |probe| {
                    let Some(base_plan) = plan.as_ref() else {
                        return false;
                    };
                    if choose_claim(
                        expansion,
                        &mut economy,
                        tuning,
                        owner,
                        state,
                        probe,
                        ClaimReason::FrontlineStall(&base_plan.desired),
                    )
                    .is_none()
                        || economy.expansion.is_none()
                    {
                        return false;
                    }
                    let Some(combined) = materialize_plan(
                        selected,
                        &economy,
                        frontline.as_ref(),
                        current,
                        self.growth.attached_cells(),
                        owner,
                        state,
                        tuning,
                        probe,
                    ) else {
                        return false;
                    };
                    plan = Some(combined);
                    true
                });
                if !accepted {
                    economy.expansion = None;
                }
                if let Some(front) = plan.as_mut().and_then(|plan| plan.frontline.as_mut()) {
                    front.record_stall_claim_attempt(state.tick, accepted);
                }
            }
            claim = economy.expansion;
            (plan, explanation)
        };
        // Incomplete observations cannot justify dismantling a reachable Frontline.
        let plan = if budget.exhausted
            && plan.as_ref().is_none_or(|plan| plan.mine_defense.is_none())
            && current.is_some_and(|plan| {
                plan.frontline.is_some()
                    && (plan.mine_defense.is_some()
                        || unreachable_paint.is_empty() && lost_deposit.is_none())
            }) {
            if let Some((reason, _)) = explanation.split_once("; selected") {
                explanation = reason.to_string();
            }
            None
        } else {
            plan
        };
        let plan = plan.and_then(|mut plan| {
            if plan.supported_chargers.is_none() {
                plan.supported_chargers = Some(super::spending::retain_service_footprints(
                    Arc::make_mut(&mut plan.desired),
                    false,
                    current,
                    owner,
                    state,
                    &mut budget,
                )?);
                if plan.desired.len() > plan.paint_capacity {
                    return None;
                }
            }
            Some(plan)
        });
        let Some(mut selected) = plan else {
            self.tuning_review_requested |= tuning_review && budget.exhausted;
            // Preserve valid paint when the planning allowance runs out, while
            // removing cells the completed validation already proved inaccessible.
            let mut edits = Vec::new();
            if !invalidated
                && let Some(growth_edits) = self.adjust_retained_growth(
                    owner,
                    state,
                    growth_reserve,
                    mines_clear,
                    &mut budget,
                )
            {
                edits = growth_edits;
            } else if !unreachable_paint.is_empty() {
                budget.release_edit_reserve(unreachable_paint.len());
                edits.extend(
                    unreachable_paint
                        .into_iter()
                        .filter(|intent| {
                            state
                                .grid
                                .cell(intent.cell)
                                .is_some_and(|cell| cell.has_owned(intent.kind, owner))
                        })
                        .map(|intent| IntentEdit {
                            cell: intent.cell,
                            kind: intent.kind,
                            action: IntentEditAction::Erase,
                        }),
                );
            }
            edits.sort_by_key(|edit| (edit.cell.y, edit.cell.x, edit.kind.index()));
            self.work_used = budget.used;
            return Decision {
                edits,
                explanation: self.describe_active_plan(&explanation),
                reviewed: true,
                work_units: budget.call_work(),
            };
        };
        let previous_growth = Arc::clone(self.growth.attached_cells());
        if growth_reserve > 0 {
            budget.use_growth_reserve(
                growth_reserve.max(self.growth.reserve(state.tick, Some(&selected))),
                |budget| {
                    self.growth.apply(
                        &mut selected,
                        owner,
                        state,
                        budget,
                        false,
                        mines_clear == Some(true),
                    )
                },
            );
        }
        if let Some(reason) = invalidation.filter(|_| selected.mine_defense.is_none()) {
            explanation = format!("{reason}; {explanation}");
        }
        if let Some(id) = lost_deposit {
            explanation.push_str(&format!(
                ", owned Resource Deposit {id} was exhausted, lost, or unreachable"
            ));
        }
        let keeps_objective =
            current.is_some_and(|current| current.objective == selected.objective);
        let previous = current.map(|plan| plan.desired.as_ref());
        budget.release_edit_reserve(previous.map_or(0, HashSet::len) + selected.desired.len());
        let edits = intent_edits(
            owner,
            state,
            previous,
            &selected,
            &previous_growth,
            &mut self.cleanup_cursor,
            &mut self.unreachable_cleanup_cursor,
            &mut budget,
        );
        self.work_used = budget.used;
        self.last_review_tick = Some(state.tick);
        self.retained_covered_movement = keeps_objective && covered_attack && tracked_movement;
        self.covered_stall_grace_used = self.retained_covered_movement
            && !attack_progressed
            && (stall_grace || self.covered_stall_grace_used);
        if let Some(denials) = denied_deposits {
            self.denied_deposits = denials;
        }
        if let Some(claim) = claim {
            if let Some(replacement) = claim.replacement {
                explanation.push_str(&format!(
                    ", replaced stalled Resource Deposit {} with {}",
                    replacement.retires, claim.mine.id
                ));
            } else if claim.after_frontline_stall {
                explanation.push_str(&format!(
                    ", claimed neutral Resource Deposit {} after the Frontline stalled",
                    claim.mine.id
                ));
            } else {
                explanation.push_str(&format!(
                    ", claimed neutral Resource Deposit {}",
                    claim.mine.id
                ));
            }
        }
        selected.append_context(&mut explanation);
        self.current = Some(selected);
        Decision {
            edits,
            explanation,
            reviewed: true,
            work_units: budget.call_work(),
        }
    }
}

fn with_fallback(fallback: Option<IntentPlan>, reason: &str) -> (Option<IntentPlan>, String) {
    let explanation = fallback.as_ref().map_or_else(
        || reason.to_string(),
        |plan| {
            format!(
                "{reason}; selected {} without a new claim",
                plan.objective.label()
            )
        },
    );
    (fallback, explanation)
}

#[cfg(test)]
#[test]
fn exhausted_reviews_can_extend_and_retire_growth_on_a_validated_plan() {
    use super::tests::{apply, empty_state, world};

    let owner = SwarmId::PLAYER;
    let mut grid = IntentGrid::new(16, 16);
    let swarms = [SwarmState {
        id: owner,
        home: world(IVec2::ZERO),
        minerals: 1_000,
        mineral_income_per_second: 0.0,
    }];
    let mut planner = PlannerState::default();
    let opening = planner.decide(
        owner,
        &AutonomyTuning::default(),
        &GameState {
            swarms: &swarms,
            ..empty_state(&grid, 1)
        },
    );
    apply(&mut grid, owner, &opening);
    assert!(planner.current.is_some());
    planner.growth.observe(true, 1);
    let state = GameState {
        swarms: &swarms,
        ..empty_state(&grid, 61)
    };
    let reserve = planner.growth.reserve(state.tick, planner.current.as_ref());
    let mut budget = WorkBudget::planning(0);
    budget.limit -= reserve;
    assert!(budget.spend(budget.limit));
    assert!(!budget.spend(1));

    let edits = planner
        .adjust_retained_growth(owner, &state, reserve, None, &mut budget)
        .unwrap();
    assert!(matches!(
        edits.as_slice(),
        [IntentEdit {
            kind: IntentKind::Defend,
            action: IntentEditAction::Paint,
            ..
        }]
    ));
    assert!(budget.used <= PLANNING_WORK_BUDGET);
    let grown_cell = edits[0].cell;
    grid.paint(grown_cell, IntentKind::Defend, owner);

    planner.growth.observe(false, 62);
    planner.growth.observe_support(false, 62);
    let state = empty_state(&grid, 62 + 20 * crate::SIMULATION_HZ as u64);
    let reserve = planner.growth.reserve(state.tick, planner.current.as_ref());
    let mut budget = WorkBudget::planning(0);
    budget.limit -= reserve;
    assert!(budget.spend(budget.limit));
    assert!(!budget.spend(1));

    let edits = planner
        .adjust_retained_growth(owner, &state, reserve, None, &mut budget)
        .unwrap();
    assert_eq!(
        edits,
        [IntentEdit {
            cell: grown_cell,
            kind: IntentKind::Defend,
            action: IntentEditAction::Erase,
        }]
    );
    assert!(budget.used <= PLANNING_WORK_BUDGET);
}
