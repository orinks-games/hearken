# iPhone and iPad

`hearken release --ios` builds a game as an iOS app, on a Mac with Xcode.
The game needs no iOS code of its own: `hearken::run` hands the main thread
to UIKit, and the engine's touch layer (see [touch.md](touch.md)) plays it.

## Set up

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
```

The app takes its name, bundle ID and icon from `[package.metadata.hearken]`,
the keys the Mac app uses. A table of its own overrides them and adds the
rest; every key is optional.

```toml
[package.metadata.hearken]
app-name = "My Game"
bundle-id = "com.example.my-game"
icon = "icon.png"                         # 1024 px square .png, no transparency

[package.metadata.hearken.ios]
bundle-id = "com.example.my-game"         # when the phone app's differs
app-name = "My Game"                      # when the name under the icon differs
icon = "icon-ios.png"                     # when the Mac icon is an .icns
orientations = ["portrait", "landscape"]  # the default; also upside-down, landscape-left, landscape-right
min-ios = "15.0"                          # the default
features = ["online"]                     # Cargo features for the phone, in place of the defaults
game-center = true                        # verify the Game Center entitlement when signing
```

The version is the package's, cut to three numbers (`1.2.0-beta.3` is
`1.2.0`). The app says it uses no encryption that needs an export
declaration (`ITSAppUsesNonExemptEncryption` is false).

## On the Simulator

```sh
hearken release my-game --ios --simulator          # the booted Simulator
hearken release my-game --ios --udid=<UDID>        # one by name; see xcrun simctl list devices
hearken release my-game --ios --simulator --no-launch
```

This builds for `aarch64-apple-ios-sim`, makes
`dist/ios-simulator/<App>.app`, installs it and starts it. The game's log,
with every line it spoke, is in the app's data container:

```sh
xcrun simctl get_app_container <UDID> <bundle-id> data
# then Library/Application Support/<DATA_DIR>/session.log
```

Environment variables reach the game with a `SIMCTL_CHILD_` prefix on
`xcrun simctl launch`, for example
`SIMCTL_CHILD_MY_GAME_AUDIO_BACKEND=silent` on a Mac whose Simulator has no
sound.

## For a device and TestFlight

```sh
hearken release my-game --ios --sign-identity="Apple Distribution: Your Name (TEAMID)" --upload
```

| Flag | Environment | |
| --- | --- | --- |
| `--sign-identity=NAME` | `IOS_SIGN_IDENTITY` | The certificate to sign with, by name or SHA-1, as `security find-identity -v -p codesigning` lists it. |
| | `IOS_SIGN_KEYCHAIN` | The keychain holding it, when it is not the login keychain. |
| `--profile=FILE` | `IOS_PROVISIONING_PROFILE` | The `.mobileprovision` to embed. |
| `--build=N` | `IOS_BUILD_NUMBER` | The build number (`CFBundleVersion`). |
| `--upload` | | Send the `.ipa` to App Store Connect. |
| | `ASC_KEY_ID`, `ASC_ISSUER_ID` | An App Store Connect API key's ID and issuer. |
| | `ASC_KEY_P8`, `ASC_KEY_P8_BASE64` or `ASC_KEY_PATH` | The key: its text, the text in base64, or the `AuthKey_<id>.p8` file. |

The result is `dist/<package>-<version>-ios.ipa`, with the app it was made
from in `dist/ios/<App>.app`.

With the API key set, and no `--profile`, the command finds the active App
Store profile for the bundle ID that names the signing certificate, or makes
one. With no `--build` it takes one more than the highest build number
uploaded; without the key, the date and time. It never makes or revokes a
certificate: the identity is one already in the keychain, and it must be an
Apple Distribution certificate of the team the key belongs to. The bundle ID
and the app's record must exist in App Store Connect.

Without `--upload` nothing leaves the Mac, which makes a signed build
without it a full check of signing. With no identity at all the app is
signed ad hoc, for a sideloading tool to sign again.

After an upload Apple processes the build, then TestFlight offers it to the
app's internal testers.

## In GitHub Actions

On a `macos` runner: import the distribution certificate's `.p12` into a
temporary keychain, set `IOS_SIGN_IDENTITY` and `IOS_SIGN_KEYCHAIN` to it,
put the API key in `ASC_KEY_ID`, `ASC_ISSUER_ID` and `ASC_KEY_P8` from
secrets, and run `hearken release --ios --upload`. A run that leaves out
`--upload` verifies the build and the signing and uploads nothing.

## What the app does on a phone

- The screen is a direct touch area for VoiceOver, and VoiceOver's scrub,
  magic tap and adjust gestures reach the game (see [touch.md](touch.md)).
- Sound follows the app: it stops when the app leaves the foreground or a
  call takes the sound, and a `TouchMode::Play` screen is paused.
- The keyboard on screen comes up only for a text field. A hardware
  keyboard and a controller work as on a computer.
- Saves and settings are in the app's own Application Support folder.

## Game Center

Games can use Apple Game Center (GameKit) on iPhone and iPad for player
sign-in, achievements, leaderboards, and the native Game Center dashboard:

1. Enable the **Game Center** capability on the bundle ID in Apple Developer
   and configure achievements and leaderboards in App Store Connect.
2. Add `"game-center"` to the iOS Cargo features (forwarding
   `hearken/game-center`) and set `game-center = true` under
   `[package.metadata.hearken.ios]` so signed builds verify that the
   provisioning profile carries `com.apple.developer.game-center`.
3. In a `hearken-app` game, return `Some(GameCenterConfig::new())` from
   `Game::game_center()` and call `ctx.game_center` (`unlock_achievement`,
   `report_achievements`, `submit_score`, `load_scores`, `show_dashboard`,
   `take_events`). Games without `hearken-app` can depend on
   `hearken-game-center` directly and call `GameCenter::native()` and
   `poll()`.

Off iOS, or without the `game-center` feature, the bridge stays dormant and
every call is a safe no-op.

