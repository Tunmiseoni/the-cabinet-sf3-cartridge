# The Cabinet — SF3 cartridge

A [cartridge](https://github.com/Tunmiseoni/the-cabinet) for The Cabinet that plays
**Street Fighter III: 3rd Strike** (`sfiii3nr1`) over RetroArch netplay, with sets, a waiting
queue and automatic rotation. The Cabinet itself is game-free; everything game-specific lives
here.

Nothing here is a ROM, and no ROM is ever distributed. Each player brings their own
`sfiii3nr1.zip`; the cartridge checks it against the group's copy before every session.

## What it does

- **Host:** starts RetroArch as the netplay host and reads its log to see who sits in each seat
  and who is waiting. It watches the game's memory over RetroArch's command socket, counts rounds
  into games and games into sets (first to N), and when a set ends it announces a rotation: the
  loser steps out and the longest-waiting player steps in.
- **Member:** waits for the host's lobby, takes the free seat or spectates, and acts on each
  rotation by toggling its own RetroArch instance. A player stepping in waits until the losing
  seat is actually free, then gets a coin prompt until the game sees their coin.
- **Screen:** seats, score, queue, the coin prompt and a status line, drawn by The Cabinet from
  the cartridge's widgets.

The whole room state travels through The Cabinet's cartridge protocol: the host publishes its
lobby as `state.public`, and every member receives it as `member.state`.

## Layout

| Path | What |
|---|---|
| `cartridge.toml` | the manifest: settings, the FBNeo core download, the ROM check |
| `sf3-cart/src/session.rs` | the protocol loop (host and member) |
| `sf3-cart/src/retroarch/` | RetroArch launch arguments, config, key preset, command socket |
| `sf3-cart/src/netplay.rs` | reads RetroArch's netplay log into seats and a waiting queue |
| `sf3-cart/src/results.rs`, `sets.rs` | round results from game memory, rolled up into games and sets |
| `sf3-cart/src/lobby.rs`, `rotation.rs` | the host's lobby state and the rotation each machine acts on |
| `sf3-cart/src/ui.rs` | the widgets |
| `sf3-cart/src/mute.rs` | follows RetroArch's mute state through seat changes |
| `core/` | the SOCD patch to the FBNeo core, its test and build script |
| `scripts/pack.sh` | packs the `.cart` |
| `scripts/clean.sh` | removes build output (`target`, packed `.cart` files) |

`sf3-cart` depends on `cabinet-cartridge` from The Cabinet's repository (the protocol types),
pinned to a commit in `sf3-cart/Cargo.toml`; the workflows install `cabinet-pack` from the same
commit.

## Settings

| Setting | Meaning |
|---|---|
| ROM folder | the folder holding `sfiii3nr1.zip` (required) |
| RetroArch | the RetroArch program (found automatically when installed in the usual place) |
| Set length when hosting | first to N games (default 2) |
| When hosting, play as | Player 1 (default), Player 2 or Spectate |
| Netplay port | default 55435 |
| Hear the game while spectating | spectators are muted unless set |
| Ignore my own RetroArch settings | start from a clean RetroArch config |

Left + right and up + down (SOCD) are not a setting: every machine uses Simultaneous Neutral, because
the core resolves both players' input on each machine and different rules would desync.

The keyboard preset is fixed for now: arrows on `space`/`a`/`s`/`d`, punches `u`/`i`/`o`,
kicks `j`/`k`/`l`, start `num1`, coin `num5`.

## Build and test

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The protocol tests (`sf3-cart/tests/protocol.rs`, macOS and Linux) run the real program against
a stand-in for RetroArch. Live runs with real RetroArch, the frozen core and a local ROM are
described in [`docs/parity.md`](docs/parity.md).

## Packing and releasing

```sh
scripts/pack.sh --host-only --out sf3-dev.cart   # this machine only, unsigned
```

Tag `vX.Y.Z` (matching `version` in `cartridge.toml`) to have `release.yml` build every
platform, sign the cartridge with the publisher key held in the `CABINET_PUBLISHER_KEY` and
`CABINET_PACK_KEY_PASSWORD` secrets, and attach it to a draft release.

## The FBNeo core

The cartridge downloads a frozen FBNeo libretro core (revision `GIT6bb3167`) from this
repository's `cores-v1` release, so every machine in a group runs the same build. See
[`CORE-NOTICE.txt`](CORE-NOTICE.txt) for its licence.

`core/` holds the one change this cartridge makes to the FBNeo libretro core: in Simultaneous
Neutral, left + right and up + down held together are neutral, with no memory of earlier frames
(stock FBNeo also blanks a direction that flips to its opposite between two frames).
`core/socd-neutral.patch` is the change against libretro/FBNeo `6bb3167`, `core/socd_test.cpp`
checks the rule on every combination of both players' directions over two frames, and
`core/build.sh OUT_DIR` fetches FBNeo, checks the test fails on the stock code and passes on the
patched code, and builds the core for this machine. The `Core` workflow (run by hand) builds all
three platforms. FBNeo's license requires modified source to be public; this folder is that.

## Licence

MIT, see [`LICENSE`](LICENSE). The FBNeo core is not covered by it.
