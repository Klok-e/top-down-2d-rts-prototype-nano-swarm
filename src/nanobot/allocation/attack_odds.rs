//! What an Attack at a cell would meet, counted one way for the scripted plan,
//! the player's targeting line and agent control.

use bevy::prelude::IVec2;

use super::{Attacks, ResponsePost, Strongholds, ThreatResponderItem};
use crate::{nanobot::SwarmId, tuning::Tuning};

/// The margin over an even fight that the scripted plan keeps: the multiple
/// the Held Ground buff gives a Defender on its own live ground, times this.
/// The player's verdict shows the margin as the line between an even fight and
/// a good one.
pub const ATTACK_ODDS_MARGIN: f64 = 1.25;

/// The most characters of the targeting line before it shortens: the
/// width of the prompt's panel.
pub const LINE_WIDTH: usize = 78;

/// A Defender of another swarm as the Threat response sees it: where it
/// stands, where it answers from and whether it may answer now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostileDefender {
    pub cell: IVec2,
    pub post: ResponsePost,
    pub available: bool,
}

impl HostileDefender {
    /// Whether it meets an Attack at `target`: it stands in the cell, or the
    /// Threat response would send it there from its post. Members of a Wave
    /// or a Skirmish Party answer only their own cell, which is the first
    /// case; Defenders in a Rout, committed or returning are the first case
    /// only too.
    pub fn meets(&self, target: IVec2) -> bool {
        self.cell == target || (self.available && self.post.answers_from_post(target))
    }
}

/// The hostile Defenders an Attack at `target` would meet.
pub fn hostile_defenders_near(target: IVec2, hostiles: &[HostileDefender]) -> u32 {
    hostiles
        .iter()
        .filter(|hostile| hostile.meets(target))
        .count() as u32
}

/// The living Defenders that do not belong to `owner`.
pub fn hostile_defenders<'a>(
    owner: SwarmId,
    tuning: &Tuning,
    responders: impl IntoIterator<Item = ThreatResponderItem<'a, 'a>>,
) -> Vec<HostileDefender> {
    responders
        .into_iter()
        .filter(|responder| responder.is_living_defender() && responder.swarm() != owner)
        .map(|responder| HostileDefender {
            cell: responder.cell(),
            post: responder.post(tuning),
            available: responder.may_answer(),
        })
        .collect()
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
    /// Hostile Defenders the Attack would meet.
    pub hostile: u32,
    /// Attackers an even fight against them takes: the multiple times them.
    pub needed: u32,
    pub verdict: Verdict,
}

impl AttackOdds {
    /// `multiple` is what the Held Ground buff makes a Defender on its own live
    /// ground worth in a fight.
    pub fn new(set_out: u32, walking: u32, hostile: u32, multiple: f64) -> Self {
        let needed = (multiple * f64::from(hostile)).ceil() as u32;
        let verdict = if set_out < needed {
            Verdict::Poor
        } else if f64::from(set_out) < multiple * ATTACK_ODDS_MARGIN * f64::from(hostile) {
            Verdict::Even
        } else {
            Verdict::Good
        };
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
        let verdict = match self.verdict {
            Verdict::Good => ": good odds".to_string(),
            Verdict::Even => ": even".to_string(),
            Verdict::Poor => format!(": poor odds: {} needed", self.needed),
        };
        format!(
            "Attack {},{}: {} set out{walking} against {} nearby{verdict}",
            target.x, target.y, self.set_out, self.hostile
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
    use bevy::prelude::{Transform, Vec2, With, World};

    use super::*;
    use crate::{
        nanobot::{
            Commitment, GarrisonPost, Health, Nanobot, NanobotType, SkirmishMember,
            StrongholdMember, SwarmMember, ThreatResponder, WaveMember,
            defender_strength_multiplier, may_answer_threats,
        },
        tuning::Tuning,
    };

    const HOME: IVec2 = IVec2::new(2, 5);
    const TARGET: IVec2 = IVec2::new(5, 5);

    fn posted(post: IVec2, reach: Option<u32>) -> HostileDefender {
        HostileDefender {
            cell: post,
            post: ResponsePost::at(post, reach),
            available: true,
        }
    }

    #[test]
    fn hostiles_count_from_their_posts_within_the_reach_by_the_larger_of_the_row_and_column_distance()
     {
        let at = |post: IVec2, count: usize| vec![posted(post, Some(3)); count];
        let hostiles = [
            at(TARGET, 4),
            // Three cells east and three north: the corner of the reach.
            at(IVec2::new(8, 8), 1),
            at(IVec2::new(8, 5), 3),
            at(IVec2::new(5, 2), 5),
            // Four cells away in either axis: outside.
            at(IVec2::new(9, 5), 2),
            at(IVec2::new(5, 9), 7),
            at(IVec2::new(9, 9), 11),
        ]
        .concat();
        assert_eq!(hostile_defenders_near(TARGET, &hostiles), 13);
        assert_eq!(hostile_defenders_near(TARGET, &[]), 0);
    }

    #[test]
    fn a_defender_standing_in_the_target_counts_whatever_it_is_doing_and_one_that_cannot_answer_does_not_elsewhere()
     {
        let far = IVec2::new(20, 20);
        // Posted far away, in a Rout, standing in the target: counts.
        let routing = HostileDefender {
            cell: TARGET,
            post: ResponsePost::at(far, Some(3)),
            available: false,
        };
        assert!(routing.meets(TARGET));
        // The same Defender posted beside the target but in a Rout, standing
        // outside it: it does not answer.
        let routing_beside = HostileDefender {
            cell: far,
            post: ResponsePost::at(TARGET + IVec2::X, Some(3)),
            available: false,
        };
        assert!(!routing_beside.meets(TARGET));
        // A member of a Wave or party has no reach: it meets only its own
        // cell, though its post is beside the target.
        let wave = HostileDefender {
            cell: far,
            post: ResponsePost::at(TARGET + IVec2::X, None),
            available: true,
        };
        assert!(!wave.meets(TARGET));
        assert!(
            HostileDefender {
                cell: TARGET,
                ..wave
            }
            .meets(TARGET)
        );
        // A Defender posted beside the target but standing far off answers.
        assert!(posted(TARGET + IVec2::X, Some(3)).meets(TARGET));
    }

    #[test]
    fn a_defender_may_answer_only_when_alive_idle_out_of_a_rout_and_not_returning() {
        let health = |current| Health { current, max: 10 };
        let returning = WaveMember {
            stronghold: HOME,
            returning_to: Some(HOME),
        };
        let out = WaveMember {
            stronghold: HOME,
            returning_to: None,
        };
        let idle = Commitment::Idle;
        assert!(may_answer_threats(Some(&health(5)), &idle, false, None));
        assert!(may_answer_threats(None, &idle, false, Some(&out)));
        assert!(!may_answer_threats(Some(&health(0)), &idle, false, None));
        assert!(!may_answer_threats(Some(&health(5)), &idle, true, None));
        assert!(!may_answer_threats(
            Some(&health(5)),
            &Commitment::Carrying,
            false,
            None
        ));
        assert!(!may_answer_threats(
            Some(&health(5)),
            &idle,
            false,
            Some(&returning)
        ));
    }

    #[test]
    fn the_count_reads_each_defenders_post_and_role_from_its_components() {
        let mut world = World::new();
        let tuning = Tuning::default();
        let cell_of = |cell: IVec2| {
            Transform::from_translation(
                ((cell.as_vec2() + Vec2::splat(0.5)) * crate::ZONE_BLOCK_SIZE).extend(0.0),
            )
        };
        let far = IVec2::new(30, 30);
        let beside = TARGET + IVec2::new(2, 1);
        let enemy = SwarmId(1);
        let spawn = |world: &mut World, swarm: SwarmId, at: IVec2| {
            world
                .spawn((
                    Nanobot {},
                    NanobotType::Defender,
                    Commitment::Idle,
                    Health {
                        current: 10,
                        max: 10,
                    },
                    SwarmMember(swarm),
                    cell_of(at),
                ))
                .id()
        };
        // Counted: one posted to a Garrison beside the target, standing
        // elsewhere; one called by a Stronghold beside it; one standing in
        // the target without a post.
        let garrisoned = spawn(&mut world, enemy, far);
        world
            .entity_mut(garrisoned)
            .insert(GarrisonPost { cell: beside });
        let called = spawn(&mut world, enemy, far);
        world
            .entity_mut(called)
            .insert(StrongholdMember { cell: beside });
        spawn(&mut world, enemy, TARGET);
        // A Wave member standing in the target meets it too.
        let in_wave = spawn(&mut world, enemy, TARGET);
        world.entity_mut(in_wave).insert(WaveMember {
            stronghold: far,
            returning_to: None,
        });
        // One with no post answers from the cell it stands in: beside the
        // target it counts, far away it does not.
        spawn(&mut world, enemy, beside);
        spawn(&mut world, enemy, far);
        // Not counted: a Wave member and a party member beside it; a
        // committed Defender posted beside it; a returning one; a dead one; one
        // of the owner's; a Worker.
        let wave = spawn(&mut world, enemy, beside);
        world.entity_mut(wave).insert(WaveMember {
            stronghold: far,
            returning_to: None,
        });
        let party = spawn(&mut world, enemy, beside);
        world.entity_mut(party).insert((
            StrongholdMember { cell: beside },
            SkirmishMember {
                front: far,
                target: far,
            },
        ));
        let committed = spawn(&mut world, enemy, far);
        world
            .entity_mut(committed)
            .insert((GarrisonPost { cell: beside }, Commitment::Working));
        let returning = spawn(&mut world, enemy, beside);
        world.entity_mut(returning).insert(WaveMember {
            stronghold: far,
            returning_to: Some(far),
        });
        let dead = spawn(&mut world, enemy, TARGET);
        world.entity_mut(dead).insert(Health {
            current: 0,
            max: 10,
        });
        spawn(&mut world, SwarmId(0), TARGET);
        let worker = spawn(&mut world, enemy, TARGET);
        world.entity_mut(worker).insert(NanobotType::Worker);

        let mut responders = world.query_filtered::<ThreatResponder, With<Nanobot>>();
        let hostiles = hostile_defenders(SwarmId(0), &tuning, responders.iter(&world));
        assert_eq!(hostile_defenders_near(TARGET, &hostiles), 5);
        // Cells away from them nothing is met but what stands there.
        assert_eq!(hostile_defenders_near(far, &hostiles), 4);
    }

    #[test]
    fn the_even_fight_multiple_is_the_default_held_ground_buff() {
        let tuning = Tuning::default();
        assert_eq!(defender_strength_multiplier(true, &tuning), 1.875);
    }

    fn verdict(set_out: u32, hostile: u32) -> (Verdict, u32) {
        let odds = AttackOdds::new(set_out, 0, hostile, 1.875);
        (odds.verdict, odds.needed)
    }

    #[test]
    fn the_verdict_changes_where_the_wave_reaches_an_even_fight_and_the_plans_odds() {
        // Eighteen defenders: an even fight takes 33.75, so 34; the plan's
        // odds are 33.75 times 1.25, 42.1875.
        assert_eq!(verdict(33, 18), (Verdict::Poor, 34));
        assert_eq!(verdict(34, 18), (Verdict::Even, 34));
        assert_eq!(verdict(42, 18), (Verdict::Even, 34));
        assert_eq!(verdict(43, 18), (Verdict::Good, 34));
        // Eight: exactly 15 is an even fight; the plan's odds are exactly 18.75.
        assert_eq!(verdict(14, 8), (Verdict::Poor, 15));
        assert_eq!(verdict(15, 8), (Verdict::Even, 15));
        assert_eq!(verdict(18, 8), (Verdict::Even, 15));
        assert_eq!(verdict(19, 8), (Verdict::Good, 15));
        // Nobody to meet is always good.
        assert_eq!(verdict(0, 0), (Verdict::Good, 0));
    }

    #[test]
    fn the_line_names_the_target_the_wave_the_walkers_the_hostiles_and_the_verdict() {
        let target = IVec2::new(14, 6);
        let line = |set_out, walking, hostile| {
            AttackOdds::new(set_out, walking, hostile, 1.875).line(target)
        };
        assert_eq!(
            line(43, 8, 18),
            "Attack 14,6: 43 set out (8 walking) against 18 nearby: good odds"
        );
        assert_eq!(
            line(36, 0, 18),
            "Attack 14,6: 36 set out against 18 nearby: even"
        );
        assert_eq!(
            line(20, 3, 18),
            "Attack 14,6: 20 set out (3 walking) against 18 nearby: poor odds: 34 needed"
        );
        // Three-digit counts do not fit: the walkers shorten to a plus.
        assert_eq!(
            line(999, 999, 999),
            "Attack 14,6: 999 set out (+999) against 999 nearby: poor odds: 1874 needed"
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
