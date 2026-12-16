//! The completed structure and its health.

use crate::tuning::Tuning;
use bevy::prelude::*;

#[derive(Debug, Component, Default, Clone, Copy, PartialEq, Eq)]
pub enum StructureKind {
    #[default]
    Basic,
    Filament,
}

impl StructureKind {
    pub fn max_health(self, tuning: &Tuning) -> u32 {
        match self {
            Self::Basic => tuning.construction.max_health,
            Self::Filament => tuning.filament.filament_health,
        }
    }
}

/// A completed structure in the world. `health` is in
/// `[0, kind.max_health(tuning)]`. A new structure starts at full
/// health; degradation (issue #12) lowers it. The build work
/// system treats a `Structure` with `health < max` as repair work
/// and raises the value back to the cap.
///
/// `ticks_since_maintained` is the maintenance buffer counter
/// from issue #12. The maintenance system resets it to 0 when a
/// worker maintains the structure, and increments it every tick
/// otherwise. When the counter exceeds the buffer, the structure
/// starts losing health. The counter lives on the structure so
/// the maintenance work system can reset it without searching
/// for a separate state object.
#[derive(Debug, Component, Default, Clone, Copy)]
pub struct Structure {
    pub kind: StructureKind,
    pub health: u32,
    pub ticks_since_maintained: u32,
    pub suspended: bool,
    /// A completed Filament that is not live. It receives no Maintenance.
    pub withering: bool,
}

impl Structure {
    /// Build a new structure at full health. Used by tests and
    /// by the completion system when a build site finishes.
    pub fn new(kind: StructureKind) -> Self {
        Self::with_tuning(kind, &Tuning::default())
    }

    pub fn with_tuning(kind: StructureKind, tuning: &Tuning) -> Self {
        Self {
            kind,
            health: kind.max_health(tuning),
            ticks_since_maintained: 0,
            suspended: false,
            withering: false,
        }
    }

    /// True when the structure is at or above max health. Used
    /// by the build work system to decide whether repair is
    /// still useful.
    pub fn is_full_health(&self, tuning: &Tuning) -> bool {
        self.health >= self.kind.max_health(tuning)
    }

    /// True when the structure has just collapsed (no health
    /// left). The degradation system uses this to despawn
    /// collapsed structures. A structure that has not been
    /// collapsed has at least 1 health point.
    pub fn is_collapsed(&self) -> bool {
        self.health == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structure_starts_at_full_health() {
        let s = Structure::new(StructureKind::Basic);
        assert_eq!(s.health, Tuning::default().construction.max_health);
        assert!(s.is_full_health(&Tuning::default()));
    }

    #[test]
    fn structure_reports_full_health_correctly_after_damage() {
        let mut s = Structure::new(StructureKind::Basic);
        s.health = Tuning::default().construction.max_health - 1;
        assert!(!s.is_full_health(&Tuning::default()));
        s.health = 0;
        assert!(!s.is_full_health(&Tuning::default()));
        s.health = Tuning::default().construction.max_health;
        assert!(s.is_full_health(&Tuning::default()));
    }
}
