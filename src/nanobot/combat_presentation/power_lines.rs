//! Power Lines drawn as short segments toward each edge-adjacent member of
//! their swarm's power network: bright while powered, dim while unpowered,
//! and dashed while planned. Also collects the unpowered consumer markers.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::{
    nanobot::{
        Charger, EDGE_NEIGHBOURS, OwnerSwarm, PlannedKind, PlannedStructure, PowerLine,
        PowerNetworks, PowerStation, ProductionFacility, SwarmId, footprint_cells, is_powered,
        nav_cell_center, swarm_presentation_color,
    },
    navigation::CELL_WIDTH,
};

use super::UpdateNanobotPresentation;

/// Segment opacity of a powered Power Line.
pub const POWERED_LINE_ALPHA: f32 = 0.9;
/// Segment opacity of a Power Line its network cannot power.
pub const UNPOWERED_LINE_ALPHA: f32 = 0.45;
/// Segment opacity of a planned Power Line.
pub const PLANNED_LINE_ALPHA: f32 = 0.72;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PowerLineSegment {
    pub from: Vec2,
    pub to: Vec2,
    pub color: Color,
    pub planned: bool,
}

#[derive(Debug, Default, Resource)]
pub struct ActivePowerLines {
    segments: Vec<PowerLineSegment>,
    unpowered_consumers: Vec<Vec2>,
}

impl ActivePowerLines {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &PowerLineSegment> {
        self.segments.iter()
    }

    pub fn unpowered_consumers(&self) -> &[Vec2] {
        &self.unpowered_consumers
    }
}

pub(super) struct PowerLinesPlugin;

impl Plugin for PowerLinesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActivePowerLines>().add_systems(
            Update,
            collect_power_lines.in_set(UpdateNanobotPresentation),
        );
    }
}

#[allow(clippy::type_complexity)]
fn collect_power_lines(
    members: Query<
        (
            Entity,
            &Transform,
            &OwnerSwarm,
            Option<&PlannedStructure>,
            Has<PowerLine>,
            Has<PowerStation>,
        ),
        Or<(
            With<PowerLine>,
            With<PowerStation>,
            With<Charger>,
            With<ProductionFacility>,
            With<PlannedStructure>,
        )>,
    >,
    swarms: Query<&SwarmId>,
    networks: Option<Res<PowerNetworks>>,
    mut lines: ResMut<ActivePowerLines>,
) {
    lines.segments.clear();
    lines.unpowered_consumers.clear();
    let mut occupant = HashMap::<(SwarmId, IVec2), Entity>::new();
    let mut found = Vec::new();
    for (entity, transform, owner, plan, line, station) in &members {
        let Ok(&swarm) = swarms.get(owner.0) else {
            continue;
        };
        if plan.is_some_and(|plan| {
            !matches!(
                plan.kind,
                PlannedKind::PowerLine
                    | PlannedKind::PowerStation
                    | PlannedKind::Charger
                    | PlannedKind::ProductionFacility
            )
        }) {
            continue;
        }
        for cell in footprint_cells(transform) {
            occupant.insert((swarm, cell), entity);
        }
        let planned_line = plan.is_some_and(|plan| plan.kind == PlannedKind::PowerLine);
        if line || planned_line {
            found.push((entity, swarm, transform, plan.is_some()));
        } else if plan.is_none() && !station && !is_powered(networks.as_deref(), entity) {
            let corner = footprint_cells(transform)
                .last()
                .expect("nonempty footprint");
            lines
                .unpowered_consumers
                .push(nav_cell_center(corner) + Vec2::splat(CELL_WIDTH * 0.25));
        }
    }
    for (entity, swarm, transform, planned) in found {
        let alpha = if planned {
            PLANNED_LINE_ALPHA
        } else if is_powered(networks.as_deref(), entity) {
            POWERED_LINE_ALPHA
        } else {
            UNPOWERED_LINE_ALPHA
        };
        let color = swarm_presentation_color(swarm).with_alpha(alpha);
        let before = lines.segments.len();
        for cell in footprint_cells(transform) {
            let center = nav_cell_center(cell);
            for step in EDGE_NEIGHBOURS {
                if occupant
                    .get(&(swarm, cell + step))
                    .is_some_and(|other| *other != entity)
                {
                    lines.segments.push(PowerLineSegment {
                        from: center,
                        to: center + step.as_vec2() * CELL_WIDTH / 2.0,
                        color,
                        planned,
                    });
                }
            }
        }
        // A line touching nothing still shows as a short stub.
        if lines.segments.len() == before {
            let center = transform.translation.truncate();
            let half = Vec2::X * CELL_WIDTH / 6.0;
            lines.segments.push(PowerLineSegment {
                from: center - half,
                to: center + half,
                color,
                planned,
            });
        }
    }
}
