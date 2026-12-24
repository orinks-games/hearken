# Hearken

Hearken is a game engine for audio games: games you play by ear, built for
blind and visually impaired players first. It is written in Rust as a set
of crates, and a game made with it speaks through the player's screen
reader, plays positioned 3D sound, and works with the keyboard or a game
controller from the first menu on.

Hearken runs on Windows, Linux and macOS. It is young and still changing:
there is no release on crates.io yet, and its API can change between
commits.

## What players get

Every Hearken game has these, without the game writing any of it:

- **Your own screen reader.** Speech and braille go through Prism, which
  reaches NVDA, JAWS, VoiceOver, Speech Dispatcher, SAPI and more. Hearken
  picks the one that is actually running. Switch screen readers while you play, and the game
  follows within a few seconds instead of going silent. With no screen
  reader on Windows, an installed SAPI voice speaks instead. If no usable
  screen reader or system voice is available, the built-in voice speaks
  when included in the build. Press Ctrl+Shift+V on any screen to switch
  between your chosen built-in voice and automatic selection. The choice
  is saved. Automatic selection may still use the built-in voice.
- **The same keys everywhere.** Up and Down move through menus, Enter
  chooses and Escape goes back. F1 reads help for the screen you are on, and
  F2 stops speech.
- **Settings**: speech rate, how much the game says while you play (when
  the game offers levels for it), a volume for each kind of sound, lowering
  music and background sound while the game speaks, and whether menus say where you are ("2 of 4").
- **Controls you can move.** Any key or controller button the game lets
  you move can go to another one, from Settings. Each change is saved at
  once.
- **Game controllers**, through SDL2, with a spoken notice when one
  disconnects, and rumble a game asks for with `ctx.rumble(Effect::thump(0.8))`
  or holds with `ctx.hold_rumble`. Rumble has its own on/off in Settings.
- **A help document** read a section at a time, which works before the game
  has saved anything.
- **A game that keeps running when sound or speech fails.** Without a sound
  device, the game says so and keeps running. A missing sound file plays a
  built-in stand-in. Speech runs on its own thread, so a screen reader that
  hangs loses a sentence instead of freezing the game.

## What developers get

A game depends on one crate, `hearken`, which brings in the rest:

| Crate | What it does |
|-------|--------------|
| `hearken` | The one dependency for a game. It re-exports everything below. |
| `hearken-app` | The window, the screen stack, spoken menus, and ready-made Settings, Help, Pause, Confirm, text-entry and key-binding screens. Includes a headless harness for tests. |
| `hearken-speech` | Screen reader, braille and text-to-speech output through Prism. Includes an event voice with pacing, priorities and repeat suppression, and a verbosity table the player sets. |
| `hearken-audio` | A pool of positioned sounds, buses and live voices, played through [Kira](https://github.com/tesselode/kira), which compiles into the game. |
| `hearken-synth` | Sound made with [fundsp](https://github.com/SamiPerttu/fundsp): built-in menu earcons, a default sound for every category, and recipes for live voices such as engines. A game can make sound with no sound files at all. |
| `hearken-pack` | Encrypted sound packs, with an optional pack per folder for smaller updates. Written by `hearken release`, read by `hearken-audio`. |
| `hearken-seal` | A game's records and saves, sealed in a release so a player cannot edit, swap or restore them (`ctx.vault`, `hearken::seal`). |
| `hearken-replay` | Verified online runs: a run recorded as its seed and inputs, and the game's rules built for WebAssembly so a server can replay it and trust only the result it computes (`hearken::replay`, `ctx.online` with the `online` feature). The server side is `server/`; see `docs/online.md`. |
| `hearken-rooms` | Rooms, chat, lobby, shared zones and an optional WebSocket client for [live worlds](docs/live.md). |
| `hearken-comms` | Push to talk, voice activation and Opus playback. The [Harbor relay example](docs/live.md#try-harbor-relay) uses it with a live world. |
| `hearken-bake` | Build scripts only: puts a release's keys into the program as scattered shares. |
| `hearken-update` | A released game updating itself from GitHub releases, any HTTPS host, or a source of its own, with every update signed (`ctx.updates`, with the `update` feature). See `docs/updates.md`. |
| `hearken-report` | Problem reports from the player, emailed to the developer through a relay the game names, with the session log attached, and an offer to report a crash at the next start (`ctx.reports`, with the `report` feature). See `docs/reports.md`. |
| `hearken-discord` | Discord Rich Presence: the "Playing ..." status friends see, from the game's own Discord application. Off the game loop, throttled, and silent when Discord is not running (`ctx.discord`, with the `discord` feature). |
| `hearken-radio` | Internet radio, played as a sound: HTTP and ICY stations, playlists and live HLS, with now-playing titles. Optional. |

Some of what that gives a game:

- **Screens on a stack.** A game is a set of screens that implement
  `State`. Push one, pop back, and the screen underneath announces itself
  again. Closing a screen can also leave the one beneath silent
  (`ctx.pop_quiet()`), hand it a result to speak first
  (`ctx.pop_with("Route deleted.")`), or go back to a named screen
  (`ctx.pop_to("routes")`).
- **Spoken menus.** A `Menu` builds its rows; Hearken speaks them, plays the
  earcons and handles the keys. Rows carry their own help for F1.
- **Named phases.** A screen's phases are an enum behind `Phases`, changed
  in one place; each change is logged beside the screen-stack changes,
  readable by tests and the agent server, and never spoken. `StatusKey`
  reads the status in layers. See [`docs/state-machines.md`](docs/state-machines.md).
- **Translations (optional).** Drop gettext PO files in `lang/`; `Ctx::say`
  translates finished English lines, with missing entries left in English.
  See [`docs/l10n.md`](docs/l10n.md).
- **Remappable actions.** A game lists its controls as an `Action` enum with
  default keys and controller buttons. `ctx.action_for(event)` and
  `ctx.action_held(action)` read input through the player's bindings, and
  `ctx.control_name(action)` says the key the player chose ("the Up arrow").
- **Gameplay speech that keeps up.** The event voice drops a line the
  player just heard, speaks a standing warning only when it changes, and
  lets an important line go ahead of chatter instead of waiting behind it.
  A game names its own event categories and what each one does at each
  verbosity level, so a quiet mode can turn chatter into earcons. Speech
  can also go to the braille display alone.
- **Countdowns that wait for speech.** `ctx.speech_busy()` says whether
  either voice is still speaking, by the voice's own report or an estimate
  from the line's length, and `SpeechHold` stops a game clock until the
  line is heard, so a slow speech rate does not cost the player time. See
  [`docs/waiting-for-speech.md`](docs/waiting-for-speech.md).
- **3D sound.** Sounds play at a position around a listener with a heading,
  on buses (UI, effects, ambience, music, voice) the player sets volumes
  for. A game can add buses, muffle sounds behind walls through
  `Game::occluded`, and put effects such as cab speakers on a bus.
- **Loops with a start and a release.** A looping clip can repeat a region
  inside its file and play out the rest when released, so a horn is one
  file. The loop points come from a WAV's `smpl` chunk, `LOOPSTART` and
  `LOOPEND` (or `LOOPLENGTH`) tags in Ogg, Opus or FLAC files, or
  `Audio::start_loop_region`.
- **Sound files that replace built-in sounds.** Sounds are named by key,
  such as `sfx/beacon`. Hearken looks for `sfx/beacon.ogg` (or `.opus`,
  `.wav`, `.flac`, `.mp3`) in a `sounds` folder next to the game, and plays
  the game's built-in sound when there is no file. Dropping in a recording
  needs no code change.
- **Unlockable soundtracks.** A game lists its music as `Track`s; the
  player unlocks each by hearing it in play (or when the game says so) and
  listens from `SoundtrackScreen`, which plays each track as it was heard
  in the game. A game can let players export a finished album to Ogg Vorbis, as
  heard or freshly varied; the stems never leave the sound pack. See
  [Soundtracks](#soundtracks).
- **Tests without a window.** `hearken::Headless` runs a game with no
  window, sound or screen reader. Press keys, then check what it said.
- **Saved settings and logs.** Settings, including the game's own, are
  saved as JSON in the platform's local data folder, next to a session log.
  The log can also carry a transcript of everything the game said.

## Getting started

Building a Hearken game from source takes four steps, the same on Windows,
macOS and Linux: install the tools below, install the `hearken` command,
let it check your computer, and play. The first build of any game takes a
while (Prism, SDL2 and the Opus decoder are compiled from C and C++
source); later builds are quick.

### 1. Install the tools

Every platform needs [Git](https://git-scm.com/downloads), Rust installed
through [rustup](https://rustup.rs), and CMake 3.24 or newer. Install Rust
through rustup even if your system offers another way: rustup reads each
game's `rust-toolchain.toml` and fetches the compiler that game pins,
on its first build.

**macOS**, in Terminal:

1. Install Apple's compilers (Git comes with them), and follow the dialog
   it opens:

   ```sh
   xcode-select --install
   ```

2. Install CMake. With [Homebrew](https://brew.sh), run
   `brew install cmake`; without it, use the macOS installer from
   [cmake.org](https://cmake.org/download/), then run
   `sudo "/Applications/CMake.app/Contents/bin/cmake-gui" --install` so
   Terminal finds it. Do not install Homebrew's `sdl2`: games build their
   own.
3. Install Rust, accepting the defaults, then open a new Terminal window:

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

**Windows**, in PowerShell:

1. Install Git, CMake and the Visual Studio Build Tools with the C++ tools
   and the C++ ATL component (Prism's speech backends need ATL):

   ```powershell
   winget install Git.Git
   winget install Kitware.CMake
   winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.ATL --includeRecommended"
   ```

   The CMake inside Visual Studio is too old for Prism, so install CMake
   on its own as above. If you already have Visual Studio, add
   "Desktop development with C++" and "C++ ATL for latest build tools" from
   the Visual Studio Installer instead.
2. Install Rust with `rustup-init.exe` from [rustup.rs](https://rustup.rs),
   then open a new PowerShell window.

**Linux**: GCC 13 or newer (on Ubuntu 22.04, `gcc-13` and `g++-13` beside
the system GCC work; `hearken play` picks them up), and the development
files for ALSA, Speech Dispatcher and SDL2's window and sound backends.
Prism will not build without a Linux speech backend. With GCC 14 or newer,
`hearken` builds set `CFLAGS=-Wno-error=incompatible-pointer-types` for
SDL2's PipeWire code unless `CC` or `CFLAGS` is set already; set it yourself
to run `cargo` directly. On Debian and Ubuntu:

```sh
sudo apt install git cmake pkg-config build-essential libasound2-dev \
  libpulse-dev libspeechd-dev libx11-dev libxext-dev libxrandr-dev \
  libxcursor-dev libxi-dev libxss-dev libxkbcommon-dev libwayland-dev \
  wayland-protocols libdecor-0-dev libegl1-mesa-dev libgl1-mesa-dev \
  libdbus-1-dev libudev-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Fedora and Arch have the same libraries under their own names
(`alsa-lib-devel` and `speech-dispatcher-devel` on Fedora).
`.github/actions/linux-deps/action.yml` lists every package CI installs.

### 2. Install the hearken command

```sh
cargo install --locked --git https://github.com/orinks-games/hearken hearken-cli
```

This puts `hearken` in Cargo's `bin` folder, which rustup already added to
your path. Run the same command with `--force` to update it.

### 3. Check your computer

```sh
hearken doctor
```

It checks each tool above, says "ok" or "missing" for each, and for
anything missing gives the command that installs it on your system. Run it
again until everything is ok.

### 4. Play a game from source

Turn your screen reader on. `hearken play` takes a game's GitHub
repository, clones it into your home folder (`~/Freight-Fate` here) the
first time, pulls the latest source each time after, builds it and starts
it:

```sh
hearken play orinks-games/Freight-Fate
```

Inside a game's own folder, `hearken play` alone builds and starts the
copy you are in, changes and all. When the game uses an older Hearken than
the latest, `hearken play` says so in one line. `hearken update` moves it:
every Hearken pin in the game's `Cargo.toml` files and its `Cargo.lock` go
to the newest Hearken. Build and play, then commit both files. Each game's README has its own build
notes, such as Freight Fate's
[Run from source](https://github.com/orinks-games/Freight-Fate#run-from-source).
A private game's repository needs your git credentials, as any `git clone`
of it does: ask its owner for access, then sign Git in to GitHub (the
[GitHub CLI](https://cli.github.com)'s `gh auth login` does it).

`cargo` works too, without the `hearken` command: in a game's folder,
`cargo run --release -p <the game's package>`.

### Build the template game

The repository includes Hello Hearken (`template/`), the smallest complete
game: a title menu, settings, help, and a practice room with a beacon that
circles you and an engine you can rev.

```sh
git clone https://github.com/orinks-games/hearken
cd hearken
cargo run -p hello-hearken
```

To skip Prism's build, set `PRISM_LIB_DIR` to a folder holding a prebuilt
Prism library.

### Make your own game

`hearken new` makes a game in a new folder, ready to build, test and play:

```
hearken new cave-run
cd cave-run
hearken play
```

`--template=menu` (the default) gives you a title menu, settings, help
and a practice room. `--template=blank` gives you one screen that speaks
and plays a sound. `--template=multiplayer` turns on the menu game's
shared world, radio, chat, friends and invitations. Run
`hearken new river-crew --template=multiplayer` and open
`river-crew/MULTIPLAYER.md` for the [two-player test](docs/live.md#start-a-new-project).

`--title="Cave Run"` sets the title. By default it comes from the name.
All templates have a `sounds` folder, a test that keeps the program from
opening a console window and a CI workflow. Hearken Studio's New game
runs the same command.

Or set a game up by hand:

1. Add Hearken to your game's `Cargo.toml`:

   ```toml
   [dependencies]
   hearken = { git = "https://github.com/orinks-games/hearken", branch = "main" }
   ```

   `hearken` must be a direct dependency: the build script below can only
   read link arguments from a direct dependency.

2. Copy `template/build.rs` into your game and set `build = "build.rs"` in
   `[package]`. It passes on the link arguments that `hearken-speech` works
   out for Prism. There are none since Prism 0.1.4, but the build script
   means a future one reaches your game with no change to it.

3. Describe your game by implementing `hearken::Game`:

   ```rust
   pub struct MyGame;

   impl hearken::Game for MyGame {
       const TITLE: &'static str = "My Game";
       // The folder that holds settings and logs.
       const DATA_DIR: &'static str = "MyGame";
       // Names the environment overrides, such as MY_GAME_NO_SPEECH.
       const ENV_PREFIX: &'static str = "MY_GAME";
       type Event = ();
       type Data = ();
       type Settings = ();
       type Action = hearken::NoAction;
       type Category = hearken::NoCategory;
   }
   ```

   Fill in the associated types as the game grows: `Data` for your game's
   state, `Settings` for your own saved settings, `Action` for controls the
   player can move, `Event` and `Category` for gameplay events and their
   verbosity. Optional methods add your own sound setup, built-in sounds,
   occlusion and Settings rows.

4. Start it from `main`, with the first screen:

   ```rust
   fn main() {
       std::process::exit(hearken::run::<MyGame>((), || Box::new(Title::new())));
   }
   ```

5. Write screens. A screen implements `hearken::State`, and only `name`
   and `help` are required:

   ```rust
   use hearken::{Ctx, InputEvent, Key, State};

   struct Room;

   impl State<MyGame> for Room {
       fn name(&self) -> &'static str {
           "room"
       }

       fn enter(&mut self, ctx: &mut Ctx<MyGame>) {
           ctx.say("A quiet room. Space plays a sound.");
       }

       fn handle_input(&mut self, ctx: &mut Ctx<MyGame>, event: &InputEvent) {
           if event.pressed() == Some(Key::Space) {
               ctx.audio.play("sfx/beacon", hearken::Bus::EFFECTS);
           }
       }

       fn help(&self, _ctx: &Ctx<MyGame>) -> String {
           "Space plays a sound. Escape goes back.".into()
       }
   }
   ```

   For menus, implement `hearken::menu::Menu` instead, as `template/src/title.rs`
   does. `hearken::screens` has the ready-made Settings, Help, Pause and
   Confirm screens to push from them.

6. Test it without a window. With a title menu like the template's:

   ```rust
   use hearken::{Headless, Key};

   #[test]
   fn the_title_announces_itself() {
       let mut h = Headless::<MyGame>::new((), Title::new());
       assert_eq!(h.spoken(), ["My Game.", "Play. 1 of 4."]);
       h.press(Key::Return);
       assert_eq!(h.app.top_name(), "room");
   }
   ```

`template/src/` shows the rest in a few short files: remappable actions in
`lib.rs`, a menu in `title.rs`, positioned sound and a pause menu in
`practice.rs`, and a synthesized engine voice in `sound.rs`.
`template/tests/walkthrough.rs` plays through the game in tests.

### Let others build and play your game

Put the game on GitHub and anyone can play it from source with one line,
after the four steps in [Getting started](#getting-started):

```sh
hearken play your-name/your-game
```

Your repository needs nothing special for this. `hearken play` finds the
program that depends on `hearken` in your workspace, so a game made from
the template, or a single crate with one program, works as it is. Add a
`[package.metadata.hearken]` table (see
[Play and release](#play-and-release-with-the-hearken-command)) only when
your workspace has more than one such program, such as the game and an
editor, to say which one is the game, or to set what a release holds.

`hearken play` is one way among several, not a requirement: a game builds
with plain Cargo too, and a game can ship its own build scripts. Offer
whichever ways suit your players. A README for your game can stay short:

````markdown
## Build from source

Install the tools in Getting started in Hearken's README
(https://github.com/orinks-games/hearken#getting-started). Then either
install the hearken command and run:

    hearken play your-name/your-game

or clone this repository and, in its folder, run:

    cargo run --release
````

Players without Rust can run the same command with `--download` once you
publish a release made with `hearken release`.

### Environment overrides

Each game's `ENV_PREFIX` names a set of environment variables, so two games
on one machine never share them. For a prefix of `MY_GAME`:

| Variable | Effect |
|----------|--------|
| `MY_GAME_DATA_DIR` | Keep settings and logs in this folder instead. A `portable.txt` beside the executable keeps them in a `saves` folder there. A sealed release ignores it. |
| `MY_GAME_SOUNDS` | Load sound files from this folder. A packed release ignores it. |
| `MY_GAME_LOG`, `MY_GAME_LOG_FILE` | Set the log level and where the log goes. |
| `MY_GAME_NO_SPEECH` | Turn speech off, for test runs. |
| `MY_GAME_SPEECH_BACKEND` | Speak through this Prism backend only. |
| `MY_GAME_STREAM_TRANSCRIPT` | Print each spoken line to standard output. |
| `MY_GAME_AUDIO_BACKEND` | `silent` turns sound off. |

A game can also let players choose the main voice in its own settings.
`SpeechSink::main_backend_options()` lists every voice that can speak right
now, in the order automatic selection ranks them: a running screen reader,
the system voices, Narrator only while it runs, and the built-in voice. It
never lists the clipboard or the silent backend. Pass the chosen name to
`select_main_backend`, or `None` for automatic. A chosen voice that cannot
speak yet stays chosen: automatic selection speaks until the voice can,
and the health check then switches to it. `MY_GAME_SPEECH_BACKEND` still
comes first. When the event voice names the voice that is the main voice,
events go through the main voice.

### Play and release with the hearken command

[Getting started](#getting-started) installs the command. Besides
`hearken doctor`:

- `hearken play <game>` starts a game. With Rust installed it pulls the
  latest source and builds a developer build, agent server included.
  Without Rust, or with `--download`, it downloads the game's latest
  GitHub release instead.
- `hearken release <game>` builds the zip players get, in `dist/`: the
  executable, the game's files, and on Windows SDL2 and the Visual C++
  runtime. It leaves out an `agent-server` Cargo feature. The archive is
  named for the computer it was built on (`windows-x64.zip`,
  `macos-arm64.zip`, `macos.zip` for Intel Macs, `linux-x64.tar.gz`), so
  run it once on each system you ship for and upload every archive to the
  same GitHub release. `hearken play --download` picks the one for the
  player's computer, and on an Arm Windows PC or Mac takes the x64 build
  when there is no Arm one.
- `hearken release --portable` or `--no-portable` builds the other kind of
  copy for that one release, whatever `portable` says in `Cargo.toml`, so one
  game can ship both. Give at most one, once. When the flag makes the build
  differ from the game's setting, the archive's name ends in `-portable` or
  `-installed` (`my-game-1.4.0-windows-x64-portable.zip`), so the two never
  overwrite each other in `dist/` and both can go to the same GitHub release.
  The game's own kind keeps the plain name, and `hearken play --download`
  takes it when both are there. The other kind gets no update manifest:
  its copies update from the usual build's manifest, so publish it as an
  extra download beside the usual build. An update keeps every copy the kind
  it is, whichever kind of archive it installs: a portable copy's `portable.txt`
  goes into an update that lacks one, and an installed copy gets none from
  the update, so the saves stay where the copy reads them. With `update = true`, every release,
  with the flag or without it, needs a Hearken that does this, and
  `hearken release` says to run `cargo update -p hearken` when the game's is
  older. On a Mac the flag
  changes nothing, because the app always keeps its saves in Application
  Support.
- On a Mac, the zip holds an app (`My Game.app`), so players open the
  game from Finder with no Terminal window. The program goes in
  `Contents/MacOS`, the game's files and `sounds.pak` in
  `Contents/Resources`, where the engine looks first, and the README and
  licence beside the app. The app keeps its saves in Application Support,
  even when the game is `portable`.
- On a Mac, `hearken release` signs the app with Developer ID when
  `MACOS_SIGN_IDENTITY` names a codesigning identity (with
  `MACOS_SIGN_KEYCHAIN` if it is not in the default keychains), using the
  hardened runtime. With an App Store Connect API key in
  `MACOS_NOTARY_KEY_PATH`, `MACOS_NOTARY_KEY_ID` and
  `MACOS_NOTARY_ISSUER_ID` as well, it sends the zip to Apple's notary
  service, fails unless Apple accepts it, and staples Apple's ticket into
  the app. Without them the app is signed ad hoc, and players have to
  allow it in Privacy & Security.
- `hearken seal-key <game>` shows where a sealing game's key is kept and
  its ID; `--print` shows the key itself, for a CI secret.
- For a game with `update = true`, `hearken release` also writes a signed
  update manifest beside the archive (`update-stable-linux-x64.json`), and
  for a zip a file index (`my-game-1.4.0-windows-x64.index.json`) that lets
  players download only the files that changed; `--channel=beta`
  publishes on another channel and `--notes=NOTES.md` adds release notes.
  `hearken update-key <game>` shows the update key, as `seal-key` does.
  See Updates.

The command knows no games of its own: a game is its GitHub repository or
a folder on this computer.

```sh
hearken play orinks-games/Freight-Fate        # or https://github.com/orinks-games/Freight-Fate
hearken play orinks-games/Freight-Fate --download
hearken release ../my-game
```

A repository is played from the checkout you are standing in when it is
that repository's, or else from a folder of the same name in your home
folder, cloned the first time. A download goes under your local data
folder, one folder per release, and starts the release's only program, or
the one named like the repository. Inside a game's own folder the name can
be left out; `hearken play` then builds the work in progress as it is. The
game's `Cargo.toml` says which package is the game and what a release
holds; a workspace without a `[package.metadata.hearken]` table plays its
one program that depends on `hearken`:

```toml
[package.metadata.hearken]
portable = true                               # saves beside the game
pack = true                                   # encrypt the sounds
pack-by-folder = true                         # optional, reuse unchanged folders on updates
seal = true                                   # data written through ctx.vault is sealed
seal-id = "k1:3f9a0c2e7b14d685"               # the seal key's ID, added after the first release
update = true                                 # releases sign an update manifest
update-key = "ed25519:3d40…"                  # the update key's public half, added after the first release
include = ["sounds", "README.md", "LICENSE"]  # the default
app-name = "My Game"                          # the Mac app's name; the package's by default
bundle-id = "com.example.my-game"             # the Mac app's ID; io.hearken.<package> by default
icon = "icon.png"                             # the Mac app's icon, a square PNG or an .icns
prepare = "tools/prepare.py"                  # run before every build (below)
```

`hearken play` and `hearken release` build for the computer they run on:
Windows on Windows, macOS on a Mac, Linux on Linux. `--windows`, `--macos`
or `--linux` may name it; another computer's name is refused with one
line. `--ios` builds for iPhone and iPad on a Mac with Xcode: `hearken
release --ios` makes the app, and `hearken play --ios` starts it in the
Simulator.

A game that needs a step of its own before it builds, such as fetching
private files that live beside it, names a script in `prepare` (or a list
of the script and its arguments). Both commands run it from the workspace
root before each build, with `play` or `release` as its last argument and
the platform in `HEARKEN_TARGET`. A `.py` script runs with the Python 3
found on the computer. Its output is shown, except lines like
`hearken:env=NAME=VALUE`, which set NAME for the build. If it fails,
nothing is built.

A portable release carries `portable.txt`, so the game keeps its settings,
saves and log in a `saves` folder beside it instead of the user's folder.
`hearken release --portable` or `--no-portable` overrides the setting for one
build; see the `hearken release` entry above.

By default, a packed release puts all the audio in `sounds.pak`. For
smaller updates, set `pack-by-folder = true` alongside `pack = true` and
use a game built with `hearken-pack` 0.2.x. Desktop builds then put an
encrypted catalog in `sounds.pak` and one encrypted file per top-level
sound folder in `sound-packs/`. Sounds directly under `sounds/` share a
separate pack. Keep both the catalog and its packs beside the game.

The first update from a single pack replaces all the audio. Later Windows
and Mac ZIP updates can reuse matching packs. Editing one clip replaces
its folder's pack. Small files can still travel with the update, and the
updater can fall back to the full archive. Linux tarballs are still full
downloads. iOS continues to use a single pack.

Each release has a fresh random key for its catalog or single pack.
Grouped builds derive separate keys from the game's seal key and the
contents of each folder. Games without sealed saves need a stable
`HEARKEN_PACK_SECRET` (64 random hex digits kept outside the repository).
Changing the secret or package name changes every pack. The filenames
hide the folder names, but matching bytes reveal which groups stayed the
same. The game can decrypt its own sounds, so this discourages casual
browsing. ChaCha20-Poly1305 detects edits to the catalog, indexes and clips.
A damaged index triggers the reinstall warning. A damaged clip cannot play.
A packed release reads its pack and nothing else, so a
loose `sounds` folder or `MY_GAME_SOUNDS` cannot replace its sounds. Files
in `sounds` that are not sounds, such as credits, still ship loose.
Developer builds and `hearken play` read the loose folder as before, and
`MY_GAME_SOUNDS` points them at any folder.

This stops browsing, not a determined person: the key is inside the program
players run, and someone willing to take that program apart can find it.
Any game that plays its own sounds on the player's computer has the same
limit.

`hearken release <game> --ios` builds the iPhone and iPad app on a Mac
with Xcode: a signed `.ipa` in `dist/`, sent to TestFlight with
`--upload`, or with `--simulator` an app installed and started on the
Simulator. See [`docs/ios.md`](docs/ios.md). Games play there with
gestures, declared per action beside the keys; see
[`docs/touch.md`](docs/touch.md).

### Make games from an AI app

`hearken mcp` is an MCP server. Through it an AI app can make a game from
a template, read and change its files, run its tests, open it for you to
play, play it itself, pack a release, move it to the latest Hearken and
check your computer. It also has these docs.

In Claude Desktop on Windows, open `hearken.mcpb`, choose Install and pick
the folder for your games. The file holds its own copy of the command;
`node extension/build.mjs` makes it. Building a game still needs Rust and
the rest, which `hearken doctor` checks.

For the other AI apps on your computer, run

```
hearken mcp --add
```

It adds Hearken to Claude Code, the ChatGPT desktop app and Codex, Gemini
CLI, GitHub Copilot CLI, Visual Studio Code and Cursor, whichever it finds.
Another app that starts MCP servers needs the command `hearken` and the
argument `mcp`.

Games go in `Hearken Games` in your home folder. To use another folder,
put its path after `mcp`. The file tools reach only the games inside it.
Building or testing a game runs its code on your computer, so an app you
connect can run programs as you.

When the app plays a game, the real window opens and you hear it. Its
saves are kept apart from yours. A game needs no setup for this, and a
release never contains it. Warnings, errors and panics the game logs, such
as a missing sound, come with the playtest replies.

For a big game, these make an app's work quicker:

- `test_game` takes a `package`, and then builds and tests that one alone.
- `playtest_steps` plays several keys and waits in one call. It can repeat
  them, and stop when a line is heard.
- `playtest_start` takes `env`, environment variables for the game, and
  `hide_sounds`, sounds to leave out of the replies.
- `wait`, on the tools that build, is how long a call waits for the build.

### Sealed saves

A game that keeps high scores, unlocks or progress can stop players
editing them. It writes those files through `ctx.vault` instead of
`std::fs`, and sets `seal = true`:

```rust
use hearken::{Opened, Tamper};

match ctx.vault.read("progress.json") {
    Opened::Sealed(bytes) | Opened::Plain(bytes) => load(&bytes),
    Opened::Missing => start_fresh(),
    // A plain file from a version before sealing: import it, or don't.
    Opened::Legacy(bytes) => load(&bytes),
    Opened::Tampered(how) => {
        log::warn!("progress was changed outside the game: {how}");
        let _ = ctx.vault.set_aside("progress.json");
        start_fresh();
    }
    // A developer build with a release's saves, or a disk error: keep the
    // file and don't save over it.
    Opened::Locked | Opened::Failed(_) => start_fresh_without_saving(),
}
ctx.vault.write("progress.json", &bytes)?;
```

In a release, each file is encrypted and authenticated with its name bound
in, and the data folder holds the game's files and nothing else. A file
edited in any editor, copied over another of the game's files, or forged
reads as `Tampered`;
what the game does then is its own choice. Developer builds, tests and
`hearken play` read and write plain files, so you can look at them, and
never overwrite a release's sealed files. Settings stay plain: they are
the player's own. A sealed release ignores `MY_GAME_DATA_DIR`.

The key is the game's own, the same for every release, so updates keep
players' saves. The first `hearken release` makes it in your config
folder (`hearken/seal-keys/<package>.key`; on Windows, `.hearken` in your
home folder) and says where. **Back it up:**
if it is lost, players' saves stop loading in the next release. It also
prints a `seal-id = "k1:..."` line to commit; from then on a release with
no key, or another key, is refused. On CI, store the key
(`hearken seal-key --print` shows it) as a secret and pass it as
`HEARKEN_SEAL_SECRET`; keys are never made on CI. Never commit the key.

The limits are those of the sound pack, and a few more. The key is in the
program, so someone who takes it apart can forge any file. Each file
stands alone, so putting back an older copy of a file, deleting one, or
copying one from a friend's install looks like real play. Results that
must be trusted belong on a server that replays them. A game that sets
`IMPORTS_PLAIN_SAVES = true` on its `Game` gets `Legacy` for plain saves
an older, unsealed version left. The first time it seals, the vault
leaves a marker outside the folder listing the plain saves that were
there; from then on only those names can still be imported, and any
other plain file reads as `Tampered`. That marker is one small file,
named for the game: in the config folder for an installed copy, or beside the
executable for a portable one, so a portable copy leaves nothing in the
player's user folders. A player who deletes the marker too, or plays as a
new user, can still have a hand-written plain file imported; turn
`IMPORTS_PLAIN_SAVES` off once players have moved to sealed releases, and
no marker is written at all. Games that never import (the default) leave
no marker. This raises cheating from "open a text
editor" to "reverse engineer the program", which is as far as any offline
game can go.

### Soundtracks

A game can give players its music to listen to, a piece at a time as they
earn it. It lists the pieces from `Game::soundtrack` (or
`ctx.soundtrack.set_tracks` while running) and opens the menu with
`ctx.push(SoundtrackScreen::<MyGame>::new())`:

```rust
use hearken::{Stems, Track};

fn soundtrack() -> Vec<Track> {
    vec![
        // Unlocked the first time music/title plays.
        Track::clip("title", "Title theme", "music/title")
            .about("The title screen's theme.")
            .hint("Open the game."),
        // Layers recorded to loop together, arranged anew each play.
        Track::stems(
            "night-song",
            "The night song",
            Stems::new(8.0)
                .bed(["song/base"])
                .voices(["song/flute", "song/harp", "song/choir"]),
        )
        .unlocked_by(["music/night_complete"])
        .hint("Finish a night."),
        // Hidden, and not counted, until it is heard.
        Track::clip("waltz", "Midnight waltz", "music/waltz").secret(),
    ]
}
```

A track unlocks the first time any of its `unlocked_by` keys starts
playing, or when the game calls `ctx.unlock_track("night-song")` for a rule
the engine cannot hear. The game hears of new ones through
`ctx.soundtrack.take_new()` and announces them when it suits it. A screen
that plays sounds outside play, such as a sound test, calls
`ctx.soundtrack.listen(false)` while it is open; a key heard at any
moment listening was off never counts, even if the screen closed in the
same frame. Unlocks are saved to
`soundtrack.json` through `ctx.vault`, so a release with `seal = true`
seals them; a game that keeps progress elsewhere overrides
`Game::load_soundtrack` and `Game::save_soundtrack`. `SoundtrackScreen`
lists one game's tracks with `.album("My Game")` when a collection
groups them by `Track::album`. While it is open the game's music is
paused, and it goes on from the same place on Escape. Nothing played on
that screen unlocks a track but a `.heard_in_menu()` one (below), and playback stops when another screen is
pushed over it. A save keeps what `soundtrack.json` already holds and
writes nothing while the file cannot be read, so a file held for a moment
by a virus scanner or a sync client never costs the player their tracks:
a save that could not be made is tried again every few seconds, and once
more as the game closes. `Game::save_soundtrack` returns whether it saved.

A track marked `.heard_in_menu()` is for music a player may never be
there for, such as a piece that plays only after midnight. The menu lists
it by title ("Small hours, not heard yet") and plays it before it is heard
in play; playing it there counts it as heard, for the album's export,
without announcing it as new.

The menu plays a track as the player heard it: a clip as recorded, and
`Stems` with the bed first and the voices joining one loop at a time in
the order listed, then all playing to the end. A track marked
`.varied()`, for music the game itself plays differently each time, is
instead a new performance on every play, from a fresh seed:

- `Stems` start every layer on the same sample (`Audio::start_together`),
  however long each takes to decode, so they never drift, and fade
  voices in and out at loop boundaries: which ones open, the order they
  join, a breakdown now and then, how it thins out, and how long it runs
  all change; a play runs up to a fifth longer or shorter than
  `length_s` (at most an hour). With no bed, no loop holds fewer than two
  voices. The arrangement keeps time by the wall clock as well as the
  frames, so a stalled frame does not put it behind the music. Arranging
  needs at least three voices with no bed, or two over a bed
  (`Stems::arranges`); with fewer, every loop is the full mix and a
  warning is logged. A piece whose stems do not all load (a damaged pack
  entry) does not play at all, and the screen says "Can't play that
  track." `tests/soundtrack.rs` checks that every voice is heard and that
  eight plays give at least six arrangements.
- `Variation` (by default `GENTLE`) moves the whole piece up or down a
  semitone, key and tempo together, never leaving it at the recorded
  pitch, and shades each voice's level and place. It moves at most an
  octave. `Variation::NONE` plays a track as recorded.
- `Track::live` hands the play to the game's own `Performer`, made from
  that play's `Variety`, for music the game composes as it goes.
- `Track::take` plays a `Take`: one run's music, recorded as the calls
  that made it (see [Takes](#takes-a-run-as-a-track)).

#### Takes: a run as a track

Music a game builds as it goes (voices joining and dropping, a chorus
swelling, a fade as the player falters) is different every run, and a
seed cannot bring it back once the run depended on the player. A take
keeps it: a timed list of every call the game made on the buses it
follows, usually `Bus::MUSIC` (each clip's start, with its key, volume,
pan, pitch, loop, region, offset and position; stops and releases;
pauses; volume, pitch and pan ramps; positions; listener moves). The
mixed sound is never recorded, only the calls, so a take of an hour is a
few hundred kilobytes of JSON (`Take::to_json`), and playing it back
goes through the pool's own spatial code, so a positioned part lands
where it did.

```rust
fn enter(&mut self, ctx: &mut Ctx<MyGame>) {
    ctx.begin_take(&[Bus::MUSIC]);
}

fn finish(&mut self, ctx: &mut Ctx<MyGame>) {
    if let Some(take) = ctx.end_take() {
        if !take.is_empty() {
            save(take.to_json());
            ctx.soundtrack.set_tracks(my_tracks_with(Track::take("run-7", "Tuesday evening", take)));
        }
    }
}
```

The take belongs to the screen that began it. While another screen is
on top (a pause, a menu) the take is held: its clock stops and sounds
started there are not followed, so the song has no gap and no menu
music. A screen that leaves the stack without ending its take drops it.
The recorder's state (`TakeState`: idle, recording, held, ended) changes
in one place and each change goes into `ctx.changes` as
`[take] recording -> held`, so a test can watch it with
`Headless::changes`. Ramps set every frame are coalesced: a change is
written once the value has sat still for 50 ms, and a change smaller
than 0.01 is nothing. A take stops itself at an hour or 250,000 events
and is marked `cut`.

A `Track::take` (or `Track::take_shared` for an `Rc<Take>` the game
keeps loaded) is open from the start, plays in the menu as
`TakePerformer` (`Replay`: waiting, playing, ringing out, done) and
exports like any other track; on an album with export on, Shift and
Enter on any unlocked track saves that one track as a file, numbered
as the album lists it, and a take's export runs for the take's own
length, not the 15-minute cap of a piece that never ends. A take replays
on the music bus whatever buses it followed. A game's own "Save this
run's song" row opens the menu with
`SoundtrackScreen::new().album("Runs").saving("run-7")`, which starts
that save on arrival.

#### Exporting an album

Export is off unless the game turns it on, an album at a time (`""` is a
game whose tracks have no album):

```rust
use hearken::soundtrack::AlbumOptions;

ctx.soundtrack.set_album("", AlbumOptions { export: true, vary_export: false });
```

The menu then shows an "Export album" row (or "Export Lantern Lake" for a
named album). It reads "Export album, locked: 2 of 5 heard" until every
track listed in that album is unlocked; a secret track counts once heard.
Export plays each track once on a mixer with no device, faster than real
time, and writes only its finished mix, never the stems, as a stereo
48 kHz Ogg Vorbis file (quality 6, about 192 kbit/s) to
`Music/<game>/<album>/01 <title>.ogg`, tagged with its title, album, game
and track number. Shift and Enter on one unlocked track saves that
track alone ("Saving Night song. Escape stops it."). A portable
copy (one with `portable.txt` beside its executable) writes to
`Music/<album>/` in its own folder instead, as it keeps its saves there,
and says the path from that folder. When the system has no Music folder
it uses `Soundtrack` in the game's data folder, and
`ctx.soundtrack.set_export_dir` moves it anywhere else. A track that
would run on (a live piece that never ends) stops at 15 minutes. The game
keeps answering while it works; Escape stops it and leaves no half-written
file, and when it is done it says where the files are. With
`vary_export: true` each export is a fresh variation instead of the track
as heard.

In a developer build, `MY_GAME_ALL_TRACKS=1` opens every track to
audition, and saves nothing.

What this cannot protect, as no offline game can:

- **Recording the speakers.** A loopback recording of a play is that play.
  A voice's level and place hold for the whole play and the stems stay
  sample-aligned, so a patient listener can subtract one loop from the
  next to pull out the voices that changed, and undo the pitch step,
  which is a plain resample by a known amount. Any loop where every voice
  plays is the full mix. Varying each play makes that slow work; it does not
  make it impossible. A single-file `Track::clip` varies only in key and
  level, so a recording of it is close to the file.
- **Exports.** An exported file is the mix as it is, to share or keep. A
  player can export a varied album as many times as they like, and
  nothing limits that.
- **Copied saves.** The seal ties `soundtrack.json` to the game, not to
  the player. A sealed file copied from another player of the same game,
  or an old copy of one's own, is taken as it is.
- **The pack key.** Someone who digs it out of the program can read the
  stems (see `hearken-pack`).

## Optional features

`hearken`'s `kira` feature, which plays sound, and `testing`, which provides
`Headless`, are on by default. These are opt-in:

- `radio`: internet radio, as `hearken::radio::Stream`. On Windows and
  macOS, AAC goes through the system's own decoder (Media Foundation,
  AudioToolbox), so HE-AAC and HE-AAC v2 stations play in full stereo. On
  Linux, Symphonia decodes AAC, and an HE-AAC station plays its AAC-LC base
  layer only: half the bandwidth and, for v2, mono.
- `fdk-aac`: Fraunhofer's FDK AAC decodes radio's AAC in place of the
  system's decoder and Symphonia's, adding HE-AAC on Linux. It turns on
  `radio`. Fraunhofer's licence permits using FDK AAC only under AAC patent
  licences the game holds, and grants none itself: a game without them is
  not licensed to use it at all. Read the licence notes below first.
- `voice`: AI commentary voices, as `hearken::voice`. See Commentary voices.
  It adds ONNX Runtime to the build (downloaded prebuilt at build time).
- `voice-download`: `voice`, plus the in-game installer for the voice
  package. It adds `ureq` and rustls.
- `discord`: Discord Rich Presence. See Discord status.
- `update`: a released copy checks for, downloads and installs its own
  updates, from wherever the game publishes them. See Updates.
- `report`: the player reports a problem from Settings, with the game log,
  and is offered to report a crash at the next start. See Problem reports.

## Discord status

A game can show its players' Discord friends what they are doing, as
Freight Fate does. Make an application at
<https://discord.com/developers/applications>, named after the game (Discord
shows that name as the game being played), and give its application ID:

```rust
impl Game for MyGame {
    // ...
    fn discord() -> Option<hearken::DiscordConfig> {
        Some(hearken::DiscordConfig::new("123456789012345678"))
    }

    // Shown when no screen reports one of its own.
    fn presence(ctx: &Ctx<Self>) -> Option<hearken::Presence> {
        Some(hearken::Presence::new("In the menus"))
    }
}
```

Turn on `hearken`'s `discord` feature in the game's `Cargo.toml`. Each screen
can report its own status with `State::presence` (or `Menu::presence`):

```rust
fn presence(&self, ctx: &Ctx<MyGame>) -> Option<hearken::Presence> {
    Some(hearken::Presence::new("Playing a round").detail(format!("Level {}", self.level)))
}
```

The engine asks from the top screen down and takes the first answer, then
falls back to `Game::presence`, so a help or Settings screen over play can
return `None` and the status stays on the game. Keep it to public game
content: never a save path, a typed name or debug text.

What the engine does with it:

- **Settings** gets a "Discord status" switch, on by default, saved in
  `settings.json`. Discord's own activity setting still applies.
- **Nothing on the game loop.** A worker thread owns Discord's pipe. A
  presence equal to the last one is dropped, changes go at most once every
  15 seconds (Discord's rate limit), and an elapsed-time counter runs from
  the start of the session (`DiscordConfig::without_elapsed` turns it off).
- **Silent when Discord is absent.** Not running, not installed, quitting
  mid-session or refusing the ID: the game plays on and says nothing. It
  tries to connect again every 30 seconds.
- **Idle players drop off.** After 30 minutes with no change the status
  comes down; the next change puts it back.
- **Quitting stays quick.** The status is cleared at quit, waiting at most
  two seconds, and only when Discord is connected.
- Tests (`Headless`) and agent sessions never touch Discord.

## Updates

A released game can update itself from wherever its developer publishes:
GitHub releases, any HTTPS host, or a source the game writes. Turn on
`hearken`'s `update` feature, set `update = true` under
`[package.metadata.hearken]`, and say where updates are:

```rust
impl Game for MyGame {
    // ...
    fn updates() -> Option<hearken::UpdateConfig> {
        hearken::UpdateConfig::github("My Game", "me", "my-game")
        // or UpdateConfig::manifest_url("My Game",
        //     "https://example.com/my-game/update-{channel}-{platform}.json")
    }
}
```

`hearken release` signs a small manifest for each platform with the game's
own Ed25519 key, and a released copy installs only what that key signed,
for its own game, platform and channel, and newer than itself. The archive
must match its signed size and SHA-256 before it is unpacked, and it is
unpacked as untrusted input. A detached script waits for the game to close,
backs up the install, swaps the update in, puts the backup back if that
fails, and starts the game again. The player hears a check at start, can
check from Settings, choose a channel, read what's new, skip a version, and
cancel a download with Escape. Developer builds, iOS, and copies run by AG
Now never update themselves.

`docs/updates.md` covers publishing, keys, the manifest format and what
this cannot protect against.

## Problem reports

A game can take a problem report from the player and have it emailed to
its developer, with the session log attached. Turn on `hearken`'s `report`
feature and name the relay the reports go to:

```rust
impl Game for MyGame {
    // ...
    fn reports() -> Option<hearken::ReportConfig> {
        hearken::ReportConfig::new("My Game", env!("CARGO_PKG_VERSION"),
            "https://example.com/api/problem-reports")
    }
}
```

Settings gets a Report a problem row. It sends the game log ahead and
opens the relay's web page in the browser, where the player writes what
happened with the log already attached; with `.in_game_form()`, or when
the page cannot be opened, the game's own screen takes the report instead:
what happened, an email address for a reply, whether the log goes along,
Read the report, and Send. A run that never exited cleanly is noticed at
the next start, and the game offers to report it, with Don't ask again.
Sending runs off the game loop, and a report the relay will not take can
be saved to a file instead. The relay is a small web service that emails
each report to one address; the game never holds a mail password. The
format is mailbag's, so a `mailbag-server` takes these reports too.

`docs/reports.md` covers the screens, the format and running a relay.

## Commentary voices

With `voice` on, a game speaks commentary in Kokoro's voices, synthesized
on the player's computer by [local-tts](https://github.com/GarAlex/local-tts)
and ONNX Runtime. No account, key or network is needed once the voice
package (`kokoro-en-q8`, about 92 MB) is installed.

```rust
use hearken::voice::{HasVoiceSettings, Role, Voice, VoiceConfig, VoiceSettings};
use hearken::Line;

const CREW: &[Role] = &[Role {
    id: "pbp",
    label: "Play-by-play",
    default_voice: "bf_emma",
    sample: "Welcome in, everybody.",
}];

// Once, at startup: the model loads on a worker thread.
let voice = Voice::new(&ctx, VoiceConfig::new(CREW));
ctx.set_commentary(Box::new(voice));

// On entering a screen, get its fixed lines ready.
ctx.prime_commentary(&[Line::new("pbp", "Tip-off!")]);

// Any time: returns at once, plays when ready.
ctx.commentate(Line::new("pbp", "Hawks lead 54-49 at the half.").key("score"));
```

The game's `Settings` type holds a `VoiceSettings` and implements
`HasVoiceSettings`, and its `Game::settings_rows` adds
`hearken::voice::settings_rows(CREW)`: who speaks commentary (AI voices,
screen reader, or off), a voice for each role (Enter plays its sample), and
the speed.

How lines are delivered:

- One line plays at a time on `Bus::VOICE`, so the crew never talks over
  itself. The mix ducks under it as it does under event speech, when the
  player has "Lower game sound under speech" on. F2 stops it.
- A line takes 1 to 6 seconds to synthesize on a modest computer, so lines
  are cached in memory and as WAV files under `voice-cache/` in the game's
  data folder (256 MB at most, oldest first). `prime` fills the cache
  ahead of time without saying anything. A cached line plays the same frame.
- The pacer's rules apply: the same line within 2.5 s is said once, a
  keyed line only when its text changes, and a line that would start more
  than 4 s (`Ambient`) or 8 s (`Important`) after it was asked for is
  dropped. A `Critical` line cuts off the voice and clears the queue.
- The player's verbosity level applies to each line's category, as it does
  to `say_event_with`.
- With no package installed, a model that will not load, or the player's
  setting on the screen reader, every line goes to the event voice through
  `ctx.say_line`, and Settings says why. A build without `voice` does the
  same, so `ctx.commentate` always works.

`hearken::voice::FakeVoice` stands in for `Headless` tests: it records each
line at once (`VoicedLog::texts`), following the voice setting and the
verbosity level, so tests assert commentary with no model.

### Getting the voice package to players

Either works, and a game can offer both:

- **In the release zip.** Install the package into the game's own `voices`
  folder and list `voices` in `[package.metadata.hearken] include`; `Voice`
  finds `voices/kokoro-en-q8` beside the program. The zip grows by about
  92 MB. To install, call `hearken::voice::install` (with `hearken`'s
  `voice-download` feature) from a small program of the game's own, or
  from Hearken's repository run
  `cargo run -p hearken-voice --example install --features download -- <game>/voices`.
- **Downloaded on first use.** With `hearken`'s `voice-download` feature,
  the Settings rows gain "Download the AI voices", which asks first
  (`install_confirm`) and then downloads into `voices` in the game's data
  folder, checking each file's pinned SHA-256, and switches to the AI
  voices when it is done.

`<PREFIX>_VOICES` points any build at another voices folder. A
`lexicon.txt` (CMU format) in the voices folder, or `VoiceConfig::lexicon`,
corrects how names are said; editing it re-synthesizes the cached lines.

### On Windows

ONNX Runtime links statically, but the prebuilt one includes Microsoft's
DirectML, so the program needs `DirectML.dll` beside it. The build puts it
in `target/<profile>`, and `hearken release` ships it with the other DLLs,
as it does the Visual C++ runtime, adding `DirectML-LICENSE.txt` and
`DirectML-ThirdPartyNotices.txt` beside it. Hearken's voices run on the CPU; DirectML
is only loaded. A game that wants no Microsoft DLL can build ONNX Runtime
itself without DirectML and point `ORT_LIB_LOCATION` at it.

## Working on Hearken

`cargo test --workspace` runs every crate's tests and the template's
walkthrough. CI also runs `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings` on Windows and
Linux for every pull request, and on macOS for release tags. Set
`HEARKEN_TEST_NO_SPEECH=1` to run the tests without a screen reader.

The engine's design and the notes behind it are in `docs/superpowers/`,
starting with `specs/2026-09-26-hearken-engine-design.md`.

## Licence

Hearken is licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. Prism's screen reader clients
keep their own licences. Two decoders compile into every game with sound,
and the game's credits or licence notes carry what they ask:

- Symphonia (MPL-2.0): where its source is, when shipped unchanged.
- libopus (BSD-3-Clause): its copyright notice and licence text, from
  [opus-codec.org/license](https://opus-codec.org/license/). Xiph's,
  Broadcom's and Microsoft's Opus patents are licensed royalty-free; Vectis
  IP's Opus pool covers hardware devices, not software.

The opt-in features compile in more, all of it into the game, with no DLLs
but one (`voice` on Windows):

- `radio`: `ureq`, `icy-metadata` and `url` (each MIT or Apache-2.0),
  `m3u8-rs` and `mpeg2ts` (MIT), and Symphonia's AAC decoder (MPL-2.0, as
  the rest of Symphonia). On Windows and macOS, `windows` or
  `objc2-audio-toolbox` (each MIT or Apache-2.0) bind the system's AAC
  decoder, which ships with the operating system: Microsoft and Apple
  license the AAC patents for it, and the game carries no AAC decoder of
  its own there. `ureq`'s TLS is rustls, which is built on `ring`
  (Apache-2.0 and ISC) and brings in `rustls-webpki` and `untrusted` (ISC).
  `url` brings in ICU's Unicode data through `idna` (Unicode-3.0).
- `fdk-aac`: `symphonia-adapter-fdk-aac` ((MIT or Apache-2.0) and MPL-2.0),
  the `fdk-aac` and `fdk-aac-sys` crates (MIT), and Fraunhofer's FDK AAC
  library, under its own licence. That licence asks the game to keep its
  complete text with its credits or licence notes and to make the FDK AAC
  source available free of charge to anyone who gets the game. It permits
  use only under AAC patent licences the game holds, and grants none: see
  Optional features.
- `voice`: local-tts (MIT), ONNX Runtime (MIT) through `ort` and `ort-sys`
  (MIT or Apache-2.0), Hugging Face `tokenizers` (Apache-2.0), `ndarray`
  (MIT or Apache-2.0) and `rustfst` (MIT or Apache-2.0). The voice package
  is data, not code: the Kokoro-82M weights and voices (Apache-2.0) and the
  CMU Pronouncing Dictionary (BSD-2-Clause), whose notices the game's
  credits carry. On Windows the game also ships `DirectML.dll` (1.15.4),
  which is not open source: Microsoft's DirectML licence lets a developer
  distribute it inside games and applications for Windows and Xbox, but not
  on its own, and its notices must not be removed. `hearken release` puts
  the licence and its third-party notices (Microsoft GSL and half, MIT;
  Zstandard, BSD-3-Clause, whose notice must travel with the binary) beside
  the DLL. The game's own MIT or Apache-2.0 licence does not cover the DLL,
  so the game's licence notes say so. The licence also says DirectML may
  send usage data to Microsoft.

These lists name the notable licences, not every crate's. `cargo about`
builds the complete notice for what a game actually compiles in.


## Visuals

The default `visuals` feature draws menus, text, focus and caption history in
the SDL window. Disable it for an audio-only build. Display settings can
also turn drawing off, enlarge text, use high-contrast text, or request
reduced decorative motion without changing speech or gameplay controls.

A screen can override `State::visuals(&Ctx)` and return a
`hearken::visuals::Scene`. Its shapes use a 1000 by 600 coordinate space;
its text uses the same labels as the screen's speech. Capture only facts the
player may perceive. Keep secret answers and diagnostic maps out of the
snapshot. Read `ctx.settings.display.reduced_motion` when drawing decoration;
positions and essential timing cues still need to update.

The renderer uses Freight Fate's batched SDL geometry and cached Overpass
glyph atlas. Fonts and their OFL license are bundled with `hearken-app`.
Unchanged frames are skipped, minimized windows do not draw, and headless
shells keep their text capture behavior. `visuals::save_bmp` renders a
snapshot with SDL software rendering for review without opening a window.

Control with Page Up or Page Down scrolls screen text; adding Shift scrolls
caption history. History retains speech requests in order rather than
claiming synchronization with a screen reader's internal playback queue.
