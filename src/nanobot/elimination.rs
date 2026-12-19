//! End-of-tick Swarm Elimination and permanent match outcomes. A swarm that
//! holds no cell is eliminated; its structures and Nanobots do not save it. So
//! is a swarm that had Workers and has none left, with no operational
//! Production Facility making one, holding the minerals to begin one or able
//! to be brought them by a Hauler: it cannot recover.

use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Cargo, Health, HeldGround, Nanobot, NanobotType, OwnerSwarm, ProductionFacility,
    SupportCondition, Swarm, SwarmId, SwarmMember, nanobot_death_cleanup_system,
};
use crate::{
    resources::{ResourceKind, Stockpile},
    tuning::Tuning,
};

/// Current elimination set for all participating swarms.
#[derive(Debug, Default, Resource, Clone, PartialEq, Eq)]
pub struct SwarmEliminationState {
    pub eliminated: BTreeSet<SwarmId>,
}

impl SwarmEliminationState {
    pub fn is_eliminated(&self, id: SwarmId) -> bool {
        self.eliminated.contains(&id)
    }
}

/// The first terminal result remains permanent even if simulation continues.
#[derive(Debug, Default, Resource, Clone, Copy, PartialEq, Eq)]
pub enum MatchOutcome {
    #[default]
    InProgress,
    Winner(SwarmId),
    Draw,
}

/// The swarms that have had a living Worker. A swarm that never had one, as
/// in a fixture that starts with structures or Defenders only, cannot be left
/// without one.
#[derive(Debug, Default, Resource)]
pub struct SwarmsThatHadWorkers(BTreeSet<SwarmId>);

#[allow(clippy::type_complexity)]
fn detect_swarm_elimination(
    (swarms, nanobots, (facilities, stockpiles)): (
        Query<(Entity, &SwarmId), With<Swarm>>,
        Query<(&SwarmMember, &NanobotType, Option<&Health>, Option<&Cargo>), With<Nanobot>>,
        (
            Query<(&ProductionFacility, &OwnerSwarm, Option<&SupportCondition>)>,
            Query<(&Stockpile, &OwnerSwarm, Option<&SupportCondition>)>,
        ),
    ),
    ground: Res<HeldGround>,
    tuning: Res<Tuning>,
    mut had_workers: ResMut<SwarmsThatHadWorkers>,
    mut state: ResMut<SwarmEliminationState>,
    mut outcome: ResMut<MatchOutcome>,
) {
    state.eliminated.clear();
    let (mut with_workers, mut with_haulers) = (BTreeSet::new(), BTreeSet::new());
    // Minerals the swarm's Haulers carry: on their way to a Stockpile or a
    // facility, they are still the swarm's way to fund a Worker.
    let mut in_transit = BTreeMap::<SwarmId, u32>::new();
    for (member, kind, health, cargo) in &nanobots {
        if health.is_none_or(|health| health.current > 0) {
            match kind {
                NanobotType::Worker => with_workers.insert(member.0),
                NanobotType::Hauler => {
                    if let Some(cargo) = cargo.filter(|cargo| cargo.kind == ResourceKind::Minerals)
                    {
                        *in_transit.entry(member.0).or_default() += cargo.amount;
                    }
                    with_haulers.insert(member.0)
                }
                NanobotType::Defender => false,
            };
        }
    }
    had_workers.0.extend(&with_workers);
    let worker = tuning.production.cycle_cost(NanobotType::Worker);
    let mut living = 0;
    let mut participating = 0;
    let mut winner = None;
    for (entity, id) in &swarms {
        participating += 1;
        // A swarm with a Worker can build; one without needs a facility that
        // is making a Worker, holds the minerals for one, or can be brought
        // them: minerals in its Stockpile and a Hauler to carry them.
        // The swarm's Stockpiles and its Haulers' cargo together: a Hauler
        // carries from every Stockpile.
        let stock = stockpiles
            .iter()
            .filter(|(stockpile, owner, condition)| {
                owner.0 == entity
                    && stockpile.kind == ResourceKind::Minerals
                    && condition.is_none_or(SupportCondition::is_operational)
            })
            .fold(0u32, |total, (stockpile, ..)| {
                total.saturating_add(stockpile.amount)
            })
            .saturating_add(in_transit.get(id).copied().unwrap_or_default());
        let hauler = with_haulers.contains(id);
        let can_recover = with_workers.contains(id)
            || !had_workers.0.contains(id)
            || facilities.iter().any(|(facility, owner, condition)| {
                owner.0 == entity
                    && condition.is_none_or(SupportCondition::is_operational)
                    && (facility.current_target == Some(NanobotType::Worker)
                        || facility.input_amount >= worker
                        // What stands in its input and what a Hauler can bring
                        // to it together.
                        || (hauler && facility.input_amount.saturating_add(stock) >= worker))
            });
        if ground.holds_any(*id) && can_recover {
            living += 1;
            winner = Some(*id);
        } else {
            state.eliminated.insert(*id);
        }
    }
    if *outcome == MatchOutcome::InProgress {
        *outcome = if participating < 2 || living > 1 {
            MatchOutcome::InProgress
        } else if living == 1 {
            MatchOutcome::Winner(winner.expect("living swarm has an id"))
        } else {
            MatchOutcome::Draw
        };
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SwarmEliminationSet;

pub struct SwarmEliminationPlugin;

impl Plugin for SwarmEliminationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeldGround>()
            .init_resource::<super::held_ground::GroundCache>()
            .init_resource::<SwarmEliminationState>()
            .init_resource::<SwarmsThatHadWorkers>()
            .init_resource::<Tuning>()
            .init_resource::<MatchOutcome>()
            .init_resource::<crate::session::SessionRules>()
            .add_systems(
                FixedLast,
                detect_swarm_elimination
                    .in_set(SwarmEliminationSet)
                    // Statistics after this set must include the tick's deaths.
                    .after(nanobot_death_cleanup_system)
                    .run_if(outcomes_enabled),
            );
    }
}

fn outcomes_enabled(rules: Res<crate::session::SessionRules>) -> bool {
    rules.outcomes.enabled()
}
