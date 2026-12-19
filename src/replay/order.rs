//! What a controller can order in a match, as data, and the function that
//! applies it.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::MatchRecorder;
use crate::{
    brush_policy::ClaimEdit,
    claim::{ClaimAction, ClaimGrid},
    nanobot::{Attacks, DefenderTargets, HeldGround, Strongholds, Swarm, SwarmId},
    reachability::{ClaimWriteError, SwarmReachabilityMap, apply_claim},
    strategic_runtime::outside_controller,
};

/// One order to a swarm, or a change of the tuning both swarms play by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchOrder {
    Claim(#[serde(with = "cell")] IVec2),
    Release(#[serde(with = "cell")] IVec2),
    /// Set the Defender Target to this count.
    DefenderTarget(u32),
    /// Give the Held Cell this percent of the swarm's Defenders as a Stronghold.
    Stronghold {
        #[serde(with = "cell")]
        cell: IVec2,
        share: u32,
    },
    ClearStronghold(#[serde(with = "cell")] IVec2),
    /// Attack `target` from the Stronghold `from`.
    Attack {
        #[serde(with = "cell")]
        from: IVec2,
        #[serde(with = "cell")]
        target: IVec2,
    },
    /// Cancel the Attack at this cell.
    CancelAttack(#[serde(with = "cell")] IVec2),
    /// Set a tuning key to a value in display units.
    Tuning {
        key: String,
        value: f64,
    },
}

/// Where an order came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderSource {
    /// The player's mouse, keys and panels.
    Player,
    /// Agent control, through which a driver outside the game plays too.
    AgentControl,
}

/// The code and message an order is refused with.
pub type OrderRefusal = (&'static str, String);

/// Apply `order` for `swarm` and log it in the match being recorded.
pub fn give_order(
    world: &mut World,
    swarm: SwarmId,
    source: OrderSource,
    order: MatchOrder,
) -> Result<bool, OrderRefusal> {
    let changed = apply_order(world, swarm, source, &order)?;
    if let Some(mut recorder) = world.get_resource_mut::<MatchRecorder>() {
        recorder.record(swarm, source, order);
    }
    Ok(changed)
}

/// Apply `order` for `swarm` through the functions the player's controls use.
/// Returns whether a claim order changed who claims the cell, and true for any
/// other accepted order. Who may order the swarm is the caller's to decide.
pub fn apply_order(
    world: &mut World,
    swarm: SwarmId,
    source: OrderSource,
    order: &MatchOrder,
) -> Result<bool, OrderRefusal> {
    match *order {
        MatchOrder::Claim(cell) => return edit_claim(world, swarm, cell, ClaimAction::Claim),
        MatchOrder::Release(cell) => return edit_claim(world, swarm, cell, ClaimAction::Release),
        MatchOrder::DefenderTarget(count) => {
            let exists = world
                .query_filtered::<&SwarmId, With<Swarm>>()
                .iter(world)
                .any(|id| *id == swarm);
            if !exists {
                return Err((
                    "unknown_swarm",
                    format!("swarm {} is not in the match", swarm.0),
                ));
            }
            let mut targets = resource_mut::<DefenderTargets>(world, "DefenderTargets")?;
            match source {
                OrderSource::Player => targets.set(swarm, count),
                OrderSource::AgentControl => targets.set_by_driver(swarm, count),
            }
        }
        MatchOrder::Stronghold { cell, share } => {
            if !world.contains_resource::<HeldGround>() {
                return Err(unavailable("HeldGround"));
            }
            resource_mut::<Strongholds>(world, "Strongholds")?;
            world
                .resource_scope(|world, mut strongholds: Mut<Strongholds>| {
                    strongholds.set(world.resource::<HeldGround>(), swarm, cell, share)
                })
                .map_err(|refusal| (refusal.code(), refusal.message().to_string()))?;
        }
        MatchOrder::ClearStronghold(cell) => resource_mut::<Strongholds>(world, "Strongholds")?
            .clear(swarm, cell)
            .map_err(|refusal| (refusal.code(), refusal.message().to_string()))?,
        MatchOrder::Attack { from, target } => {
            if !world.contains_resource::<Strongholds>() || !world.contains_resource::<HeldGround>()
            {
                return Err(unavailable("Strongholds"));
            }
            resource_mut::<Attacks>(world, "Attacks")?;
            world
                .resource_scope(|world, mut attacks: Mut<Attacks>| {
                    let strongholds = world.resource::<Strongholds>();
                    let ground = world.resource::<HeldGround>();
                    attacks.order(strongholds, ground, swarm, from, target)
                })
                .map_err(|refusal| (refusal.code(), refusal.message().to_string()))?;
        }
        MatchOrder::CancelAttack(target) => resource_mut::<Attacks>(world, "Attacks")?
            .cancel(swarm, target)
            .map_err(|refusal| (refusal.code(), refusal.message().to_string()))?,
        MatchOrder::Tuning { ref key, value } => {
            crate::ui::tuning_panel::edit_value(world, key, &value.to_string())
                .map_err(|error| ("invalid_tuning", error))?;
        }
    }
    Ok(true)
}

fn unavailable(name: &str) -> OrderRefusal {
    ("runtime_unavailable", format!("{name} is unavailable"))
}

fn resource_mut<'w, R: Resource>(
    world: &'w mut World,
    name: &str,
) -> Result<Mut<'w, R>, OrderRefusal> {
    world
        .get_resource_mut::<R>()
        .ok_or_else(|| unavailable(name))
}

fn edit_claim(
    world: &mut World,
    swarm: SwarmId,
    cell: IVec2,
    action: ClaimAction,
) -> Result<bool, OrderRefusal> {
    if !world.contains_resource::<SwarmReachabilityMap>() {
        return Err(unavailable("SwarmReachabilityMap"));
    }
    resource_mut::<ClaimGrid>(world, "ClaimGrid")?;
    let changed = world
        .resource_scope(|world, mut grid: Mut<ClaimGrid>| {
            let reachability = world.resource::<SwarmReachabilityMap>();
            let ground = world.get_resource::<HeldGround>();
            apply_claim(&mut grid, reachability, ground, swarm, cell, action)
        })
        .map_err(|error| {
            let code = match error {
                ClaimWriteError::OutOfBounds => "out_of_bounds",
                ClaimWriteError::Unreachable => "unreachable_claim_cell",
                ClaimWriteError::HeldByAnother => "cell_held_by_another",
            };
            (code, error.to_string())
        })?;
    if changed && let Some(mut controller) = outside_controller(world, swarm) {
        controller.note_outside_edit(ClaimEdit { cell, action });
    }
    Ok(changed)
}

/// A cell as `[x, y]`.
mod cell {
    use bevy::prelude::IVec2;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(cell: &IVec2, serializer: S) -> Result<S::Ok, S::Error> {
        cell.to_array().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<IVec2, D::Error> {
        <[i32; 2]>::deserialize(deserializer).map(IVec2::from)
    }
}
