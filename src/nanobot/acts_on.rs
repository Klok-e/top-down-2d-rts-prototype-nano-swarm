//! Which hostiles a Defender acts on: fires at, engages and counts toward a
//! Rout. A Defender ignores every other hostile, so two Garrisons do not fight
//! across a border and Workers are safe beside one.

use bevy::prelude::*;

use super::SwarmId;

/// A Defender, as the rule sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Actor {
    pub swarm: SwarmId,
    /// Out in a Wave, returning members included.
    pub wave: bool,
    /// The target cell of the Attack its Wave is out in, while that Attack is
    /// out.
    pub target: Option<IVec2>,
    /// The Threat it is answering.
    pub answering: Option<Entity>,
}

impl Actor {
    /// A Defender of `swarm` posted to a Garrison and answering no Threat.
    pub(crate) fn posted(swarm: SwarmId) -> Self {
        Self {
            swarm,
            wave: false,
            target: None,
            answering: None,
        }
    }
}

/// A hostile Nanobot or structure, as the rule sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hostile {
    pub entity: Entity,
    /// The Claim Grid cell it stands in.
    pub cell: IVec2,
    /// The swarm that holds that cell.
    pub holder: Option<SwarmId>,
    pub structure: bool,
    /// A Defender out in a Wave.
    pub wave_defender: bool,
}

/// Whether `actor` acts on `hostile`. A Defender out in a Wave acts on every
/// hostile Nanobot, and on a hostile structure only in its Attack's target
/// cell. Any other Defender acts on a hostile in one of its swarm's Held
/// Cells, on the Threat it is answering, and on a hostile Defender out in a
/// Wave.
pub(crate) fn acts_on(actor: Actor, hostile: Hostile) -> bool {
    if actor.wave {
        return !hostile.structure || actor.target == Some(hostile.cell);
    }
    hostile.holder == Some(actor.swarm)
        || actor.answering == Some(hostile.entity)
        || hostile.wave_defender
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
        }
    }

    #[test]
    fn a_defender_acts_on_hostiles_in_its_held_cells_its_threat_and_wave_defenders() {
        let actor = Actor {
            answering: Some(Entity::from_bits(3)),
            ..Actor::posted(OWN)
        };
        assert!(acts_on(actor, hostile(1, Some(OWN), false, false)));
        assert!(acts_on(actor, hostile(2, Some(OWN), true, false)));
        assert!(acts_on(actor, hostile(3, Some(OTHER), true, false)));
        assert!(acts_on(actor, hostile(4, Some(OTHER), false, true)));
        assert!(!acts_on(actor, hostile(5, Some(OTHER), false, false)));
        assert!(!acts_on(actor, hostile(6, None, true, false)));
    }

    #[test]
    fn a_wave_member_acts_on_every_hostile_nanobot_and_on_structures_in_its_target() {
        let actor = Actor {
            wave: true,
            target: Some(IVec2::new(7, 0)),
            ..Actor::posted(OWN)
        };
        assert!(acts_on(actor, hostile(1, Some(OTHER), false, false)));
        assert!(acts_on(actor, hostile(2, None, false, false)));
        assert!(acts_on(actor, hostile(7, Some(OTHER), true, false)));
        assert!(!acts_on(actor, hostile(8, Some(OTHER), true, false)));
    }
}
