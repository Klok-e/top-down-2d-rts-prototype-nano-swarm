use crate::scenario_selection::{Scenario, ScenarioSelection};
use crate::ui::scenario_menu::{MenuAction, MenuInputSet, ScenarioMenu};
use std::{
    collections::HashMap,
    io::{self, BufRead},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

use bevy::{
    camera::RenderTarget,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
};
use serde::{Deserialize, Serialize};

mod execution;
mod transport;

pub use transport::{AgentControlConfig, AgentControlPlugin, AgentControlServerError};

use crate::{
    MainCamera,
    brush_policy::{ClaimEdit, PLANES, SCALARS, SIDE},
    claim::{ClaimAction, ClaimGrid},
    fly_camera::{CameraControlError, CameraZoom2d, FlyCamera2d, set_camera_view},
    nanobot::{
        Attacks, DefenderPosture, DefenderRoles, DefenderTargets, GatherQuotas, GrowingCells,
        HaulQuotas, Health, HeldGround, MatchOutcome, Nanobot, NanobotType, OpponentSwarm,
        OwnerSwarm, PendingClaims, PlannedStructure, PopulationDemand, ProductionFacility,
        Strongholds, Structure, Swarm, SwarmEliminationState, SwarmId, SwarmMember, claimed_cells,
        pending_cells,
    },
    perf::RecordedHitches,
    reachability::{ClaimWriteError, SwarmReachabilityMap, apply_claim},
    resources::{ResourceKind, ResourceLedger, Stockpile, StockpileRole},
    session::SessionRules,
    session_lifecycle::SessionGeneration,
    strategic_runtime::StrategicController,
    zones::{ClaimError, apply_player_claim},
};

pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_WAIT_DELTA: u64 = 18_000;
pub const DEFAULT_STATE_CELL_LIMIT: u32 = 10_000;
pub const MAX_STATE_CELL_LIMIT: u32 = 10_000;
const MAX_CONTROL_RESPONSE_DURATION: Duration = Duration::from_secs(310);
const CONTROL_RESPONSE_POLL_DURATION: Duration = Duration::from_millis(10);
const MAX_CONTROL_LINE_DURATION: Duration = Duration::from_secs(30);
pub const AGENT_PROTOCOL_VERSION: u32 = 14;
pub const SUPPORTED_METHODS: [&str; 25] = [
    "session.hello",
    "state.get",
    "state.checksum",
    "perf.hitches",
    "battle.stats",
    "button.press",
    "menu.toggle",
    "watch.speed",
    "tuning.get",
    "tuning.set",
    "tuning.toggle",
    "claim",
    "release",
    "observation.get",
    "army.target",
    "stronghold.set",
    "stronghold.clear",
    "attack.order",
    "attack.odds",
    "attack.cancel",
    "camera.set",
    "camera.pan",
    "frame.wait",
    "screenshot.capture",
    "process.shutdown",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(u64),
    String(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProtocolButton {
    #[serde(rename = "menu.start")]
    MenuStart,
    #[serde(rename = "menu.standard")]
    MenuStandard,
    #[serde(rename = "menu.sandbox")]
    MenuSandbox,
    #[serde(rename = "menu.ai_battle")]
    MenuAiBattle,
    #[serde(rename = "menu.quit")]
    MenuQuit,
    #[serde(rename = "match.dismiss")]
    MatchDismiss,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentCommand {
    SessionHello,
    PerfHitches {
        after_id: Option<u64>,
    },
    BattleStats {
        after_sample: Option<u64>,
        after_hitch: Option<u64>,
        after_mineral_starvation_onset: Option<u64>,
    },
    StateGet {
        cell_offset: u32,
        cell_limit: u32,
        map_revision: Option<u64>,
        details: bool,
    },
    StateChecksum,
    ButtonPress {
        button: ProtocolButton,
    },
    MenuToggle,
    /// Report a watched session's speed, after setting it when `speed` is given:
    /// zero pauses.
    WatchSpeed {
        speed: Option<u32>,
    },
    TuningGet,
    TuningSet {
        key: String,
        value: f64,
    },
    TuningToggle {
        group: Option<String>,
    },
    CameraSet {
        x: f32,
        y: f32,
        zoom: Option<f32>,
    },
    CameraPan {
        dx: f32,
        dy: f32,
    },
    FrameWait {
        frames: u64,
        fixed_ticks: u64,
    },
    ProcessShutdown,
    ScreenshotCapture {
        name: Option<String>,
    },
    /// Claim or release one cell for `swarm`.
    ClaimEdit {
        action: ClaimAction,
        x: i32,
        y: i32,
        swarm: u32,
    },
    ObservationGet {
        swarm: u32,
    },
    /// Set the Defender Target of `swarm`.
    ArmyTarget {
        swarm: u32,
        count: u32,
    },
    /// Give `swarm`'s Held Cell a share of its Defenders as a Stronghold.
    StrongholdSet {
        swarm: u32,
        cell: IVec2,
        share: u32,
    },
    StrongholdClear {
        swarm: u32,
        cell: IVec2,
    },
    AttackOrder {
        swarm: u32,
        from: IVec2,
        target: IVec2,
    },
    AttackCancel {
        swarm: u32,
        target: IVec2,
    },
    /// What an Attack from a Stronghold at a cell would set out and meet.
    AttackOdds {
        swarm: u32,
        from: IVec2,
        target: IVec2,
    },
}

impl AgentCommand {
    fn is_player_action(&self) -> bool {
        matches!(
            self,
            Self::ClaimEdit { .. }
                | Self::ArmyTarget { .. }
                | Self::StrongholdSet { .. }
                | Self::StrongholdClear { .. }
                | Self::AttackOrder { .. }
                | Self::AttackCancel { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRequest {
    pub id: RequestId,
    pub command: AgentCommand,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AgentResponse {
    pub id: Option<RequestId>,
    pub ok: bool,
    pub frame: u64,
    pub fixed_tick: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AgentResponseError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentResponseError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentSubmitError {
    #[error("agent control request queue is full")]
    QueueFull,
    #[error("agent control request queue is disconnected")]
    Disconnected,
}

struct QueuedRequest {
    request: AgentRequest,
    reply: SyncSender<AgentResponse>,
    cancellation: RequestCancellation,
}

#[derive(Clone, Default)]
struct RequestCancellation(Arc<AtomicBool>);

impl RequestCancellation {
    fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

struct SubmittedRequest {
    response: Receiver<AgentResponse>,
    cancellation: RequestCancellation,
}

#[derive(Clone)]
pub struct AgentControlHandle {
    sender: SyncSender<QueuedRequest>,
    shared_clock: Arc<SharedAgentControlClock>,
}

impl AgentControlHandle {
    pub fn submit(
        &self,
        request: AgentRequest,
    ) -> Result<Receiver<AgentResponse>, AgentSubmitError> {
        self.submit_cancellable(request)
            .map(|submitted| submitted.response)
    }

    fn submit_cancellable(
        &self,
        request: AgentRequest,
    ) -> Result<SubmittedRequest, AgentSubmitError> {
        let (reply, response) = sync_channel(1);
        let cancellation = RequestCancellation::default();
        self.sender
            .try_send(QueuedRequest {
                request,
                reply,
                cancellation: cancellation.clone(),
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => AgentSubmitError::QueueFull,
                TrySendError::Disconnected(_) => AgentSubmitError::Disconnected,
            })?;
        Ok(SubmittedRequest {
            response,
            cancellation,
        })
    }

    fn clock(&self) -> AgentControlClock {
        AgentControlClock {
            frame: self.shared_clock.frame.load(Ordering::Acquire),
            fixed_tick: self.shared_clock.fixed_tick.load(Ordering::Acquire),
        }
    }
}

#[derive(Resource)]
struct AgentRequestInbox(Mutex<Receiver<QueuedRequest>>);

#[derive(Debug, Default, Resource)]
struct PendingButtonReleases(Vec<Entity>);

struct PendingWait {
    id: RequestId,
    reply: SyncSender<AgentResponse>,
    cancellation: RequestCancellation,
    start: AgentControlClock,
    target_frame: u64,
    target_fixed_tick: u64,
}

#[derive(Default, Resource)]
struct PendingWaits(Vec<PendingWait>);

#[derive(Resource)]
struct AgentScreenshotDirectory(PathBuf);

struct PendingScreenshot {
    id: RequestId,
    reply: SyncSender<AgentResponse>,
    cancellation: RequestCancellation,
    path: PathBuf,
    capture_clock: Option<AgentControlClock>,
}

#[derive(Default, Resource)]
struct PendingScreenshots(HashMap<Entity, PendingScreenshot>);

struct DeferredScreenshotRequest {
    id: RequestId,
    reply: SyncSender<AgentResponse>,
    cancellation: RequestCancellation,
    name: Option<String>,
}

#[derive(Default, Resource)]
struct DeferredScreenshotRequests(Vec<DeferredScreenshotRequest>);

#[derive(Default, Resource)]
struct ScreenshotSequence(u64);

#[derive(Debug, Default, Resource, Clone, Copy)]
pub struct AgentControlClock {
    pub frame: u64,
    pub fixed_tick: u64,
}

pub(crate) struct AgentControlClockPlugin;

impl Plugin for AgentControlClockPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AgentControlClock>()
            .add_systems(FixedLast, advance_agent_fixed_tick)
            .add_systems(Last, advance_agent_frame);
    }
}

pub struct AgentControlCorePlugin {
    inbox: Mutex<Option<AgentRequestInbox>>,
    shared_clock: Arc<SharedAgentControlClock>,
}

#[derive(Default)]
struct SharedAgentControlClock {
    frame: AtomicU64,
    fixed_tick: AtomicU64,
}

#[derive(Resource, Clone)]
struct SharedAgentControlClockResource(Arc<SharedAgentControlClock>);

enum IncomingControlLine {
    Data(Vec<u8>),
    TooLarge,
    Eof,
}

fn read_control_line<R, N>(
    reader: &mut R,
    stop: &AtomicBool,
    deadline: Instant,
    mut now: N,
) -> io::Result<IncomingControlLine>
where
    R: BufRead,
    N: FnMut() -> Instant,
{
    let mut line = Vec::new();
    let mut too_large = false;
    loop {
        if now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "control request line exceeded its deadline",
            ));
        }
        let buffer = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && !stop.load(Ordering::Acquire) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if buffer.is_empty() {
            return Ok(if line.is_empty() && !too_large {
                IncomingControlLine::Eof
            } else if too_large {
                IncomingControlLine::TooLarge
            } else {
                IncomingControlLine::Data(line)
            });
        }

        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let data_length = newline.unwrap_or(buffer.len());
        if !too_large {
            if line.len().saturating_add(data_length) > MAX_REQUEST_BYTES {
                too_large = true;
                line.clear();
            } else {
                line.extend_from_slice(&buffer[..data_length]);
            }
        }
        let consumed = newline.map_or(buffer.len(), |position| position + 1);
        reader.consume(consumed);

        if newline.is_some() {
            if too_large {
                return Ok(IncomingControlLine::TooLarge);
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(IncomingControlLine::Data(line));
        }
    }
}

fn extract_request_id(line: &[u8]) -> Option<RequestId> {
    serde_json::from_slice::<serde_json::Value>(line)
        .ok()?
        .get("id")
        .cloned()
        .and_then(|id| serde_json::from_value(id).ok())
}

impl AgentControlCorePlugin {
    pub fn channel(capacity: usize) -> (AgentControlHandle, Self) {
        let (sender, receiver) = sync_channel(capacity);
        let shared_clock = Arc::new(SharedAgentControlClock::default());
        (
            AgentControlHandle {
                sender,
                shared_clock: shared_clock.clone(),
            },
            Self {
                inbox: Mutex::new(Some(AgentRequestInbox(Mutex::new(receiver)))),
                shared_clock,
            },
        )
    }
}

impl Plugin for AgentControlCorePlugin {
    fn build(&self, app: &mut App) {
        let inbox = self
            .inbox
            .lock()
            .expect("agent control plugin inbox lock poisoned")
            .take()
            .expect("agent control core plugin can only be added once");
        if !app.is_plugin_added::<AgentControlClockPlugin>() {
            app.add_plugins(AgentControlClockPlugin);
        }
        app.insert_resource(inbox)
            .insert_resource(SharedAgentControlClockResource(self.shared_clock.clone()))
            .init_resource::<SessionRules>()
            .init_resource::<crate::tuning::Tuning>()
            .init_resource::<PendingButtonReleases>()
            .init_resource::<PendingWaits>()
            .init_resource::<PendingScreenshots>()
            .init_resource::<DeferredScreenshotRequests>()
            .init_resource::<ScreenshotSequence>()
            .add_observer(complete_agent_screenshot)
            .add_systems(
                PreUpdate,
                (
                    process_agent_cancellations,
                    queue_deferred_screenshots,
                    release_agent_buttons,
                    process_agent_requests,
                    draw_frames_for_frame_waits,
                )
                    .chain()
                    .after(bevy::ui::UiSystems::Focus)
                    .after(MenuInputSet::Keyboard)
                    .before(MenuInputSet::Actions),
            )
            .add_systems(
                Last,
                (stamp_pending_screenshot_clocks, complete_agent_waits)
                    .chain()
                    .after(advance_agent_frame),
            );
    }
}

fn process_agent_requests(world: &mut World) {
    let requests = {
        let inbox = world.resource::<AgentRequestInbox>();
        inbox
            .0
            .lock()
            .expect("agent control request queue lock poisoned")
            .try_iter()
            .collect::<Vec<_>>()
    };

    for queued in requests {
        if queued.cancellation.is_cancelled() {
            continue;
        }
        let clock = *world.resource::<AgentControlClock>();
        if let AgentCommand::ScreenshotCapture { name } = &queued.request.command {
            queue_agent_screenshot(
                world,
                queued.request.id,
                queued.reply,
                queued.cancellation,
                name.clone(),
                clock,
            );
            continue;
        }
        if let AgentCommand::FrameWait {
            frames,
            fixed_ticks,
        } = &queued.request.command
        {
            if (*frames == 0 && *fixed_ticks == 0)
                || *frames > MAX_WAIT_DELTA
                || *fixed_ticks > MAX_WAIT_DELTA
            {
                let _ = queued.reply.send(AgentResponse::failure(
                    queued.request.id,
                    clock,
                    "invalid_parameters",
                    format!(
                        "frame.wait requires a positive delta no greater than {MAX_WAIT_DELTA}"
                    ),
                ));
                continue;
            }
            world.resource_mut::<PendingWaits>().0.push(PendingWait {
                id: queued.request.id,
                reply: queued.reply,
                cancellation: queued.cancellation,
                start: clock,
                target_frame: clock.frame.saturating_add(*frames),
                target_fixed_tick: clock.fixed_tick.saturating_add(*fixed_ticks),
            });
            continue;
        }
        let response = execute_agent_command(world, queued.request, clock);
        let _ = queued.reply.send(response);
    }
}

/// A `frame.wait` with `frames` wants each of its frames drawn; one with only
/// `fixed_ticks` wants none.
fn draw_frames_for_frame_waits(
    clock: Res<AgentControlClock>,
    waits: Res<PendingWaits>,
    frames: Option<ResMut<crate::offscreen_frames::OffscreenFrames>>,
) {
    if let Some(mut frames) = frames
        && waits.0.iter().any(|wait| wait.target_frame > clock.frame)
    {
        frames.request();
    }
}

fn process_agent_cancellations(world: &mut World) {
    world
        .resource_mut::<PendingWaits>()
        .0
        .retain(|wait| !wait.cancellation.is_cancelled());
    world
        .resource_mut::<DeferredScreenshotRequests>()
        .0
        .retain(|request| !request.cancellation.is_cancelled());
    let screenshot_entities = world
        .resource::<PendingScreenshots>()
        .0
        .iter()
        .filter_map(|(entity, screenshot)| {
            screenshot.cancellation.is_cancelled().then_some(*entity)
        })
        .collect::<Vec<_>>();
    for entity in screenshot_entities {
        world.resource_mut::<PendingScreenshots>().0.remove(&entity);
        let _ = world.despawn(entity);
    }
}

fn queue_deferred_screenshots(world: &mut World) {
    let clock = *world.resource::<AgentControlClock>();
    if clock.frame == 0 {
        return;
    }
    let requests = std::mem::take(&mut world.resource_mut::<DeferredScreenshotRequests>().0);
    for request in requests {
        if request.cancellation.is_cancelled() {
            continue;
        }
        queue_agent_screenshot(
            world,
            request.id,
            request.reply,
            request.cancellation,
            request.name,
            clock,
        );
    }
}

fn collect_tuning(world: &World) -> serde_json::Value {
    let tuning = world.resource::<crate::tuning::Tuning>();
    let fields = crate::tuning::Tuning::fields()
        .iter()
        .map(|field| {
            let mut metadata =
                serde_json::to_value(field).expect("tuning metadata is serializable");
            metadata["value"] = serde_json::json!(tuning.get(field.key));
            metadata
        })
        .collect::<Vec<_>>();
    let editor = world.get_resource::<crate::ui::tuning_panel::TuningEditor>();
    serde_json::json!({
        "revision": world.get_resource::<crate::tuning::TuningRevision>().map_or(0, |revision| revision.revision),
        "fields": fields,
        "editor": editor.map(|editor| serde_json::json!({
            "open": editor.open,
            "focused": editor.focused,
            "expanded": editor.expanded,
            "errors": editor.errors,
        })),
    })
}

fn execute_agent_command(
    world: &mut World,
    request: AgentRequest,
    clock: AgentControlClock,
) -> AgentResponse {
    if (request.command.is_player_action()
        || matches!(
            request.command,
            AgentCommand::CameraSet { .. } | AgentCommand::CameraPan { .. }
        ))
        && world
            .get_resource::<ScenarioMenu>()
            .is_some_and(|menu| menu.blocks_world_input)
    {
        return AgentResponse::failure(
            request.id,
            clock,
            "menu_open",
            "world controls are blocked by the menu",
        );
    }
    if request.command.is_player_action()
        && world
            .get_resource::<MatchOutcome>()
            .is_some_and(|outcome| *outcome != MatchOutcome::InProgress)
    {
        return AgentResponse::failure(
            request.id,
            clock,
            "match_finished",
            "the match is already complete",
        );
    }
    let result = match request.command {
        AgentCommand::SessionHello => serde_json::json!({
            "protocol_version": AGENT_PROTOCOL_VERSION,
            "application": "nano-swarm",
            "methods": SUPPORTED_METHODS,
        }),
        AgentCommand::PerfHitches { after_id } => match world.get_resource::<RecordedHitches>() {
            Some(hitches) => serde_json::json!({
                "episodes": hitches.0.episodes_after(after_id).collect::<Vec<_>>(),
                "dropped": hitches.0.dropped(),
            }),
            None => serde_json::json!({"episodes": [], "dropped": 0}),
        },
        AgentCommand::BattleStats {
            after_sample,
            after_hitch,
            after_mineral_starvation_onset,
        } => match world.get_resource::<crate::battle_statistics::BattleRun>() {
            Some(run) => {
                run.stats_payload(after_sample, after_hitch, after_mineral_starvation_onset)
            }
            None => {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "battle_unavailable",
                    "no AI Battle is recording statistics",
                );
            }
        },
        AgentCommand::StateGet {
            cell_offset,
            cell_limit,
            map_revision,
            details,
        } => match collect_agent_state(world, cell_offset, cell_limit, map_revision, details) {
            Ok(state) => state,
            Err(current_revision) => {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "stale_state_page",
                    format!(
                        "state.get map_revision does not match current revision {current_revision}; restart at cell_offset 0"
                    ),
                );
            }
        },
        AgentCommand::StateChecksum => crate::sim_checksum::sim_checksum(world).to_json(),
        AgentCommand::ButtonPress { button } => {
            let entity = match resolve_button(world, button) {
                Ok(entity) => entity,
                Err(message) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "button_unavailable",
                        message,
                    );
                }
            };
            world.entity_mut(entity).insert(Interaction::Pressed);
            world.resource_mut::<PendingButtonReleases>().0.push(entity);
            serde_json::json!({ "button": button })
        }
        AgentCommand::TuningGet => collect_tuning(world),
        AgentCommand::TuningSet { key, value } => {
            match crate::ui::tuning_panel::edit_value(world, &key, &value.to_string()) {
                Ok(revision) => {
                    serde_json::json!({"key": key, "value": world.resource::<crate::tuning::Tuning>().get(&key), "revision": revision})
                }
                Err(error) => {
                    return AgentResponse::failure(request.id, clock, "invalid_tuning", error);
                }
            }
        }
        AgentCommand::TuningToggle { group } => {
            if !world.contains_resource::<crate::ui::tuning_panel::TuningEditor>() {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "tuning_unavailable",
                    "the tuning editor is unavailable",
                );
            }
            match crate::ui::tuning_panel::toggle_editor(world, group.as_deref()) {
                Ok(open) => serde_json::json!({"open": open}),
                Err(error) => {
                    return AgentResponse::failure(request.id, clock, "invalid_tuning", error);
                }
            }
        }
        AgentCommand::WatchSpeed { speed } => {
            if !world.contains_resource::<crate::watch::WatchedSession>() {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "session_not_watched",
                    "only an AI Battle or a replay has a speed",
                );
            }
            let mut current = world.resource_mut::<crate::watch::WatchSpeed>();
            match speed {
                Some(0) => current.pause(),
                Some(rate) if !current.run_at(rate) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "invalid_speed",
                        format!("the speed is 0 or one of {:?}", crate::watch::WATCH_SPEEDS),
                    );
                }
                _ => {}
            }
            let current = *current;
            serde_json::json!({
                "speed": current.rate(),
                "paused": current.is_paused(),
                "reached": world.resource::<crate::watch::ReachedSpeed>().get(),
            })
        }
        AgentCommand::MenuToggle => {
            let Some(mut menu) = world.get_resource_mut::<ScenarioMenu>() else {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "menu_unavailable",
                    "the scenario menu is unavailable",
                );
            };
            menu.toggle();
            serde_json::json!({ "menu_open": menu.open })
        }
        command @ (AgentCommand::CameraSet { .. } | AgentCommand::CameraPan { .. }) => {
            let camera_result = {
                let mut cameras = world.query_filtered::<(
                    &mut Transform,
                    &mut Projection,
                    &mut CameraZoom2d,
                    &mut FlyCamera2d,
                ), With<MainCamera>>();
                let Ok((mut transform, mut projection, mut camera_zoom, mut movement)) =
                    cameras.single_mut(world)
                else {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "camera_unavailable",
                        "runtime must have exactly one main camera",
                    );
                };
                let (position, requested_zoom) = match command {
                    AgentCommand::CameraSet { x, y, zoom } => (Vec2::new(x, y), zoom),
                    AgentCommand::CameraPan { dx, dy } => {
                        (transform.translation.truncate() + Vec2::new(dx, dy), None)
                    }
                    _ => unreachable!("only camera set and pan enter this branch"),
                };
                set_camera_view(
                    &mut transform,
                    &mut projection,
                    &mut camera_zoom,
                    &mut movement,
                    position,
                    requested_zoom,
                )
            };
            match camera_result {
                Ok((position, zoom)) => {
                    serde_json::json!({ "x": position.x, "y": position.y, "zoom": zoom })
                }
                Err(CameraControlError::NonFinite) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "invalid_camera",
                        CameraControlError::NonFinite.to_string(),
                    );
                }
                Err(CameraControlError::UnsupportedProjection) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "camera_unavailable",
                        CameraControlError::UnsupportedProjection.to_string(),
                    );
                }
            }
        }
        AgentCommand::FrameWait { .. } => unreachable!("frame waits are queued before execution"),
        AgentCommand::ClaimEdit {
            action,
            x,
            y,
            swarm,
        } if world
            .resource::<SessionRules>()
            .player_swarm
            .is_none_or(|player| player.0 != swarm) =>
        {
            let spectator = world.resource::<SessionRules>().player_swarm.is_none();
            match apply_outside_claim(world, SwarmId(swarm), IVec2::new(x, y), action) {
                Err(("swarm_not_driven", _)) if spectator => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "spectator_only",
                        ClaimError::SpectatorOnly.to_string(),
                    );
                }
                Ok(result) => result,
                Err((code, message)) => {
                    return AgentResponse::failure(request.id, clock, code, message);
                }
            }
        }
        AgentCommand::ArmyTarget { swarm, count } => {
            match set_army_target(world, SwarmId(swarm), count) {
                Ok(result) => result,
                Err((code, message)) => {
                    return AgentResponse::failure(request.id, clock, code, message);
                }
            }
        }
        command @ (AgentCommand::StrongholdSet { .. }
        | AgentCommand::StrongholdClear { .. }
        | AgentCommand::AttackOrder { .. }
        | AgentCommand::AttackCancel { .. }) => match army_order(world, command) {
            Ok(result) => result,
            Err((code, message)) => {
                return AgentResponse::failure(request.id, clock, code, message);
            }
        },
        AgentCommand::AttackOdds {
            swarm,
            from,
            target,
        } => attack_odds(world, SwarmId(swarm), from, target),
        AgentCommand::ObservationGet { swarm } => {
            match outside_observation(world, SwarmId(swarm)) {
                Ok(result) => result,
                Err((code, message)) => {
                    return AgentResponse::failure(request.id, clock, code, message);
                }
            }
        }
        AgentCommand::ClaimEdit { action, x, y, .. } => {
            let outcome = world
                .get_resource::<MatchOutcome>()
                .copied()
                .unwrap_or_default();
            let rules = *world.resource::<SessionRules>();
            if rules.player_swarm.is_none() {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "spectator_only",
                    ClaimError::SpectatorOnly.to_string(),
                );
            }
            if outcome != MatchOutcome::InProgress {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "match_finished",
                    ClaimError::MatchFinished.to_string(),
                );
            }
            let Some(reachability) = world.get_resource::<SwarmReachabilityMap>().cloned() else {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "runtime_unavailable",
                    "SwarmReachabilityMap resource is unavailable",
                );
            };
            let ground = world.get_resource::<HeldGround>().cloned();
            let Some(mut grid) = world.get_resource_mut::<ClaimGrid>() else {
                return AgentResponse::failure(
                    request.id,
                    clock,
                    "runtime_unavailable",
                    "ClaimGrid resource is unavailable",
                );
            };
            match apply_player_claim(
                &mut grid,
                &reachability,
                ground.as_ref(),
                outcome,
                rules,
                IVec2::new(x, y),
                action,
            ) {
                Ok(changed) => serde_json::json!({ "changed": changed }),
                Err(ClaimError::MatchFinished) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "match_finished",
                        ClaimError::MatchFinished.to_string(),
                    );
                }
                Err(ClaimError::SpectatorOnly) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "spectator_only",
                        ClaimError::SpectatorOnly.to_string(),
                    );
                }
                Err(ClaimError::OutOfBounds) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "out_of_bounds",
                        ClaimError::OutOfBounds.to_string(),
                    );
                }
                Err(ClaimError::Unreachable) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "unreachable_claim_cell",
                        ClaimError::Unreachable.to_string(),
                    );
                }
                Err(ClaimError::HeldByAnother) => {
                    return AgentResponse::failure(
                        request.id,
                        clock,
                        "cell_held_by_another",
                        ClaimError::HeldByAnother.to_string(),
                    );
                }
            }
        }
        AgentCommand::ProcessShutdown => {
            world.write_message(AppExit::Success);
            serde_json::json!({ "shutting_down": true })
        }
        AgentCommand::ScreenshotCapture { .. } => {
            unreachable!("screenshots are queued before execution")
        }
    };
    AgentResponse::success(request.id, clock, result)
}

type CommandFailure = (&'static str, String);

/// The controller of `swarm` when an outside driver chooses its edits.
fn outside_controller(
    world: &mut World,
    swarm: SwarmId,
) -> Result<Mut<'_, StrategicController>, CommandFailure> {
    let mut controllers = world.query::<&mut StrategicController>();
    controllers
        .iter_mut(world)
        .find(|controller| controller.owner() == swarm && controller.is_outside())
        .ok_or_else(|| {
            (
                "swarm_not_driven",
                format!("swarm {} is not left to an outside driver", swarm.0),
            )
        })
}

/// Claim or release for a swarm left to an outside driver, under the write rules
/// of the Strategic Controller's edits.
fn apply_outside_claim(
    world: &mut World,
    swarm: SwarmId,
    cell: IVec2,
    action: ClaimAction,
) -> Result<serde_json::Value, CommandFailure> {
    outside_controller(world, swarm)?;
    let unavailable = |name: &str| ("runtime_unavailable", format!("{name} is unavailable"));
    let reachability = world
        .get_resource::<SwarmReachabilityMap>()
        .cloned()
        .ok_or_else(|| unavailable("SwarmReachabilityMap"))?;
    let ground = world.get_resource::<HeldGround>().cloned();
    let mut grid = world
        .get_resource_mut::<ClaimGrid>()
        .ok_or_else(|| unavailable("ClaimGrid"))?;
    let changed = apply_claim(
        &mut grid,
        &reachability,
        ground.as_ref(),
        swarm,
        cell,
        action,
    )
    .map_err(|error| {
        let code = match error {
            ClaimWriteError::OutOfBounds => "out_of_bounds",
            ClaimWriteError::Unreachable => "unreachable_claim_cell",
            ClaimWriteError::HeldByAnother => "cell_held_by_another",
        };
        (code, error.to_string())
    })?;
    if changed {
        outside_controller(world, swarm)?.note_outside_edit(ClaimEdit { cell, action });
    }
    Ok(serde_json::json!({ "changed": changed }))
}

/// Give an order to the Strongholds and Attacks of the player's swarm, or of
/// a swarm left to an outside driver, through the write functions the
/// player's controls use. A refusal fails with its reason.
fn army_order(
    world: &mut World,
    command: AgentCommand,
) -> Result<serde_json::Value, CommandFailure> {
    let (swarm, cell) = match command {
        AgentCommand::StrongholdSet { swarm, cell, .. }
        | AgentCommand::StrongholdClear { swarm, cell } => (swarm, cell),
        AgentCommand::AttackOrder { swarm, from, .. } => (swarm, from),
        AgentCommand::AttackCancel { swarm, target } => (swarm, target),
        _ => unreachable!("only army orders are given here"),
    };
    let swarm = SwarmId(swarm);
    let player = world.resource::<SessionRules>().player_swarm;
    if player != Some(swarm) {
        match outside_controller(world, swarm) {
            Err(("swarm_not_driven", _)) if player.is_none() => {
                return Err(("spectator_only", ClaimError::SpectatorOnly.to_string()));
            }
            Err(failure) => return Err(failure),
            Ok(_) => {}
        }
    }
    let unavailable = |name: &str| ("runtime_unavailable", format!("{name} is unavailable"));
    let refused = |code: &'static str, message: &'static str| (code, message.to_string());
    let cell_json = |cell: IVec2| serde_json::json!([cell.x, cell.y]);
    match command {
        AgentCommand::StrongholdSet { share, .. } => {
            world.resource_scope(|world, mut strongholds: Mut<Strongholds>| {
                let ground = world
                    .get_resource::<HeldGround>()
                    .ok_or_else(|| unavailable("HeldGround"))?;
                strongholds
                    .set(ground, swarm, cell, share)
                    .map_err(|refusal| refused(refusal.code(), refusal.message()))
            })?;
            Ok(serde_json::json!({ "cell": cell_json(cell), "share": share }))
        }
        AgentCommand::StrongholdClear { .. } => {
            world
                .get_resource_mut::<Strongholds>()
                .ok_or_else(|| unavailable("Strongholds"))?
                .clear(swarm, cell)
                .map_err(|refusal| refused(refusal.code(), refusal.message()))?;
            Ok(serde_json::json!({ "cell": cell_json(cell) }))
        }
        AgentCommand::AttackOrder { from, target, .. } => {
            world.resource_scope(|world, mut attacks: Mut<Attacks>| {
                let (Some(strongholds), Some(ground)) = (
                    world.get_resource::<Strongholds>(),
                    world.get_resource::<HeldGround>(),
                ) else {
                    return Err(unavailable("Strongholds"));
                };
                attacks
                    .order(strongholds, ground, swarm, from, target)
                    .map_err(|refusal| refused(refusal.code(), refusal.message()))
            })?;
            Ok(serde_json::json!({ "from": cell_json(from), "target": cell_json(target) }))
        }
        AgentCommand::AttackCancel { target, .. } => {
            world
                .get_resource_mut::<Attacks>()
                .ok_or_else(|| unavailable("Attacks"))?
                .cancel(swarm, target)
                .map_err(|refusal| refused(refusal.code(), refusal.message()))?;
            Ok(serde_json::json!({ "target": cell_json(target) }))
        }
        _ => unreachable!("only army orders are given here"),
    }
}

/// What an Attack ordered now from `swarm`'s Stronghold `from` at `target`
/// would set out and meet, counted as the player's targeting line and the
/// scripted plans count it: the Defenders standing in the Stronghold, those it
/// has called that are still walking, the hostile Defenders within the Threat
/// response reach of the target, the Wave an even fight there takes and the
/// verdict. Read-only; `refusal` is what an order would be refused with.
fn attack_odds(world: &mut World, swarm: SwarmId, from: IVec2, target: IVec2) -> serde_json::Value {
    use crate::nanobot::{
        AttackOdds, Verdict, defender_strength_multiplier, hostile_defenders_near,
    };
    let tuning = world
        .get_resource::<crate::tuning::Tuning>()
        .cloned()
        .unwrap_or_default();
    let mut responders = world.query_filtered::<crate::nanobot::ThreatResponder, With<Nanobot>>();
    let hostiles = crate::nanobot::hostile_defenders(swarm, &tuning, responders.iter(world));
    let (Some(strongholds), Some(attacks), Some(ground)) = (
        world.get_resource::<Strongholds>(),
        world.get_resource::<Attacks>(),
        world.get_resource::<HeldGround>(),
    ) else {
        return serde_json::json!({ "refusal": "runtime_unavailable" });
    };
    let refusal = attacks
        .check(strongholds, ground, swarm, from, target)
        .err()
        .map(crate::nanobot::AttackRefusal::code);
    let (set_out, walking) = attacks.crowd(strongholds, swarm, from).unwrap_or((0, 0));
    let reach = tuning.combat.threat_response_reach_cells;
    let hostile = hostile_defenders_near(target, &hostiles);
    let odds = AttackOdds::new(
        set_out,
        walking,
        hostile,
        f64::from(defender_strength_multiplier(true, &tuning)),
    );
    serde_json::json!({
        "from": [from.x, from.y],
        "target": [target.x, target.y],
        "refusal": refusal,
        "set_out": odds.set_out,
        "walking": odds.walking,
        "hostile_nearby": hostile,
        "reach": reach,
        "needed": odds.needed,
        "verdict": match odds.verdict {
            Verdict::Good => "good",
            Verdict::Even => "even",
            Verdict::Poor => "poor",
        },
    })
}

/// Set the Defender Target of any swarm of the match.
fn set_army_target(
    world: &mut World,
    swarm: SwarmId,
    count: u32,
) -> Result<serde_json::Value, CommandFailure> {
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
    let mut targets = world.get_resource_mut::<DefenderTargets>().ok_or((
        "runtime_unavailable",
        "DefenderTargets is unavailable".to_string(),
    ))?;
    targets.set_by_driver(swarm, count);
    Ok(serde_json::json!({ "swarm": swarm.0, "defender_target": count }))
}

/// The observation a model reads for a swarm left to an outside driver, as of
/// its latest decision.
fn outside_observation(
    world: &mut World,
    swarm: SwarmId,
) -> Result<serde_json::Value, CommandFailure> {
    let session = world
        .get_resource::<SessionGeneration>()
        .map_or(0, |generation| generation.0);
    let controller = outside_controller(world, swarm)?;
    let (tick, input, board) = controller.latest_observation().ok_or((
        "observation_unavailable",
        format!("swarm {} has not decided yet", swarm.0),
    ))?;
    let first = board.cell(0);
    let mut hex = String::with_capacity(2 * input.len());
    for byte in input {
        use std::fmt::Write;
        write!(hex, "{byte:02x}").expect("writing to a string succeeds");
    }
    Ok(serde_json::json!({
        "swarm": swarm.0,
        "session": session,
        "tick": tick,
        "board": {
            "side": SIDE,
            "first_cell": [first.x, first.y],
            "step": board.cell(1).x - first.x,
        },
        "planes": PLANES,
        "scalars": SCALARS,
        "input": hex,
    }))
}

fn collect_agent_state(
    world: &mut World,
    cell_offset: u32,
    cell_limit: u32,
    map_revision: Option<u64>,
    details: bool,
) -> Result<serde_json::Value, u64> {
    let map = if let Some(grid) = world.get_resource::<ClaimGrid>() {
        let current_revision = grid.revision();
        if map_revision.is_some_and(|revision| revision != current_revision)
            || (cell_offset > 0 && map_revision.is_none())
        {
            return Err(current_revision);
        }
        let active_cell_total = grid.iter_active_cells().count();
        let page_cells = grid
            .iter_active_cells()
            .skip(cell_offset as usize)
            .take(cell_limit as usize)
            .collect::<Vec<_>>();
        let active_cells = page_cells
            .iter()
            .map(|(cell, claims)| {
                let owners = claims.owners().map(|owner| owner.0).collect::<Vec<_>>();
                serde_json::json!({ "x": cell.x, "y": cell.y, "owners": owners })
            })
            .collect::<Vec<_>>();
        let next_cell_offset = (cell_offset as usize + active_cells.len() < active_cell_total)
            .then_some(cell_offset.saturating_add(active_cells.len() as u32));
        Some(serde_json::json!({
            "width": grid.width(),
            "height": grid.height(),
            "map_revision": current_revision,
            "active_cells": active_cells,
            "active_cell_total": active_cell_total,
            "next_cell_offset": next_cell_offset,
        }))
    } else {
        None
    };
    if cell_offset > 0 {
        return Ok(serde_json::json!({ "map": map }));
    }

    let camera = {
        let mut query = world.query_filtered::<(&Transform, &CameraZoom2d), With<MainCamera>>();
        query.single(world).ok().map(|(transform, zoom)| {
            serde_json::json!({
                "x": transform.translation.x,
                "y": transform.translation.y,
                "zoom": zoom.zoom,
            })
        })
    };
    let outcome = world
        .get_resource::<MatchOutcome>()
        .copied()
        .unwrap_or_default();
    let elimination = world
        .get_resource::<SwarmEliminationState>()
        .cloned()
        .unwrap_or_default();
    let rules = world
        .get_resource::<SessionRules>()
        .copied()
        .unwrap_or_default();
    let opponent_eliminated = rules
        .player_swarm
        .and_then(|player| {
            let mut query = world.query_filtered::<&SwarmId, With<Swarm>>();
            query.iter(world).find(|id| **id != player).copied()
        })
        .map(|id| elimination.is_eliminated(id))
        .unwrap_or(false);
    let match_state = serde_json::json!({
        "outcome": rules.outcome_name(outcome),
        "player_eliminated": rules.player_swarm.map(|id| elimination.is_eliminated(id)).unwrap_or(false),
        "opponent_eliminated": opponent_eliminated,
    });

    let mut swarms = {
        let mut query =
            world.query_filtered::<(Entity, &SwarmId, Option<&OpponentSwarm>), With<Swarm>>();
        query
            .iter(world)
            .map(|(entity, id, opponent)| (entity, *id, opponent.is_some()))
            .collect::<Vec<_>>()
    };
    swarms.sort_by_key(|(_, id, _)| *id);
    let bots = {
        let mut query = world.query_filtered::<(
            &SwarmMember,
            &NanobotType,
            Option<&Health>,
            Option<&Transform>,
        ), With<Nanobot>>();
        query
            .iter(world)
            .map(|(member, kind, health, transform)| {
                (
                    member.0,
                    *kind,
                    health.map(|health| (health.current, health.max)),
                    transform.map(|transform| transform.translation.truncate()),
                )
            })
            .collect::<Vec<_>>()
    };
    let defenders = {
        let mut query = world.query_filtered::<(
            &SwarmMember,
            &NanobotType,
            Option<&Health>,
            DefenderPosture,
        ), With<Nanobot>>();
        query
            .iter(world)
            .filter(|(_, kind, health, ..)| {
                **kind == NanobotType::Defender && health.is_none_or(|health| health.current > 0)
            })
            .map(|(member, _, _, posture)| (member.0, posture.standing()))
            .collect::<Vec<_>>()
    };
    let production = world.resource::<crate::tuning::Tuning>().production.clone();
    let facilities = {
        let mut query = world.query::<(&ProductionFacility, &OwnerSwarm, Option<&Structure>)>();
        query
            .iter(world)
            .map(|(facility, owner, condition)| {
                let active = condition.is_none_or(Structure::is_operational)
                    && facility.is_busy(&production);
                (owner.0, active)
            })
            .collect::<Vec<_>>()
    };
    let sources = {
        let mut query = world
            .query_filtered::<(&Stockpile, &OwnerSwarm, &StockpileRole), Without<PlannedStructure>>(
            );
        query
            .iter(world)
            .filter(|(stockpile, _, role)| {
                stockpile.kind == ResourceKind::Minerals && **role == StockpileRole::Source
            })
            .map(|(_, owner, _)| owner.0)
            .collect::<Vec<_>>()
    };
    let ledger = world.get_resource::<ResourceLedger>().cloned();
    let gather = world.get_resource::<GatherQuotas>();
    let haul = world.get_resource::<HaulQuotas>();
    let upkeep = world.get_resource::<crate::nanobot::DefenderUpkeep>();
    let economy = |id, swarm_entity| {
        let gather = gather.and_then(|quotas| quotas.economy(id));
        let haul = haul.and_then(|quotas| quotas.economy(id));
        let account = upkeep.map(|upkeep| upkeep.account(id));
        serde_json::json!({
            "income": haul.map(|haul| haul.income),
            "spending_capacity": gather.map(|gather| gather.spending_capacity),
            "upkeep": gather.map(|gather| gather.upkeep),
            "income_capacity": gather.map(|gather| gather.income_capacity),
            "upkeep_paid": account.map(|account| account.paid),
            "upkeep_debt": account.map(|account| account.debt),
            "defenders_disbanded": account.map(|account| account.disbanded),
            "reserve_target": gather.map(|gather| gather.reserve_target),
            "reserve_stock": gather.map(|gather| gather.reserve_stock),
            "source_stockpiles": sources.iter().filter(|owner| **owner == swarm_entity).count(),
            "gather_rate": gather.map(|gather| gather.gather_rate),
            "gathering_workers": gather.map(|gather| gather.gathering_workers),
            "gather_quota": gather.map(|gather| gather.gather_quota),
            "income_headroom": gather.map(|gather| gather.income_headroom),
            "haul_quota": haul.map(|haul| haul.haul_quota),
            "delivered_rate": haul.map(|haul| haul.delivered_rate),
        })
    };
    let held_ground = world.get_resource::<HeldGround>();
    let defender_targets = world.get_resource::<DefenderTargets>();
    let growing_cells = world.get_resource::<GrowingCells>();
    let pending_claims = world.get_resource::<PendingClaims>();
    let automatic = world.get_resource::<crate::nanobot::AutomaticClaims>();
    let strongholds = world.get_resource::<crate::nanobot::Strongholds>();
    let attacks = world.get_resource::<crate::nanobot::Attacks>();
    let grid = world.get_resource::<ClaimGrid>();
    let ground = |id| {
        let cells = held_ground.map_or_else(Vec::new, |ground| ground.held_cells(id));
        let held = |cut_off_only: bool| {
            cells
                .iter()
                .filter(|(_, cut_off)| *cut_off || !cut_off_only)
                .map(|(cell, _)| [cell.x, cell.y])
                .collect::<Vec<_>>()
        };
        let coordinates = |cells: Vec<IVec2>| {
            cells
                .iter()
                .map(|cell| [cell.x, cell.y])
                .collect::<Vec<_>>()
        };
        let claimed = grid.map_or_else(Vec::new, |grid| claimed_cells(grid, id));
        let pending = grid
            .zip(held_ground)
            .map_or_else(Vec::new, |(grid, ground)| pending_cells(grid, ground, id));
        let mut roles = DefenderRoles::default();
        for (_, standing) in defenders.iter().filter(|(swarm, _)| *swarm == id) {
            roles.count(*standing);
        }
        let counts = attacks
            .map(|attacks| attacks.counts(id))
            .unwrap_or_default();
        serde_json::json!({
            "held_cells": held(false),
            "cut_off_cells": held(true),
            "claimed_cells": coordinates(claimed),
            "pending_cells": coordinates(pending),
            "automatic_claims": automatic.map_or(0, |automatic| automatic.made(id)),
            "growing_cells": coordinates(
                growing_cells.map_or_else(Vec::new, |growing| growing.get(id).to_vec())
            ),
            "waiting_claims": coordinates(
                pending_claims.map_or_else(Vec::new, |claims| claims.waiting(id).to_vec())
            ),
            "blocked_claims": pending_claims.map_or_else(Vec::new, |claims| {
                claims
                    .blocked(id)
                    .iter()
                    .map(|claim| {
                        serde_json::json!({
                            "cell": [claim.cell.x, claim.cell.y],
                            "reason": claim.reason.name(),
                        })
                    })
                    .collect()
            }),
            "strongholds": strongholds.map_or_else(Vec::new, |strongholds| {
                strongholds
                    .of(id)
                    .map(|(cell, stronghold)| {
                        serde_json::json!({
                            "cell": [cell.x, cell.y],
                            "share": stronghold.share,
                            "called": stronghold.called,
                            "standing": stronghold.standing,
                        })
                    })
                    .collect()
            }),
            "attacks": attacks.map_or_else(Vec::new, |attacks| {
                attacks
                    .of(id)
                    .map(|(from, attack)| {
                        serde_json::json!({
                            "from": [from.x, from.y],
                            "target": [attack.target.x, attack.target.y],
                            "alive": attack.alive,
                            "set_out": attack.set_out,
                        })
                    })
                    .collect()
            }),
            "defenders": {
                "garrison": roles.garrison,
                "stronghold": roles.stronghold,
                "wave": roles.wave,
                "returning": roles.returning,
                "party": roles.party,
            },
            "attack_counts": {
                "ordered": counts.ordered,
                "cancelled": counts.cancelled,
                "won": counts.won,
                "lost": counts.lost,
            },
        })
    };
    let demand = world
        .get_resource::<PopulationDemand>()
        .map(|demand| {
            swarms
                .iter()
                .map(|(_, id, _)| {
                    (
                        *id,
                        [
                            demand.desired_for(*id, NanobotType::Worker),
                            demand.desired_for(*id, NanobotType::Hauler),
                            demand.desired_for(*id, NanobotType::Defender),
                        ],
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let swarms = swarms
        .into_iter()
        .map(|(swarm_entity, id, opponent)| {
            let mut population = [0u32; NanobotType::COUNT];
            let mut health_current = 0u32;
            let mut health_max = 0u32;
            let mut position_sum = Vec2::ZERO;
            let mut positioned = 0u32;
            for (member, kind, health, position) in &bots {
                if *member != id {
                    continue;
                }
                population[nanobot_type_index(*kind)] += 1;
                if let Some((current, max)) = health {
                    health_current = health_current.saturating_add(*current);
                    health_max = health_max.saturating_add(*max);
                }
                if let Some(position) = position {
                    position_sum += *position;
                    positioned += 1;
                }
            }
            let centroid = (positioned > 0).then(|| {
                let position = position_sum / positioned as f32;
                serde_json::json!({ "x": position.x, "y": position.y })
            });
            let (facility_count, active_facilities) = facilities
                .iter()
                .filter(|(owner, _)| *owner == swarm_entity)
                .fold((0u32, 0u32), |(total, active), (_, busy)| {
                    (total + 1, active + u32::from(*busy))
                });
            let desired = |kind| {
                demand
                    .iter()
                    .find(|(demand_id, _)| *demand_id == id)
                    .map(|(_, desired)| desired[nanobot_type_index(kind)])
                    .unwrap_or_default()
            };

            serde_json::json!({
                "id": id.0,
                "opponent": opponent,
                "eliminated": elimination.is_eliminated(id),
                "population": {
                    "worker": population[nanobot_type_index(NanobotType::Worker)],
                    "hauler": population[nanobot_type_index(NanobotType::Hauler)],
                    "defender": population[nanobot_type_index(NanobotType::Defender)],
                },
                "defender_target": defender_targets.and_then(|targets| targets.get(id)),
                "demand": {
                    "worker": desired(NanobotType::Worker),
                    "hauler": desired(NanobotType::Hauler),
                    "defender": desired(NanobotType::Defender),
                },
                "health": { "current": health_current, "max": health_max },
                "centroid": centroid,
                "minerals": ledger
                    .as_ref()
                    .map(|ledger| ledger.total_for(id, ResourceKind::Minerals))
                    .unwrap_or_default(),
                "facilities": { "total": facility_count, "active": active_facilities },
                "economy": economy(id, swarm_entity),
                "ground": ground(id),
            })
        })
        .collect::<Vec<_>>();

    let scenario = world.get_resource::<ScenarioSelection>().map(|selection| serde_json::json!({
        "current": selection.current, "next_launch": selection.next_launch, "save_error": selection.error,
        "menu_open": world.get_resource::<ScenarioMenu>().is_some_and(|menu| menu.open),
    }));
    let mut state = serde_json::json!({
        "scenario": scenario,
        "map": map,
        "camera": camera,
        "match": match_state,
        "swarms": swarms,
    });
    if details {
        state["execution"] = execution::collect(world);
    }
    Ok(state)
}

fn nanobot_type_index(kind: NanobotType) -> usize {
    match kind {
        NanobotType::Worker => 0,
        NanobotType::Hauler => 1,
        NanobotType::Defender => 2,
    }
}

fn resolve_button(world: &mut World, button: ProtocolButton) -> Result<Entity, &'static str> {
    use crate::ui::match_banner::{MatchBannerDismiss, MatchBannerRoot};

    let menu_open = world
        .get_resource::<ScenarioMenu>()
        .is_some_and(|menu| menu.open);
    let entity = if let Some(action) = button.menu_action() {
        if !menu_open {
            return Err("open the menu first");
        }
        world
            .query::<(Entity, &MenuAction)>()
            .iter(world)
            .find_map(|(entity, marker)| (*marker == action).then_some(entity))
    } else {
        let finished = world
            .get_resource::<MatchOutcome>()
            .is_some_and(|outcome| *outcome != MatchOutcome::InProgress);
        let visible = world
            .query_filtered::<&Visibility, With<MatchBannerRoot>>()
            .single(world)
            .is_ok_and(|visibility| *visibility == Visibility::Visible);
        if menu_open || !finished || !visible {
            return Err("the match banner is unavailable");
        }
        world
            .query_filtered::<Entity, With<MatchBannerDismiss>>()
            .single(world)
            .ok()
    };
    entity.ok_or("requested UI button is unavailable")
}

fn release_agent_buttons(world: &mut World) {
    let entities = std::mem::take(&mut world.resource_mut::<PendingButtonReleases>().0);
    for entity in entities {
        if let Some(mut interaction) = world.get_mut::<Interaction>(entity) {
            *interaction = Interaction::None;
        }
    }
}

fn queue_agent_screenshot(
    world: &mut World,
    id: RequestId,
    reply: SyncSender<AgentResponse>,
    cancellation: RequestCancellation,
    name: Option<String>,
    clock: AgentControlClock,
) {
    if !world.resource::<PendingScreenshots>().0.is_empty()
        || !world.resource::<DeferredScreenshotRequests>().0.is_empty()
    {
        let _ = reply.send(AgentResponse::failure(
            id,
            clock,
            "screenshot_in_progress",
            "another screenshot capture is already in progress",
        ));
        return;
    }
    if clock.frame == 0 {
        world
            .resource_mut::<DeferredScreenshotRequests>()
            .0
            .push(DeferredScreenshotRequest {
                id,
                reply,
                cancellation,
                name,
            });
        return;
    }
    let target = {
        let mut cameras = world.query_filtered::<&RenderTarget, With<MainCamera>>();
        cameras.single(world).ok().cloned()
    };
    let Some(target) = target else {
        let _ = reply.send(AgentResponse::failure(
            id,
            clock,
            "camera_unavailable",
            "runtime must have exactly one main camera render target",
        ));
        return;
    };
    let path = match next_screenshot_path(world, name.as_deref()) {
        Ok(path) => path,
        Err((code, message)) => {
            let _ = reply.send(AgentResponse::failure(id, clock, code, message));
            return;
        }
    };

    let entity = world.spawn(Screenshot(target)).id();
    world.resource_mut::<PendingScreenshots>().0.insert(
        entity,
        PendingScreenshot {
            id,
            reply,
            cancellation,
            path,
            capture_clock: None,
        },
    );
}

fn stamp_pending_screenshot_clocks(
    clock: Res<AgentControlClock>,
    mut pending: ResMut<PendingScreenshots>,
) {
    for screenshot in pending.0.values_mut() {
        screenshot.capture_clock.get_or_insert(*clock);
    }
}

fn next_screenshot_path(
    world: &mut World,
    requested_name: Option<&str>,
) -> Result<PathBuf, (&'static str, String)> {
    let directory = world
        .get_resource::<AgentScreenshotDirectory>()
        .map(|directory| directory.0.clone())
        .ok_or_else(|| {
            (
                "runtime_unavailable",
                "screenshot directory is unavailable".to_string(),
            )
        })?;
    let directory = if directory.is_absolute() {
        directory
    } else {
        std::env::current_dir()
            .map_err(|error| ("screenshot_failed", error.to_string()))?
            .join(directory)
    };
    std::fs::create_dir_all(&directory)
        .map_err(|error| ("screenshot_failed", error.to_string()))?;
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| ("screenshot_failed", error.to_string()))?;

    let stem = match requested_name {
        Some(name)
            if !name.is_empty()
                && name.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                }) =>
        {
            name.to_string()
        }
        Some(_) => {
            return Err((
                "invalid_screenshot_name",
                "screenshot name may contain only ASCII letters, digits, '-' and '_'".to_string(),
            ));
        }
        None => "capture".to_string(),
    };
    let sequence = {
        let mut sequence = world.resource_mut::<ScreenshotSequence>();
        let current = sequence.0;
        sequence.0 = sequence.0.saturating_add(1);
        current
    };
    Ok(directory.join(format!("{stem}-{}-{sequence:06}.png", std::process::id())))
}

fn complete_agent_screenshot(
    capture: On<ScreenshotCaptured>,
    mut pending: ResMut<PendingScreenshots>,
    clock: Res<AgentControlClock>,
) {
    let Some(pending) = pending.0.remove(&capture.entity) else {
        return;
    };
    if pending.cancellation.is_cancelled() {
        return;
    }
    let capture_clock = pending.capture_clock.unwrap_or(*clock);
    let size = capture.image.texture_descriptor.size;
    let image = capture
        .image
        .clone()
        .try_into_dynamic()
        .map_err(|error| error.to_string())
        .map(|image| image.to_rgb8());
    if pending.cancellation.is_cancelled() {
        return;
    }
    let save_result = image
        .and_then(|image| image.save(&pending.path).map_err(|error| error.to_string()))
        .and_then(|()| {
            std::fs::set_permissions(&pending.path, std::fs::Permissions::from_mode(0o600))
                .map_err(|error| error.to_string())?;
            Ok(())
        });
    if pending.cancellation.is_cancelled() {
        let _ = std::fs::remove_file(&pending.path);
        return;
    }
    let response = match save_result {
        Ok(()) => AgentResponse::success(
            pending.id,
            *clock,
            serde_json::json!({
                "path": pending.path.to_string_lossy(),
                "width": size.width,
                "height": size.height,
                "capture_frame": capture_clock.frame,
                "capture_fixed_tick": capture_clock.fixed_tick,
            }),
        ),
        Err(error) => AgentResponse::failure(
            pending.id,
            *clock,
            "screenshot_failed",
            format!("failed to save screenshot: {error}"),
        ),
    };
    let _ = pending.reply.send(response);
}

impl AgentResponse {
    fn success(id: RequestId, clock: AgentControlClock, result: serde_json::Value) -> Self {
        Self {
            id: Some(id),
            ok: true,
            frame: clock.frame,
            fixed_tick: clock.fixed_tick,
            result: Some(result),
            error: None,
        }
    }

    fn failure(
        id: RequestId,
        clock: AgentControlClock,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::failure_with_optional_id(Some(id), clock, code, message)
    }

    fn failure_with_optional_id(
        id: Option<RequestId>,
        clock: AgentControlClock,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id,
            ok: false,
            frame: clock.frame,
            fixed_tick: clock.fixed_tick,
            result: None,
            error: Some(AgentResponseError {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

fn advance_agent_frame(
    mut clock: ResMut<AgentControlClock>,
    shared: Option<Res<SharedAgentControlClockResource>>,
) {
    clock.frame = clock.frame.saturating_add(1);
    if let Some(shared) = shared {
        shared.0.frame.store(clock.frame, Ordering::Release);
    }
}

fn advance_agent_fixed_tick(
    mut clock: ResMut<AgentControlClock>,
    shared: Option<Res<SharedAgentControlClockResource>>,
) {
    clock.fixed_tick = clock.fixed_tick.saturating_add(1);
    if let Some(shared) = shared {
        shared
            .0
            .fixed_tick
            .store(clock.fixed_tick, Ordering::Release);
    }
}

fn complete_agent_waits(
    clock: Res<AgentControlClock>,
    battle: Option<Res<crate::battle_statistics::BattleRun>>,
    mut pending: ResMut<PendingWaits>,
) {
    let halt_reason = battle.and_then(|run| run.halt_reason());
    let mut remaining = Vec::new();
    for wait in std::mem::take(&mut pending.0) {
        if wait.cancellation.is_cancelled() {
            continue;
        }
        let ticks_short = clock.fixed_tick < wait.target_fixed_tick;
        if clock.frame < wait.target_frame || (ticks_short && halt_reason.is_none()) {
            remaining.push(wait);
            continue;
        }
        let mut result = serde_json::json!({
            "waited_frames": clock.frame.saturating_sub(wait.start.frame),
            "waited_fixed_ticks": clock.fixed_tick.saturating_sub(wait.start.fixed_tick),
        });
        if ticks_short {
            result["halted"] = serde_json::to_value(halt_reason).unwrap();
        }
        let _ = wait
            .reply
            .send(AgentResponse::success(wait.id, *clock, result));
    }
    pending.0 = remaining;
}

impl ProtocolButton {
    fn menu_action(self) -> Option<MenuAction> {
        Some(match self {
            Self::MenuStart => MenuAction::Start,
            Self::MenuStandard => MenuAction::Select(Scenario::Standard),
            Self::MenuSandbox => MenuAction::Select(Scenario::Sandbox),
            Self::MenuAiBattle => MenuAction::Select(Scenario::AiBattle),
            Self::MenuQuit => MenuAction::Quit,
            _ => return None,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("request exceeds {limit} byte limit")]
    RequestTooLarge { limit: usize },
    #[error("invalid JSON request: {0}")]
    InvalidJson(serde_json::Error),
    #[error("unknown method: {0}")]
    UnknownMethod(String),
    #[error("invalid request parameters: {0}")]
    InvalidParameters(String),
}

impl ProtocolError {
    fn response_code(&self) -> &'static str {
        match self {
            Self::RequestTooLarge { .. } => "request_too_large",
            Self::InvalidJson(_) => "invalid_request",
            Self::UnknownMethod(_) => "unknown_method",
            Self::InvalidParameters(_) => "invalid_parameters",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRequest {
    id: RequestId,
    method: String,
    #[serde(default)]
    params: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimEditParams {
    x: i32,
    y: i32,
    swarm: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservationGetParams {
    swarm: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArmyTargetParams {
    swarm: u32,
    count: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrongholdSetParams {
    swarm: u32,
    cell: [i32; 2],
    share: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrongholdClearParams {
    swarm: u32,
    cell: [i32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttackOrderParams {
    swarm: u32,
    from: [i32; 2],
    target: [i32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttackOddsParams {
    swarm: u32,
    from: [i32; 2],
    target: [i32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttackCancelParams {
    swarm: u32,
    target: [i32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ButtonPressParams {
    button: ProtocolButton,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TuningSetParams {
    key: String,
    value: f64,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TuningToggleParams {
    #[serde(default)]
    group: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraSetParams {
    x: f32,
    y: f32,
    #[serde(default)]
    zoom: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraPanParams {
    dx: f32,
    dy: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameWaitParams {
    #[serde(default)]
    frames: u64,
    #[serde(default)]
    fixed_ticks: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateGetParams {
    #[serde(default)]
    cell_offset: u32,
    #[serde(default = "default_state_cell_limit")]
    cell_limit: u32,
    #[serde(default)]
    map_revision: Option<u64>,
    #[serde(default)]
    details: bool,
}

impl Default for StateGetParams {
    fn default() -> Self {
        Self {
            cell_offset: 0,
            cell_limit: DEFAULT_STATE_CELL_LIMIT,
            map_revision: None,
            details: false,
        }
    }
}

fn default_state_cell_limit() -> u32 {
    DEFAULT_STATE_CELL_LIMIT
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenshotCaptureParams {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchSpeedParams {
    speed: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PerfHitchesParams {
    after_id: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct BattleStatsParams {
    after_sample: Option<u64>,
    after_hitch: Option<u64>,
    after_mineral_starvation_onset: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyParams {}

fn require_empty_params(params: serde_json::Value) -> Result<(), ProtocolError> {
    if params.is_null() {
        return Ok(());
    }
    serde_json::from_value::<EmptyParams>(params)
        .map(|_| ())
        .map_err(ProtocolError::InvalidJson)
}

pub fn parse_request_line(line: &[u8]) -> Result<AgentRequest, ProtocolError> {
    if line.len() > MAX_REQUEST_BYTES {
        return Err(ProtocolError::RequestTooLarge {
            limit: MAX_REQUEST_BYTES,
        });
    }
    let request: WireRequest = serde_json::from_slice(line).map_err(ProtocolError::InvalidJson)?;
    let command = match request.method.as_str() {
        "session.hello" => {
            require_empty_params(request.params)?;
            AgentCommand::SessionHello
        }
        "perf.hitches" => {
            let params = if request.params.is_null() {
                PerfHitchesParams::default()
            } else {
                serde_json::from_value::<PerfHitchesParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            AgentCommand::PerfHitches {
                after_id: params.after_id,
            }
        }
        "battle.stats" => {
            let params = if request.params.is_null() {
                BattleStatsParams::default()
            } else {
                serde_json::from_value::<BattleStatsParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            AgentCommand::BattleStats {
                after_sample: params.after_sample,
                after_hitch: params.after_hitch,
                after_mineral_starvation_onset: params.after_mineral_starvation_onset,
            }
        }
        "state.get" => {
            let params = if request.params.is_null() {
                StateGetParams::default()
            } else {
                serde_json::from_value::<StateGetParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            if params.cell_limit == 0 || params.cell_limit > MAX_STATE_CELL_LIMIT {
                return Err(ProtocolError::InvalidParameters(format!(
                    "state.get cell_limit must be between 1 and {MAX_STATE_CELL_LIMIT}"
                )));
            }
            AgentCommand::StateGet {
                cell_offset: params.cell_offset,
                cell_limit: params.cell_limit,
                map_revision: params.map_revision,
                details: params.details,
            }
        }
        "state.checksum" => {
            require_empty_params(request.params)?;
            AgentCommand::StateChecksum
        }
        "button.press" => {
            let params = serde_json::from_value::<ButtonPressParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::ButtonPress {
                button: params.button,
            }
        }
        "watch.speed" => {
            let params = if request.params.is_null() {
                WatchSpeedParams::default()
            } else {
                serde_json::from_value::<WatchSpeedParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            AgentCommand::WatchSpeed {
                speed: params.speed,
            }
        }
        "menu.toggle" => {
            require_empty_params(request.params)?;
            AgentCommand::MenuToggle
        }
        "tuning.get" => {
            require_empty_params(request.params)?;
            AgentCommand::TuningGet
        }
        "tuning.set" => {
            let params = serde_json::from_value::<TuningSetParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            if !params.value.is_finite() {
                return Err(ProtocolError::InvalidParameters(
                    "tuning.set value must be finite".into(),
                ));
            }
            AgentCommand::TuningSet {
                key: params.key,
                value: params.value,
            }
        }
        "tuning.toggle" => {
            let params = if request.params.is_null() {
                TuningToggleParams::default()
            } else {
                serde_json::from_value::<TuningToggleParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            AgentCommand::TuningToggle {
                group: params.group,
            }
        }
        "camera.set" => {
            let params = serde_json::from_value::<CameraSetParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::CameraSet {
                x: params.x,
                y: params.y,
                zoom: params.zoom,
            }
        }
        "camera.pan" => {
            let params = serde_json::from_value::<CameraPanParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::CameraPan {
                dx: params.dx,
                dy: params.dy,
            }
        }
        "frame.wait" => {
            let params = serde_json::from_value::<FrameWaitParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            if params.frames == 0 && params.fixed_ticks == 0 {
                return Err(ProtocolError::InvalidParameters(
                    "frame.wait requires frames or fixed_ticks greater than zero".to_string(),
                ));
            }
            if params.frames > MAX_WAIT_DELTA || params.fixed_ticks > MAX_WAIT_DELTA {
                return Err(ProtocolError::InvalidParameters(format!(
                    "frame.wait values cannot exceed {MAX_WAIT_DELTA}"
                )));
            }
            AgentCommand::FrameWait {
                frames: params.frames,
                fixed_ticks: params.fixed_ticks,
            }
        }
        method @ ("claim" | "release") => {
            let params = serde_json::from_value::<ClaimEditParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::ClaimEdit {
                action: if method == "claim" {
                    ClaimAction::Claim
                } else {
                    ClaimAction::Release
                },
                x: params.x,
                y: params.y,
                swarm: params.swarm,
            }
        }
        "observation.get" => {
            let params = serde_json::from_value::<ObservationGetParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::ObservationGet {
                swarm: params.swarm,
            }
        }
        "army.target" => {
            let params = serde_json::from_value::<ArmyTargetParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::ArmyTarget {
                swarm: params.swarm,
                count: params.count,
            }
        }
        "stronghold.set" => {
            let params = serde_json::from_value::<StrongholdSetParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::StrongholdSet {
                swarm: params.swarm,
                cell: IVec2::from(params.cell),
                share: params.share,
            }
        }
        "stronghold.clear" => {
            let params = serde_json::from_value::<StrongholdClearParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::StrongholdClear {
                swarm: params.swarm,
                cell: IVec2::from(params.cell),
            }
        }
        "attack.order" => {
            let params = serde_json::from_value::<AttackOrderParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::AttackOrder {
                swarm: params.swarm,
                from: IVec2::from(params.from),
                target: IVec2::from(params.target),
            }
        }
        "attack.odds" => {
            let params = serde_json::from_value::<AttackOddsParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::AttackOdds {
                swarm: params.swarm,
                from: IVec2::from(params.from),
                target: IVec2::from(params.target),
            }
        }
        "attack.cancel" => {
            let params = serde_json::from_value::<AttackCancelParams>(request.params)
                .map_err(ProtocolError::InvalidJson)?;
            AgentCommand::AttackCancel {
                swarm: params.swarm,
                target: IVec2::from(params.target),
            }
        }
        "process.shutdown" => {
            require_empty_params(request.params)?;
            AgentCommand::ProcessShutdown
        }
        "screenshot.capture" => {
            let params = if request.params.is_null() {
                ScreenshotCaptureParams::default()
            } else {
                serde_json::from_value::<ScreenshotCaptureParams>(request.params)
                    .map_err(ProtocolError::InvalidJson)?
            };
            AgentCommand::ScreenshotCapture { name: params.name }
        }
        _ => return Err(ProtocolError::UnknownMethod(request.method)),
    };
    Ok(AgentRequest {
        id: request.id,
        command,
    })
}

#[cfg(test)]
mod tests {
    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn tuning_protocol_rejects_non_json_numbers_before_submission() {
        assert!(matches!(parse_request_line(br#"{"id":1,"method":"tuning.set","params":{"key":"combat.base_attack","value":27.0}}"#).unwrap().command,
            AgentCommand::TuningSet { value: 27.0, .. }));
        for value in ["NaN", "Infinity", "-Infinity", "1e999", "\"NaN\"", "null"] {
            let request = format!(
                r#"{{"id":1,"method":"tuning.set","params":{{"key":"combat.base_attack","value":{value}}}}}"#
            );
            assert!(
                parse_request_line(request.as_bytes()).is_err(),
                "accepted {value}"
            );
        }
    }

    #[test]
    fn parses_claim_and_release_requests_naming_a_swarm() {
        for (method, action) in [
            ("claim", ClaimAction::Claim),
            ("release", ClaimAction::Release),
        ] {
            let line = format!(
                r#"{{"id":"edit-1","method":"{method}","params":{{"x":2,"y":-3,"swarm":1}}}}"#
            );
            assert_eq!(
                parse_request_line(line.as_bytes()).unwrap(),
                AgentRequest {
                    id: RequestId::String("edit-1".to_string()),
                    command: AgentCommand::ClaimEdit {
                        action,
                        x: 2,
                        y: -3,
                        swarm: 1,
                    },
                }
            );
        }
    }

    #[test]
    fn a_claim_edit_must_name_its_swarm_and_nothing_else() {
        for params in [
            r#"{"x":2,"y":-3}"#,
            r#"{"x":2,"y":-3,"swarm":0,"intent":"defend"}"#,
        ] {
            let line = format!(r#"{{"id":1,"method":"claim","params":{params}}}"#);
            assert!(parse_request_line(line.as_bytes()).is_err(), "{params}");
        }
        for method in ["map.apply", "intent.select"] {
            let line = format!(r#"{{"id":1,"method":"{method}","params":{{}}}}"#);
            assert!(matches!(
                parse_request_line(line.as_bytes()),
                Err(ProtocolError::UnknownMethod(_))
            ));
        }
    }

    #[test]
    fn parses_menu_toggle_without_button_compatibility_aliases() {
        assert_eq!(
            parse_request_line(br#"{"id":8,"method":"menu.toggle"}"#).unwrap(),
            AgentRequest {
                id: RequestId::Number(8),
                command: AgentCommand::MenuToggle,
            }
        );
        for removed in ["menu.open", "menu.resume"] {
            let line =
                format!(r#"{{"id":8,"method":"button.press","params":{{"button":"{removed}"}}}}"#);
            assert!(matches!(
                parse_request_line(line.as_bytes()),
                Err(ProtocolError::InvalidJson(_))
            ));
        }
    }

    #[test]
    fn rejects_requests_over_the_ndjson_line_limit() {
        let oversized = vec![b' '; MAX_REQUEST_BYTES + 1];

        assert!(matches!(
            parse_request_line(&oversized),
            Err(ProtocolError::RequestTooLarge {
                limit: MAX_REQUEST_BYTES
            })
        ));
    }

    #[test]
    fn rejects_wait_deltas_above_the_server_bound() {
        let request = format!(
            "{{\"id\":9,\"method\":\"frame.wait\",\"params\":{{\"frames\":{}}}}}",
            MAX_WAIT_DELTA + 1
        );

        assert!(matches!(
            parse_request_line(request.as_bytes()),
            Err(ProtocolError::InvalidParameters(_))
        ));
    }

    #[test]
    fn claim_command_adds_the_players_claim_to_a_partially_reachable_enemy_cell() {
        use crate::{
            claim::ClaimGrid,
            nanobot::{MatchOutcome, SwarmId},
            navigation::Obstacle,
            reachability::SwarmReachabilityMap,
        };
        use bevy::prelude::*;

        let cell = IVec2::new(2, -3);
        let opponent = SwarmId(4);
        let mut grid = ClaimGrid::new(11, 11);
        grid.claim(cell, opponent);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::new(1280.0, 0.0),
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::ZERO)],
        )
        .unwrap();
        let mut app = App::new();
        app.insert_resource(grid)
            .insert_resource(reachability)
            .insert_resource(MatchOutcome::InProgress);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(12),
                command: AgentCommand::ClaimEdit {
                    action: ClaimAction::Claim,
                    x: cell.x,
                    y: cell.y,
                    swarm: 0,
                },
            })
            .unwrap();
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok, "{:?}", response.error);
        assert_eq!(
            response.result,
            Some(serde_json::json!({ "changed": true }))
        );
        let grid = app.world().resource::<ClaimGrid>();
        assert_eq!(
            grid.cell(cell).unwrap().owners().collect::<Vec<_>>(),
            vec![SwarmId::PLAYER, opponent]
        );
    }

    #[test]
    fn claim_command_rejects_an_unreachable_player_claim() {
        use crate::{
            claim::ClaimGrid, nanobot::SwarmId, navigation::Obstacle,
            reachability::SwarmReachabilityMap,
        };
        use bevy::prelude::*;

        let grid = ClaimGrid::new(8, 8);
        let reachability = SwarmReachabilityMap::new(
            &grid,
            [Obstacle::Rectangle {
                center: Vec2::ZERO,
                half: Vec2::new(36.0, 8_000.0),
            }],
            [(SwarmId::PLAYER, Vec2::new(-252.0, 36.0))],
        )
        .unwrap();
        let mut app = App::new();
        app.insert_resource(grid).insert_resource(reachability);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(13),
                command: AgentCommand::ClaimEdit {
                    action: ClaimAction::Claim,
                    x: 1,
                    y: 0,
                    swarm: 0,
                },
            })
            .unwrap();
        app.update();
        let response = response.recv().unwrap();

        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(error.code, "unreachable_claim_cell");
        assert_eq!(error.message, "rock: it cannot be claimed");
        assert!(
            app.world()
                .resource::<ClaimGrid>()
                .iter_active_cells()
                .next()
                .is_none()
        );
    }

    #[test]
    fn parses_stable_button_id() {
        let request = parse_request_line(
            br#"{"id":13,"method":"button.press","params":{"button":"menu.standard"}}"#,
        )
        .unwrap();

        assert_eq!(
            request,
            AgentRequest {
                id: RequestId::Number(13),
                command: AgentCommand::ButtonPress {
                    button: ProtocolButton::MenuStandard,
                },
            }
        );
        assert!(
            parse_request_line(
                br#"{"id":14,"method":"button.press","params":{"button":"intent.defend"}}"#
            )
            .is_err(),
            "the layer buttons are gone"
        );
    }

    #[test]
    fn button_command_activates_and_releases_the_real_ui_button() {
        use crate::{
            scenario_selection::Scenario,
            ui::scenario_menu::{MenuAction, ScenarioMenu},
        };
        use bevy::prelude::*;

        fn clear_interactions_like_headless_ui_focus(
            mut interactions: Query<&mut Interaction, With<MenuAction>>,
        ) {
            for mut interaction in &mut interactions {
                *interaction = Interaction::None;
            }
        }

        let mut app = App::new();
        app.add_systems(
            PreUpdate,
            clear_interactions_like_headless_ui_focus.in_set(bevy::ui::UiSystems::Focus),
        );
        let mut menu = ScenarioMenu::default();
        menu.open = true;
        app.insert_resource(menu);
        let button = app
            .world_mut()
            .spawn((
                Button,
                MenuAction::Select(Scenario::Standard),
                Interaction::None,
            ))
            .id();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(14),
                command: AgentCommand::ButtonPress {
                    button: ProtocolButton::MenuStandard,
                },
            })
            .unwrap();
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok, "{:?}", response.error);
        assert_eq!(
            app.world().entity(button).get::<Interaction>(),
            Some(&Interaction::Pressed)
        );

        app.update();
        assert_eq!(
            app.world().entity(button).get::<Interaction>(),
            Some(&Interaction::None)
        );
    }

    #[test]
    fn parses_absolute_camera_request() {
        let request = parse_request_line(
            br#"{"id":15,"method":"camera.set","params":{"x":1024.0,"y":256.0,"zoom":2.0}}"#,
        )
        .unwrap();

        assert_eq!(
            request,
            AgentRequest {
                id: RequestId::Number(15),
                command: AgentCommand::CameraSet {
                    x: 1024.0,
                    y: 256.0,
                    zoom: Some(2.0),
                },
            }
        );
    }

    #[test]
    fn camera_set_returns_the_bounded_view_applied_to_the_camera() {
        use crate::{
            MainCamera,
            fly_camera::{CameraZoom2d, FlyCamera2d},
        };
        use bevy::prelude::*;

        let mut app = App::new();
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Transform::from_xyz(1.0, 2.0, 7.0),
                Projection::Orthographic(OrthographicProjection {
                    scale: 3.0,
                    ..OrthographicProjection::default_2d()
                }),
                CameraZoom2d {
                    zoom: 3.0,
                    ..default()
                },
                FlyCamera2d {
                    velocity: Vec2::new(4.0, -2.0),
                    ..default()
                },
            ))
            .id();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(16),
                command: AgentCommand::CameraSet {
                    x: -50000.0,
                    y: 6000.0,
                    zoom: Some(100.0),
                },
            })
            .unwrap();
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok, "{:?}", response.error);
        assert_eq!(
            response.result.unwrap(),
            serde_json::json!({"x": -768.0, "y": 6000.0, "zoom": 30.0})
        );
        let entity = app.world().entity(camera);
        let translation = entity.get::<Transform>().unwrap().translation;
        assert_abs_diff_eq!(translation.x, -768.0, epsilon = 0.01);
        assert_abs_diff_eq!(translation.y, 6000.0, epsilon = 0.01);
        assert_abs_diff_eq!(translation.z, 7.0, epsilon = 0.01);
        assert_abs_diff_eq!(
            entity.get::<CameraZoom2d>().unwrap().zoom,
            30.0,
            epsilon = 1e-5
        );
        let Projection::Orthographic(projection) = entity.get::<Projection>().unwrap() else {
            panic!("main camera must use an orthographic projection");
        };
        assert_abs_diff_eq!(projection.scale, 30.0, epsilon = 1e-5);
        let velocity = entity.get::<FlyCamera2d>().unwrap().velocity;
        assert_abs_diff_eq!(velocity.x, 0.0, epsilon = 1e-5);
        assert_abs_diff_eq!(velocity.y, 0.0, epsilon = 1e-5);
    }

    #[test]
    fn camera_pan_is_relative_and_preserves_zoom() {
        use crate::{
            MainCamera,
            fly_camera::{CameraZoom2d, FlyCamera2d},
        };
        use bevy::prelude::*;

        let mut app = App::new();
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Transform::from_xyz(10.0, 20.0, 3.0),
                Projection::Orthographic(OrthographicProjection {
                    scale: 4.0,
                    ..OrthographicProjection::default_2d()
                }),
                CameraZoom2d {
                    zoom: 4.0,
                    zoom_min_max: (1.0, 10.0),
                    ..default()
                },
                FlyCamera2d::default(),
            ))
            .id();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(17),
                command: AgentCommand::CameraPan { dx: -3.0, dy: 8.0 },
            })
            .unwrap();
        app.update();
        assert!(response.recv().unwrap().ok);

        let entity = app.world().entity(camera);
        let translation = entity.get::<Transform>().unwrap().translation;
        assert_abs_diff_eq!(translation.x, 7.0, epsilon = 0.01);
        assert_abs_diff_eq!(translation.y, 28.0, epsilon = 0.01);
        assert_abs_diff_eq!(translation.z, 3.0, epsilon = 0.01);
        assert_abs_diff_eq!(
            entity.get::<CameraZoom2d>().unwrap().zoom,
            4.0,
            epsilon = 1e-5
        );
    }

    #[test]
    fn completed_match_rejects_claim_commands() {
        use crate::nanobot::MatchOutcome;
        use bevy::prelude::*;

        for outcome in [
            MatchOutcome::Winner(SwarmId::PLAYER),
            MatchOutcome::Winner(SwarmId(1)),
            MatchOutcome::Draw,
        ] {
            let mut app = App::new();
            app.insert_resource(outcome);
            let (control, plugin) = AgentControlCorePlugin::channel(4);
            app.add_plugins(plugin);

            let response = control
                .submit(AgentRequest {
                    id: RequestId::Number(19),
                    command: AgentCommand::ClaimEdit {
                        action: ClaimAction::Claim,
                        x: 0,
                        y: 0,
                        swarm: 0,
                    },
                })
                .unwrap();
            app.update();
            let response = response.recv().unwrap();

            assert!(!response.ok);
            assert_eq!(response.error.unwrap().code, "match_finished");
        }
    }

    #[test]
    fn session_hello_reports_protocol_and_supported_methods() {
        use bevy::prelude::*;

        let mut app = App::new();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let response = control
            .submit(parse_request_line(br#"{"id":20,"method":"session.hello"}"#).unwrap())
            .unwrap();

        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok);
        let result = response.result.unwrap();
        assert_eq!(result["protocol_version"], 14);
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "state.get"),
            "hello must advertise state.get"
        );
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "menu.toggle"),
            "hello must advertise menu.toggle"
        );
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "perf.hitches"),
            "hello must advertise perf.hitches"
        );
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "battle.stats"),
            "hello must advertise battle.stats"
        );
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| method == "army.target"),
            "hello must advertise army.target"
        );
        assert!(
            result["methods"]
                .as_array()
                .unwrap()
                .iter()
                .all(|method| method != "production_priority.set"),
            "hello must not advertise the removed priority command"
        );
    }

    #[test]
    fn state_get_returns_sparse_claimed_cells() {
        use crate::{claim::ClaimGrid, nanobot::SwarmId};
        use bevy::prelude::*;

        let mut grid = ClaimGrid::new(7, 5);
        grid.claim(IVec2::new(-2, 1), SwarmId::PLAYER);
        let mut app = App::new();
        app.insert_resource(grid);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(parse_request_line(br#"{"id":21,"method":"state.get"}"#).unwrap())
            .unwrap();
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok, "{:?}", response.error);
        let state = response.result.unwrap();
        assert!(state.get("selected_intent").is_none());
        assert_eq!(state["map"]["width"], 7);
        assert_eq!(state["map"]["height"], 5);
        assert_eq!(state["map"]["active_cells"].as_array().unwrap().len(), 1);
        assert_eq!(state["map"]["active_cells"][0]["x"], -2);
        assert_eq!(state["map"]["active_cells"][0]["y"], 1);
        assert_eq!(
            state["map"]["active_cells"][0]["owners"],
            serde_json::json!([0])
        );
    }

    #[test]
    fn state_checksum_answers_the_same_twice_and_changes_with_the_simulation() {
        use crate::claim::ClaimGrid;
        use bevy::prelude::*;

        let mut app = App::new();
        app.insert_resource(ClaimGrid::new(7, 5));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let ask = |app: &mut App, id: u64| {
            let response = control
                .submit(
                    parse_request_line(
                        format!(r#"{{"id":{id},"method":"state.checksum"}}"#).as_bytes(),
                    )
                    .unwrap(),
                )
                .unwrap();
            app.update();
            let response = response.recv().unwrap();
            assert!(response.ok, "{:?}", response.error);
            response.result.unwrap()
        };

        let first = ask(&mut app, 30);
        let second = ask(&mut app, 31);
        assert_eq!(first, second, "two calls at the same tick answer the same");
        assert!(first["total"].is_string());
        assert_eq!(first["categories"]["claims"]["records"], 0);

        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(IVec2::new(1, 1), SwarmId::PLAYER);
        let third = ask(&mut app, 32);
        assert_ne!(first["total"], third["total"]);
        assert_ne!(first["categories"]["claims"], third["categories"]["claims"]);
        assert_eq!(
            first["categories"]["deposits"],
            third["categories"]["deposits"]
        );
    }

    #[test]
    fn state_get_paginates_active_cells_with_a_bounded_page() {
        use crate::claim::ClaimGrid;
        use bevy::prelude::*;

        let mut grid = ClaimGrid::new(7, 5);
        for x in -1..=1 {
            grid.claim(IVec2::new(x, 0), SwarmId::PLAYER);
        }
        let mut app = App::new();
        app.insert_resource(grid);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let first = control
            .submit(AgentRequest {
                id: RequestId::Number(211),
                command: AgentCommand::StateGet {
                    cell_offset: 0,
                    cell_limit: 2,
                    map_revision: None,
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let first = first.recv().unwrap().result.unwrap();

        assert_eq!(first["map"]["active_cell_total"], 3);
        assert_eq!(first["map"]["active_cells"].as_array().unwrap().len(), 2);
        assert_eq!(first["map"]["next_cell_offset"], 2);
        let map_revision = first["map"]["map_revision"].as_u64().unwrap();

        let second = control
            .submit(AgentRequest {
                id: RequestId::Number(212),
                command: AgentCommand::StateGet {
                    cell_offset: 2,
                    cell_limit: 2,
                    map_revision: Some(map_revision),
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let second = second.recv().unwrap().result.unwrap();
        assert_eq!(second["map"]["active_cells"].as_array().unwrap().len(), 1);
        assert!(second["map"]["next_cell_offset"].is_null());
    }

    #[test]
    fn state_get_continuation_pages_do_not_mix_newer_non_map_state() {
        use crate::{claim::ClaimGrid, nanobot::MatchOutcome};
        use bevy::prelude::*;

        let mut grid = ClaimGrid::new(7, 5);
        grid.claim(IVec2::new(0, 0), SwarmId::PLAYER);
        grid.claim(IVec2::new(1, 0), SwarmId::PLAYER);
        let mut app = App::new();
        app.insert_resource(grid)
            .insert_resource(MatchOutcome::InProgress);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let first = control
            .submit(AgentRequest {
                id: RequestId::Number(216),
                command: AgentCommand::StateGet {
                    cell_offset: 0,
                    cell_limit: 1,
                    map_revision: None,
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let first = first.recv().unwrap().result.unwrap();
        let map_revision = first["map"]["map_revision"].as_u64().unwrap();
        assert_eq!(first["match"]["outcome"], "in_progress");

        app.world_mut()
            .insert_resource(MatchOutcome::Winner(SwarmId::PLAYER));
        let second = control
            .submit(AgentRequest {
                id: RequestId::Number(217),
                command: AgentCommand::StateGet {
                    cell_offset: 1,
                    cell_limit: 1,
                    map_revision: Some(map_revision),
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let second = second.recv().unwrap().result.unwrap();

        assert_eq!(second.as_object().unwrap().len(), 1);
        assert!(second.get("map").is_some());
        assert!(second.get("match").is_none());
    }

    #[test]
    fn state_get_rejects_a_page_from_a_changed_map_revision() {
        use crate::claim::ClaimGrid;
        use bevy::prelude::*;

        let mut grid = ClaimGrid::new(7, 5);
        grid.claim(IVec2::new(0, 0), SwarmId::PLAYER);
        grid.claim(IVec2::new(1, 0), SwarmId::PLAYER);
        let mut app = App::new();
        app.insert_resource(grid);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let first = control
            .submit(AgentRequest {
                id: RequestId::Number(213),
                command: AgentCommand::StateGet {
                    cell_offset: 0,
                    cell_limit: 1,
                    map_revision: None,
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let revision = first.recv().unwrap().result.unwrap()["map"]["map_revision"]
            .as_u64()
            .unwrap();
        app.world_mut()
            .resource_mut::<ClaimGrid>()
            .claim(IVec2::new(-1, 0), SwarmId::PLAYER);

        let stale = control
            .submit(AgentRequest {
                id: RequestId::Number(214),
                command: AgentCommand::StateGet {
                    cell_offset: 1,
                    cell_limit: 1,
                    map_revision: Some(revision),
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let stale = stale.recv().unwrap();

        assert!(!stale.ok);
        assert_eq!(stale.error.unwrap().code, "stale_state_page");
    }

    #[test]
    fn state_get_keeps_all_overlapping_owners_on_the_active_cell_page() {
        use crate::claim::ClaimGrid;
        use bevy::prelude::*;

        let mut grid = ClaimGrid::new(7, 5);
        for x in -1..=1 {
            let cell = IVec2::new(x, 0);
            grid.claim(cell, SwarmId(7));
            grid.claim(cell, SwarmId::PLAYER);
        }
        let mut app = App::new();
        app.insert_resource(grid);
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(215),
                command: AgentCommand::StateGet {
                    cell_offset: 0,
                    cell_limit: 1,
                    map_revision: None,
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let state = response.recv().unwrap().result.unwrap();

        assert_eq!(state["map"]["active_cells"].as_array().unwrap().len(), 1);
        assert_eq!(
            state["map"]["active_cells"][0]["owners"],
            serde_json::json!([0, 7])
        );
    }

    #[test]
    fn state_get_reports_camera_economy_outcome_and_swarm_status() {
        use crate::{
            MainCamera,
            fly_camera::CameraZoom2d,
            nanobot::{
                Health, MatchOutcome, Nanobot, NanobotType, OwnerSwarm, ProductionFacility, Swarm,
                SwarmEliminationState, SwarmId, SwarmMember,
            },
            resources::{ResourceKind, ResourceLedger},
        };
        use bevy::prelude::*;

        let mut ledger = ResourceLedger::new();
        ledger.add_for(SwarmId::PLAYER, ResourceKind::Minerals, 37);
        let mut app = App::new();
        app.insert_resource(ledger)
            .insert_resource(MatchOutcome::Winner(SwarmId::PLAYER))
            .insert_resource(SwarmEliminationState {
                eliminated: [SwarmId(1)].into_iter().collect(),
            });
        app.world_mut().spawn((Swarm::default(), SwarmId(1)));
        app.world_mut().spawn((
            MainCamera,
            Transform::from_xyz(80.0, -40.0, 0.0),
            CameraZoom2d {
                zoom: 2.5,
                ..default()
            },
        ));
        let player = app
            .world_mut()
            .spawn((Swarm::default(), SwarmId::PLAYER))
            .id();
        app.world_mut()
            .spawn((ProductionFacility::new(), OwnerSwarm(player)));
        let mut orphan = ProductionFacility::new();
        orphan.current_target = Some(NanobotType::Worker);
        app.world_mut().spawn(orphan);
        app.world_mut().spawn((
            Nanobot::default(),
            NanobotType::Worker,
            SwarmMember::new(SwarmId::PLAYER),
            Health::full(100),
            Transform::from_xyz(5.0, 7.0, 0.0),
        ));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(22),
                command: AgentCommand::StateGet {
                    cell_offset: 0,
                    cell_limit: DEFAULT_STATE_CELL_LIMIT,
                    map_revision: None,
                    details: false,
                },
            })
            .unwrap();
        app.update();
        let state = response.recv().unwrap().result.unwrap();

        assert_eq!(
            state["camera"],
            serde_json::json!({ "x": 80.0, "y": -40.0, "zoom": 2.5 })
        );
        assert!(state.get("production_priority").is_none());
        assert_eq!(state["match"]["outcome"], "victory");
        assert_eq!(
            state["match"],
            serde_json::json!({
                "outcome": "victory",
                "player_eliminated": false,
                "opponent_eliminated": true,
            })
        );
        assert_eq!(state["swarms"][0]["eliminated"], false);
        assert!(state["swarms"][0].get("collapsed").is_none());
        assert_eq!(state["swarms"][0]["id"], 0);
        assert_eq!(state["swarms"][0]["population"]["worker"], 1);
        assert_eq!(state["swarms"][0]["minerals"], 37);
        assert_eq!(state["swarms"][0]["facilities"]["total"], 1);
        assert_eq!(state["swarms"][0]["facilities"]["active"], 0);
        assert_eq!(
            state["swarms"][0]["centroid"],
            serde_json::json!({ "x": 5.0, "y": 7.0 })
        );
    }

    #[test]
    fn frame_wait_responds_only_after_requested_frames_complete() {
        use std::sync::mpsc::TryRecvError;

        use bevy::prelude::*;

        let mut app = App::new();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(23),
                command: AgentCommand::FrameWait {
                    frames: 2,
                    fixed_ticks: 0,
                },
            })
            .unwrap();

        app.update();
        assert!(matches!(response.try_recv(), Err(TryRecvError::Empty)));
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok);
        assert_eq!(response.frame, 2);
        assert_eq!(response.fixed_tick, 0);
    }

    #[test]
    fn cancellation_targets_one_request_instance_when_protocol_ids_repeat() {
        use bevy::prelude::*;

        let mut app = App::new();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let cancelled = control
            .submit_cancellable(AgentRequest {
                id: RequestId::Number(23),
                command: AgentCommand::FrameWait {
                    frames: 100,
                    fixed_ticks: 0,
                },
            })
            .unwrap();
        let retained = control
            .submit(AgentRequest {
                id: RequestId::Number(23),
                command: AgentCommand::SessionHello,
            })
            .unwrap();
        cancelled.cancellation.cancel();

        app.update();

        assert!(cancelled.response.recv().is_err());
        assert!(retained.recv().unwrap().ok);
    }

    #[test]
    fn wait_completion_observes_cancellation_from_the_same_frame() {
        use bevy::prelude::*;

        #[derive(Resource)]
        struct CancelDuringUpdate(RequestCancellation);

        fn cancel_during_update(cancellation: Res<CancelDuringUpdate>) {
            cancellation.0.cancel();
        }

        let mut app = App::new();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin)
            .add_systems(Update, cancel_during_update);
        let submitted = control
            .submit_cancellable(AgentRequest {
                id: RequestId::Number(232),
                command: AgentCommand::FrameWait {
                    frames: 1,
                    fixed_ticks: 0,
                },
            })
            .unwrap();
        app.insert_resource(CancelDuringUpdate(submitted.cancellation));

        app.update();

        assert!(submitted.response.recv().is_err());
    }

    #[test]
    fn fixed_tick_wait_uses_the_fixed_simulation_clock() {
        use std::sync::mpsc::TryRecvError;

        use bevy::{prelude::*, time::TimeUpdateStrategy};

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(crate::fixed_simulation_time())
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        app.update();
        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(231),
                command: AgentCommand::FrameWait {
                    frames: 0,
                    fixed_ticks: 2,
                },
            })
            .unwrap();

        app.update();
        assert!(matches!(response.try_recv(), Err(TryRecvError::Empty)));
        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok);
        assert_eq!(response.result.unwrap()["waited_fixed_ticks"], 2);
    }

    #[test]
    fn shutdown_command_responds_and_requests_clean_app_exit() {
        use bevy::prelude::*;

        let mut app = App::new();
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let response = control
            .submit(parse_request_line(br#"{"id":24,"method":"process.shutdown"}"#).unwrap())
            .unwrap();

        app.update();
        let response = response.recv().unwrap();

        assert!(response.ok);
        assert_eq!(app.should_exit(), Some(AppExit::Success));
    }

    #[test]
    fn request_line_reader_enforces_an_absolute_deadline() {
        use std::{io::Read, time::Duration};

        struct TimedOutReader;

        impl Read for TimedOutReader {
            fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::TimedOut.into())
            }
        }

        impl BufRead for TimedOutReader {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                Err(io::ErrorKind::TimedOut.into())
            }

            fn consume(&mut self, _amount: usize) {}
        }

        let mut reader = TimedOutReader;
        let stop = AtomicBool::new(false);
        let start = Instant::now();
        let deadline = start + Duration::from_secs(1);
        let mut clock_reads = 0;

        let error = match read_control_line(&mut reader, &stop, deadline, || {
            clock_reads += 1;
            if clock_reads == 1 {
                start
            } else {
                deadline + Duration::from_secs(1)
            }
        }) {
            Ok(_) => panic!("idle line unexpectedly completed"),
            Err(error) => error,
        };

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn screenshot_command_targets_the_main_cameras_offscreen_image() {
        use std::sync::mpsc::TryRecvError;

        use bevy::{camera::RenderTarget, prelude::*, render::view::screenshot::Screenshot};

        let directory = std::env::temp_dir().join(format!(
            "nano-swarm-screenshot-target-{}",
            std::process::id()
        ));
        let mut images = Assets::<Image>::default();
        let image = images.add(Image::default());
        let expected_target = RenderTarget::from(image.clone());
        let mut app = App::new();
        app.insert_resource(images)
            .insert_resource(AgentScreenshotDirectory(directory.clone()));
        app.world_mut().spawn((MainCamera, expected_target.clone()));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(25),
                command: AgentCommand::ScreenshotCapture { name: None },
            })
            .unwrap();
        app.update();

        assert!(matches!(response.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(
            app.world_mut()
                .query::<&Screenshot>()
                .iter(app.world())
                .count(),
            0,
            "capture waits until one frame has been submitted",
        );
        app.update();
        let world = app.world_mut();
        let mut screenshots = world.query::<&Screenshot>();
        let screenshot = screenshots.single(world).unwrap();
        assert_eq!(screenshot.0.as_image(), Some(&image));

        drop(app);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn offscreen_frames_are_drawn_only_while_a_frame_wait_or_a_capture_wants_them() {
        use bevy::{
            camera::{RenderTarget, visibility::VisibilitySystems},
            prelude::*,
            render::view::screenshot::Screenshot,
        };

        #[derive(Resource, Default)]
        struct SeenByVisibility(bool);

        fn see(camera: Single<&Camera, With<MainCamera>>, mut seen: ResMut<SeenByVisibility>) {
            seen.0 = camera.is_active;
        }

        fn drawn(app: &mut App) -> bool {
            app.world().resource::<SeenByVisibility>().0
        }

        let directory = std::env::temp_dir().join(format!(
            "nano-swarm-offscreen-frames-{}",
            std::process::id()
        ));
        let mut app = App::new();
        app.insert_resource(AgentScreenshotDirectory(directory.clone()))
            .add_plugins(crate::offscreen_frames::OffscreenFramesPlugin)
            .init_resource::<SeenByVisibility>()
            .add_systems(PostUpdate, see.in_set(VisibilitySystems::CheckVisibility));
        app.world_mut().spawn((
            MainCamera,
            Camera::default(),
            RenderTarget::from(Handle::<Image>::default()),
        ));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);

        app.update();
        assert!(!drawn(&mut app), "nothing asked for a frame");

        let ticks = control
            .submit(AgentRequest {
                id: RequestId::Number(40),
                command: AgentCommand::FrameWait {
                    frames: 0,
                    fixed_ticks: 2,
                },
            })
            .unwrap();
        app.update();
        assert!(!drawn(&mut app), "a fixed-tick wait draws nothing");
        drop(ticks);

        let frames = control
            .submit(AgentRequest {
                id: RequestId::Number(41),
                command: AgentCommand::FrameWait {
                    frames: 2,
                    fixed_ticks: 0,
                },
            })
            .unwrap();
        app.update();
        assert!(drawn(&mut app), "the first waited frame is drawn");
        app.update();
        assert!(drawn(&mut app), "the last waited frame is drawn");
        assert!(frames.recv().unwrap().ok);
        app.update();
        assert!(!drawn(&mut app), "drawing stops once the wait is over");

        let capture = control
            .submit(AgentRequest {
                id: RequestId::Number(42),
                command: AgentCommand::ScreenshotCapture { name: None },
            })
            .unwrap();
        app.update();
        assert!(drawn(&mut app), "a pending capture is drawn");
        let screenshot = app
            .world_mut()
            .query_filtered::<Entity, With<Screenshot>>()
            .single(app.world())
            .unwrap();
        app.update();
        assert!(drawn(&mut app), "drawing lasts until the readback is done");
        app.world_mut().despawn(screenshot);
        app.update();
        assert!(
            !drawn(&mut app),
            "drawing stops once the capture is read back"
        );

        drop((capture, app));
        let _ = std::fs::remove_dir(directory);
    }

    #[test]
    fn screenshot_deferred_before_first_frame_can_be_cancelled() {
        use std::sync::mpsc::TryRecvError;

        use bevy::{camera::RenderTarget, prelude::*, render::view::screenshot::Screenshot};

        let mut app = App::new();
        let image = Handle::<Image>::default();
        app.world_mut()
            .spawn((MainCamera, RenderTarget::from(image)));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let submitted = control
            .submit_cancellable(AgentRequest {
                id: RequestId::Number(28),
                command: AgentCommand::ScreenshotCapture { name: None },
            })
            .unwrap();

        app.update();
        assert_eq!(
            app.world().resource::<DeferredScreenshotRequests>().0.len(),
            1
        );
        submitted.cancellation.cancel();
        app.update();

        assert!(
            app.world()
                .resource::<DeferredScreenshotRequests>()
                .0
                .is_empty()
        );
        assert_eq!(
            app.world_mut()
                .query::<&Screenshot>()
                .iter(app.world())
                .count(),
            0
        );
        assert!(matches!(
            submitted.response.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn screenshot_completion_skips_cancelled_image_conversion_and_file_creation() {
        use bevy::{prelude::*, render::view::screenshot::ScreenshotCaptured};

        let directory = std::env::temp_dir().join(format!(
            "nano-swarm-cancelled-screenshot-{}",
            std::process::id()
        ));
        let path = directory.join("cancelled.png");
        let mut app = App::new();
        let (_control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let entity = app.world_mut().spawn_empty().id();
        let (reply, response) = sync_channel(1);
        let cancellation = RequestCancellation::default();
        cancellation.cancel();
        app.world_mut()
            .resource_mut::<PendingScreenshots>()
            .0
            .insert(
                entity,
                PendingScreenshot {
                    id: RequestId::Number(27),
                    reply,
                    cancellation,
                    path: path.clone(),
                    capture_clock: None,
                },
            );

        app.world_mut().trigger(ScreenshotCaptured {
            entity,
            image: Image::default(),
        });

        assert!(!path.exists());
        assert!(response.recv().is_err());
    }

    #[test]
    fn screenshot_command_targets_the_main_cameras_primary_window() {
        use std::sync::mpsc::TryRecvError;

        use bevy::{
            camera::RenderTarget, prelude::*, render::view::screenshot::Screenshot,
            window::WindowRef,
        };

        let directory = std::env::temp_dir().join(format!(
            "nano-swarm-window-screenshot-target-{}",
            std::process::id()
        ));
        let mut app = App::new();
        app.insert_resource(AgentScreenshotDirectory(directory.clone()));
        app.world_mut()
            .spawn((MainCamera, RenderTarget::Window(WindowRef::Primary)));
        let (control, plugin) = AgentControlCorePlugin::channel(4);
        app.add_plugins(plugin);
        let response = control
            .submit(AgentRequest {
                id: RequestId::Number(26),
                command: AgentCommand::ScreenshotCapture { name: None },
            })
            .unwrap();

        app.update();
        assert!(matches!(response.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(
            app.world_mut()
                .query::<&Screenshot>()
                .iter(app.world())
                .count(),
            0,
            "capture waits until one frame has been submitted",
        );
        app.update();
        let world = app.world_mut();
        let mut screenshots = world.query::<&Screenshot>();
        assert!(matches!(
            screenshots.single(world).unwrap().0,
            RenderTarget::Window(WindowRef::Primary)
        ));

        drop(app);
        std::fs::remove_dir(directory).unwrap();
    }
}
