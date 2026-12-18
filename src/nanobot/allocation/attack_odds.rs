//! What an Attack at a cell would meet, counted one way for the scripted plan,
//! the player's targeting line and agent control.

use std::collections::HashMap;

use bevy::prelude::{IVec2, Transform};

use super::{Attacks, Strongholds};
use crate::nanobot::{Health, NanobotType, SwarmId, SwarmMember, world_to_cell};

/// The margin over an even fight that the scripted plan keeps: the multiple
/// the Held Ground buff gives a Defender on its own live ground, times this.
/// The player's verdict shows the margin as the line between an even fight and
/// a good one.
pub const ATTACK_ODDS_MARGIN: f64 = 1.25;

/// The most characters of the targeting line before it shortens: the
/// width of the prompt's panel.
pub const LINE_WIDTH: usize = 78;

/// The hostile Defenders within `reach` Claim Grid cells of `cell`, by the
/// larger of the row and column distance: the ones that will answer a Threat
/// there. `hostiles` gives each cell that holds some with its count.
pub fn hostile_defenders_near(
    cell: IVec2,
    reach: u32,
    hostiles: impl IntoIterator<Item = (IVec2, u32)>,
) -> u32 {
    hostiles
        .into_iter()
        .filter(|&(at, _)| {
            let apart = (at - cell).abs();
            apart.x.max(apart.y) as u32 <= reach
        })
        .map(|(_, count)| count)
        .sum()
}

/// The living Defenders that do not belong to `owner`, by the cell each stands
/// in: Wave members and Skirmish Party members count where they stand.
pub fn hostile_defender_cells<'a>(
    owner: SwarmId,
    nanobots: impl IntoIterator<
        Item = (
            &'a NanobotType,
            &'a SwarmMember,
            &'a Transform,
            Option<&'a Health>,
        ),
    >,
) -> Vec<(IVec2, u32)> {
    let mut cells = HashMap::<IVec2, u32>::new();
    for (kind, member, transform, health) in nanobots {
        if *kind == NanobotType::Defender
            && member.0 != owner
            && health.is_none_or(|health| health.current > 0)
        {
            *cells
                .entry(world_to_cell(transform.translation.truncate()))
                .or_default() += 1;
        }
    }
    cells.into_iter().collect()
}

/// How an Attack would fare against what stands near its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The Wave reaches the plan's odds: the multiple times the margin.
    Good,
    /// The Wave reaches the multiple but not the margin.
    Even,
    /// The Wave is smaller than an even fight on the defenders' own ground.
    Poor,
}

/// The numbers an Attack's order is judged by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackOdds {
    /// Defenders standing in the Stronghold now, which the order would take.
    pub set_out: u32,
    /// Defenders it has called that are still walking to it.
    pub walking: u32,
    /// Hostile Defenders within the reach of the target, or `None` when the
    /// player cannot see them.
    pub hostile: Option<u32>,
    /// Attackers an even fight against them takes: the multiple times them.
    pub needed: u32,
    pub verdict: Option<Verdict>,
}

impl AttackOdds {
    /// `multiple` is what the Held Ground buff makes a Defender on its own live
    /// ground worth in a fight.
    pub fn new(set_out: u32, walking: u32, hostile: Option<u32>, multiple: f64) -> Self {
        let needed = hostile.map_or(0, |hostile| (multiple * f64::from(hostile)).ceil() as u32);
        let verdict = hostile.map(|hostile| {
            if set_out < needed {
                Verdict::Poor
            } else if f64::from(set_out) < multiple * ATTACK_ODDS_MARGIN * f64::from(hostile) {
                Verdict::Even
            } else {
                Verdict::Good
            }
        });
        Self {
            set_out,
            walking,
            hostile,
            needed,
            verdict,
        }
    }

    /// The line of the targeting mode: for example
    /// `Attack 14,6: 42 set out (8 walking) against 18 nearby: good odds`.
    /// A line wider than [`LINE_WIDTH`] shortens the walkers' clause to
    /// `(+8)`, the one part it can spare.
    pub fn line(&self, target: IVec2) -> String {
        let full = self.line_with(target, format!(" ({} walking)", self.walking));
        if full.chars().count() <= LINE_WIDTH {
            return full;
        }
        self.line_with(target, format!(" (+{})", self.walking))
    }

    fn line_with(&self, target: IVec2, walking: String) -> String {
        let walking = if self.walking > 0 {
            walking
        } else {
            String::new()
        };
        let hostile = self
            .hostile
            .map_or_else(|| "?".to_string(), |hostile| hostile.to_string());
        let verdict = match self.verdict {
            Some(Verdict::Good) => ": good odds".to_string(),
            Some(Verdict::Even) => ": even".to_string(),
            Some(Verdict::Poor) => format!(": poor odds: {} needed", self.needed),
            None => String::new(),
        };
        format!(
            "Attack {},{}: {} set out{walking} against {hostile} nearby{verdict}",
            target.x, target.y, self.set_out
        )
    }
}

impl Attacks {
    /// The Defenders an order from `swarm`'s Stronghold in `from` would take
    /// now, and those it has called that are still walking to it: those out in
    /// its Wave are neither.
    pub fn crowd(
        &self,
        strongholds: &Strongholds,
        swarm: SwarmId,
        from: IVec2,
    ) -> Option<(u32, u32)> {
        let stronghold = strongholds.get(swarm, from)?;
        let out = self.get(swarm, from).map_or(0, |attack| attack.alive);
        Some((
            stronghold.standing,
            stronghold.called.saturating_sub(stronghold.standing + out),
        ))
    }
}

#[cfg(test)]
mod tests {
    use bevy::prelude::Vec2;

    use super::*;
    use crate::{
        nanobot::{SwarmMember, defender_strength_multiplier},
        tuning::Tuning,
    };

    const HOME: IVec2 = IVec2::new(2, 5);
    const TARGET: IVec2 = IVec2::new(5, 5);

    #[test]
    fn hostiles_count_within_the_reach_by_the_larger_of_the_row_and_column_distance() {
        let hostiles = [
            (TARGET, 4),
            // Three cells east and three north: the corner of the reach.
            (IVec2::new(8, 8), 1),
            (IVec2::new(8, 5), 3),
            (IVec2::new(5, 2), 5),
            // Four cells away in either axis: outside.
            (IVec2::new(9, 5), 2),
            (IVec2::new(5, 9), 7),
            (IVec2::new(9, 9), 11),
        ];
        assert_eq!(hostile_defenders_near(TARGET, 3, hostiles), 13);
        assert_eq!(hostile_defenders_near(TARGET, 2, hostiles), 4);
        assert_eq!(hostile_defenders_near(TARGET, 0, hostiles), 4);
        assert_eq!(hostile_defenders_near(TARGET, 3, []), 0);
    }

    fn defender_at(
        cell: IVec2,
        swarm: u32,
        health: u32,
    ) -> (NanobotType, SwarmMember, Transform, Health) {
        let at = (cell.as_vec2() + Vec2::splat(0.5)) * crate::ZONE_BLOCK_SIZE;
        (
            NanobotType::Defender,
            SwarmMember(SwarmId(swarm)),
            Transform::from_translation(at.extend(0.0)),
            Health {
                current: health,
                max: 10,
            },
        )
    }

    #[test]
    fn hostile_cells_hold_the_living_defenders_of_other_swarms_where_they_stand() {
        let mut worker = defender_at(TARGET, 1, 10);
        worker.0 = NanobotType::Worker;
        let nanobots = [
            defender_at(TARGET, 1, 10),
            // A Wave member and a Skirmish Party member count where they
            // stand, as any other Defender does.
            defender_at(TARGET, 1, 10),
            defender_at(IVec2::new(6, 5), 1, 10),
            defender_at(IVec2::new(6, 5), 2, 10),
            // Not counted: the owner's own, a dead one and a Worker.
            defender_at(TARGET, 0, 10),
            defender_at(TARGET, 1, 0),
            worker,
        ];
        let mut cells = hostile_defender_cells(
            SwarmId(0),
            nanobots
                .iter()
                .map(|(kind, member, transform, health)| (kind, member, transform, Some(health))),
        );
        cells.sort_by_key(|(cell, _)| (cell.y, cell.x));
        assert_eq!(cells, [(TARGET, 2), (IVec2::new(6, 5), 2)]);
    }

    #[test]
    fn the_even_fight_multiple_is_the_default_held_ground_buff() {
        let tuning = Tuning::default();
        assert_eq!(defender_strength_multiplier(true, &tuning), 1.875);
    }

    fn verdict(set_out: u32, hostile: u32) -> (Option<Verdict>, u32) {
        let odds = AttackOdds::new(set_out, 0, Some(hostile), 1.875);
        (odds.verdict, odds.needed)
    }

    #[test]
    fn the_verdict_changes_where_the_wave_reaches_an_even_fight_and_the_plans_odds() {
        // Eighteen defenders: an even fight takes 33.75, so 34; the plan's
        // odds are 33.75 times 1.25, 42.1875.
        assert_eq!(verdict(33, 18), (Some(Verdict::Poor), 34));
        assert_eq!(verdict(34, 18), (Some(Verdict::Even), 34));
        assert_eq!(verdict(42, 18), (Some(Verdict::Even), 34));
        assert_eq!(verdict(43, 18), (Some(Verdict::Good), 34));
        // Eight: exactly 15 is an even fight; the plan's odds are exactly 18.75.
        assert_eq!(verdict(14, 8), (Some(Verdict::Poor), 15));
        assert_eq!(verdict(15, 8), (Some(Verdict::Even), 15));
        assert_eq!(verdict(18, 8), (Some(Verdict::Even), 15));
        assert_eq!(verdict(19, 8), (Some(Verdict::Good), 15));
        // Nobody to meet is always good; nobody known is no verdict.
        assert_eq!(verdict(0, 0), (Some(Verdict::Good), 0));
        assert_eq!(AttackOdds::new(9, 0, None, 1.875).verdict, None);
    }

    #[test]
    fn the_line_names_the_target_the_wave_the_walkers_the_hostiles_and_the_verdict() {
        let target = IVec2::new(14, 6);
        let line = |set_out, walking, hostile| {
            AttackOdds::new(set_out, walking, hostile, 1.875).line(target)
        };
        assert_eq!(
            line(43, 8, Some(18)),
            "Attack 14,6: 43 set out (8 walking) against 18 nearby: good odds"
        );
        assert_eq!(
            line(36, 0, Some(18)),
            "Attack 14,6: 36 set out against 18 nearby: even"
        );
        assert_eq!(
            line(20, 3, Some(18)),
            "Attack 14,6: 20 set out (3 walking) against 18 nearby: poor odds: 34 needed"
        );
        // Three-digit counts do not fit: the walkers shorten to a plus.
        assert_eq!(
            line(999, 999, Some(999)),
            "Attack 14,6: 999 set out (+999) against 999 nearby: poor odds: 1874 needed"
        );
        // The branch the Fog of War would take: the hostiles are not seen.
        assert_eq!(
            line(20, 0, None),
            "Attack 14,6: 20 set out against ? nearby"
        );
    }

    #[test]
    fn the_crowd_is_those_standing_and_those_called_but_neither_standing_nor_out() {
        let ground =
            crate::nanobot::HeldGround::from_holders([(HOME, SwarmId(0)), (TARGET, SwarmId(1))]);
        let mut strongholds = Strongholds::default();
        strongholds.set(&ground, SwarmId(0), HOME, 50).unwrap();
        let strongholds = strongholds.with_counts(SwarmId(0), HOME, 50, 42);
        let none = Attacks::default();
        assert_eq!(none.crowd(&strongholds, SwarmId(0), HOME), Some((42, 8)));
        // Ten of the called are out in the Wave: they are no longer walking.
        let out = Attacks::with_attack(SwarmId(0), HOME, TARGET, 10, 10);
        assert_eq!(out.crowd(&strongholds, SwarmId(0), HOME), Some((42, 0)));
        assert_eq!(none.crowd(&strongholds, SwarmId(0), TARGET), None);
    }
}
