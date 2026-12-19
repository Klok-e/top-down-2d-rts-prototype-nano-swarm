# Testing

This document defines repo-specific testing conventions.

## Required test review

When writing or reviewing tests, inspect the tests in scope and nearby coverage of the same behavior. This is a local review, not a required audit of the entire suite.

- Look for redundant coverage and assertions that mirror implementation details without checking behavior.
- When edits are authorized, clean up redundant coverage within scope. Before removing or consolidating duplicate coverage, name the behavior and the test that will still cover it. Run the retained test after cleanup.
- In read-only reviews, report concrete cleanup recommendations and retained coverage without editing files or temporarily mutating production code.
- In the handoff, summarize removed or consolidated coverage, retained protection, and verification performed.

## Commands

Run one focused test while developing:

```bash
cargo test <test_name>
```

Run one file of the behavior or playtest integration target, or the whole target:

```bash
cargo test --test behavior <file_stem>::
cargo test --test behavior
cargo test --test playtest
```

Run the offscreen GPU screenshot target — ignored by default, run with `--ignored`:

```bash
cargo test --test screenshots -- --ignored          # all
cargo test --test screenshots -- --ignored smoke     # filter by name
cargo test --test screenshots -- --list             # list
```

Use rendered self-play for acceptance that depends on combat or survival in the player runtime.

Design each automated test or unattended verification scenario to finish within five minutes of wall-clock execution. If one takes longer, shorten its setup or scenario while preserving the behavior it checks. This applies to scripts that drive the agent control interface unattended.

For checks that need longer observation, [drive the game interactively over the agent control interface](agent-control.md#client). Inspect state, counters, or screenshots between steps. The agent decides when it has enough evidence and sends `shutdown`.

Before handoff, format and lint the final code:

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
```

A change to shared helpers in `tests/common/`, plugin wiring, schedule order, or a tuning value most scenarios read affects most of a suite: run that suite whole, with `cargo test` (unit tests, behavior tests, and headless scripted playtests) or `cargo test --test screenshots -- --ignored`.

List each check in the handoff with its result and the commit it ran on.

## No-window policy

Automated tests, agent verification, and required playtests must never create an OS window or connect to a desktop compositor.

Allowed:

- Minimal Bevy apps with only the resources, schedules, and systems under test.
- GPU rendering into `Presentation::Offscreen` image targets.
- ECS-only `Window` component fixtures when a system needs viewport or cursor math, provided `WinitPlugin` is not installed.
- A real binary launched with `--headless` and a private `XDG_RUNTIME_DIR`, and controlled through `scripts/nano_swarm_control.py`.

Forbidden:

- Winit-backed test windows.
- Sway, X11, Wayland, or other compositor automation.
- Focus-dependent OS mouse or keyboard automation.
- Treating a windowed playtest as required verification.

Windowed `cargo run` remains a supported player mode, but it is not an automated test path.

## File layout

```txt
src/
  lib.rs
  main.rs
  ...modules with #[cfg(test)] unit tests...

tests/
  common/
    mod.rs
  behavior.rs          # aggregate integration target
  behavior/
    *.rs              # focused behavior / acceptance tests
  playtest.rs         # aggregate integration target
  playtest/
    *.rs              # scripted player/runtime flows
screenshots/            # offscreen GPU-rendered visual tests (harness = false)
  main.rs             # libtest-mimic entry point + TESTS list
  harness.rs          # deterministic callback/update/readback driver
  *.rs                # screenshot test callbacks
```

Nested integration files import the shared seam explicitly:

```rust
#[path = "../common/mod.rs"]
mod common;
```

`tests/common/mod.rs` is the shared test seam introduced for issue #17. Behavior and playtest files use the `sim_app_with_*` builders and `spawn_*` helpers from there. New tests should follow the same pattern:

1. Import the common seam with `#[path = "../common/mod.rs"] mod common;` when the test needs shared helpers.
2. Replace local `build_app`, `cell_world_center`, and `spawn_*` helpers with canonical helpers in `common::`.
3. Pick the smallest `common::sim_app_with_*` builder that covers the test's plugin set.
4. Put specialised spawn helpers that need markers or non-default fields in `tests/common/mod.rs`, not duplicated in test files.
5. Add new files to the matching aggregate target (`tests/behavior.rs` or `tests/playtest.rs`) so Cargo discovers them.

Unit tests live beside the module they test. Automated integration tests live under `tests/behavior/`. Scripted playtests live under `tests/playtest/`.

## Unit tests

Use unit tests for behavior that belongs to one Rust module and can be checked without a Bevy `App`, ECS schedule, spawned world, or public crate boundary. Put them beside code they exercise.

Good unit-test targets in this repo:

- Local data encoding, masking, bounds, and validation rules.
- Module-owned indexing helpers and boundary checks.
- Pure math helpers such as coordinate conversion, distance checks, scoring, sorting, and clamping.
- Small local state transitions that only need normal Rust structs/enums.
- Extracted helper functions from systems when system logic is mostly calculation.

Prefer extracting pure functions over mocking Bevy queries, resources, commands, assets, or windows. Use fakes only at real module boundaries, not to simulate Bevy internals.

If test needs `App::new()`, schedules, events/messages flowing between multiple systems, spawned entities with several components, or access through `tests/` and crate public API, make it an integration test.

Do not unit-test UI layout, text, or formatting; verify those with [screenshot evidence](#screenshot-evidence).

Keep unit tests narrow: one behavior, one module, minimal setup, direct assertions. Test private implementation details only when they are invariant under test, such as corruption-prone packed storage layout; otherwise verify behavior through module public methods.

## Behavior tests

Use `tests/behavior/*.rs` for automated behavior that crosses module or system boundaries. Build the smallest Bevy `App` that proves behavior:

- Add only needed plugins, systems, resources, and messages.
- Spawn entities directly instead of running full startup.
- Prefer direct systems for one behavior path.
- Use plugins only when testing plugin wiring or ordering.
- Avoid `DefaultPlugins` unless the test explicitly needs window, rendering, or asset behavior.

Assert deterministic ECS state: components, resources, events/messages, spawned/despawned entities, or other world state. Do not assert through screenshots, logs, wall-clock timing, or human/LLM interpretation.

Use `app.update()` or a small helper only after repetition appears. Avoid sleeps and wall-clock waits.

Headless behavior tests run in normal `cargo test`. Mark only slow, window, rendering, or local-debug checks with `#[ignore]`. Every ignored check must state why it is ignored and how to run it.

## Scripted playtests

For runtime/player-facing changes, add or update a scripted playtest when the change touches input, interactive UI, camera, startup/plugin wiring, gameplay flow, or rendering-visible behavior. A change that only alters what the UI displays, such as HUD text, layout, or colour, needs [screenshot evidence](#screenshot-evidence) instead. This is mandatory for bug fixes in those areas: reproduce the reported failure in a failing playtest before or alongside the fix, then prove the same playtest passes after the fix. Existing passing playtests are not enough unless one is explicitly updated or identified as covering the exact reported regression.

A handoff for runtime/player-facing fixes must state the playtest coverage by file and test name. If no scripted playtest was added or changed, the handoff must explain why the change is not player-facing or why an existing named playtest covers the exact bug. "cargo test passed" alone is not sufficient evidence.

Use `tests/playtest/*.rs` for flows that combine app wiring and player actions. Examples:

- Left- and right-click a cell to claim and release it, and assert the Claim Grid changed.
- Press camera controls, advance frames, and assert camera state changed.
- Click UI controls by setting `Interaction::Pressed`, advance frames, and assert resources/components changed.
- Run a near-runtime plugin stack long enough to catch missing startup resources or ordering failures.

Script input through Bevy state, not OS automation:

- Mutate `ButtonInput<KeyCode>` / `ButtonInput<MouseButton>`.
- Send Bevy events/messages such as mouse wheel or app messages.
- Set cursor/window state only if the system reads it.
- Set UI `Interaction` components for UI controls.
- Run `app.update()` and assert deterministic ECS state.

Headless scripted playtests run in normal `cargo test`. GPU-bearing presentation checks carry `#[ignore]`, and GPU-rendered screenshot evidence belongs in the ignored `screenshots/` target; see "Screenshot evidence" below.

For a real-process playtest, launch `cargo run -- --headless` with a private `XDG_RUNTIME_DIR` and pass the matching `--control` to the client, as in [Agent Control](agent-control.md#launch); the standard control FIFO belongs to the user's own game. Drive all actions through `scripts/nano_swarm_control.py`, use `frame.wait` for explicit synchronization, capture offscreen screenshots throughout the flow, inspect every required artifact, and finish with `shutdown`. Do not substitute direct ECS mutation, `socat`, or compositor input for the external client during final verification.

### Screenshot evidence

For a change to rendering, shaders, UI, camera, scene setup, or startup wiring, or one whose acceptance criteria describe how something looks, the agent must produce screenshot evidence in addition to deterministic ECS assertions: render the full game app into an offscreen image, capture a frame, read the image back, and describe the visual facts that satisfy the acceptance criteria. The screenshot exists to force the agent to look at the rendered result — deterministic assertions do not catch rendering, UI, camera, or scene-setup breakage, and "cargo test passed" alone is not sufficient evidence.

Offscreen tests live in `screenshots/`, a `harness = false` cargo target driven by `libtest-mimic`. They are marked ignored so the default `cargo test` skips GPU rendering (`test foo ... ignored`); run them with `cargo test --test screenshots -- --ignored` (filter: `-- --ignored <name>`). The harness creates no desktop window or compositor connection.

Each screenshot test is a `fn(&mut TestContext) -> TestFlow` callback called once per gameplay update, built on `top_down_2d_rts_prototype_nano_swarm::build_app_with_presentation(Presentation::Offscreen { .. })`. Callback runs in `First`. `TestFlow::Screenshot(name)` pauses callback execution until the named PNG exists and validates, then callback resumes on its next frame; multiple captures are supported, and `TestFlow::Exit` succeeds only after at least one validated capture. Harness returns the final captured path. Request and readback-pump updates run full app schedules, so gameplay **continues advancing while callback waits**. After every resume, callback must assert and reset any relevant world state before requesting the next capture; never assume state still matches capture-request time. Bevy's public `App` API offers no supported render-extraction-only pump, and harness avoids mutating internal schedule order. Callback/readback budgets fail only between completed updates. They are not wall-clock timeouts and cannot preempt `bevy_image_export` blocking inside `RenderDevice::poll(PollType::Wait { timeout: None, .. })` or cleanup's blocking worker wait. Register tests in `screenshots/main.rs`; artifacts land under `target/playtest-screenshots/` (gitignored with `/target`) and are never committed.

Screenshot evidence must be inspected, not merely produced. The producing agent must open/read the image artifact, describe the relevant visual facts, and state whether they satisfy the acceptance criteria. For visual bug fixes, the verifier must independently inspect the screenshots before passing. If a screenshot is ambiguous, improve the scripted setup or fail/needs-info with the exact blocker; do not pass on artifact existence alone. Rust pixel assertions are useful deterministic checks but do not replace agent inspection for visual bug fixes.

GPU adapter or readback failures may surface as app-update panic, plugin-readiness failure, or exhausted completed-update budget; adapter-specific diagnostics are not guaranteed by Bevy/wgpu. `bevy_image_export` exposes worker count plus blocking `finish()`, but no worker `JoinHandle` or save-error channel. Harness can wait for worker completion, detect missing output, and clean temporary output through RAII, but cannot enforce exact timeout or recover dependency's logged save error. Harness never falls back to desktop window.

## The same match twice

A match is a function of its orders ([ADR 0086](../adr/0086-a-match-is-a-function-of-its-orders.md)). `tests/common/same_match.rs` plays one match in several modes and compares the simulation checksum (`state.checksum`, [Agent Control](agent-control.md#simulation-checksum)) every few ticks, reporting the first tick and category that differ. A mode varies what must not matter: how the fixed ticks fall into frames, cosmetic entities and components that come and go between frames as presentation adds them, whether the match is drawn offscreen, and screenshot requests.

- `cargo test --test behavior same_match::` runs the short comparison: two armies in contact in a Standard match, 1,500 fixed ticks (25 seconds), five modes, among them cosmetic components added to and removed from Nanobots and structures between frames. The armies stand 160 units apart, so combat, targeting, movement among many bodies, Production and the economy all take part within the first seconds.
- The long comparisons play a whole Standard match of 25 simulated minutes with a fixed list of 58 orders (`push_orders`: a claimed road, a Defender Target of 180, Strongholds and Attacks that bring the armies to battle) and check every 120 ticks (`SAME_MATCH_MARK_EVERY` sets the interval; 1 finds the exact tick). They are `#[ignore]`d for their duration and print a table of each mode's last compared tick and result:

```bash
ulimit -v 16000000; nice -n 19 timeout 7200 cargo test --test behavior same_match::long -- --ignored --nocapture --test-threads=1
ulimit -v 16000000; nice -n 19 timeout 10800 flock /tmp/opencode/nano-swarm-gpu.lock cargo test --test playtest same_match -- --ignored --nocapture --test-threads=1   # draws offscreen: needs a GPU
```

`SAME_MATCH_MINUTES` shortens a long run (for example `SAME_MATCH_MINUTES=5`). The playtest `presentation_leaves_the_archetype_of_every_simulation_entity_alone` (GPU) watches that presentation moves no simulation entity to another archetype between ticks. When a comparison fails, the message gives the first tick and the category, the Nanobot fields or route requests that differ, and for a run that made other route requests the first request (id, tick, purpose, start bits, goal digest) that differs, and a temporary `eprintln!` with a `Backtrace` in `Scheduler::request` at that tick names the calling system. Read the category's records against [the audit categories](../adr/0086-a-match-is-a-function-of-its-orders.md#what-the-checksum-covers) to find the system that writes it, rerun with `every` set to the 1 or 2 ticks before the first difference (`Mode::reference()` against the failing mode, in a scratch test, and the checksum's `records` count tells whether something was spawned or lost), and look for a tie decided by an `Entity` value, the order of a hash container or a query, or presentation writing a component the simulation reads. Fix it in the simulation: ties go by `SimId` ([glossary](../../GLOSSARY.md)), never by the checksum sorting a difference away.

## Test data

Create needed data in code. Avoid loading assets or config files unless behavior under test is file loading, asset lookup, or rendering.

## Testing hard-to-reach behavior

When behavior is trapped inside a large Bevy system, extract the decision or calculation into a small pure function or module. Unit-test that function, then keep one behavior or playtest test for system wiring if needed.
