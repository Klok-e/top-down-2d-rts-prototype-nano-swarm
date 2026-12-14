//! Planned Filaments drawn as dashed segments toward each edge-adjacent
//! member of their swarm's power network; completed Filaments are the trunks
//! of the growth ([`crate::growth`]). Also collects the unpowered consumer
//! markers.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::{
    nanobot::{
        Charger, EDGE_NEIGHBOURS, Filament, OwnerSwarm, PlannedKind, PlannedStructure,
        PowerNetworks, PowerStation, ProductionFacility, SwarmId, footprint_cells, is_powered,
        nav_cell_center, swarm_presentation_color,
    },
    navigation::CELL_WIDTH,
};

use super::UpdateNanobotPresentation;

/// Segment opacity of a planned Filament.
pub const PLANNED_LINE_ALPHA: f32 = 0.72;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilamentSegment {
    pub from: Vec2,
    pub to: Vec2,
    pub color: Color,
}

#[derive(Debug, Default, Resource)]
pub struct ActiveFilaments {
    segments: Vec<FilamentSegment>,
    unpowered_consumers: Vec<Vec2>,
}

impl ActiveFilaments {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &FilamentSegment> {
        self.segments.iter()
    }

    pub fn unpowered_consumers(&self) -> &[Vec2] {
        &self.unpowered_consumers
    }
}

pub(super) struct FilamentsPlugin;

impl Plugin for FilamentsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActiveFilaments>()
            .add_systems(Update, collect_filaments.in_set(UpdateNanobotPresentation));
    }
}

#[allow(clippy::type_complexity)]
fn collect_filaments(
    members: Query<
        (
            Entity,
            &Transform,
            &OwnerSwarm,
            Option<&PlannedStructure>,
            Has<Filament>,
            Has<PowerStation>,
        ),
        Or<(
            With<Filament>,
            With<PowerStation>,
            With<Charger>,
            With<ProductionFacility>,
            With<PlannedStructure>,
        )>,
    >,
    swarms: Query<&SwarmId>,
    networks: Option<Res<PowerNetworks>>,
    mut lines: ResMut<ActiveFilaments>,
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
                PlannedKind::Filament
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
        let planned_line = plan.is_some_and(|plan| plan.kind == PlannedKind::Filament);
        if planned_line {
            found.push((entity, swarm, transform));
        } else if !line && plan.is_none() && !station && !is_powered(networks.as_deref(), entity) {
            let corner = footprint_cells(transform)
                .last()
                .expect("nonempty footprint");
            lines
                .unpowered_consumers
                .push(nav_cell_center(corner) + Vec2::splat(CELL_WIDTH * 0.25));
        }
    }
    for (entity, swarm, transform) in found {
        let color = swarm_presentation_color(swarm).with_alpha(PLANNED_LINE_ALPHA);
        let before = lines.segments.len();
        for cell in footprint_cells(transform) {
            let center = nav_cell_center(cell);
            for step in EDGE_NEIGHBOURS {
                if occupant
                    .get(&(swarm, cell + step))
                    .is_some_and(|other| *other != entity)
                {
                    lines.segments.push(FilamentSegment {
                        from: center,
                        to: center + step.as_vec2() * CELL_WIDTH / 2.0,
                        color,
                    });
                }
            }
        }
        // A line touching nothing still shows as a short stub.
        if lines.segments.len() == before {
            let center = transform.translation.truncate();
            let half = Vec2::X * CELL_WIDTH / 6.0;
            lines.segments.push(FilamentSegment {
                from: center - half,
                to: center + half,
                color,
            });
        }
    }
}
