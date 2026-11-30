# Parity runs

The cartridge must match what the old in-app lobby did (The Cabinet 1.x, up to commit `4445bff`
in The Cabinet's repository, whose `docs/10-lobby-spike.md` §6 records the findings L11–L20 cited
below). The automated tests cover the logic; these runs prove it against real RetroArch, the
frozen FBNeo core and a real `sfiii3nr1.zip`. They need one machine with all three, a keyboard,
and someone to press coin and start.

All three RetroArch windows run on one machine. The default keys are the same for every window,
so click a window to give it the keyboard: arrows `space`/`a`/`s`/`d`, punches `u`/`i`/`o`,
kicks `j`/`k`/`l`, **start `num1`**, **coin `num5`**.

## Setup

```sh
cargo build --release -p sf3-cart --bins --examples
ROM_DIR=<folder holding sfiii3nr1.zip>
CORE=<path to the frozen fbneo_libretro core>   # e.g. the core The Cabinet 1.x downloaded
```

The loopback harness (`sf3-cart/examples/loopback.rs`) plays The Cabinet's part: it starts the
host, then each member three seconds apart, relays every program's public state to the others,
and prints each screen change with a timestamp. Press Enter to stop everyone. Each program's own
log is in the run folder it prints (`host.log`, `player-2.log`, …); set `SF3_CART_LOG=debug` for
the memory snapshots too.

If RetroArch's own cores folder has no `fbneo_libretro` core, the session places one there for
its duration and removes it when it stops (L9). Check the folder afterwards.

## Run 1 — loopback pair

```sh
cargo run --release -p sf3-cart --example loopback -- --rom-dir "$ROM_DIR" --core "$CORE" --players 2 --first-to 2
```

| # | Check | Pass |
|---|---|---|
| 1 | two RetroArch windows open; the second connects to the first | `player-2` shows `P1=host P2=player-2` |
| 2 | both windows coin in (`num5`, then `num1`) and play a round | the KO or timeout appears in the score (`rounds 1–0`) |
| 3 | one side wins two rounds | the score shows `1–0` games |
| 4 | Enter | both programs exit `0`, no RetroArch window or process is left (`pgrep -fl RetroArch`) |

## Run 2 — three-player rotation (R6 again)

```sh
cargo run --release -p sf3-cart --example loopback -- --rom-dir "$ROM_DIR" --core "$CORE" --players 3 --first-to 1
```

`player-3` joins a full room, so it starts as a spectator and is first in the queue.

| # | Check | Pass |
|---|---|---|
| 1 | `player-3` joins | every screen shows `queue [player-3]` |
| 2 | host and `player-2` coin in and play one game; **`player-2` loses** | the host logs `set won in slot 1; rotation N -> Some("player-3")` |
| 3 | handover | `player-2` logs `steps out`; `player-3` logs `waiting for seat 2 to free` (or nothing, if the seat was already free), then `steps in`, and joins **as player 2** in its RetroArch window, never "player 3" (L19) |
| 4 | coin prompt | `player-3` shows `>>> You're up — press start (num1)`; the others show `Waiting for player-3 to coin in` |
| 5 | `player-3` coins in | the prompt clears on every screen; the game goes to character select and a versus match (L16/L17) |
| 6 | queue order | the queue reads `[player-2]`: the loser waits at the back (L20) |
| 7 | the arcade drift: after a 2P match, let the winner play the CPU for a round | no round or game is counted (L15) |
| 8 | **seat 1**: in the next set, make the **host (P1) lose** | the rotation names slot 1; `player-2` steps in on seat 1 and gets the coin prompt, which clears on its coin (the untested half of L12) |
| 9 | a second full rotation | each waiting player gets a turn in order; nobody is skipped or rotated straight back in (L14/L20) |
| 10 | Enter | all three exit `0`; no RetroArch left |

Note the time of anything unexpected; the harness output and the run folder's logs are enough to
trace it.

## Run 3 — in The Cabinet

Needs a build of The Cabinet with the cartridge runtime (2.0 development builds report a
`0.1.x` version, so pack with `--min-cabinet` set to that version).

```sh
scripts/pack.sh --host-only --out sf3-dev.cart --key <publisher secret key> --min-cabinet <the app's version>
```

| # | Check | Pass |
|---|---|---|
| 1 | install `sf3-dev.cart` with the dev `cartridge_install` command | the publisher prompt shows your key's fingerprint; the FBNeo core downloads and verifies |
| 2 | settings | RetroArch is filled in by itself; with the ROM folder set, the ROM check passes; with a different `sfiii3nr1.zip`, it fails with the check's message |
| 3 | host and join over loopback (two app instances) | the same as Run 1, through the app |
| 4 | stop, then uninstall | nothing is left running; the cartridge's data folder is gone |

If the app cannot run two instances on one machine, run step 3 with a friend over the tailnet.
