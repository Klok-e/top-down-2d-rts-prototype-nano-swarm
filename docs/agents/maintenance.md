# Papercuts and Maintenance Suggestions

- AI Battle telemetry groups Charge expiry with other Nanobot deaths and Charger construction with other completed structures. Controller telemetry reports total intent edits. Separate Charge expiry, Charger plan outcomes and mineral pulses, and Defend erasures so controller comparisons can explain the outcomes without an instrumented build.
- Charger and expansion delivery forecasts discard cached detours when any navigation geometry changes. A remote structure activation can restart a prospective delivery probe. Retain cached routes that stay clear so unrelated construction does not repeat route work.
- Cargo reports `pathfinding` as an unused direct dependency. There are no references in the source, tests, screenshots, or benches. Remove the manifest entry and refresh the lockfile to reduce build noise and the dependency surface.
- Production restart can drain the hopper before the first delivery arrives. The default full hopper funds four seconds of production, and loading a full Hauler takes four seconds before travel and unloading. Evaluate ranking the first refill by how soon it can fund the next cycle to reduce restart stalls.
- AI Battle statistics track the duration of mineral starvation. Record the affected facility's hopper, pickup stock, and inbound Hauler phases at the start of each stall so recorded battles can identify where supply was delayed.

- Standalone offscreen verification can resolve the wrong Bevy dynamic library in a shared Cargo target. A freshly built game failed to start with an undefined `App::run` symbol until it used the matching `bevy_dylib` build directory. Have the verification launcher capture Cargo’s runtime library path with the built binary.

- Strategic Controller test snapshots repeat optional runtime observation fields across dozens of fixtures. Centralize the empty observations in the test builders so adding a planner input only changes fixtures that exercise it.
