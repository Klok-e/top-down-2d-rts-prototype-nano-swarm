# Papercuts and Maintenance Suggestions

- Charger and expansion delivery forecasts discard cached detours when any navigation geometry changes. A remote structure activation can restart a prospective delivery probe. Retain cached routes that stay clear so unrelated construction does not repeat route work.
- Cargo reports `pathfinding` as an unused direct dependency. There are no references in the source, tests, screenshots, or benches. Remove the manifest entry and refresh the lockfile to reduce build noise and the dependency surface.
- Production restart can drain the hopper before the first delivery arrives. The default full hopper funds four seconds of production, and loading a full Hauler takes four seconds before travel and unloading. Evaluate ranking the first refill by how soon it can fund the next cycle to reduce restart stalls.
- AI Battle statistics track the duration of mineral starvation. Record the affected facility's hopper, pickup stock, and inbound Hauler phases at the start of each stall so recorded battles can identify where supply was delayed.

- A shared Cargo target can hand an integration test pre-change crate metadata after building another worktree. A test compiled from the changed checkout reported newly added telemetry fields as missing. Pass a distinct `NANO_SWARM_SOURCE_IDENTITY` for each checkout, or isolate their reflinked target directories, to tie the library and build stamp to the intended sources.

- Standalone offscreen verification can resolve the wrong Bevy dynamic library in a shared Cargo target. A freshly built game failed to start with an undefined `App::run` symbol until it used the matching `bevy_dylib` build directory. Have the verification launcher capture Cargo’s runtime library path with the built binary.

- Strategic Controller test snapshots repeat optional runtime observation fields across dozens of fixtures. Centralize the empty observations in the test builders so adding a planner input only changes fixtures that exercise it.
- Offscreen fixtures that replace the authored `IntentGrid` with different dimensions can silently hide Defend paint because `ZoneMaterial` still uses the authored dimensions. Match the authored dimensions or rebuild the material in the fixture so captures show the same paint the simulation owns.
- Charge rotation can leave slots unused when the highest-priority low-Charge Defender has no eligible Charger route. Runtime and forecast select only as many candidates as the remaining swarm slots before checking destinations. Exercise an unreachable priority Defender and a reachable lower-priority Defender with one free slot, then evaluate checking further candidates after a confirmed unreachable result.
