---
status: accepted
---

# The agent control interface communicates over FIFOs

The agent control interface replaces its Unix socket with FIFOs so agents can drive games from inside their command sandbox without a manual approval for each command. The sandbox blocks creating Unix sockets, and it gives every command its own network namespace, so neither a socket nor a loopback TCP port can link a game started in one command to a client in a later one. FIFOs are ordinary files in the shared filesystem, so they work between sandboxed commands and from a sandboxed command to a game outside the sandbox.

Each game creates `$XDG_RUNTIME_DIR/nano-swarm/control.fifo` with mode `0600`. A client creates its own pair of FIFOs and writes one connection request naming them, short enough for an atomic FIFO write. The game opens the pair and serves it with the same newline-delimited JSON protocol as before, one client at a time. The game opens only FIFOs owned by its own user, so access stays limited to that user, as with the socket. The lifecycle lock and the always-on rule of ADR-0032 are unchanged.

## Considered Options

- **Allow Unix sockets in the sandbox.** Rejected: the sandbox's switch allows every Unix socket, which would expose other programs' sockets to every command.
- **Loopback TCP on a range of ports, with the sandbox proxy allowed to reach them.** Rejected: a game started in a sandboxed command still could not be reached from the next command. Any local process, including a web page, could also drive the game unless the game authenticated clients.

## Consequences

- A client must follow the FIFO handshake, so generic tools such as `socat` cannot connect directly. `scripts/nano_swarm_control.py` is the supported client.
- Runtime directory paths no longer need to stay short, so private runtime directories can live under the repository's `.tmp/`.
