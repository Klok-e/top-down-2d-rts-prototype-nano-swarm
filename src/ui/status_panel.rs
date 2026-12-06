use std::time::Duration;

use bevy::prelude::*;
use bevy::ui::{AlignItems, BorderRadius, FlexDirection, RelativeCursorPosition, UiRect};

use crate::{
    nanobot::{
        Charger, MatchOutcome, Nanobot, NanobotSprites, NanobotType, OpponentSwarm, OwnerSwarm,
        PopulationDemand, PowerLine, PowerNetworks, PowerStation, ProductionFacility,
        ResolvedCombatFact, SupportCondition, Swarm, SwarmId, SwarmMember, TerritorySnapshot,
        is_powered, swarm_presentation_color,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    session::SessionRules,
    session_lifecycle::SessionGeneration,
};

use super::ui_setup::FontsResource;

const WARNING_COLOR: Color = Color::srgb(1.0, 0.68, 0.40);
const ATTACK_NOTICE_DURATION: Duration = Duration::from_secs(4);

#[derive(Debug, Component)]
pub(super) enum StatusPanelText {
    Player,
    NoNanobots,
    Spectator { opponent: bool },
}

#[derive(Debug, Component)]
pub(super) enum SpectatorSpan {
    Details,
    Power,
    Unpowered,
    Production,
}

#[derive(Component)]
pub(super) struct CombatAlert;

#[derive(Debug, Clone, Copy, Default)]
struct SwarmHudState {
    minerals: u32,
    workers: u32,
    haulers: u32,
    defenders: u32,
    worker_demand: u32,
    hauler_demand: u32,
    defender_demand: u32,
    facilities: u32,
    power_stations: u32,
    station_minerals: u32,
    power_lines: u32,
    unpowered_chargers: u32,
    unpowered_facilities: u32,
    producing_workers: u32,
    producing_haulers: u32,
    producing_defenders: u32,
    producing_surplus_defenders: u32,
    production_status: ProductionStatus,
}

#[derive(Debug, Clone, Copy, Default)]
enum ProductionStatus {
    #[default]
    DemandMet,
    Producing,
    WaitingForDelivery,
    NoHaulers,
    Unavailable,
    Unpowered,
}

#[derive(Default)]
pub(super) struct RecentAttack {
    generation: u64,
    until: Duration,
}

impl ProductionStatus {
    fn color(self) -> Color {
        match self {
            Self::DemandMet | Self::Producing => Color::WHITE,
            Self::WaitingForDelivery | Self::NoHaulers | Self::Unavailable | Self::Unpowered => {
                WARNING_COLOR
            }
        }
    }
}

fn format_player_panel(state: SwarmHudState, home_deposit_minerals: u32) -> String {
    format!(
        "Minerals: {}\nHome deposit minerals: {}\nFacilities: {}\n{}\n{}\n\nPopulation / Demand\nWorkers: {} / {}\nHaulers: {} / {}\nDefenders: {} / {}\n\nProduction: {}",
        state.minerals,
        home_deposit_minerals,
        state.facilities,
        format_power(state),
        format_unpowered(state),
        state.workers,
        state.worker_demand,
        state.haulers,
        state.hauler_demand,
        state.defenders,
        state.defender_demand,
        format_production(state),
    )
}

fn format_spectator_details(state: SwarmHudState) -> String {
    format!(
        "\nWorkers: {} / {}    Haulers: {} / {}\nDefenders: {} / {}\nMinerals: {}    Facilities: {}",
        state.workers,
        state.worker_demand,
        state.haulers,
        state.hauler_demand,
        state.defenders,
        state.defender_demand,
        state.minerals,
        state.facilities,
    )
}

fn format_power(state: SwarmHudState) -> String {
    format!(
        "Power stations: {}    Lines: {}\nStation minerals: {}",
        state.power_stations, state.power_lines, state.station_minerals,
    )
}

fn format_unpowered(state: SwarmHudState) -> String {
    format!(
        "Unpowered: {} Charger / {} Facility",
        state.unpowered_chargers, state.unpowered_facilities,
    )
}

fn format_production(state: SwarmHudState) -> String {
    match state.production_status {
        ProductionStatus::DemandMet => "demand met".into(),
        ProductionStatus::WaitingForDelivery => "waiting for delivery".into(),
        ProductionStatus::NoHaulers => "no Haulers to deliver".into(),
        ProductionStatus::Unavailable => "unavailable".into(),
        ProductionStatus::Unpowered => "no power".into(),
        ProductionStatus::Producing => [
            (state.producing_workers, "Worker", "Workers"),
            (state.producing_haulers, "Hauler", "Haulers"),
            (state.producing_defenders, "Defender", "Defenders"),
            (
                state.producing_surplus_defenders,
                "surplus Defender",
                "surplus Defenders",
            ),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, singular, plural)| {
            let label = if count == 1 { singular } else { plural };
            format!("{count} {label}")
        })
        .collect::<Vec<_>>()
        .join(", "),
    }
}

pub(super) fn setup_status_panel(
    mut commands: Commands,
    fonts: Res<FontsResource>,
    sprites: Option<Res<NanobotSprites>>,
) {
    let font = TextFont {
        font: fonts.font.clone(),
        font_size: 16.0,
        ..default()
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(72.0),
                left: Val::Px(5.0),
                width: Val::Px(272.0),
                max_width: Val::Percent(90.0),
                padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: Val::Px(8.0),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.03, 0.04, 0.05, 0.85)),
            RelativeCursorPosition::default(),
        ))
        .with_children(|parent| {
            parent
                .spawn((
                    Name::new("Combat alert"),
                    CombatAlert,
                    Node {
                        display: Display::None,
                        width: Val::Px(34.0),
                        height: Val::Px(34.0),
                        align_self: AlignSelf::Start,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        border: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor::default(),
                    BorderColor::default(),
                ))
                .with_child((
                    ImageNode::new(sprites.as_ref().map_or_else(Handle::default, |sprites| {
                        sprites.handle(NanobotType::Defender, true)
                    })),
                    Node {
                        width: Val::Px(26.0),
                        height: Val::Px(26.0),
                        ..default()
                    },
                ));
            parent.spawn((
                Text::default(),
                font.clone(),
                TextColor(WARNING_COLOR),
                StatusPanelText::NoNanobots,
            ));
            parent.spawn((
                Text::default(),
                font.clone(),
                TextColor(Color::WHITE),
                StatusPanelText::Player,
            ));
            for opponent in [false, true] {
                parent
                    .spawn((
                        Text::default(),
                        font.clone(),
                        StatusPanelText::Spectator { opponent },
                    ))
                    .with_children(|text| {
                        for part in [
                            SpectatorSpan::Details,
                            SpectatorSpan::Power,
                            SpectatorSpan::Unpowered,
                            SpectatorSpan::Production,
                        ] {
                            text.spawn((
                                part,
                                TextSpan::default(),
                                font.clone(),
                                TextColor(Color::WHITE),
                            ));
                        }
                    });
            }
        });
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn update_status_panel_system(
    swarms: Query<(Entity, &SwarmId, Has<OpponentSwarm>), With<Swarm>>,
    rules: Res<SessionRules>,
    nanobots: Query<(&NanobotType, &SwarmMember), With<Nanobot>>,
    deposits: Query<(&ResourceDeposit, &OwnerSwarm)>,
    (facilities, power_structures, networks): (
        Query<(
            Entity,
            &ProductionFacility,
            &OwnerSwarm,
            Option<&SupportCondition>,
        )>,
        Query<
            (Entity, &OwnerSwarm, Option<&PowerStation>, Has<PowerLine>),
            Or<(With<PowerStation>, With<PowerLine>, With<Charger>)>,
        >,
        Option<Res<PowerNetworks>>,
    ),
    ledger: Res<ResourceLedger>,
    population_demand: Option<Res<PopulationDemand>>,
    territory: Option<Res<TerritorySnapshot>>,
    outcome: Option<Res<MatchOutcome>>,
    generation: Option<Res<SessionGeneration>>,
    time: Option<Res<Time<Virtual>>>,
    mut combat: Option<MessageReader<ResolvedCombatFact>>,
    mut recent_attack: Local<RecentAttack>,
    mut panel: Query<
        (
            &StatusPanelText,
            &mut Node,
            &mut Text,
            &mut TextColor,
            Option<&Children>,
        ),
        Without<CombatAlert>,
    >,
    mut alerts: Query<(&mut Node, &mut BackgroundColor, &mut BorderColor), With<CombatAlert>>,
    mut spectator_spans: Query<
        (&SpectatorSpan, &mut TextSpan, &mut TextColor),
        Without<StatusPanelText>,
    >,
) {
    let now = time.map_or(Duration::ZERO, |time| time.elapsed());
    let generation = generation.map_or(0, |generation| generation.0);
    if recent_attack.generation != generation {
        *recent_attack = RecentAttack {
            generation,
            ..default()
        };
    }
    if let Some(combat) = &mut combat {
        for fact in combat.read() {
            if let ResolvedCombatFact::Hit(hit) = fact
                && Some(hit.target.swarm) == rules.player_swarm
            {
                recent_attack.until = now + ATTACK_NOTICE_DURATION;
            }
        }
    }

    let player = swarms
        .iter()
        .find(|(_, id, _)| Some(**id) == rules.player_swarm);
    let swarm_state = |swarm: Entity, id: SwarmId| {
        let demand = |kind| {
            population_demand
                .as_deref()
                .map_or(0, |demand| demand.desired_for(id, kind))
        };
        let mut state = SwarmHudState {
            minerals: ledger.total_for(id, ResourceKind::Minerals),
            worker_demand: demand(NanobotType::Worker),
            hauler_demand: demand(NanobotType::Hauler),
            defender_demand: demand(NanobotType::Defender),
            ..default()
        };
        for (kind, member) in &nanobots {
            if member.0 == id {
                match kind {
                    NanobotType::Worker => state.workers += 1,
                    NanobotType::Hauler => state.haulers += 1,
                    NanobotType::Defender => state.defenders += 1,
                }
            }
        }

        for (entity, owner, station, line) in &power_structures {
            if owner.0 == swarm {
                if let Some(station) = station {
                    state.power_stations += 1;
                    state.station_minerals = state.station_minerals.saturating_add(station.amount);
                }
                state.power_lines += u32::from(line);
                if station.is_none() && !line && !is_powered(networks.as_deref(), entity) {
                    state.unpowered_chargers += 1;
                }
            }
        }
        let mut supported = false;
        let mut powered = false;
        for (entity, facility, owner, condition) in &facilities {
            if owner.0 != swarm {
                continue;
            }
            state.facilities += 1;
            let has_power = is_powered(networks.as_deref(), entity);
            state.unpowered_facilities += u32::from(!has_power);
            if condition.is_some_and(|condition| !condition.is_operational()) {
                continue;
            }
            supported = true;
            if !has_power {
                continue;
            }
            powered = true;
            match facility.current_target {
                Some(NanobotType::Worker) => state.producing_workers += 1,
                Some(NanobotType::Hauler) => state.producing_haulers += 1,
                Some(NanobotType::Defender) if facility.surplus_production => {
                    state.producing_surplus_defenders += 1;
                }
                Some(NanobotType::Defender) => state.producing_defenders += 1,
                None => {}
            }
        }

        let active = state.producing_workers
            + state.producing_haulers
            + state.producing_defenders
            + state.producing_surplus_defenders;
        let has_shortage = state.workers < state.worker_demand
            || state.haulers < state.hauler_demand
            || state.defenders < state.defender_demand;
        state.production_status = if active > 0 {
            ProductionStatus::Producing
        } else if !has_shortage {
            ProductionStatus::DemandMet
        } else if !supported {
            ProductionStatus::Unavailable
        } else if !powered {
            ProductionStatus::Unpowered
        } else if state.haulers == 0 {
            ProductionStatus::NoHaulers
        } else {
            ProductionStatus::WaitingForDelivery
        };
        state
    };

    let mut state = SwarmHudState::default();
    let mut home_deposit_minerals = 0;
    let mut no_nanobots = false;
    let mut alert_colors = None;
    if let Some((player, &id, _)) = player {
        state = swarm_state(player, id);
        home_deposit_minerals = deposits
            .iter()
            .filter(|(deposit, owner)| deposit.kind == ResourceKind::Minerals && owner.0 == player)
            .fold(0u32, |total, (deposit, _)| {
                total.saturating_add(deposit.amount)
            });

        if outcome.as_deref().copied().unwrap_or_default() == MatchOutcome::InProgress {
            no_nanobots = state.workers + state.haulers + state.defenders == 0;
            if !no_nanobots {
                alert_colors = if now < recent_attack.until {
                    Some((Color::srgb_u8(110, 43, 17), Color::srgb_u8(255, 140, 65)))
                } else if territory.is_some_and(|territory| territory.threat_count(id) > 0) {
                    Some((Color::NONE, swarm_presentation_color(SwarmId(1))))
                } else {
                    None
                };
            }
        }
    }

    for (mut node, mut background, mut border) in &mut alerts {
        let display = if let Some((fill, outline)) = alert_colors {
            background.set_if_neq(BackgroundColor(fill));
            border.set_if_neq(BorderColor::all(outline));
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }

    for (kind, mut node, mut text, mut color, children) in &mut panel {
        let next = match kind {
            StatusPanelText::Player if !rules.spectator() => {
                Some(format_player_panel(state, home_deposit_minerals))
            }
            StatusPanelText::NoNanobots if no_nanobots => Some("No nanobots remaining".into()),
            StatusPanelText::Spectator { opponent } if rules.spectator() => swarms
                .iter()
                .find(|(_, _, side)| side == opponent)
                .map(|(swarm, id, _)| {
                    let state = swarm_state(swarm, *id);
                    for child in children.into_iter().flatten() {
                        let Ok((span, mut text, mut color)) = spectator_spans.get_mut(*child)
                        else {
                            continue;
                        };
                        let (content, next_color) = match span {
                            SpectatorSpan::Details => {
                                (format_spectator_details(state), Color::WHITE)
                            }
                            SpectatorSpan::Power => {
                                (format!("\n{}", format_power(state)), Color::WHITE)
                            }
                            SpectatorSpan::Unpowered => (
                                format!("\n{}", format_unpowered(state)),
                                if state.unpowered_chargers > 0 || state.unpowered_facilities > 0 {
                                    WARNING_COLOR
                                } else {
                                    Color::WHITE
                                },
                            ),
                            SpectatorSpan::Production => (
                                format!("\nProduction: {}", format_production(state)),
                                state.production_status.color(),
                            ),
                        };
                        if text.0 != content {
                            text.0 = content;
                        }
                        color.set_if_neq(TextColor(next_color));
                    }
                    let accent = swarm_presentation_color(*id);
                    if color.0 != accent {
                        color.0 = accent;
                    }
                    format!("Swarm {}", id.0)
                }),
            _ => None,
        };
        let display = if next.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let Some(next) = next
            && text.0 != next
        {
            text.0 = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_minerals_use_complete_player_ledger() {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .add_systems(Update, update_status_panel_system);
        let player = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
        app.world_mut().spawn((
            crate::resources::Stockpile {
                kind: ResourceKind::Minerals,
                amount: 3,
                capacity: 100,
                radius: 32.0,
            },
            OwnerSwarm(player),
        ));
        app.world_mut()
            .resource_mut::<crate::resources::ResourceLedger>()
            .add_for(SwarmId::PLAYER, ResourceKind::Minerals, 17);
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        assert!(
            app.world()
                .entity(text)
                .get::<Text>()
                .unwrap()
                .0
                .starts_with("Minerals: 17\n"),
            "HUD includes cargo and terminal minerals tracked by the player ledger",
        );
    }

    #[test]
    fn hud_deposits_exclude_neutral_and_foreign_resources() {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .add_systems(Update, update_status_panel_system);
        let player = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
        let foreign = app.world_mut().spawn_empty().id();
        for (amount, owner) in [(7, Some(player)), (11, None), (13, Some(foreign))] {
            let mut deposit = app.world_mut().spawn(ResourceDeposit {
                kind: ResourceKind::Minerals,
                amount,
                capacity: amount,
                radius: 32.0,
            });
            if let Some(owner) = owner {
                deposit.insert(OwnerSwarm(owner));
            }
        }
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        assert!(
            app.world()
                .entity(text)
                .get::<Text>()
                .unwrap()
                .0
                .contains("\nHome deposit minerals: 7\n"),
            "the player HUD reports only explicitly player-owned deposits",
        );
    }

    #[test]
    fn hud_ignores_unowned_production_facilities() {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .add_systems(Update, update_status_panel_system);
        app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
        let mut orphan = ProductionFacility::new();
        orphan.current_target = Some(NanobotType::Worker);
        app.world_mut().spawn(orphan);
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        let text = &app.world().entity(text).get::<Text>().unwrap().0;
        assert!(text.contains("Production: demand met"));
        assert!(text.contains("Facilities: 0"));
    }

    #[test]
    fn hud_names_defenders_produced_from_mineral_surplus() {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .add_systems(Update, update_status_panel_system);
        let player = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
        let mut surplus = ProductionFacility::new();
        surplus.current_target = Some(NanobotType::Defender);
        surplus.surplus_production = true;
        let mut waiting = ProductionFacility::new();
        waiting.surplus_production = true;
        for facility in [surplus, waiting] {
            app.world_mut().spawn((facility, OwnerSwarm(player)));
        }
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        let text = &app.world().entity(text).get::<Text>().unwrap().0;
        assert!(
            text.ends_with("\nProduction: 1 surplus Defender"),
            "a facility waiting for surplus minerals adds no warning: {text}"
        );
    }
}
