use std::time::Duration;

use bevy::prelude::*;
use bevy::ui::{AlignItems, BorderRadius, FlexDirection, RelativeCursorPosition, UiRect};

use crate::{
    nanobot::{
        Attack, AttackStage, Attacks, BlockedClaim, BlockedReason, DefenderPosture, DefenderRoles,
        DefenderTargets, DefenderUpkeep, Filament, GatherQuotas, GatherStop, HaulQuotas, Health,
        HeldGround, MatchOutcome, Nanobot, NanobotSprites, NanobotType, OpponentSwarm, OwnerSwarm,
        PendingClaims, PopulationDemand, ProductionFacility, ResolvedCombatFact, Stronghold,
        Strongholds, SupportCondition, Swarm, SwarmId, SwarmMember, TerritorySnapshot, WaveMember,
        swarm_presentation_color, world_to_cell,
    },
    resources::{ResourceDeposit, ResourceKind, ResourceLedger, Stockpile},
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    tuning::Tuning,
};

use super::ui_setup::FontsResource;

/// Upkeep above this share of income is said to cost the army the income.
const ARMY_COST_WARNING_SHARE: f32 = 0.8;

const WARNING_COLOR: Color = Color::srgb(1.0, 0.68, 0.40);
const ATTACK_NOTICE_DURATION: Duration = Duration::from_secs(4);
/// Shown beside the player's Defenders: the keys that lower and raise the
/// Defender Target.
const DEFENDER_TARGET_KEYS: &str = " [-] [=]";
/// Lines of Strongholds and Attacks, legends included, the panel shows.
const ARMY_LINES: usize = 8;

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

#[derive(Debug, Clone, Default)]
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
    /// The swarm's Strongholds and Attacks, by row then column.
    strongholds: Vec<(IVec2, Stronghold)>,
    attacks: Vec<(IVec2, Attack, AttackStage)>,
    facilities: u32,
    filaments: u32,
    /// The swarm's pending claims that wire cannot reach.
    blocked_claims: Vec<BlockedClaim>,
    producing_workers: u32,
    producing_haulers: u32,
    producing_defenders: u32,
    production_status: ProductionStatus,
    /// Minerals a second Workers gathered and the swarm spent, upkeep
    /// included, as the Haul Quota last measured the facilities' part.
    income: Option<(f32, f32)>,
    /// Minerals a second the Defenders cost to keep.
    upkeep: f32,
    /// Upkeep is owed that the swarm's Stockpiles could not pay.
    upkeep_unpaid: bool,
    /// How many Defenders the swarm's deposits could keep, to the nearest ten,
    /// while Defenders cost upkeep.
    deposits_keep: Option<u32>,
    /// Why gathering is stopped, when it is.
    gathering_stopped: Option<GatherStop>,
}

#[derive(Debug, Clone, Copy, Default)]
enum ProductionStatus {
    #[default]
    DemandMet,
    /// The upkeep hold keeps the army at its living Defenders though the
    /// target is higher.
    ArmyHeld,
    Producing,
    /// Minerals stand in Stockpiles, this many, that no Hauler has brought.
    WaitingForDelivery(u32),
    NoMinerals,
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
            Self::ArmyHeld
            | Self::WaitingForDelivery(_)
            | Self::NoMinerals
            | Self::NoHaulers
            | Self::Unavailable => WARNING_COLOR,
        }
    }
}

fn format_player_panel(state: &SwarmHudState, home_deposit_minerals: u32) -> String {
    let blocked = format_blocked_claims(&state.blocked_claims)
        .map_or_else(String::new, |line| format!("\n{line}"));
    format!(
        "Minerals: {}\n{}\nHome deposit minerals: {}\nFacilities: {}\n{}{blocked}\n\nPopulation: alive (want)\nWorkers: {}\nHaulers: {}\n{}\n\nProduction: {}",
        state.minerals,
        format_income(state),
        home_deposit_minerals,
        state.facilities,
        format_filaments(state),
        format_count(state.workers, state.worker_demand),
        format_count(state.haulers, state.hauler_demand),
        format_defenders(state, true),
        format_production(state),
    )
}

/// Living nanobots, then what the swarm wants of them.
fn format_count(alive: u32, wanted: u32) -> String {
    format!("{alive} (want {wanted})")
}

/// Minerals gathered and spent a second, and why gathering stopped when it has.
fn format_income(state: &SwarmHudState) -> String {
    let Some((gathered, spent)) = state.income else {
        return "Income: measuring".into();
    };
    let mut text = format!("Income: {gathered:.1}/s in, {spent:.1}/s spent");
    if state.upkeep > ARMY_COST_WARNING_SHARE * gathered {
        // The army takes the income that would grow the ground.
        text.push_str(&format!(
            "\nArmy costs {:.1} of {gathered:.1}/s income",
            state.upkeep
        ));
    } else if state.upkeep > 0.0 {
        text.push_str(&format!("\n  (upkeep {:.1}/s)", state.upkeep));
    }
    if state.upkeep_unpaid {
        text.push_str("\nUpkeep unpaid: Defenders\n  are disbanding");
    }
    if let Some(reason) = state.gathering_stopped {
        text.push_str(match reason {
            GatherStop::StorageFull => "\nGathering stopped:\n  storage full, nothing to build",
            GatherStop::NoDeposit => "\nGathering stopped:\n  no deposit on held ground",
            GatherStop::NoFreeWorker => {
                "\nGathering stopped:\n  no free Worker (wire, maintenance)"
            }
        });
    }
    text
}

fn format_spectator_details(state: &SwarmHudState) -> String {
    format!(
        "\nWorkers: {}    Haulers: {}\n{}\nMinerals: {}    Facilities: {}",
        format_count(state.workers, state.worker_demand),
        format_count(state.haulers, state.hauler_demand),
        format_defenders(state, false),
        state.minerals,
        state.facilities,
    )
}

/// Living Defenders against the Defender Target, with the keys that change
/// it beside the player's own, the Defenders on posts, those of them out in
/// Skirmish Parties, each Stronghold with
/// its share, the Defenders standing in it and those it has called, and each
/// Attack with its living members and those that set out.
/// The Defenders `capacity` minerals a second keeps at `per_minute` each, to
/// the nearest ten.
fn deposits_keep(capacity: f32, per_minute: f32) -> u32 {
    ((capacity * 60.0 / per_minute / 10.0).round() as u32) * 10
}

fn format_defenders(state: &SwarmHudState, keys: bool) -> String {
    let living = state.roles.living();
    let mut text = format!("Defenders {living} (want {})", state.defender_target);
    if keys {
        text.push_str(DEFENDER_TARGET_KEYS);
    }
    match state.deposits_keep {
        Some(0) => text.push_str("\n  Deposits keep none"),
        // An upper bound: a swarm sustained about 45 percent of it in play.
        Some(kept) => text.push_str(&format!("\n  Deposits: up to ~{kept} Defenders")),
        None => {}
    }
    text.push_str(&format!("\n  Garrisons: {}", state.roles.garrison));
    if state.roles.returning > 0 {
        text.push_str(&format!("\n  Returning: {}", state.roles.returning));
    }
    if state.roles.party > 0 {
        text.push_str(&format!("\n  Skirmishing: {}", state.roles.party));
    }
    // One short line each, under a legend, and no more than `ARMY_LINES` of
    // them, so twenty Strongholds do not run off the window.
    let mut lines = Vec::new();
    if !state.strongholds.is_empty() {
        lines.push("  S cell share standing/called".to_string());
    }
    for (cell, stronghold) in &state.strongholds {
        lines.push(format!(
            "  S {},{} {}% {}/{}",
            cell.x, cell.y, stronghold.share, stronghold.standing, stronghold.called,
        ));
    }
    if !state.attacks.is_empty() {
        lines.push("  A from>target alive/set out stage".to_string());
    }
    for (from, attack, stage) in &state.attacks {
        lines.push(format!(
            "  A {},{}>{},{} {}/{} {}",
            from.x,
            from.y,
            attack.target.x,
            attack.target.y,
            attack.alive,
            attack.set_out,
            stage.word(),
        ));
    }
    let more = lines.len().saturating_sub(ARMY_LINES);
    for line in lines.into_iter().take(ARMY_LINES) {
        text.push('\n');
        text.push_str(&line);
    }
    if more > 0 {
        text.push_str(&format!("\n  +{more} more"));
    }
    text
}

/// The claims wire cannot reach, while there are any. A way the player closed
/// by releasing a cell is theirs to open again, so that is said.
fn format_blocked_claims(claims: &[BlockedClaim]) -> Option<String> {
    let released = claims
        .iter()
        .all(|claim| claim.reason == BlockedReason::WayReleased);
    let reason = if released {
        "way released"
    } else {
        "no way for wire"
    };
    (!claims.is_empty()).then(|| format!("Claims blocked: {}\n  ({reason})", claims.len()))
}

fn format_filaments(state: &SwarmHudState) -> String {
    format!("Filaments: {}", state.filaments)
}

fn format_production(state: &SwarmHudState) -> String {
    match state.production_status {
        ProductionStatus::DemandMet => "idle, demand met".into(),
        ProductionStatus::ArmyHeld => "army held, upkeep unpaid".into(),
        ProductionStatus::WaitingForDelivery(stock) => {
            format!("waiting for delivery, {stock} minerals standing")
        }
        ProductionStatus::NoMinerals => "no minerals".into(),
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
    nanobots: Query<(&NanobotType, &SwarmMember, DefenderPosture, Option<&Health>), With<Nanobot>>,
    (strongholds, attacks, pending_claims, tuning): (
        Option<Res<Strongholds>>,
        Option<Res<Attacks>>,
        Option<Res<PendingClaims>>,
        Option<Res<Tuning>>,
    ),
    deposits: Query<(&ResourceDeposit, &OwnerSwarm)>,
    wave: Query<(&WaveMember, &SwarmMember, &Transform, Option<&Health>), With<Nanobot>>,
    ground: Option<Res<HeldGround>>,
    (facilities, filaments, stockpiles): (
        Query<(&ProductionFacility, &OwnerSwarm, Option<&SupportCondition>)>,
        Query<&OwnerSwarm, With<Filament>>,
        Query<(&Stockpile, &OwnerSwarm)>,
    ),
    (gather_quotas, haul_quotas, defender_upkeep): (
        Option<Res<GatherQuotas>>,
        Option<Res<HaulQuotas>>,
        Option<Res<DefenderUpkeep>>,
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
        let mut state = SwarmHudState {
            minerals: ledger.total_for(id, ResourceKind::Minerals),
            worker_demand: demand(NanobotType::Worker),
            hauler_demand: demand(NanobotType::Hauler),
            defender_demand: demand(NanobotType::Defender),
            defender_target: targets
                .as_deref()
                .and_then(|targets| targets.get(id))
                .unwrap_or(tuning.combat.defender_target_start),
            strongholds: strongholds
                .as_deref()
                .map_or_else(Vec::new, |strongholds| strongholds.of(id).collect()),
            attacks: attacks.as_deref().map_or_else(Vec::new, |attacks| {
                attacks
                    .of(id)
                    .map(|(from, attack)| {
                        let in_target = wave
                            .iter()
                            .filter(|(member, owner, transform, health)| {
                                owner.0 == id
                                    && member.stronghold == from
                                    && member.returning_to.is_none()
                                    && health.is_none_or(|health| health.current > 0)
                                    && world_to_cell(transform.translation.truncate())
                                        == attack.target
                            })
                            .count() as u32;
                        let held_by_another = ground.as_deref().is_some_and(|ground| {
                            ground
                                .holder(attack.target)
                                .is_some_and(|holder| holder != id)
                        });
                        (from, attack, AttackStage::of(in_target, held_by_another))
                    })
                    .collect()
            }),
            ..default()
        };
        for (kind, member, posture, health) in &nanobots {
            if member.0 == id {
                match kind {
                    NanobotType::Worker => state.workers += 1,
                    NanobotType::Hauler => state.haulers += 1,
                    NanobotType::Defender => {
                        state.defenders += 1;
                        if health.is_none_or(|health| health.current > 0) {
                            state.roles.count(posture.standing());
                        }
                    }
                }
            }
        }

        if let Some(claims) = &pending_claims {
            state.blocked_claims = claims.blocked(id).to_vec();
        }
        for owner in &filaments {
            state.filaments += u32::from(owner.0 == swarm);
        }
        let mut supported = false;
        // What a facility trying to build needs in minerals: the cost of what
        // it is trying to build, else of the smallest shortage's type.
        let mut wanted_cost = u32::MAX;
        for (facility, owner, condition) in &facilities {
            if owner.0 != swarm {
                continue;
            }
            state.facilities += 1;
            if condition.is_some_and(|condition| !condition.is_operational()) {
                continue;
            }
            supported = true;
            if let Some(kind) = facility.production_type() {
                wanted_cost = wanted_cost.min(tuning.production.cycle_cost(kind));
            }
            match facility.current_target {
                Some(NanobotType::Worker) => state.producing_workers += 1,
                Some(NanobotType::Hauler) => state.producing_haulers += 1,
                Some(NanobotType::Defender) => state.producing_defenders += 1,
                None => {}
            }
        }

        let shortage_cost = [
            (state.workers < state.worker_demand, NanobotType::Worker),
            (state.haulers < state.hauler_demand, NanobotType::Hauler),
            (
                state.defenders < state.defender_demand,
                NanobotType::Defender,
            ),
        ]
        .into_iter()
        .filter(|(short, _)| *short)
        .map(|(_, kind)| tuning.production.cycle_cost(kind))
        .min()
        .unwrap_or_default();
        let wanted_cost = if wanted_cost == u32::MAX {
            shortage_cost
        } else {
            wanted_cost
        };
        let stock = stockpiles
            .iter()
            .filter(|(stockpile, owner)| {
                owner.0 == swarm && stockpile.kind == ResourceKind::Minerals
            })
            .fold(0u32, |total, (stockpile, _)| {
                total.saturating_add(stockpile.amount)
            });
        let gather = gather_quotas
            .as_deref()
            .and_then(|quotas| quotas.economy(id));
        state.upkeep = gather.map_or(0.0, |economy| economy.upkeep);
        let per_minute = tuning.production.defender_upkeep_per_minute;
        state.deposits_keep = (per_minute > 0.0).then(|| {
            let capacity = gather.map_or(0.0, |economy| economy.income_capacity);
            deposits_keep(capacity, per_minute)
        });
        state.upkeep_unpaid = defender_upkeep
            .as_deref()
            .is_some_and(|upkeep| upkeep.account(id).debt > 0);
        state.income = haul_quotas
            .as_deref()
            .and_then(|quotas| quotas.economy(id))
            .map(|haul| (haul.income, haul.delivered_rate + state.upkeep));
        state.gathering_stopped = gather.and_then(|economy| economy.gather_stop);
        let active = state.producing_workers + state.producing_haulers + state.producing_defenders;
        let has_shortage = state.workers < state.worker_demand
            || state.haulers < state.hauler_demand
            || state.defenders < state.defender_demand;
        state.production_status = if active > 0 {
            ProductionStatus::Producing
        } else if !has_shortage {
            let army_held = defender_upkeep
                .as_deref()
                .is_some_and(|upkeep| upkeep.account(id).holds_the_army())
                && state.defender_target > state.defenders;
            if army_held {
                ProductionStatus::ArmyHeld
            } else {
                ProductionStatus::DemandMet
            }
        } else if !supported {
            ProductionStatus::Unavailable
        } else if state.haulers == 0 {
            ProductionStatus::NoHaulers
        } else if stock >= wanted_cost {
            ProductionStatus::WaitingForDelivery(stock)
        } else {
            ProductionStatus::NoMinerals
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
                Some(format_player_panel(&state, home_deposit_minerals))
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
                                (format_spectator_details(&state), Color::WHITE)
                            }
                            SpectatorSpan::Filaments => {
                                (format!("\n{}", format_filaments(&state)), Color::WHITE)
                            }
                            SpectatorSpan::Production => (
                                format!("\nProduction: {}", format_production(&state)),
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
    use crate::nanobot::{HeldGround, StrongholdMember, WaveMember};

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

    /// The player's panel with two held cells, one Defender posted to a
    /// Garrison, three called by a Stronghold of 20 percent in the first cell
    /// (two of them standing there) and, with `attacking`, two out in the
    /// Stronghold's Attack at the cell beside them.
    fn panel_with_stronghold(attacking: bool) -> String {
        let mut app = App::new();
        app.init_resource::<crate::resources::ResourceLedger>()
            .init_resource::<SessionRules>()
            .init_resource::<Tuning>()
            .add_systems(Update, update_status_panel_system);
        let (home, beside) = (IVec2::new(0, 0), IVec2::new(1, 0));
        let ground = HeldGround::from_holders([(home, SwarmId::PLAYER), (beside, SwarmId(1))]);
        let mut strongholds = Strongholds::default();
        strongholds.set(&ground, SwarmId::PLAYER, home, 20).unwrap();
        app.insert_resource(strongholds.with_counts(SwarmId::PLAYER, home, 3, 2));
        app.insert_resource(ground);
        if attacking {
            app.insert_resource(Attacks::with_attack(SwarmId::PLAYER, home, beside, 3, 2));
            for _ in 0..2 {
                app.world_mut().spawn((
                    Nanobot {},
                    NanobotType::Defender,
                    SwarmMember::new(SwarmId::PLAYER),
                    WaveMember {
                        stronghold: home,
                        returning_to: None,
                    },
                    Transform::from_translation(crate::ai::get_world_from_zone(beside).extend(0.0)),
                ));
            }
        }
        app.world_mut().spawn((Swarm {}, SwarmId::PLAYER));
        let at =
            |cell| Transform::from_translation(crate::ai::get_world_from_zone(cell).extend(0.0));
        for called in [false, true, true, true] {
            let mut defender = app.world_mut().spawn((
                Nanobot {},
                NanobotType::Defender,
                SwarmMember::new(SwarmId::PLAYER),
                at(home),
            ));
            if called {
                defender.insert(StrongholdMember { cell: home });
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
    fn the_panel_shows_the_garrisons_and_each_stronghold_with_its_share_standing_and_called() {
        let text = panel_with_stronghold(false);
        assert!(
            text.contains(
                "\nDefenders 4 (want 16) [-] [=]\n  Garrisons: 1\n  S cell share standing/called\n  S 0,0 20% 2/3\n\n"
            ),
            "{text}"
        );
        assert!(!text.contains("  A "), "no Attack is out: {text}");
    }

    #[test]
    fn an_attack_out_shows_its_living_members_and_how_many_set_out() {
        let text = panel_with_stronghold(true);
        assert!(
            text.contains(
                "\nDefenders 6 (want 16) [-] [=]\n  Garrisons: 1\n  S cell share standing/called\n  S 0,0 20% 2/3\n  A from>target alive/set out stage\n  A 0,0>1,0 2/3 fighting\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn the_panel_names_filaments_and_idle_production() {
        let text = panel_with_stronghold(false);
        assert!(text.contains("\nFilaments: 0\n"), "{text}");
        assert!(text.ends_with("\nProduction: idle, demand met"), "{text}");
    }

    #[test]
    fn the_income_line_gives_gathered_and_spent_and_why_gathering_stopped() {
        let mut state = SwarmHudState::default();
        assert_eq!(format_income(&state), "Income: measuring");
        state.income = Some((3.7, 3.3));
        assert_eq!(format_income(&state), "Income: 3.7/s in, 3.3/s spent");
        state.upkeep = 2.1;
        assert_eq!(
            format_income(&state),
            "Income: 3.7/s in, 3.3/s spent\n  (upkeep 2.1/s)"
        );
        state.upkeep = 3.1;
        assert_eq!(
            format_income(&state),
            "Income: 3.7/s in, 3.3/s spent\nArmy costs 3.1 of 3.7/s income"
        );
        state.upkeep = 2.1;
        state.upkeep_unpaid = true;
        assert_eq!(
            format_income(&state),
            "Income: 3.7/s in, 3.3/s spent\n  (upkeep 2.1/s)\nUpkeep unpaid: Defenders\n  are disbanding"
        );
        state.upkeep = 0.0;
        state.upkeep_unpaid = false;
        for (reason, words) in [
            (GatherStop::StorageFull, "storage full, nothing to build"),
            (GatherStop::NoDeposit, "no deposit on held ground"),
            (
                GatherStop::NoFreeWorker,
                "no free Worker (wire, maintenance)",
            ),
        ] {
            state.income = Some((0.0, 0.0));
            state.gathering_stopped = Some(reason);
            assert_eq!(
                format_income(&state),
                format!("Income: 0.0/s in, 0.0/s spent\nGathering stopped:\n  {words}")
            );
        }
    }

    #[test]
    fn the_defenders_line_says_how_many_defenders_the_deposits_keep() {
        assert_eq!(deposits_keep(7.5, 3.0), 150);
        assert_eq!(deposits_keep(7.4, 3.0), 150);
        assert_eq!(deposits_keep(0.0, 3.0), 0);
        assert_eq!(deposits_keep(1.0, 3.0), 20);
        let mut state = SwarmHudState::default();
        assert!(!format_defenders(&state, true).contains("Deposits"));
        state.deposits_keep = Some(150);
        assert!(
            format_defenders(&state, true)
                .starts_with("Defenders 0 (want 0) [-] [=]\n  Deposits: up to ~150 Defenders\n"),
            "{}",
            format_defenders(&state, true)
        );
        state.deposits_keep = Some(0);
        assert!(format_defenders(&state, true).contains("\n  Deposits keep none\n"));
    }

    #[test]
    fn the_panel_counts_the_players_blocked_claims_and_says_when_it_released_the_way() {
        let claims = |reasons: &[BlockedReason]| {
            reasons
                .iter()
                .enumerate()
                .map(|(x, &reason)| BlockedClaim {
                    cell: IVec2::new(x as i32, 0),
                    reason,
                })
                .collect::<Vec<_>>()
        };
        use BlockedReason::{NoWay, WalledIn, WayReleased};
        assert_eq!(format_blocked_claims(&[]), None);
        assert_eq!(
            format_blocked_claims(&claims(&[NoWay, WalledIn, WayReleased])).as_deref(),
            Some("Claims blocked: 3\n  (no way for wire)")
        );
        assert_eq!(
            format_blocked_claims(&claims(&[WayReleased; 2])).as_deref(),
            Some("Claims blocked: 2\n  (way released)")
        );
        let mut state = SwarmHudState::default();
        assert!(!format_player_panel(&state, 0).contains("blocked"));
        state.blocked_claims = claims(&[NoWay; 6]);
        let text = format_player_panel(&state, 0);
        assert!(
            text.contains("\nFilaments: 0\nClaims blocked: 6\n  (no way for wire)\n\n"),
            "{text}"
        );
    }

    #[test]
    fn counts_say_which_number_is_alive_and_which_is_wanted() {
        assert_eq!(format_count(5, 3), "5 (want 3)");
    }

    #[test]
    fn a_facility_not_building_says_why() {
        let mut state = SwarmHudState::default();
        for (status, words) in [
            (ProductionStatus::DemandMet, "idle, demand met"),
            (ProductionStatus::ArmyHeld, "army held, upkeep unpaid"),
            (ProductionStatus::NoMinerals, "no minerals"),
            (
                ProductionStatus::WaitingForDelivery(343),
                "waiting for delivery, 343 minerals standing",
            ),
            (ProductionStatus::NoHaulers, "no Haulers to deliver"),
        ] {
            state.production_status = status;
            assert_eq!(format_production(&state), words);
        }
    }
}
