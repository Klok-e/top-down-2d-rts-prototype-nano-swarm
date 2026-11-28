use std::collections::{HashMap, HashSet, VecDeque};

use bevy::{ecs::system::SystemParam, prelude::*};
use serde::Serialize;

use crate::{
    nanobot::{
        Cargo, CombatIdentity, HaulerAssignment, HaulerLoading, Health, InteractionRegion,
        LogisticsReservation, Nanobot, NanobotType, OwnerSwarm, PlannedStructure,
        ProductionFacility, SupportCondition, Swarm, SwarmId, SwarmMember, combat_key,
    },
    resources::{ResourceDeposit, ResourceKind, Stockpile, StockpileRole},
};

use super::{BattleRun, RunStatus};

const ONSET_LIMIT: usize = 1_000;

#[derive(Serialize)]
pub(super) struct MineralStarvationOnset {
    index: u64,
    fixed_tick: u64,
    facility: u64,
    swarm: u32,
    hopper_minerals: u32,
    cycle_cost: u32,
    pickup_stock: PickupStock,
    inbound_haulers: InboundHaulers,
}

#[derive(Clone, Copy, Default, Serialize)]
struct PickupStock {
    sources: Stock,
    sinks: Stock,
}

#[derive(Clone, Copy, Default, Serialize)]
struct Stock {
    physical: u64,
    unreserved: u64,
}

#[derive(Default, Serialize)]
struct InboundHaulers {
    to_pickup: u64,
    loading: u64,
    carrying: u64,
    at_facility: u64,
}

struct Shortage {
    facility: Entity,
    owner: SwarmId,
    kind: ResourceKind,
    hopper: u32,
    cost: u32,
    sort_key: u64,
    delivery_region: Option<InteractionRegion>,
}

#[derive(Default)]
pub(super) struct MineralStarvationLog {
    previous_stalls: HashSet<Entity>,
    current_stalls: HashSet<Entity>,
    onsets: VecDeque<MineralStarvationOnset>,
    next_index: u64,
}

impl MineralStarvationLog {
    fn push(&mut self, mut onset: MineralStarvationOnset) {
        onset.index = self.next_index;
        self.next_index += 1;
        if self.onsets.len() == ONSET_LIMIT {
            self.onsets.pop_front();
        }
        self.onsets.push_back(onset);
    }

    pub(super) fn after(
        &self,
        cursor: Option<u64>,
    ) -> impl Iterator<Item = &MineralStarvationOnset> {
        self.onsets
            .iter()
            .filter(move |onset| cursor.is_none_or(|cursor| onset.index > cursor))
    }

    pub(super) fn last_index(&self) -> Option<u64> {
        self.next_index.checked_sub(1)
    }

    pub(super) fn evicted(&self) -> u64 {
        self.next_index - self.onsets.len() as u64
    }

    pub(super) fn omitted_after(&self, cursor: Option<u64>) -> u64 {
        self.evicted()
            .saturating_sub(cursor.map_or(0, |cursor| cursor.saturating_add(1)))
    }
}

#[doc(hidden)]
#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub struct MineralStarvationObservation<'w, 's> {
    run: Option<ResMut<'w, BattleRun>>,
    pending: Local<'s, Vec<Shortage>>,
    facilities: Query<
        'w,
        's,
        (Option<&'static Transform>, Option<&'static CombatIdentity>),
        With<ProductionFacility>,
    >,
    swarms: Query<'w, 's, &'static SwarmId, With<Swarm>>,
    stockpiles: Query<
        'w,
        's,
        (
            Entity,
            &'static Stockpile,
            &'static OwnerSwarm,
            Option<&'static StockpileRole>,
            Option<&'static SupportCondition>,
        ),
        (With<Transform>, Without<PlannedStructure>),
    >,
    pickups: Query<
        'w,
        's,
        (
            Option<&'static ResourceDeposit>,
            Option<&'static Stockpile>,
            Option<&'static SupportCondition>,
        ),
        (
            With<Transform>,
            Or<(With<ResourceDeposit>, With<Stockpile>)>,
        ),
    >,
    reservations: Query<'w, 's, &'static LogisticsReservation>,
    haulers: Query<
        'w,
        's,
        (
            &'static HaulerAssignment,
            &'static NanobotType,
            &'static SwarmMember,
            Option<&'static Health>,
            Option<&'static Cargo>,
            Option<&'static LogisticsReservation>,
            Option<&'static Transform>,
            Has<HaulerLoading>,
        ),
        With<Nanobot>,
    >,
}

impl MineralStarvationObservation<'_, '_> {
    pub(crate) fn mark_stall(
        &mut self,
        facility: Entity,
        owner: SwarmId,
        state: &ProductionFacility,
        cost: u32,
    ) {
        let Some(run) = self
            .run
            .as_deref_mut()
            .filter(|run| run.summary.status == RunStatus::InProgress)
        else {
            return;
        };
        let log = &mut run.mineral_starvation;
        if !log.current_stalls.insert(facility) || log.previous_stalls.contains(&facility) {
            return;
        }
        let (transform, identity) = self.facilities.get(facility).unwrap_or_default();
        self.pending.push(Shortage {
            facility,
            owner,
            kind: state.input_kind,
            hopper: state.input_amount,
            cost,
            sort_key: combat_key(facility, identity),
            delivery_region: transform.map(InteractionRegion::structure),
        });
    }

    pub(crate) fn finish_tick(&mut self) {
        let Some(run) = self
            .run
            .as_deref_mut()
            .filter(|run| run.summary.status == RunStatus::InProgress)
        else {
            return;
        };
        let log = &mut run.mineral_starvation;
        std::mem::swap(&mut log.previous_stalls, &mut log.current_stalls);
        log.current_stalls.clear();
        if self.pending.is_empty() {
            return;
        }

        let mut pickup_stock = self
            .pending
            .iter()
            .map(|shortage| ((shortage.owner, shortage.kind), PickupStock::default()))
            .collect::<HashMap<_, _>>();
        let mut by_facility = self
            .pending
            .iter()
            .map(|shortage| (shortage.facility, (shortage, InboundHaulers::default())))
            .collect::<HashMap<_, _>>();

        let mut source_claims = HashMap::<_, u64>::new();
        for claim in &self.reservations {
            if claim.source_remaining > 0 {
                *source_claims.entry(claim.source).or_default() +=
                    u64::from(claim.source_remaining);
            }
        }
        for (entity, pile, owner, role, condition) in &self.stockpiles {
            if condition.is_some_and(|condition| !condition.is_operational()) {
                continue;
            }
            let Ok(&owner) = self.swarms.get(owner.0) else {
                continue;
            };
            let Some(stock) = pickup_stock.get_mut(&(owner, pile.kind)) else {
                continue;
            };
            let stock = match role.copied().unwrap_or_default() {
                StockpileRole::Source => &mut stock.sources,
                StockpileRole::Sink => &mut stock.sinks,
            };
            let physical = u64::from(pile.amount);
            stock.physical += physical;
            stock.unreserved +=
                physical.saturating_sub(source_claims.get(&entity).copied().unwrap_or_default());
        }
        for (assignment, kind, owner, health, cargo, claim, transform, loading) in &self.haulers {
            let Some((shortage, counts)) = by_facility.get_mut(&assignment.sink) else {
                continue;
            };
            if *kind != NanobotType::Hauler
                || owner.0 != shortage.owner
                || health.is_some_and(|health| health.current == 0)
                || claim.is_some_and(|claim| {
                    claim.destination != assignment.sink
                        || claim.kind != shortage.kind
                        || claim.destination_remaining == 0
                })
                || cargo.is_some_and(|cargo| cargo.kind != shortage.kind)
            {
                continue;
            }
            let can_pick_up = || {
                claim.is_none_or(|claim| {
                    claim.source == assignment.source && claim.source_remaining > 0
                }) && self
                    .pickups
                    .get(assignment.source)
                    .is_ok_and(|(deposit, pile, condition)| {
                        condition.is_none_or(SupportCondition::is_operational)
                            && deposit
                                .map(|deposit| (deposit.kind, deposit.amount))
                                .or_else(|| pile.map(|pile| (pile.kind, pile.amount)))
                                .is_some_and(|(kind, amount)| kind == shortage.kind && amount > 0)
                    })
            };
            if loading && cargo.is_some() && can_pick_up() {
                counts.loading += 1;
            } else if cargo.is_some_and(|cargo| cargo.amount > 0) {
                let at_facility =
                    shortage
                        .delivery_region
                        .zip(transform)
                        .is_some_and(|(region, transform)| {
                            region.contains(transform.translation.truncate())
                        });
                if at_facility {
                    counts.at_facility += 1;
                } else {
                    counts.carrying += 1;
                }
            } else if !loading && cargo.is_none() && can_pick_up() {
                counts.to_pickup += 1;
            }
        }

        let mut onsets: Vec<_> = by_facility.into_values().collect();
        onsets
            .sort_unstable_by_key(|(shortage, _)| (shortage.sort_key, shortage.facility.to_bits()));
        for (shortage, inbound_haulers) in onsets {
            log.push(MineralStarvationOnset {
                index: 0,
                fixed_tick: run.ticks + 1,
                facility: shortage.facility.to_bits(),
                swarm: shortage.owner.0,
                hopper_minerals: shortage.hopper,
                cycle_cost: shortage.cost,
                pickup_stock: pickup_stock[&(shortage.owner, shortage.kind)],
                inbound_haulers,
            });
        }
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_stats_keep_the_latest_thousand_mineral_starvation_onsets_and_report_gaps() {
        let mut log = MineralStarvationLog::default();
        assert_eq!(log.last_index(), None);
        for tick in 1..=1_004 {
            log.push(MineralStarvationOnset {
                index: 0,
                fixed_tick: tick,
                facility: 42,
                swarm: 1,
                hopper_minerals: 0,
                cycle_cost: 40,
                pickup_stock: PickupStock::default(),
                inbound_haulers: InboundHaulers::default(),
            });
        }
        let retained = log.after(None).collect::<Vec<_>>();
        assert_eq!(retained.len(), 1_000);
        assert_eq!(retained[0].index, 4);
        assert_eq!(retained[0].fixed_tick, 5);
        assert_eq!(log.last_index(), Some(1_003));
        assert_eq!(log.evicted(), 4);
        assert_eq!(log.omitted_after(None), 4);
        assert_eq!(log.omitted_after(Some(1)), 2);
        assert_eq!(log.omitted_after(Some(3)), 0);
        assert_eq!(log.omitted_after(Some(u64::MAX)), 0);
        assert_eq!(
            log.after(Some(1_001))
                .map(|onset| onset.index)
                .collect::<Vec<_>>(),
            [1_002, 1_003]
        );
        assert!(log.after(Some(1_003)).next().is_none());
        assert!(log.after(Some(u64::MAX)).next().is_none());
    }
}
