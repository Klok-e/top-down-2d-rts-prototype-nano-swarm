//! End-of-tick Swarm Elimination and permanent match outcomes. A swarm that
//! holds no cell is eliminated; its structures and Nanobots do not save it. So
//! is a swarm that had Nanobots and has none left, with no operational
//! Production Facility building one or holding the minerals to begin a Worker:
//! it cannot recover.

use bevy::prelude::*;
use std::collections::BTreeSet;

use super::{
    Health, HeldGround, Nanobot, NanobotType, OwnerSwarm, ProductionFacility, SupportCondition,
    Swarm, SwarmId, SwarmMember, nanobot_death_cleanup_system,
};
use crate::tuning::Tuning;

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

/// The swarms that have had a living Nanobot. A swarm that never had one, as
/// in a fixture that starts with structures only, cannot be left without.
#[derive(Debug, Default, Resource)]
pub struct SwarmsThatHadNanobots(BTreeSet<SwarmId>);

#[allow(clippy::type_complexity)]
fn detect_swarm_elimination(
    (swarms, nanobots, facilities): (
        Query<(Entity, &SwarmId), With<Swarm>>,
        Query<(&SwarmMember, Option<&Health>), With<Nanobot>>,
        Query<(&ProductionFacility, &OwnerSwarm, Option<&SupportCondition>)>,
    ),
    ground: Res<HeldGround>,
    tuning: Res<Tuning>,
    mut had_nanobots: ResMut<SwarmsThatHadNanobots>,
    mut state: ResMut<SwarmEliminationState>,
    mut outcome: ResMut<MatchOutcome>,
) {
    state.eliminated.clear();
    let mut with_nanobots = BTreeSet::new();
    for (member, health) in &nanobots {
        if health.is_none_or(|health| health.current > 0) {
            with_nanobots.insert(member.0);
        }
    }
    had_nanobots.0.extend(&with_nanobots);
    let worker = tuning.production.cycle_cost(NanobotType::Worker);
    let mut living = 0;
    let mut participating = 0;
    let mut winner = None;
    for (entity, id) in &swarms {
        participating += 1;
        let can_recover = with_nanobots.contains(id)
            || !had_nanobots.0.contains(id)
            || facilities.iter().any(|(facility, owner, condition)| {
                owner.0 == entity
                    && condition.is_none_or(SupportCondition::is_operational)
                    && (facility.current_target.is_some() || facility.input_amount >= worker)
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
            .init_resource::<SwarmEliminationState>()
            .init_resource::<SwarmsThatHadNanobots>()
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
