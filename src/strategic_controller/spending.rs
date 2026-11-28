use super::{
    lifecycle::WorkBudget,
    materialize::{push_desired, world_to_intent_cell},
    *,
};
use crate::nanobot::{PlannedKind, footprint_intent_cells};

pub(super) struct DefenderBudget {
    pub(super) field_defenders: usize,
    baseline: f32,
    mineral_limit: f32,
    bank_fraction: f32,
    slot_fraction: f32,
    recovery_chargers: usize,
    charger_limit: usize,
}

impl DefenderBudget {
    pub(super) fn estimate(
        tuning: &AutonomyTuning,
        owner: SwarmId,
        swarm: Option<&SwarmState>,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Self {
        let baseline = tuning.strategy_defender_baseline as f32;
        let bank = swarm.map_or(0, |swarm| swarm.minerals);
        let reserve = tuning.strategy_mineral_reserve;
        let bank_fraction = if reserve > 0 {
            (bank as f32 / reserve as f32).min(1.0)
        } else {
            1.0
        };

        let charge = state.charge;
        let charge_per_second = charge.drain_per_tick * crate::SIMULATION_HZ as f32;
        let upkeep = charge_per_second / charge.per_pulse * charge.material_per_pulse as f32;
        // Rotation admits at most half the force. When charging takes longer,
        // a slot supports fewer Defenders at the configured recharge rate.
        let charging_fraction =
            charge.drain_per_tick * f32::from(charge.pulse_interval_ticks) / charge.per_pulse;
        let slot_fraction = charging_fraction.max(0.5);
        let upper_limit = EXPANSION_PLAN_CELLS.div_ceil(2) as f32;
        let delivered = state
            .supply
            .as_ref()
            .and_then(|supply| supply.economies.get(&owner))
            .map_or(0.0, |economy| economy.delivered_per_second);
        let mineral_limit = if delivered <= 0.0 {
            baseline
        } else if upkeep > 0.0 {
            let rate = delivered * tuning.strategy_income_spending_weight
                + bank.saturating_sub(reserve) as f32 / tuning.strategy_bank_spending_seconds;
            (rate.min(delivered) / upkeep).clamp(baseline, upper_limit)
        } else {
            upper_limit
        };

        let mut living_defenders = 0;
        let mut field_defenders = 0;
        for bot in state.bots {
            if !budget.spend(1) {
                break;
            }
            if bot.owner == owner && bot.kind == NanobotType::Defender && bot.health > 0 {
                living_defenders += 1;
                field_defenders += usize::from(
                    bot.charge > charge.low_threshold
                        && bot.defender_duty != DefenderDuty::Unavailable,
                );
            }
        }
        let recovery_chargers = crate::nanobot::defender_rotation_capacity(living_defenders)
            .div_ceil(charge.max_defenders_per_charger)
            .max(1) as usize;
        let funded = baseline + (mineral_limit - baseline) * bank_fraction;
        let growth_chargers = ((funded * slot_fraction).ceil() as u32)
            .div_ceil(charge.max_defenders_per_charger) as usize;
        Self {
            field_defenders,
            baseline,
            mineral_limit,
            bank_fraction,
            slot_fraction,
            recovery_chargers,
            charger_limit: growth_chargers.max(recovery_chargers),
        }
    }

    pub(super) fn supported_defenders(&self, timely_slots: usize) -> u32 {
        let sustainable = self
            .mineral_limit
            .min(timely_slots as f32 / self.slot_fraction);
        let extra = (sustainable.floor() - self.baseline).max(0.0) * self.bank_fraction;
        (self.baseline + extra) as u32
    }
}

pub(super) fn keep_charger_support(
    defense: &DefenderBudget,
    charger_reserve: u32,
    owner: SwarmId,
    state: &GameState<'_>,
    desired: &mut HashSet<DesiredIntent>,
    paint_capacity: usize,
    budget: &mut WorkBudget,
) -> Option<u64> {
    let mut chargers = Vec::new();
    let half_extent = Vec2::splat(PlannedKind::Charger.footprint_half_extent());
    for structure in state.structures {
        if !budget.spend(1) {
            return None;
        }
        if structure.owner != owner
            || structure.kind != StructureKind::Charger
            || structure.health == 0
        {
            continue;
        }
        let Some(position) = structure.position else {
            continue;
        };
        let cell = world_to_intent_cell(position);
        if let Some(map) = state.reachability {
            match map.position_is_reachable_with_budget(owner, position, state.grid, &mut || {
                budget.spend(1)
            }) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(()) => return None,
            }
        }
        let supplied = structure.minerals.min(charger_reserve);
        let footprint = footprint_intent_cells(position, half_extent).collect::<Vec<_>>();
        let already_painted = footprint.iter().all(|&cell| {
            state
                .grid
                .cell(cell)
                .is_some_and(|intent| intent.has_owned(IntentKind::Defend, owner))
        });
        chargers.push((
            std::cmp::Reverse((supplied, already_painted)),
            structure.id,
            cell,
            supplied,
            footprint,
        ));
    }
    chargers.sort_by_key(|&(priority, id, ..)| (priority, id));
    let mut key_charger = None;
    let mut kept = 0;
    let mut kept_for_recovery = 0;
    for (_, id, cell, buffer, footprint) in chargers {
        let requires_recovery_paint = buffer < charger_reserve
            && !IntentKind::ALL
                .into_iter()
                .any(|kind| desired.contains(&DesiredIntent { cell, kind }));
        if requires_recovery_paint && kept_for_recovery >= defense.recovery_chargers {
            continue;
        }
        let mut added = Vec::new();
        let supported = footprint.into_iter().all(|cell| {
            let defend = DesiredIntent {
                cell,
                kind: IntentKind::Defend,
            };
            if desired.contains(&defend) {
                return true;
            }
            if desired.len() >= paint_capacity
                || !push_desired(desired, owner, defend, state, true, budget)
            {
                return false;
            }
            added.push(defend);
            true
        });
        if !supported {
            for defend in added {
                desired.remove(&defend);
            }
            continue;
        }
        key_charger.get_or_insert(id);
        kept_for_recovery += usize::from(requires_recovery_paint);
        if desired.len() < paint_capacity {
            push_desired(
                desired,
                owner,
                DesiredIntent {
                    cell,
                    kind: IntentKind::Corridor,
                },
                state,
                true,
                budget,
            );
        }
        kept += 1;
        if kept == defense.charger_limit {
            break;
        }
    }
    key_charger
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wider_frontline_requires_deliveries_and_timely_slots_even_with_a_large_bank() {
        let owner = SwarmId::PLAYER;
        let tuning = crate::tuning::Tuning::default();
        let swarm = SwarmState {
            id: owner,
            home: Vec2::ZERO,
            minerals: 1_000,
            mineral_income_per_second: 20.0,
        };
        let grid = IntentGrid::new(4, 4);
        let mut state = GameState {
            frontline_service: None,
            grid: &grid,
            swarms: std::slice::from_ref(&swarm),
            bots: &[],
            structures: &[],
            build_footprints: &[],
            deposits: &[],
            terrain: &[],
            charge: &tuning.charge,
            reachability: None,
            route_query: None,
            mine_query: None,
            supply: None,
            tick: 0,
            finished: false,
        };
        let baseline = tuning.autonomy.strategy_defender_baseline;
        let estimate = |state: &GameState<'_>| {
            DefenderBudget::estimate(
                &tuning.autonomy,
                owner,
                Some(&swarm),
                state,
                &mut WorkBudget::planning(0),
            )
        };
        assert_eq!(estimate(&state).supported_defenders(4), baseline);
        let economies = BTreeMap::from([(
            owner,
            EconomyObservation {
                delivered_per_second: 10.0,
                ..Default::default()
            },
        )]);
        state.supply = Some(SupplyState {
            economies: &economies,
            logistics: &tuning.logistics,
        });
        let defense = estimate(&state);
        assert_eq!(defense.supported_defenders(0), baseline);
        assert_eq!(defense.supported_defenders(4), 6);

        let mut fast_charge = tuning.charge.clone();
        fast_charge.per_pulse *= 2.0;
        state.charge = &fast_charge;
        assert_eq!(estimate(&state).supported_defenders(4), 8);
    }
}
