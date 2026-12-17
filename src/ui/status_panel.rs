use std::time::Duration;

use bevy::prelude::*;
use bevy::ui::{AlignItems, BorderRadius, FlexDirection, RelativeCursorPosition, UiRect};

use crate::{
    claim::ClaimGrid,
    nanobot::{
        DefenderRoles, DefenderRout, DefenderStanding, DefenderTargets, Filament, Health,
        HeldGround, MatchOutcome, MusterCalls, MusterMember, Nanobot, NanobotSprites, NanobotType,
        Objectives, OpponentSwarm, OwnerSwarm, PopulationDemand, ProductionFacility,
        ResolvedCombatFact, SupportCondition, Swarm, SwarmId, SwarmMember, TerritorySnapshot,
        WaveMember, Waves, enemy_held_claims, reported_wave_ready, swarm_presentation_color,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger},
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    tuning::Tuning,
};

use super::ui_setup::FontsResource;

const WARNING_COLOR: Color = Color::srgb(1.0, 0.68, 0.40);
const ATTACK_NOTICE_DURATION: Duration = Duration::from_secs(4);
/// Shown beside the player's Defenders: the keys that lower and raise the
/// Defender Target.
const DEFENDER_TARGET_KEYS: &str = "   [-] [=]";

#[derive(Debug, Component)]
pub(super) enum StatusPanelText {
    Player,
    NoNanobots,
    Spectator { opponent: bool },
}

#[derive(Debug, Component)]
pub(super) enum SpectatorSpan {
    Details,
    Filaments,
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
    /// The swarm's Defender Target.
    defender_target: u32,
    roles: DefenderRoles,
    /// Defenders the claims on enemy-held cells call to the Muster, and the
    /// share of the army that is.
    muster_called: u32,
    muster_share: f32,
    /// The gathered count that sets the Wave out; zero while no Objective is
    /// contested.
    wave_ready: u32,
    /// Whether the swarm's Objective is contested.
    contested: bool,
    /// Whether the swarm has a Wave out.
    wave_out: bool,
    facilities: u32,
    filaments: u32,
    producing_workers: u32,
    producing_haulers: u32,
    producing_defenders: u32,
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
            Self::WaitingForDelivery | Self::NoHaulers | Self::Unavailable => WARNING_COLOR,
        }
    }
}

fn format_player_panel(state: SwarmHudState, home_deposit_minerals: u32) -> String {
    format!(
        "Minerals: {}\nHome deposit minerals: {}\nFacilities: {}\n{}\n\nPopulation / Demand\nWorkers: {} / {}\nHaulers: {} / {}\n{}\n\nProduction: {}",
        state.minerals,
        home_deposit_minerals,
        state.facilities,
        format_filaments(state),
        state.workers,
        state.worker_demand,
        state.haulers,
        state.hauler_demand,
        format_defenders(state, true),
        format_production(state),
    )
}

fn format_spectator_details(state: SwarmHudState) -> String {
    format!(
        "\nWorkers: {} / {}    Haulers: {} / {}\n{}\nMinerals: {}    Facilities: {}",
        state.workers,
        state.worker_demand,
        state.haulers,
        state.hauler_demand,
        format_defenders(state, false),
        state.minerals,
        state.facilities,
    )
}

/// Living Defenders against the Defender Target, with the keys that change
/// it beside the player's own, the Defenders on posts, the
/// Muster against what the claims call and the share of the army that is, and
/// while the Objective is contested, the gathered Muster against the count
/// that sets the Wave out and what it lacks.
fn format_defenders(state: SwarmHudState, keys: bool) -> String {
    let living = state.roles.garrison + state.roles.muster + state.roles.wave;
    let mut text = format!("Defenders {living} / {}", state.defender_target);
    if keys {
        text.push_str(DEFENDER_TARGET_KEYS);
    }
    text.push_str(&format!(
        "\n  Garrisons: {}\n  Muster: {} / {} ({:.0}%)",
        state.roles.garrison,
        state.roles.muster,
        state.muster_called,
        state.muster_share * 100.0,
    ));
    if state.wave_out {
        text.push_str(&format!("\n  Wave: out, {} alive", state.roles.wave));
    }
    if state.contested {
        let label = if state.wave_out { "Next group" } else { "Wave" };
        text.push_str(&format!(
            "\n  {label}: gathering {} / {}",
            state.roles.gathered, state.wave_ready,
        ));
        let lacking = state.wave_ready.saturating_sub(state.roles.gathered);
        if lacking > 0 {
            text.push_str(&format!("\n  lacks {lacking} to set out"));
        }
    }
    text
}

fn format_filaments(state: SwarmHudState) -> String {
    format!("Filaments: {}", state.filaments)
}

fn format_production(state: SwarmHudState) -> String {
    match state.production_status {
        ProductionStatus::DemandMet => "idle, demand met".into(),
        ProductionStatus::WaitingForDelivery => "waiting for delivery".into(),
        ProductionStatus::NoHaulers => "no Haulers to deliver".into(),
        ProductionStatus::Unavailable => "unavailable".into(),
        ProductionStatus::Producing => [
            (state.producing_workers, "Worker", "Workers"),
            (state.producing_haulers, "Hauler", "Haulers"),
            (state.producing_defenders, "Defender", "Defenders"),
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
                            SpectatorSpan::Filaments,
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
    nanobots: Query<
        (
            &NanobotType,
            &SwarmMember,
            &Transform,
            Has<MusterMember>,
            Has<WaveMember>,
            Has<DefenderRout>,
            Option<&Health>,
        ),
        With<Nanobot>,
    >,
    (grid, ground, objectives, waves, calls, tuning): (
        Option<Res<ClaimGrid>>,
        Option<Res<HeldGround>>,
        Option<Res<Objectives>>,
        Option<Res<Waves>>,
        Option<Res<MusterCalls>>,
        Option<Res<Tuning>>,
    ),
    deposits: Query<(&ResourceDeposit, &OwnerSwarm)>,
    (facilities, filaments): (
        Query<(&ProductionFacility, &OwnerSwarm, Option<&SupportCondition>)>,
        Query<&OwnerSwarm, With<Filament>>,
    ),
    (ledger, population_demand, targets, territory, outcome, generation): (
        Res<ResourceLedger>,
        Option<Res<PopulationDemand>>,
        Option<Res<DefenderTargets>>,
        Option<Res<TerritorySnapshot>>,
        Option<Res<MatchOutcome>>,
        Option<Res<SessionGeneration>>,
    ),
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

    let default_tuning;
    let tuning = match tuning.as_deref() {
        Some(tuning) => tuning,
        None => {
            default_tuning = Tuning::default();
            &default_tuning
        }
    };
    let player = swarms
        .iter()
        .find(|(_, id, _)| Some(**id) == rules.player_swarm);
    let swarm_state = |swarm: Entity, id: SwarmId| {
        let demand = |kind| {
            population_demand
                .as_deref()
                .map_or(0, |demand| demand.desired_for(id, kind))
        };
        let objective = objectives
            .as_deref()
            .and_then(|objectives| objectives.get(id));
        let mut state = SwarmHudState {
            minerals: ledger.total_for(id, ResourceKind::Minerals),
            worker_demand: demand(NanobotType::Worker),
            hauler_demand: demand(NanobotType::Hauler),
            defender_demand: demand(NanobotType::Defender),
            defender_target: targets
                .as_deref()
                .and_then(|targets| targets.get(id))
                .unwrap_or(tuning.combat.defender_target_start),
            contested: objective.is_some_and(|objective| objective.contested),
            wave_out: waves
                .as_deref()
                .is_some_and(|waves| waves.out(id).is_some()),
            ..default()
        };
        for (kind, member, transform, mustering, out, routing, health) in &nanobots {
            if member.0 == id {
                match kind {
                    NanobotType::Worker => state.workers += 1,
                    NanobotType::Hauler => state.haulers += 1,
                    NanobotType::Defender => {
                        state.defenders += 1;
                        if health.is_none_or(|health| health.current > 0) {
                            state.roles.count(
                                objective,
                                DefenderStanding {
                                    mustering,
                                    out,
                                    routing,
                                    position: transform.translation.truncate(),
                                },
                            );
                        }
                    }
                }
            }
        }

        let claims = grid
            .as_deref()
            .zip(ground.as_deref())
            .map_or(0, |(grid, ground)| {
                enemy_held_claims(grid, ground, id).len() as u32
            });
        let called = calls.as_deref().map_or(0, |calls| calls.get(id));
        state.muster_share = (claims as f32 * tuning.combat.muster_share_per_claim).min(1.0);
        if objective.is_some() {
            state.muster_called = called;
        }
        state.wave_ready = reported_wave_ready(objective, called, tuning);
        for owner in &filaments {
            state.filaments += u32::from(owner.0 == swarm);
        }
        let mut supported = false;
        for (facility, owner, condition) in &facilities {
            if owner.0 != swarm {
                continue;
            }
            state.facilities += 1;
            if condition.is_some_and(|condition| !condition.is_operational()) {
                continue;
            }
            supported = true;
            match facility.current_target {
                Some(NanobotType::Worker) => state.producing_workers += 1,
                Some(NanobotType::Hauler) => state.producing_haulers += 1,
                Some(NanobotType::Defender) => state.producing_defenders += 1,
                None => {}
            }
        }

        let active = state.producing_workers + state.producing_haulers + state.producing_defenders;
        let has_shortage = state.workers < state.worker_demand
            || state.haulers < state.hauler_demand
            || state.defenders < state.defender_demand;
        state.production_status = if active > 0 {
            ProductionStatus::Producing
        } else if !has_shortage {
            ProductionStatus::DemandMet
        } else if !supported {
            ProductionStatus::Unavailable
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
                            SpectatorSpan::Filaments => {
                                (format!("\n{}", format_filaments(state)), Color::WHITE)
                            }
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
        assert!(text.contains("Production: idle, demand met"));
        assert!(text.contains("Facilities: 0"));
    }

    #[test]
    fn hud_names_defender_production() {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .add_systems(Update, update_status_panel_system);
        let player = app.world_mut().spawn((Swarm {}, SwarmId::PLAYER)).id();
        let mut producing = ProductionFacility::new();
        producing.current_target = Some(NanobotType::Defender);
        for facility in [producing, ProductionFacility::new()] {
            app.world_mut().spawn((facility, OwnerSwarm(player)));
        }
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        let text = &app.world().entity(text).get::<Text>().unwrap().0;
        assert!(
            text.ends_with("\nProduction: 1 Defender"),
            "only the active facility contributes to production: {text}"
        );
    }

    /// The player's panel with two held claims and one pending, one Defender
    /// posted to a Garrison and two in the Reserve, one of them in the Muster
    /// Cell of an Objective that is `contested` or clear, and with
    /// `wave_out`, two out in a Wave.
    fn panel_with_objective(contested: bool, wave_out: bool) -> String {
        use crate::nanobot::Objective;
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .init_resource::<Objectives>()
            .init_resource::<Tuning>()
            .add_systems(Update, update_status_panel_system);
        let held = [IVec2::new(0, 0), IVec2::new(1, 0)];
        let objective = Objective {
            cell: IVec2::new(2, 0),
            contested,
            hostile_defenders: 0,
            muster: IVec2::new(1, 0),
        };
        let mut grid = ClaimGrid::new(8, 8);
        for cell in held.into_iter().chain([objective.cell]) {
            grid.claim(cell, SwarmId::PLAYER);
        }
        app.insert_resource(grid)
            .insert_resource(HeldGround::from_holders(
                held.map(|cell| (cell, SwarmId::PLAYER))
                    .into_iter()
                    .chain([(objective.cell, SwarmId(1))]),
            ));
        app.world_mut()
            .resource_mut::<Objectives>()
            .set(SwarmId::PLAYER, Some(objective));
        app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
        let mut calls = MusterCalls::default();
        calls.set(SwarmId::PLAYER, 2);
        app.insert_resource(calls);
        if wave_out {
            let wave = crate::nanobot::Wave {
                objective: objective.cell,
                set_out: 9,
            };
            app.insert_resource(Waves::with_out(SwarmId::PLAYER, wave, 2));
            for _ in 0..2 {
                app.world_mut().spawn((
                    Nanobot {},
                    NanobotType::Defender,
                    SwarmMember::new(SwarmId::PLAYER),
                    WaveMember {
                        muster: objective.muster,
                        returning_to: None,
                    },
                    Transform::from_translation(
                        crate::ai::get_world_from_zone(objective.cell).extend(0.0),
                    ),
                ));
            }
        }
        let at =
            |cell| Transform::from_translation(crate::ai::get_world_from_zone(cell).extend(0.0));
        for (cell, mustering) in [
            (IVec2::ZERO, false),
            (objective.muster, true),
            (IVec2::ZERO, true),
        ] {
            let mut defender = app.world_mut().spawn((
                Nanobot {},
                NanobotType::Defender,
                SwarmMember::new(SwarmId::PLAYER),
                at(cell),
            ));
            if mustering {
                defender.insert(MusterMember);
            }
        }
        let text = app
            .world_mut()
            .spawn((Text::new(""), StatusPanelText::Player))
            .id();

        app.update();

        app.world().entity(text).get::<Text>().unwrap().0.clone()
    }

    #[test]
    fn the_panel_shows_the_garrisons_the_muster_and_the_share_the_claims_call() {
        let text = panel_with_objective(false, false);
        assert!(
            text.contains(
                "\nDefenders 3 / 16   [-] [=]\n  Garrisons: 1\n  Muster: 2 / 2 (10%)\n\n"
            ),
            "one claim on an enemy-held cell calls a tenth of the army: {text}"
        );
        assert!(
            !text.contains("Wave"),
            "no Wave is asked for while the Objective is clear"
        );
    }

    #[test]
    fn a_contested_objective_shows_the_gathered_muster_and_what_the_wave_lacks() {
        let text = panel_with_objective(true, false);
        assert!(
            text.contains("  Muster: 2 / 2 (10%)\n  Wave: gathering 1 / 2\n  lacks 1 to set out\n"),
            "{text}"
        );
    }

    #[test]
    fn a_wave_out_shows_how_many_of_it_are_alive() {
        let text = panel_with_objective(true, true);
        assert!(
            text.contains(
                "\nDefenders 5 / 16   [-] [=]\n  Garrisons: 1\n  Muster: 2 / 2 (10%)\n  Wave: out, 2 alive\n  Next group: gathering 1 / 2\n  lacks 1 to set out\n"
            ),
            "{text}"
        );
        let clear = panel_with_objective(false, true);
        assert!(
            clear.contains("\n  Wave: out, 2 alive\n"),
            "a Wave out on a clear Objective keeps its line: {clear}"
        );
        assert!(!clear.contains("gathering"), "{clear}");
    }

    #[test]
    fn the_panel_names_filaments_and_idle_production() {
        let text = panel_with_objective(false, false);
        assert!(text.contains("\nFilaments: 0\n"), "{text}");
        assert!(text.ends_with("\nProduction: idle, demand met"), "{text}");
    }
}
