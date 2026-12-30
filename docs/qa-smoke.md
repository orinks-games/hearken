# QA smoke harness (`hearken qa`)

`hearken qa` runs repeatable checks for any Hearken game: static screen-name validation, declarative playtest smoke scripts over `--agent-server`, and verification of the recorded stereo WAV and timed event log.

Nothing about any specific game is built in. Each game supplies its own `hearken-qa.json` (or runs with the built-in default boot, menu, navigate, quit flow).

## Commands

```bash
# Run a game's declarative smoke script (plus screen-name check if configured)
hearken qa smoke [folder] [--config=FILE] [--binary=PATH] [--out=DIR] \
                 [--no-audio] [--check-screen-names] [--check-voiceover]

# Check State/Menu screen names across Rust source trees
hearken qa screen-names [folder] [--trees=DIR,...] [--prefix-trees=DIR,...] \
                                 [--shared=NAME,...] [--list]

# Verify a recorded <stem>.wav + <stem>.log pair
hearken qa verify-recording <wav-or-log> [--min-rms=FLOAT] [--min-seconds=FLOAT] \
                                         [--min-spoken=N] [--min-channels=N] [--no-audio]
```

## `hearken-qa.json`

Place `hearken-qa.json` in a game's repository root (or pass `--config=PATH`):

```json
{
  "cargo_args": ["build", "--features", "agent-server"],
  "require_audio": true,
  "min_rms": 0.0005,
  "min_seconds": 0.25,
  "screen_names": {
    "trees": ["src", "crates"],
    "prefix_trees": [],
    "shared_names": []
  },
  "steps": [
    { "action": "wait", "seconds": 0.5 },
    { "action": "assert_screen", "non_empty": true },
    { "action": "assert_spoken", "non_empty": true },
    { "action": "press", "key": "down", "settle": 0.4 },
    { "action": "assert_spoken", "non_empty": true },
    { "action": "quit" }
  ]
}
```

Supported step actions: `wait`, `wait_for`, `press`, `pad`, `gesture`, `lockstep`, `screen`, `listen`, `assert_screen`, `assert_spoken`, and `quit`.

## Recording artifact contract

`agent_server`'s `record_start` and `record_stop` write two sibling files:

- `<stem>.wav`: stereo PCM recording of the game's final audio mix.
- `<stem>.log`: timed event log (`[    0.123] said: ...`, `[    0.250] sound: ...`, key/pad events).

`hearken qa verify-recording` checks that the WAV is non-silent stereo PCM of at least `min_seconds` and that the `.log` contains spoken lines. Automated WAV checks only confirm non-silent capture; judge audio quality, balance, and speech clarity by listening to the WAV file directly (not from a spectrogram alone).

## Pairing with the Devin testing workflow

For UI, desktop, and iOS PRs:

1. Run `hearken qa screen-names` in CI (fast, headless, no audio device required).
2. Run UI, desktop, and iOS Simulator flows with the Devin testing workflow first and attach recordings and screenshots to the PR.
3. For audio changes, run `hearken qa smoke` (or `record_start` / `record_stop`), verify the output with `hearken qa verify-recording`, and perform a real listening pass on the exported WAV before merging.
4. On macOS, pass `--check-voiceover` when VoiceOver is enabled to verify VoiceOver announcement availability (`NSAccessibilityAnnouncementRequestedNotification`).
