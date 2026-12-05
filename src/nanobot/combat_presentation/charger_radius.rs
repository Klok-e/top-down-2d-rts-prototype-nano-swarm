//! Faint rings that show each completed Charger's charging radius.

use bevy::prelude::*;

use crate::{
    nanobot::{
        Charger, OwnerSwarm, PowerNetworks, SupportCondition, SwarmId, charger_is_operational,
        swarm_presentation_color,
    },
    tuning::Tuning,
};

use super::UpdateNanobotPresentation;

/// Ring opacity while the Charger charges Defenders.
pub const OPERATIONAL_RING_ALPHA: f32 = 0.40;
/// Ring opacity while the Charger cannot charge.
pub const IDLE_RING_ALPHA: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChargerRadiusRing {
    pub center: Vec2,
    pub radius: f32,
    pub color: Color,
}

#[derive(Debug, Default, Resource)]
pub struct ActiveChargerRadii(Vec<ChargerRadiusRing>);

impl ActiveChargerRadii {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &ChargerRadiusRing> {
        self.0.iter()
    }
}

pub(super) struct ChargerRadiusPlugin;

impl Plugin for ChargerRadiusPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActiveChargerRadii>().add_systems(
            Update,
            collect_charger_radii.in_set(UpdateNanobotPresentation),
        );
    }
}

fn collect_charger_radii(
    tuning: Res<Tuning>,
    chargers: Query<(Entity, &Transform, &OwnerSwarm, Option<&SupportCondition>), With<Charger>>,
    networks: Option<Res<PowerNetworks>>,
    swarms: Query<&SwarmId>,
    mut radii: ResMut<ActiveChargerRadii>,
) {
    radii.0.clear();
    let radius = tuning.charge.charging_radius;
    if radius <= 0.0 {
        return;
    }
    for (entity, transform, owner, condition) in &chargers {
        let Ok(&swarm) = swarms.get(owner.0) else {
            continue;
        };
        let alpha = if charger_is_operational(entity, condition, networks.as_deref()) {
            OPERATIONAL_RING_ALPHA
        } else {
            IDLE_RING_ALPHA
        };
        radii.0.push(ChargerRadiusRing {
            center: transform.translation.truncate(),
            radius,
            color: swarm_presentation_color(swarm).with_alpha(alpha),
        });
    }
}
