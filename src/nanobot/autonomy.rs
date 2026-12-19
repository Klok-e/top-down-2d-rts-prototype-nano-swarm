//! The types of nanobot and how committed one is to its current task.

use bevy::{prelude::Component, reflect::Reflect};

/// Specialization of a nanobot. The player does not assign individual
/// nanobots to types manually (see the project glossary); types emerge
/// from workload-driven production and are stored on the entity.
#[derive(Debug, Clone, Copy, Component, PartialEq, Eq, Hash, Reflect, Default)]
pub enum NanobotType {
    /// Performs direct work at resource deposits and construction sites,
    /// and can carry small resource amounts when needed.
    #[default]
    Worker,
    /// Specialized for transporting resources between stockpiles,
    /// facilities, and other resource needs. Carries much more than a
    /// worker.
    Hauler,
    /// Protects swarm assets and fights threats on the swarm's ground.
    Defender,
}

impl NanobotType {
    /// Number of distinct nanobot types. Matches the project glossary:
    /// Worker, Hauler, Defender.
    pub const COUNT: usize = 3;

    /// All nanobot types in stable glossary order.
    pub const ALL: [NanobotType; Self::COUNT] = [
        NanobotType::Worker,
        NanobotType::Hauler,
        NanobotType::Defender,
    ];
}

/// A nanobot's tendency to finish its current short task before
/// reconsidering. Idle nanobots react immediately, carrying nanobots
/// usually finish delivery, and active workers usually finish a short work
/// chunk before reassessing.
#[derive(Debug, Clone, Copy, Component, PartialEq, Eq, Hash, Reflect, Default)]
pub enum Commitment {
    /// No current task. Reacts immediately to useful work.
    #[default]
    Idle,
    /// Currently carrying resources to a sink. Usually finishes delivery
    /// before reassessing.
    Carrying,
    /// Actively working on a short task. Usually finishes that short work
    /// chunk before reassessing.
    Working,
}
