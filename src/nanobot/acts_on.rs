//! Which hostiles a Defender acts on: fires at, engages and counts toward a
//! Rout. A Defender ignores every other hostile, so two Garrisons do not fight
//! across a border and Workers are safe beside one, while two Reserves
//! mustering for each other fight when they meet.

use bevy::prelude::*;

use super::{Objectives, SwarmId};

/// A Defender, as the rule sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Actor {
    pub swarm: SwarmId,
    /// Out in a Wave, returning members included.
    pub wave: bool,
    /// The Objective of the Wave it is out in, while that Wave is out.
    pub objective: Option<IVec2>,
    /// The Threat it is answering.
    pub answering: Option<Entity>,
    /// Mustering: in the Reserve of a swarm whose Objective is contested.
    pub mustering: bool,
}

impl Actor {
    /// A Defender of `swarm` posted to a Garrison and answering no Threat.
    pub(crate) fn posted(swarm: SwarmId) -> Self {
        Self {
            swarm,
            wave: false,
            objective: None,
            answering: None,
            mustering: false,
        }
    }
}

/// A hostile Nanobot or structure, as the rule sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hostile {
    pub entity: Entity,
    /// The Intent Grid cell it stands in.
    pub cell: IVec2,
    /// The swarm that holds that cell.
    pub holder: Option<SwarmId>,
    pub structure: bool,
    /// A Defender out in a Wave.
    pub wave_defender: bool,
    /// A mustering Defender.
    pub mustering: bool,
}

/// Whether `actor` acts on `hostile`. A Defender out in a Wave acts on every
/// hostile Nanobot, and on a hostile structure only in its Wave's Objective.
/// Any other Defender acts on a hostile in one of its swarm's Held Cells, on
/// the Threat it is answering, and on a hostile Defender out in a Wave; a
/// mustering Defender also acts on a hostile mustering Defender.
pub(crate) fn acts_on(actor: Actor, hostile: Hostile) -> bool {
    if actor.wave {
        return !hostile.structure || actor.objective == Some(hostile.cell);
    }
    hostile.holder == Some(actor.swarm)
        || actor.answering == Some(hostile.entity)
        || hostile.wave_defender
        || (actor.mustering && hostile.mustering)
}

/// Whether a Defender of `swarm`, posted to a Garrison or not and out in a
/// Wave or not, is mustering: in the Reserve while its swarm's Objective is
/// contested, wherever it stands.
pub(crate) fn is_mustering(
    objectives: Option<&Objectives>,
    swarm: SwarmId,
    posted: bool,
    wave: bool,
) -> bool {
    !posted
        && !wave
        && objectives
            .and_then(|objectives| objectives.get(swarm))
            .is_some_and(|objective| objective.contested)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: SwarmId = SwarmId::PLAYER;
    const OTHER: SwarmId = SwarmId(1);

    fn hostile(id: u64, holder: Option<SwarmId>, structure: bool, wave: bool) -> Hostile {
        Hostile {
            entity: Entity::from_bits(id),
            cell: IVec2::new(id as i32, 0),
            holder,
            structure,
            wave_defender: wave,
            mustering: false,
        }
    }

    fn mustering(id: u64, holder: Option<SwarmId>) -> Hostile {
        Hostile {
            mustering: true,
            ..hostile(id, holder, false, false)
        }
    }

    #[test]
    fn a_defender_acts_on_hostiles_in_its_held_cells_its_threat_and_wave_defenders() {
        let actor = Actor {
            swarm: OWN,
            wave: false,
            objective: None,
            answering: Some(Entity::from_bits(3)),
            mustering: false,
        };
        assert!(acts_on(actor, hostile(1, Some(OWN), false, false)));
        assert!(acts_on(actor, hostile(2, Some(OWN), true, false)));
        assert!(acts_on(actor, hostile(3, Some(OTHER), true, false)));
        assert!(acts_on(actor, hostile(4, Some(OTHER), false, true)));
        assert!(!acts_on(actor, hostile(5, Some(OTHER), false, false)));
        assert!(!acts_on(actor, hostile(6, None, true, false)));
    }

    #[test]
    fn a_wave_member_acts_on_every_hostile_nanobot_and_on_structures_in_its_objective() {
        let actor = Actor {
            swarm: OWN,
            wave: true,
            objective: Some(IVec2::new(7, 0)),
            answering: None,
            mustering: false,
        };
        assert!(acts_on(actor, hostile(1, Some(OTHER), false, false)));
        assert!(acts_on(actor, hostile(2, None, false, false)));
        assert!(acts_on(actor, hostile(7, Some(OTHER), true, false)));
        assert!(!acts_on(actor, hostile(8, Some(OTHER), true, false)));
    }

    #[test]
    fn a_mustering_defender_acts_on_a_hostile_mustering_defender_and_nothing_more() {
        let defender = |mustering| Actor {
            swarm: OWN,
            wave: false,
            objective: None,
            answering: None,
            mustering,
        };
        // Both mustering: each acts on the other, on whosever ground.
        assert!(acts_on(defender(true), mustering(1, Some(OTHER))));
        assert!(acts_on(defender(true), mustering(2, None)));
        // A Garrison, or a Reserve with a clear Objective, does not.
        assert!(!acts_on(defender(false), mustering(3, Some(OTHER))));
        // Nor does a mustering Defender act on any other hostile off its
        // swarm's ground: a Garrison, a Worker or a structure.
        assert!(!acts_on(
            defender(true),
            hostile(4, Some(OTHER), false, false)
        ));
        assert!(!acts_on(
            defender(true),
            hostile(5, Some(OTHER), true, false)
        ));
    }
}
