//! `hearken release --ios`: the game as an iPhone and iPad app.
//!
//! Builds the game for `aarch64-apple-ios`, makes `<App>.app` with its
//! `Info.plist` and icon, signs it and zips it as an `.ipa` under `dist/`;
//! `--upload` sends that to App Store Connect, where TestFlight picks it
//! up. `--simulator` (or `--udid=UDID`) builds for the Simulator instead,
//! installs the app on a booted one and starts it.
//!
//! Needs a Mac with Xcode. The app's name, bundle ID and icon come from
//! `[package.metadata.hearken]`, with `[package.metadata.hearken.ios]`
//! overriding them and adding what only a phone has (see `project`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::project::Project;
use crate::release::{copy, engine_reads_packs, key_env, pack, UpdateIdentity, SOUNDS};

/// The signing identity, as `codesign` names it: a certificate's name
/// ("Apple Distribution: ...") or its SHA-1.
pub const SIGN_IDENTITY_ENV: &str = "IOS_SIGN_IDENTITY";
/// The keychain holding it, when it is not in the login keychain.
pub const SIGN_KEYCHAIN_ENV: &str = "IOS_SIGN_KEYCHAIN";
/// The provisioning profile to embed, a `.mobileprovision` file.
pub const PROFILE_ENV: &str = "IOS_PROVISIONING_PROFILE";
/// The build number, when `--build` does not give it.
pub const BUILD_ENV: &str = "IOS_BUILD_NUMBER";

/// The scene delegate the engine's UIKit shim defines
/// (`crates/hearken-app/ios/hk_window.m`).
const SCENE_DELEGATE: &str = "HKSceneDelegate";

/// What `hearken release --ios` was asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Build for the Simulator, install and start.
    pub simulator: bool,
    /// The Simulator to install on; the booted one when not named.
    pub udid: Option<String>,
    /// `CFBundleVersion`: a number App Store Connect has not seen for this
    /// version.
    pub build: Option<String>,
    pub identity: Option<String>,
    pub profile: Option<PathBuf>,
    /// Send the `.ipa` to App Store Connect.
    pub upload: bool,
    /// Install on the Simulator without starting the game.
    pub no_launch: bool,
    /// Inline "What to Test" note for TestFlight.
    pub whats_new: Option<String>,
    /// Path to a UTF-8 file with the "What to Test" note for TestFlight.
    pub whats_new_file: Option<PathBuf>,
    /// TestFlight localization locale (defaults to `en-US`).
    pub locale: Option<String>,
    /// Which TestFlight groups receive the build (`all`, `internal`, or
    /// comma-separated external group names). Defaults to `all` when uploading.
    pub groups: Option<crate::testflight::GroupSelection>,
}

#[derive(Clone, Copy)]
struct Target {
    triple: &'static str,
    sdk: &'static str,
    platform: &'static str,
}

const SIMULATOR: Target = Target {
    triple: "aarch64-apple-ios-sim",
    sdk: "iphonesimulator",
    platform: "iPhoneSimulator",
};
const DEVICE: Target = Target {
    triple: "aarch64-apple-ios",
    sdk: "iphoneos",
    platform: "iPhoneOS",
};

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    match cmd.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{name} failed ({status}).")),
        Err(e) => Err(format!("Could not run {name}: {e}")),
    }
}

pub(crate) fn capture(cmd: &mut Command) -> Result<String, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("Could not run {name}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{name} failed ({}).", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The version as the App Store wants it: at most three numbers.
pub fn store_version(version: &str) -> String {
    crate::macos_app::bundle_version(version)
}

/// Builds the app. Returns the `.ipa`, or for the Simulator the `.app`.
pub fn release(project: &Project, options: &Options) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err("hearken release --ios needs a Mac with Xcode.".into());
    }
    let simulator = options.simulator || options.udid.is_some();
    if simulator && (options.upload || options.identity.is_some() || options.profile.is_some()) {
        return Err(
            "A Simulator build is not signed or uploaded: leave out --upload, --sign-identity \
             and --profile, or leave out --simulator and --udid."
                .into(),
        );
    }
    let target = if simulator { SIMULATOR } else { DEVICE };
    let identity = options
        .identity
        .clone()
        .or_else(|| env_trimmed(SIGN_IDENTITY_ENV));
    let mut profile = options
        .profile
        .clone()
        .or_else(|| env_trimmed(PROFILE_ENV).map(PathBuf::from));
    if options.upload && identity.is_none() {
        return Err(format!(
            "--upload needs a distribution signing identity: pass --sign-identity=NAME or set \
             {SIGN_IDENTITY_ENV}."
        ));
    }

    // Validate the "What to Test" note before spending time building when uploading.
    let tf_config = if options.upload {
        let tf_groups = match &options.groups {
            Some(sel) => sel.clone(),
            None => match env_trimmed(crate::testflight::GROUPS_ENV) {
                Some(raw) => crate::testflight::GroupSelection::parse(&raw)?,
                None => crate::testflight::GroupSelection::All,
            },
        };
        let tf_locale = options
            .locale
            .clone()
            .or_else(|| env_trimmed(crate::testflight::LOCALE_ENV))
            .unwrap_or_else(|| crate::testflight::DEFAULT_LOCALE.to_string());
        let raw_note = crate::testflight::resolve_whats_new(
            options.whats_new.as_deref(),
            options.whats_new_file.as_deref(),
        )?;
        let tf_note = crate::testflight::checked_whats_new(
            raw_note.as_deref(),
            tf_groups.includes_external(),
        )?;
        Some((tf_note, tf_locale, tf_groups))
    } else {
        None
    };

    let dist = project.dir.join("dist");
    let work = dist.join("ios-work");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;

    // App Store Connect answers what a signed build still needs: the
    // profile for this certificate and app, and the next build number.
    let connect = match (&identity, simulator) {
        (Some(_), false) => crate::ios_signing::Api::from_env()?,
        _ => None,
    };
    let bundle_id = project
        .ios
        .bundle_id
        .as_deref()
        .unwrap_or(&project.bundle_id);
    if let (Some(api), Some(identity), None) = (&connect, &identity, &profile) {
        let keychain = env_trimmed(SIGN_KEYCHAIN_ENV);
        let path = work.join("profile.mobileprovision");
        api.app_store_profile(bundle_id, identity, keychain.as_deref(), &path)?;
        profile = Some(path);
    }
    if identity.is_some() && profile.is_none() && !simulator {
        return Err(format!(
            "A signed build needs a provisioning profile: pass --profile=FILE, set {PROFILE_ENV}, \
             or set ASC_KEY_ID, ASC_ISSUER_ID and ASC_KEY_P8 so the profile is found for you."
        ));
    }
    let build = match options.build.clone().or_else(|| env_trimmed(BUILD_ENV)) {
        Some(build) => build,
        None => match &connect {
            Some(api) => api.next_build_number(bundle_id, &store_version(&project.version))?,
            None => timestamp_build(),
        },
    };
    if build.is_empty() || !build.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err(format!(
            "The build number {build:?} may hold only digits and dots."
        ));
    }

    let built = build_game(project, target)?;
    let app_name = project.ios.app_name.as_deref().unwrap_or(&project.app_name);
    let app = dist
        .join(if simulator { "ios-simulator" } else { "ios" })
        .join(format!("{}.app", file_name(app_name)));
    stage_app(project, target, &built, &app, &build, &work)?;

    if simulator {
        run(Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(&app))?;
        let udid = options.udid.as_deref().unwrap_or("booted");
        run(Command::new("xcrun")
            .args(["simctl", "install", udid])
            .arg(&app))?;
        println!("Installed {bundle_id} on the Simulator ({udid}).");
        if !options.no_launch {
            // A copy already running would keep the old program.
            let _ = Command::new("xcrun")
                .args(["simctl", "terminate", udid, bundle_id])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            run(Command::new("xcrun").args(["simctl", "launch", udid, bundle_id]))?;
        }
        return Ok(app);
    }

    sign(
        &app,
        identity.as_deref(),
        profile.as_deref(),
        project.ios.game_center,
        &work,
    )?;
    let ipa = dist.join(format!("{}-{}-ios.ipa", project.package, project.version));
    package_ipa(&app, &ipa, &work)?;
    println!(
        "Version {}, build {build}, {bundle_id}",
        store_version(&project.version)
    );
    if identity.is_none() {
        println!(
            "No signing identity was given, so the app has an ad-hoc signature: a sideloading \
             tool signs it again before a device runs it. For TestFlight, pass --sign-identity."
        );
    }
    if let Some((tf_note, tf_locale, tf_groups)) = tf_config {
        crate::ios_signing::upload(&ipa, connect.as_ref())?;
        if let Some(api) = &connect {
            let short_version = store_version(&project.version);
            let summary = crate::testflight::distribute_build(
                api,
                &crate::testflight::DistributionRequest {
                    bundle_id,
                    short_version: Some(&short_version),
                    build_number: &build,
                    whats_new: tf_note.as_deref(),
                    locale: &tf_locale,
                    selection: &tf_groups,
                    wait_timeout: std::time::Duration::from_secs(30 * 60),
                },
            )?;
            println!("{}", summary.format_line(&build));
        } else {
            println!(
                "Uploaded to App Store Connect. TestFlight shows the build once Apple has processed it."
            );
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(ipa)
}

/// A build number nothing has used: the minute, in UTC.
fn timestamp_build() -> String {
    capture(Command::new("date").args(["-u", "+%Y%m%d%H%M"])).unwrap_or_else(|_| "1".into())
}

/// The app's name as a file name.
fn file_name(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '/' | ':' | '\\'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// `cargo build` for the target; returns the folder the program landed in.
fn build_game(project: &Project, target: Target) -> Result<PathBuf, String> {
    let installed = capture(
        Command::new("rustup")
            .args(["target", "list", "--installed"])
            .current_dir(&project.dir),
    )
    .unwrap_or_default();
    if !installed.lines().any(|line| line.trim() == target.triple) {
        return Err(format!(
            "The Rust target {0} is not installed. Run: rustup target add {0}",
            target.triple
        ));
    }
    if project.pack {
        engine_reads_packs(&project.dir)?;
    }
    let key = if project.pack {
        Some(hearken_pack::new_key().map_err(|e| format!("Could not make a pack key: {e}"))?)
    } else {
        None
    };
    let hex = key.as_ref().map(hearken_pack::key_hex).unwrap_or_default();
    let seal = crate::seal_key::release_key(project)?
        .map(|k| k.to_hex())
        .unwrap_or_default();
    // The App Store updates the app, so it carries no update identity.
    let identity = UpdateIdentity::default();
    let rules = match &project.rules {
        Some(rules) => crate::rules_module::build(project, rules)?.id,
        None => String::new(),
    };
    let mut args = project.build_args(false);
    if let Some(features) = &project.ios.features {
        // The phone's own feature list replaces the desktop's defaults.
        let at = args
            .iter()
            .position(|a| a == "--no-default-features")
            .unwrap_or(args.len());
        args.truncate(at);
        args.push("--no-default-features".into());
        if !features.is_empty() {
            args.push("--features".into());
            args.push(features.join(","));
        }
    }
    args.extend(["--target".to_string(), target.triple.to_string()]);
    println!("Building {} for {}...", project.package, target.triple);
    let mut cargo = Command::new("cargo");
    crate::doctor::prepare_build_cli(&mut cargo);
    let built = cargo
        .args(&args)
        .envs(key_env(&hex, &seal, &rules, &identity))
        .env("IPHONEOS_DEPLOYMENT_TARGET", &project.ios.min_ios)
        .current_dir(&project.dir)
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        return Err(format!(
            "{} did not build for {}.",
            project.package, target.triple
        ));
    }
    let dir = project.target_dir.join(target.triple).join("release");
    // The pack is written from the staged sounds with this build's key.
    if let Some(key) = key {
        PACK_KEY.with(|slot| *slot.borrow_mut() = Some(key));
    }
    Ok(dir)
}

thread_local! {
    /// This build's pack key, from `build_game` to `stage_app`.
    static PACK_KEY: std::cell::RefCell<Option<[u8; 32]>> = const { std::cell::RefCell::new(None) };
}

/// Lays the app out: the program and the game's files at the bundle's
/// root, where the engine looks for them, then the icon and `Info.plist`.
fn stage_app(
    project: &Project,
    target: Target,
    built: &Path,
    app: &Path,
    build: &str,
    work: &Path,
) -> Result<(), String> {
    if app.exists() {
        std::fs::remove_dir_all(app)
            .map_err(|e| format!("Could not clear {}: {e}", app.display()))?;
    }
    std::fs::create_dir_all(app).map_err(|e| e.to_string())?;
    copy(&built.join(&project.bin), &app.join(&project.bin))?;
    let key = PACK_KEY.with(|slot| slot.borrow_mut().take());
    let mut packed = false;
    for item in &project.include {
        let from = project.dir.join(item);
        if let (Some(key), SOUNDS) = (&key, item.as_str()) {
            if from.is_dir() {
                pack(&from, app, key)?;
                packed = true;
                continue;
            }
        }
        if from.exists() {
            copy(&from, &app.join(item))?;
        } else {
            println!("Skipping {item}: it is not in the workspace.");
        }
    }
    if let (Some(key), false) = (&key, packed) {
        println!("Nothing to pack: the release includes no {SOUNDS} folder.");
        pack(&work.join(".nothing-to-pack"), app, key)?;
    }

    let mut info = info_plist(project, target, build);
    let icon = project.ios.icon.as_deref().or(project.icon.as_deref());
    match icon {
        Some(icon) => merge(
            &mut info,
            compile_icon(project, &project.dir.join(icon), app, target, work)?,
        ),
        None => println!(
            "No icon: set icon = \"icon.png\" (1024 pixels square, no transparency) under \
             [package.metadata.hearken]. The App Store refuses an app without one."
        ),
    }
    if target.sdk == DEVICE.sdk {
        merge(&mut info, sdk_info(target)?);
    }
    let json = work.join("Info.json");
    std::fs::write(&json, info.to_string()).map_err(|e| e.to_string())?;
    run(Command::new("plutil")
        .args(["-convert", "binary1", "-o"])
        .arg(app.join("Info.plist"))
        .arg(&json))?;
    std::fs::write(app.join("PkgInfo"), "APPL????").map_err(|e| e.to_string())
}

fn merge(into: &mut Value, from: Value) {
    if let (Some(into), Value::Object(from)) = (into.as_object_mut(), from) {
        into.extend(from);
    }
}

/// UIKit's name for each way the screen may turn.
fn orientation(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "portrait" => &["UIInterfaceOrientationPortrait"],
        "upside-down" => &["UIInterfaceOrientationPortraitUpsideDown"],
        "landscape" => &[
            "UIInterfaceOrientationLandscapeLeft",
            "UIInterfaceOrientationLandscapeRight",
        ],
        "landscape-left" => &["UIInterfaceOrientationLandscapeLeft"],
        "landscape-right" => &["UIInterfaceOrientationLandscapeRight"],
        _ => return None,
    })
}

pub(crate) fn is_orientation(name: &str) -> bool {
    orientation(name).is_some()
}

/// The app's `Info.plist`, as JSON for `plutil` to convert.
fn info_plist(project: &Project, target: Target, build: &str) -> Value {
    let ios = &project.ios;
    let name = ios.app_name.as_deref().unwrap_or(&project.app_name);
    let turns = |names: &[String]| -> Vec<&'static str> {
        names
            .iter()
            .filter_map(|n| orientation(n))
            .flatten()
            .copied()
            .collect()
    };
    let phone = turns(&ios.orientations);
    // A tablet may be held any way up unless the game says otherwise.
    let mut tablet = phone.clone();
    if ios.orientations == crate::project::Ios::default().orientations {
        tablet.insert(1, "UIInterfaceOrientationPortraitUpsideDown");
    }
    json!({
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": name,
        "CFBundleExecutable": project.bin,
        "CFBundleIdentifier": ios.bundle_id.as_deref().unwrap_or(&project.bundle_id),
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": store_version(&project.version),
        "CFBundleVersion": build,
        "CFBundleSupportedPlatforms": [target.platform],
        "DTPlatformName": target.sdk,
        "LSRequiresIPhoneOS": true,
        "LSApplicationCategoryType": "public.app-category.games",
        "UIRequiredDeviceCapabilities": ["arm64"],
        "MinimumOSVersion": ios.min_ios,
        "UIDeviceFamily": [1, 2],
        "UILaunchScreen": {},
        // iOS 27 will not launch an app built against its SDK without a
        // scene lifecycle; the engine's shim puts SDL2's windows on it.
        "UIApplicationSceneManifest": {
            "UIApplicationSupportsMultipleScenes": false,
            "UISceneConfigurations": {
                "UIWindowSceneSessionRoleApplication": [{
                    "UISceneConfigurationName": "Default",
                    "UISceneDelegateClassName": SCENE_DELEGATE,
                }],
            },
        },
        "UIRequiresFullScreen": true,
        "UIStatusBarHidden": true,
        "UIApplicationSupportsIndirectInputEvents": true,
        "UISupportedInterfaceOrientations": phone,
        "UISupportedInterfaceOrientations~ipad": tablet,
        // Game controllers: SDL2 reads them through GameController.
        "GCSupportsControllerUserInteraction": true,
        "GCSupportedGameControllers": [
            { "ProfileName": "ExtendedGamepad" },
            { "ProfileName": "MicroGamepad" },
        ],
        "NSBluetoothAlwaysUsageDescription":
            format!("{name} uses Bluetooth to talk to game controllers."),
        "ITSAppUsesNonExemptEncryption": false,
    })
}

/// The toolchain keys Xcode stamps into `Info.plist`; App Store Connect
/// checks them.
fn sdk_info(target: Target) -> Result<Value, String> {
    let xcrun = |arg: &str| capture(Command::new("xcrun").args(["--sdk", target.sdk, arg]));
    let sdk_version = xcrun("--show-sdk-version")?;
    let sdk_build = xcrun("--show-sdk-build-version")?;
    let xcode = capture(Command::new("xcodebuild").arg("-version"))?;
    let last_word = |line: Option<&str>| {
        line.and_then(|l| l.split_whitespace().last())
            .unwrap_or_default()
            .to_string()
    };
    let version = last_word(xcode.lines().next());
    let mut numbers = version.split('.');
    let major: u32 = numbers
        .next()
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| format!("Could not read the Xcode version from {xcode:?}."))?;
    let minor = numbers.next().unwrap_or("0");
    let patch = numbers.next().unwrap_or("0");
    Ok(json!({
        "DTCompiler": "com.apple.compilers.llvm.clang.1_0",
        "DTPlatformBuild": sdk_build,
        "DTPlatformVersion": sdk_version,
        "DTSDKBuild": sdk_build,
        "DTSDKName": format!("{}{sdk_version}", target.sdk),
        "DTXcode": format!("{major:02}{minor}{patch}"),
        "DTXcodeBuild": last_word(xcode.lines().last()),
        "BuildMachineOSBuild": capture(Command::new("sw_vers").arg("-buildVersion"))?,
    }))
}

/// Compiles the icon into the app's `Assets.car`; returns the `Info.plist`
/// keys that name it.
fn compile_icon(
    project: &Project,
    icon: &Path,
    app: &Path,
    target: Target,
    work: &Path,
) -> Result<Value, String> {
    if icon.extension().and_then(|e| e.to_str()) != Some("png") {
        return Err(format!(
            "The iPhone icon must be a .png, 1024 pixels square with no transparency; {} is not. \
             Name one as icon under [package.metadata.hearken.ios].",
            icon.display()
        ));
    }
    let set = work.join("Assets.xcassets").join("AppIcon.appiconset");
    std::fs::create_dir_all(&set).map_err(|e| e.to_string())?;
    // Exactly 1024 pixels, whatever the picture's size.
    run(Command::new("sips")
        .args(["-z", "1024", "1024"])
        .arg(icon)
        .arg("--out")
        .arg(set.join("AppIcon-1024.png"))
        .stdout(Stdio::null()))?;
    let contents = json!({
        "images": [{
            "filename": "AppIcon-1024.png",
            "idiom": "universal",
            "platform": "ios",
            "size": "1024x1024",
        }],
        "info": { "author": "xcode", "version": 1 },
    });
    std::fs::write(set.join("Contents.json"), contents.to_string()).map_err(|e| e.to_string())?;
    std::fs::write(
        work.join("Assets.xcassets").join("Contents.json"),
        json!({ "info": { "author": "xcode", "version": 1 } }).to_string(),
    )
    .map_err(|e| e.to_string())?;
    let partial = work.join("assets-info.plist");
    run(Command::new("xcrun")
        .arg("actool")
        .arg("--compile")
        .arg(app)
        .args(["--platform", target.sdk])
        .args(["--minimum-deployment-target", &project.ios.min_ios])
        .args(["--app-icon", "AppIcon"])
        .arg("--output-partial-info-plist")
        .arg(&partial)
        .args(["--target-device", "iphone", "--target-device", "ipad"])
        .args(["--output-format", "human-readable-text"])
        .arg(work.join("Assets.xcassets"))
        .stdout(Stdio::null()))?;
    let text = capture(
        Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&partial),
    )?;
    serde_json::from_str(&text).map_err(|e| format!("Could not read the icon's keys: {e}"))
}

/// Signs the app: with the identity and the profile's entitlements, or
/// ad-hoc when there is no identity.
fn sign(
    app: &Path,
    identity: Option<&str>,
    profile: Option<&Path>,
    require_game_center: bool,
    work: &Path,
) -> Result<(), String> {
    let mut cmd = Command::new("codesign");
    cmd.args([
        "--force",
        "--timestamp=none",
        "--sign",
        identity.unwrap_or("-"),
    ]);
    if let (Some(_), Some(keychain)) = (identity, env_trimmed(SIGN_KEYCHAIN_ENV)) {
        cmd.arg("--keychain").arg(keychain);
    }
    if let Some(profile) = profile {
        copy(profile, &app.join("embedded.mobileprovision"))?;
        let decoded = work.join("profile.plist");
        run(Command::new("security")
            .args(["cms", "-D", "-i"])
            .arg(profile)
            .arg("-o")
            .arg(&decoded))?;
        let entitlements = work.join("entitlements.plist");
        run(Command::new("plutil")
            .args(["-extract", "Entitlements", "xml1", "-o"])
            .arg(&entitlements)
            .arg(&decoded))?;
        if require_game_center {
            let xml = std::fs::read_to_string(&entitlements).unwrap_or_default();
            if !has_game_center_entitlement(&xml) {
                return Err(
                    "The provisioning profile does not carry the com.apple.developer.game-center \
                     entitlement, but [package.metadata.hearken.ios] has game-center = true. \
                     Enable the Game Center capability on this bundle ID in Apple Developer and \
                     regenerate the provisioning profile."
                        .into(),
                );
            }
        }
        cmd.arg("--entitlements").arg(&entitlements);
    }
    run(cmd.arg(app))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--deep"])
        .arg(app))
}

fn has_game_center_entitlement(xml: &str) -> bool {
    xml.contains("<key>com.apple.developer.game-center</key>")
}

/// Zips the app as `Payload/<App>.app`.
fn package_ipa(app: &Path, ipa: &Path, work: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(ipa);
    let payload = work.join("ipa").join("Payload");
    let _ = std::fs::remove_dir_all(&payload);
    std::fs::create_dir_all(&payload).map_err(|e| e.to_string())?;
    run(Command::new("ditto")
        .arg(app)
        .arg(payload.join(app.file_name().unwrap_or_default())))?;
    run(Command::new("ditto")
        .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
        .arg(&payload)
        .arg(ipa))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_info_plist_carries_what_the_store_checks() {
        let mut project = Project::for_tests("my-game");
        project.app_name = "My Game".into();
        project.bundle_id = "com.example.my-game".into();
        project.version = "1.2.0-beta.3".into();
        let info = info_plist(&project, DEVICE, "42");
        assert_eq!(info["CFBundleDisplayName"], "My Game");
        assert_eq!(info["CFBundleIdentifier"], "com.example.my-game");
        assert_eq!(info["CFBundleShortVersionString"], "1.2.0");
        assert_eq!(info["CFBundleVersion"], "42");
        assert_eq!(info["ITSAppUsesNonExemptEncryption"], false);
        assert_eq!(info["MinimumOSVersion"], "15.0");
        assert_eq!(
            info["UIApplicationSceneManifest"]["UISceneConfigurations"]
                ["UIWindowSceneSessionRoleApplication"][0]["UISceneDelegateClassName"],
            "HKSceneDelegate"
        );
        assert_eq!(
            info["UISupportedInterfaceOrientations"],
            json!([
                "UIInterfaceOrientationPortrait",
                "UIInterfaceOrientationLandscapeLeft",
                "UIInterfaceOrientationLandscapeRight"
            ])
        );
        assert_eq!(
            info["UISupportedInterfaceOrientations~ipad"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn the_phone_table_overrides_the_name_the_id_and_the_orientations() {
        let mut project = Project::for_tests("my-game");
        project.ios.app_name = Some("My Game Go".into());
        project.ios.bundle_id = Some("com.example.go".into());
        project.ios.orientations = vec!["portrait".into()];
        let info = info_plist(&project, SIMULATOR, "1");
        assert_eq!(info["CFBundleName"], "My Game Go");
        assert_eq!(info["CFBundleIdentifier"], "com.example.go");
        assert_eq!(
            info["UISupportedInterfaceOrientations"],
            json!(["UIInterfaceOrientationPortrait"])
        );
        assert_eq!(
            info["UISupportedInterfaceOrientations~ipad"],
            json!(["UIInterfaceOrientationPortrait"])
        );
        assert_eq!(
            info["CFBundleSupportedPlatforms"],
            json!(["iPhoneSimulator"])
        );
    }

    #[test]
    fn a_simulator_build_takes_no_signing_or_upload() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let project = Project::for_tests("my-game");
        let options = Options {
            simulator: true,
            upload: true,
            ..Options::default()
        };
        assert!(release(&project, &options)
            .unwrap_err()
            .contains("Simulator"));
    }

    #[test]
    fn game_center_entitlement_check_finds_the_key() {
        let with = "<dict><key>com.apple.developer.game-center</key><true/></dict>";
        let without = "<dict><key>application-identifier</key><string>TEAM.id</string></dict>";
        assert!(has_game_center_entitlement(with));
        assert!(!has_game_center_entitlement(without));
    }
}
