//! End-of-tick Swarm Elimination and permanent match outcomes. A swarm that
//! holds no cell is eliminated; its structures and Nanobots do not save it.

use bevy::prelude::*;
use std::collections::BTreeSet;

use super::{HeldGround, Swarm, SwarmId, nanobot_death_cleanup_system};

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

fn detect_swarm_elimination(
    swarms: Query<&SwarmId, With<Swarm>>,
    ground: Res<HeldGround>,
    mut state: ResMut<SwarmEliminationState>,
    mut outcome: ResMut<MatchOutcome>,
) {
    state.eliminated.clear();
    let mut living = 0;
    let mut participating = 0;
    let mut winner = None;
    for id in &swarms {
        participating += 1;
        if ground.holds_any(*id) {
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
