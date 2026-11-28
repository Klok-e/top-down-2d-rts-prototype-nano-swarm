use super::{lifecycle::WorkBudget, materialize::world_to_intent_cell, *};

const MINIMUM_CHARGED_DEFENDERS: usize = 2;
const MINIMUM_FORCE_STRENGTH: f32 = 1.5;
const FORCE_ADVANTAGE: f32 = 1.15;

#[derive(Default)]
pub(super) struct RaidForces<'a> {
    launch_strength: f32,
    friendly: Vec<(&'a BotState, f32)>,
    hostile: Vec<(&'a BotState, f32)>,
}

#[derive(Default)]
pub(super) struct EdgeForce<'a> {
    pub(super) fighters: Vec<&'a BotState>,
    pub(super) arrived: bool,
    pub(super) strength: f32,
}

impl EdgeForce<'_> {
    pub(super) fn required_strength(opposition: f32) -> f32 {
        if opposition > 0.0 {
            MINIMUM_FORCE_STRENGTH.max(opposition * FORCE_ADVANTAGE)
        } else {
            1.0
        }
    }

    pub(super) fn can_fight(&self, required: f32) -> bool {
        self.strength >= required
            && (required <= 1.0 || self.fighters.len() >= MINIMUM_CHARGED_DEFENDERS)
    }
}

impl<'a> RaidForces<'a> {
    pub(super) fn observe(owner: SwarmId, state: &GameState<'a>, budget: &mut WorkBudget) -> Self {
        let mut forces = Self::default();
        for bot in state.bots {
            if !budget.spend(1) {
                break;
            }
            if bot.kind != NanobotType::Defender || bot.health == 0 || !bot.position.is_finite() {
                continue;
            }
            let strength = fighter_strength(bot, state.charge);
            if bot.owner == owner {
                if bot.charge > state.charge.low_threshold
                    && strength > 0.0
                    && bot.defender_duty != DefenderDuty::Unavailable
                {
                    forces.launch_strength += strength;
                    forces.friendly.push((bot, strength));
                }
            } else if strength > 0.0 {
                forces.hostile.push((bot, strength));
            }
        }
        forces
    }
    pub(super) fn can_launch(&self) -> bool {
        self.friendly.len() >= MINIMUM_CHARGED_DEFENDERS
            && self.launch_strength >= MINIMUM_FORCE_STRENGTH
    }

    pub(super) fn at_edge(
        &self,
        ground: Vec2,
        coverage: &HashSet<IVec2>,
        owner: SwarmId,
        state: &GameState<'_>,
        budget: &mut WorkBudget,
    ) -> Option<EdgeForce<'a>> {
        let edge = world_to_intent_cell(ground);
        let mut local = EdgeForce::default();
        for &(bot, strength) in &self.friendly {
            if !budget.spend(1) {
                return None;
            }
            let cell = world_to_intent_cell(bot.position);
            if (cell - edge).abs().max_element() > 1 {
                continue;
            }
            let elsewhere = match bot.defender_duty {
                DefenderDuty::StagingAt(cell) => !coverage.is_empty() && !coverage.contains(&cell),
                DefenderDuty::RespondingTo(position) => {
                    (world_to_intent_cell(position) - edge).abs().max_element() > 1
                }
                _ => false,
            };
            if elsewhere
                || !state
                    .terrain
                    .iter()
                    .all(|rock| budget.spend(1) && rock.segment_clear(bot.position, ground))
            {
                continue;
            }
            local.arrived |= cell == edge
                && (coverage.is_empty()
                    || state
                        .grid
                        .cell(cell)
                        .is_some_and(|c| c.has_owned(IntentKind::Defend, owner)));
            local.strength += strength;
            local.fighters.push(bot);
        }
        Some(local)
    }

    pub(super) fn opposition(
        &self,
        start: Vec2,
        end: Vec2,
        budget: &mut WorkBudget,
    ) -> Option<f32> {
        let approach = end - start;
        let length_squared = approach.length_squared();
        let mut strength = 0.0;
        for &(bot, hostile) in &self.hostile {
            if !budget.spend(1) {
                return None;
            }
            let fraction = if length_squared > 0.0 {
                ((bot.position - start).dot(approach) / length_squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if bot.position.distance_squared(start + approach * fraction)
                <= crate::ZONE_BLOCK_SIZE.powi(2)
            {
                strength += hostile;
            }
        }
        Some(strength)
    }
}

pub(super) fn fighter_strength(bot: &BotState, charge: &crate::tuning::ChargeTuning) -> f32 {
    let health = bot.health.min(bot.max_health) as f32 / bot.max_health.max(1) as f32;
    health * crate::nanobot::charge_strength_multiplier(bot.charge, charge)
}
