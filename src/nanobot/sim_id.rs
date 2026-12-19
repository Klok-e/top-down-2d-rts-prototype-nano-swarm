//! Simulation identity: the one stable name of every simulation entity that
//! takes part in a tie.
//!
//! Entity values depend on everything else the app spawned and despawned
//! (the HUD, sprites, effects, a screenshot), so a rule that breaks a tie by
//! `Entity` plays a seed differently when it is drawn. A [`SimId`] is a counter
//! the simulation assigns when it spawns the entity, in the order its own
//! systems spawn them, so it is the same in every run of a match. Every tie
//! the simulation breaks, every sort whose order decides something and every
//! seed goes by it, never by an `Entity` value, a hash container's order or the
//! position of an entity in a query ([ADR 0086](../../docs/adr/0086-a-match-is-a-function-of-its-orders.md)).

use bevy::{
    ecs::{lifecycle::HookContext, world::DeferredWorld},
    prelude::*,
};

use super::{Nanobot, PlannedStructure, Structure, Swarm};
use crate::{resources::ResourceDeposit, terrain::RockFormation};

/// Session-local identity assigned when a simulation entity enters the match.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[component(on_add = assign_sim_id, on_remove = release_sim_id)]
pub struct SimId(u64);

impl SimId {
    pub fn value(&self) -> u64 {
        self.0
    }
}

/// The identities handed out in this session, and which entity holds which.
#[derive(Resource, Default)]
pub struct SimIds {
    next: u64,
    /// The identity of each entity, by entity index.
    by_index: Vec<Option<u64>>,
}

/// What an entity without a [`SimId`] is keyed by: its entity bits above every
/// counter value. Only fixtures meet it.
const UNIDENTIFIED: u64 = 1 << 63;

/// What an entity without an identity is keyed by: above every counter value, then by the
/// generation and index of the entity, so that the one spawned first comes first.
fn unidentified_key(entity: Entity) -> u64 {
    UNIDENTIFIED
        | u64::from(entity.generation().to_bits() & 0x7FFF_FFFF) << 32
        | u64::from(entity.index_u32())
}

impl SimIds {
    /// The key to order `entity` by: its identity, or its entity bits above every
    /// identity when it has none.
    pub fn key(&self, entity: Entity) -> u64 {
        self.by_index
            .get(entity.index_u32() as usize)
            .copied()
            .flatten()
            .unwrap_or_else(|| unidentified_key(entity))
    }
}

impl SimIds {
    /// How many identities this session has handed out.
    pub fn handed_out(&self) -> u64 {
        self.next
    }

    /// `entities` in the order of their identity: the order to visit them in when each
    /// visit changes what the next one sees.
    pub fn ordered(&self, entities: impl IntoIterator<Item = Entity>) -> Vec<Entity> {
        let mut keyed = entities
            .into_iter()
            .map(|entity| (self.key(entity), entity))
            .collect::<Vec<_>>();
        keyed.sort_unstable();
        keyed.into_iter().map(|(_, entity)| entity).collect()
    }
}

fn assign_sim_id(mut world: DeferredWorld, context: HookContext) {
    let mut ids = world.resource_mut::<SimIds>();
    let identity = ids.next;
    ids.next += 1;
    let slot = context.entity.index_u32() as usize;
    if ids.by_index.len() <= slot {
        ids.by_index.resize(slot + 1, None);
    }
    ids.by_index[slot] = Some(identity);
    *world
        .get_mut::<SimId>(context.entity)
        .expect("identity was just added") = SimId(identity);
}

fn release_sim_id(mut world: DeferredWorld, context: HookContext) {
    if let Some(mut ids) = world.get_resource_mut::<SimIds>()
        && let Some(slot) = ids.by_index.get_mut(context.entity.index_u32() as usize)
    {
        *slot = None;
    }
}

/// The key to order an entity by: its identity when its query read one.
pub(crate) fn sim_key(entity: Entity, identity: Option<&SimId>) -> u64 {
    identity.map_or_else(|| unidentified_key(entity), |identity| identity.0)
}

pub struct SimIdPlugin;

impl SimIdPlugin {
    /// Add the plugin unless the app has it: every plugin whose systems order by
    /// identity calls this, so a partly built app has the table too.
    pub fn ensure(app: &mut App) {
        if !app.is_plugin_added::<Self>() {
            app.add_plugins(Self);
        }
    }
}

impl Plugin for SimIdPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SimIds>()
            .register_required_components::<Nanobot, SimId>()
            .register_required_components::<PlannedStructure, SimId>()
            .register_required_components::<Structure, SimId>()
            .register_required_components::<ResourceDeposit, SimId>()
            .register_required_components::<RockFormation, SimId>()
            .register_required_components::<Swarm, SimId>();
    }
}
