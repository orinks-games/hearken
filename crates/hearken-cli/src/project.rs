//! What `cargo metadata` says about a game: its package, binary, version,
//! default features and the `[package.metadata.hearken]` table.
//!
//! ```toml
//! [package.metadata.hearken]
//! portable = true                                  # saves beside the game
//! pack = true                                      # sounds in an encrypted sounds.pak
//! pack-by-folder = true                           # desktop updates can reuse unmodified folders
//! seal = true                                      # data written through ctx.vault is sealed
//! seal-id = "k1:3f9a0c2e7b14d685"                  # the seal key's ID, checked by release
//! update = true                                    # releases sign an update manifest
//! update-key = "ed25519:…"                         # the update key's public half, checked by release
//! rules = "my-game-rules"                          # built for WebAssembly, for verified runs
//! include = ["sounds", "README.md", "LICENSE"]     # shipped in a release
//! bin = "my-game"                                  # when it has several
//! app-name = "My Game"                             # the Mac app's name
//! bundle-id = "com.example.my-game"                # the Mac app's ID
//! icon = "icon.png"                                # the Mac app's icon (.png or .icns)
//! prepare = "tools/prepare.py"                     # run before every build (see `prepare`)
//!
//! [package.metadata.hearken.ios]                   # `hearken release --ios`; every key optional
//! bundle-id = "com.example.my-game"                # when the phone app's differs
//! app-name = "My Game"                             # when the name under the icon differs
//! icon = "icon-ios.png"                            # 1024 px square .png, no transparency
//! orientations = ["portrait", "landscape"]         # the default; also upside-down, landscape-left, landscape-right
//! min-ios = "15.0"                                 # the default
//! features = ["online"]                            # Cargo features for the phone, in place of the defaults
//! game-center = true                               # verify the Game Center entitlement when signing
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The Cargo feature a release build leaves out.
pub const AGENT_SERVER: &str = "agent-server";

pub struct Project {
    /// The workspace root.
    pub dir: PathBuf,
    /// Where Cargo puts builds: `target` in the workspace, unless
    /// `CARGO_TARGET_DIR` or a Cargo config moves it.
    pub target_dir: PathBuf,
    pub package: String,
    pub bin: String,
    pub version: String,
    pub default_features: Vec<String>,
    pub portable: bool,
    /// Whether a release ships the `sounds` folder as an encrypted
    /// `sounds.pak` instead of loose files.
    pub pack: bool,
    /// Split the desktop pack by top-level sound folder for incremental updates.
    pub pack_by_folder: bool,
    /// Whether a release seals the game's data files (see `seal_key`).
    pub seal: bool,
    /// The committed ID of the game's seal key, which a release must match.
    pub seal_id: Option<String>,
    /// Whether a release signs an update manifest (see `update_key`).
    pub update: bool,
    /// The committed public update key, which a release's secret must match.
    pub update_key: Option<String>,
    /// Files and folders, relative to `dir`, that a release ships.
    pub include: Vec<String>,
    /// The game's rules crate, which a release also builds for WebAssembly
    /// so a server can replay its runs (see `rules_module`).
    pub rules: Option<Rules>,
    /// The Mac app's name, as Finder shows it: `app-name`, else the package.
    pub app_name: String,
    /// The Mac app's bundle identifier: `bundle-id`, else one made from the
    /// package name.
    pub bundle_id: String,
    /// The Mac app's icon, relative to `dir`: a `.png` (1024 pixels square
    /// is best) or an `.icns`.
    pub icon: Option<String>,
    /// What `hearken release --ios` reads besides the above.
    pub ios: Ios,
    /// The game's own step before every build: a script and its
    /// arguments, relative to `dir` (see `prepare`).
    pub prepare: Vec<String>,
}

/// `[package.metadata.hearken.ios]`: the iPhone and iPad app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ios {
    /// `bundle-id`: the app's bundle identifier, when it differs from the
    /// Mac app's.
    pub bundle_id: Option<String>,
    /// `app-name`: the name under the icon, when it differs.
    pub app_name: Option<String>,
    /// `icon`: a `.png`, 1024 pixels square with no transparency, when the
    /// Mac app's icon is not one.
    pub icon: Option<String>,
    /// `orientations`: the ways the screen may turn, any of `portrait`,
    /// `upside-down`, `landscape`, `landscape-left` and `landscape-right`.
    pub orientations: Vec<String>,
    /// `min-ios`: the oldest iOS the app runs on.
    pub min_ios: String,
    /// `features`: the Cargo features the phone build turns on, in place
    /// of the package's defaults. Unset: the defaults, without the agent
    /// server.
    pub features: Option<Vec<String>>,
    /// `game-center`: require the `com.apple.developer.game-center`
    /// entitlement on signed device builds.
    pub game_center: bool,
}

impl Default for Ios {
    fn default() -> Self {
        Ios {
            bundle_id: None,
            app_name: None,
            icon: None,
            orientations: vec!["portrait".into(), "landscape".into()],
            min_ios: "15.0".into(),
            features: None,
            game_center: false,
        }
    }
}

/// Whether `id` is a valid bundle identifier: dot-separated parts of
/// letters, digits and hyphens.
fn is_bundle_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// `name` made fit for a bundle identifier.
fn bundle_part(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// A game's rules crate: a workspace package that is a `cdylib` and calls
/// `hearken_replay::export_rules!`.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub package: String,
    /// Its library's name, as the `.wasm` file is named.
    pub lib: String,
}

/// What Cargo says about the workspace at `dir`.
fn metadata(dir: &Path) -> Result<Value, String> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("Could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{} is not a Cargo workspace: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("Could not read cargo metadata: {e}"))
}

/// The names of every package in the workspace at `dir`, sorted.
pub fn package_names(dir: &Path) -> Result<Vec<String>, String> {
    let meta = metadata(dir)?;
    let mut names: Vec<String> = meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str().map(String::from))
        .collect();
    names.sort();
    Ok(names)
}

impl Project {
    /// The game in the workspace at `dir`: the package named `package`, or
    /// else the one with a `[package.metadata.hearken]` table.
    pub fn load(dir: &Path, package: Option<&str>) -> Result<Project, String> {
        Project::from_metadata(&metadata(dir)?, package)
    }

    fn from_metadata(meta: &Value, package: Option<&str>) -> Result<Project, String> {
        let packages = meta["packages"].as_array().cloned().unwrap_or_default();
        let mut found: Vec<&Value> = packages
            .iter()
            .filter(|p| match package {
                Some(name) => p["name"] == name,
                None => p["metadata"]["hearken"].is_object(),
            })
            .collect();
        if found.is_empty() && package.is_none() {
            // No table: the one program in the workspace built on Hearken.
            found = packages.iter().filter(|p| is_hearken_program(p)).collect();
        }
        let pkg = match (found.as_slice(), package) {
            ([one], _) => *one,
            ([], Some(name)) => return Err(format!("This workspace has no package {name}.")),
            _ => {
                return Err(
                    "Name the game, or add a [package.metadata.hearken] table to \
                     its Cargo.toml so hearken can find it."
                        .to_string(),
                )
            }
        };
        let hearken = &pkg["metadata"]["hearken"];
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        };
        let name = pkg["name"].as_str().unwrap_or_default().to_string();
        let bins: Vec<&str> = pkg["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| {
                t["kind"]
                    .as_array()
                    .is_some_and(|k| k.contains(&"bin".into()))
            })
            .filter_map(|t| t["name"].as_str())
            .collect();
        let bin = match hearken["bin"].as_str() {
            Some(bin) => bin.to_string(),
            None if bins.contains(&name.as_str()) => name.clone(),
            None => bins
                .first()
                .map(|b| b.to_string())
                .ok_or_else(|| format!("{name} has no program to run."))?,
        };
        let include = match hearken.get("include") {
            Some(list) => strings(list),
            None => ["sounds", "README.md", "LICENSE"]
                .map(String::from)
                .to_vec(),
        };
        let rules = match hearken.get("rules") {
            None => None,
            Some(Value::String(rules)) => Some(rules_crate(&packages, rules)?),
            Some(_) => return Err("`rules` names the game's rules crate, as a string.".into()),
        };
        let bundle_id = match hearken["bundle-id"].as_str() {
            Some(id) if is_bundle_id(id) => id.to_string(),
            Some(id) => {
                return Err(format!(
                    "bundle-id {id:?} may hold only letters, digits, dots and hyphens, \
                     like com.example.my-game."
                ))
            }
            None => format!("io.hearken.{}", bundle_part(&name)),
        };
        let phone = &hearken["ios"];
        let mut ios = Ios::default();
        match phone["bundle-id"].as_str() {
            Some(id) if is_bundle_id(id) => ios.bundle_id = Some(id.to_string()),
            Some(id) => {
                return Err(format!(
                    "ios.bundle-id {id:?} may hold only letters, digits, dots and hyphens."
                ))
            }
            None => {}
        }
        ios.app_name = phone["app-name"].as_str().map(String::from);
        ios.icon = phone["icon"].as_str().map(String::from);
        if phone.get("orientations").is_some() {
            ios.orientations = strings(&phone["orientations"]);
            if let Some(bad) = ios
                .orientations
                .iter()
                .find(|name| !crate::ios::is_orientation(name))
            {
                return Err(format!(
                    "ios.orientations: {bad:?} is not one of portrait, upside-down, landscape, \
                     landscape-left, landscape-right."
                ));
            }
            if ios.orientations.is_empty() {
                return Err("ios.orientations names no orientation.".into());
            }
        }
        if let Some(min) = phone["min-ios"].as_str() {
            ios.min_ios = min.to_string();
        }
        if phone.get("features").is_some() {
            ios.features = Some(strings(&phone["features"]));
        }
        if let Some(gc) = phone["game-center"].as_bool() {
            ios.game_center = gc;
        }
        let prepare = match hearken.get("prepare") {
            None => Vec::new(),
            Some(Value::String(script)) if !script.is_empty() => vec![script.clone()],
            Some(list @ Value::Array(_)) if !strings(list).is_empty() => strings(list),
            Some(_) => {
                return Err(
                    "`prepare` names a script, as a string or a list of the script and its \
                     arguments."
                        .into(),
                )
            }
        };
        let dir = PathBuf::from(meta["workspace_root"].as_str().unwrap_or("."));
        let target_dir = meta["target_directory"]
            .as_str()
            .map_or_else(|| dir.join("target"), PathBuf::from);
        let pack = hearken["pack"].as_bool().unwrap_or(false);
        let pack_by_folder = match hearken.get("pack-by-folder") {
            None => false,
            Some(Value::Bool(value)) => *value,
            _ => return Err("Set pack-by-folder to true or false.".into()),
        };
        if pack_by_folder && !pack {
            return Err("pack-by-folder requires pack = true.".into());
        }
        Ok(Project {
            dir,
            target_dir,
            bin,
            version: pkg["version"].as_str().unwrap_or("0.0.0").to_string(),
            default_features: strings(&pkg["features"]["default"]),
            portable: hearken["portable"].as_bool().unwrap_or(false),
            pack,
            pack_by_folder,
            seal: hearken["seal"].as_bool().unwrap_or(false),
            seal_id: hearken["seal-id"].as_str().map(String::from),
            update: hearken["update"].as_bool().unwrap_or(false),
            update_key: hearken["update-key"].as_str().map(String::from),
            include,
            rules,
            app_name: hearken["app-name"]
                .as_str()
                .map_or_else(|| name.clone(), String::from),
            bundle_id,
            icon: hearken["icon"].as_str().map(String::from),
            ios,
            prepare,
            package: name,
        })
    }

    /// A game with nothing set, for other modules' tests.
    #[cfg(test)]
    pub fn for_tests(package: &str) -> Project {
        Project {
            dir: PathBuf::from("."),
            target_dir: PathBuf::from("target"),
            package: package.into(),
            bin: package.into(),
            version: "0.1.0".into(),
            default_features: Vec::new(),
            portable: false,
            pack: false,
            pack_by_folder: false,
            seal: false,
            seal_id: None,
            update: false,
            update_key: None,
            include: Vec::new(),
            rules: None,
            app_name: package.into(),
            bundle_id: format!("io.hearken.{package}"),
            icon: None,
            ios: Ios::default(),
            prepare: Vec::new(),
        }
    }

    /// `cargo build` arguments for a release (`dev` false: the agent server
    /// left out) or a developer build (everything the game turns on).
    pub fn build_args(&self, dev: bool) -> Vec<String> {
        let mut args: Vec<String> = [
            "build",
            "--release",
            "-p",
            &self.package,
            "--bin",
            &self.bin,
        ]
        .map(String::from)
        .to_vec();
        if !dev {
            // A release builds exactly the dependencies Cargo.lock pins.
            args.push("--locked".into());
        }
        args.extend(self.feature_args(dev));
        args
    }

    /// The feature flags a build of the game gets: none for a developer
    /// build, and for a release, the game's defaults without the agent
    /// server.
    pub fn feature_args(&self, dev: bool) -> Vec<String> {
        let mut args = Vec::new();
        if !dev && self.default_features.iter().any(|f| f == AGENT_SERVER) {
            let keep: Vec<&str> = self
                .default_features
                .iter()
                .map(String::as_str)
                .filter(|f| *f != AGENT_SERVER)
                .collect();
            args.push("--no-default-features".into());
            if !keep.is_empty() {
                args.push("--features".into());
                args.push(keep.join(","));
            }
        }
        args
    }

    /// The folder a release build lands in.
    pub fn release_dir(&self) -> PathBuf {
        self.target_dir.join("release")
    }

    pub fn exe(&self) -> PathBuf {
        self.release_dir()
            .join(format!("{}{}", self.bin, std::env::consts::EXE_SUFFIX))
    }

    /// Runs the game's prepare step for `command` (`play` or `release`)
    /// building for `target`; see `prepare`.
    pub fn prepare(&self, command: &str, target: &str) -> Result<(), String> {
        crate::prepare::run(&self.dir, &self.prepare, command, target)
    }

    /// Builds the game; `dev` keeps the agent server.
    pub fn build(&self, dev: bool) -> Result<(), String> {
        self.build_with(dev, &[])
    }

    /// Builds the game with `env` set for Cargo.
    pub fn build_with(&self, dev: bool, env: &[(&str, &str)]) -> Result<(), String> {
        self.cargo(&self.build_args(dev), env)
    }

    /// Builds the debug program with the agent server in, whatever features
    /// the game names, and says where it is.
    pub fn build_playtest(&self) -> Result<PathBuf, String> {
        let feature = format!("hearken/{AGENT_SERVER}");
        let args = [
            "build",
            "-p",
            &self.package,
            "--bin",
            &self.bin,
            "--features",
            &feature,
        ]
        .map(String::from);
        self.cargo(&args, &[])?;
        Ok(self.target_dir.join("debug").join(format!(
            "{}{}",
            self.bin,
            std::env::consts::EXE_SUFFIX
        )))
    }

    fn cargo(&self, args: &[String], env: &[(&str, &str)]) -> Result<(), String> {
        println!("Building {}...", self.package);
        let mut cargo = Command::new("cargo");
        crate::doctor::prepare_build_cli(&mut cargo);
        let built = cargo
            .args(args)
            .envs(env.iter().copied())
            .current_dir(&self.dir)
            .status()
            .is_ok_and(|s| s.success());
        built.then_some(()).ok_or_else(|| {
            format!(
                "{} did not build. hearken doctor checks that this computer has what a \
                     build needs.",
                self.package
            )
        })
    }
}

/// Whether `pkg` has a program and depends on `hearken` itself.
fn is_hearken_program(pkg: &Value) -> bool {
    let has = |list: &str, test: &dyn Fn(&Value) -> bool| {
        pkg[list].as_array().is_some_and(|l| l.iter().any(test))
    };
    has("targets", &|t| {
        t["kind"]
            .as_array()
            .is_some_and(|k| k.contains(&"bin".into()))
    }) && has("dependencies", &|d| d["name"] == "hearken")
}

/// The rules crate `name`, which must be a workspace package with a
/// `cdylib` library.
fn rules_crate(packages: &[Value], name: &str) -> Result<Rules, String> {
    let pkg = packages
        .iter()
        .find(|p| p["name"] == name)
        .ok_or_else(|| format!("The rules crate {name} is not in this workspace."))?;
    let lib = pkg["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| {
            t["kind"]
                .as_array()
                .is_some_and(|k| k.contains(&"cdylib".into()))
        })
        .and_then(|t| t["name"].as_str())
        .ok_or_else(|| {
            format!(
                "The rules crate {name} must be a cdylib: add `crate-type = [\"cdylib\", \"rlib\"]` \
                 under [lib] in its Cargo.toml."
            )
        })?;
    Ok(Rules {
        package: name.to_string(),
        lib: lib.replace('-', "_"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(features: Value, hearken: Value) -> Value {
        serde_json::json!({
            "workspace_root": "/games/parlor",
            "packages": [
                { "name": "parlor-core", "version": "0.1.0", "features": {},
                  "metadata": null, "targets": [{ "kind": ["lib"], "name": "parlor_core" }] },
                { "name": "parlor", "version": "0.2.0", "features": features,
                  "metadata": { "hearken": hearken },
                  "targets": [{ "kind": ["bin"], "name": "parlor" }] }
            ]
        })
    }

    #[test]
    fn without_a_table_finds_the_one_program_built_on_hearken() {
        let meta = serde_json::json!({
            "workspace_root": "/games/trucks",
            "packages": [
                { "name": "tools", "version": "0.1.0", "features": {}, "metadata": null,
                  "dependencies": [{ "name": "hearken-update" }],
                  "targets": [{ "kind": ["bin"], "name": "tools" }] },
                { "name": "trucks-core", "version": "0.1.0", "features": {}, "metadata": null,
                  "dependencies": [{ "name": "hearken" }],
                  "targets": [{ "kind": ["lib"], "name": "trucks_core" }] },
                { "name": "trucks", "version": "1.9.0", "features": {}, "metadata": null,
                  "dependencies": [{ "name": "hearken" }],
                  "targets": [{ "kind": ["bin"], "name": "trucksgame" }] }
            ]
        });
        let p = Project::from_metadata(&meta, None).unwrap();
        assert_eq!(
            (p.package.as_str(), p.bin.as_str()),
            ("trucks", "trucksgame")
        );
        assert!(!p.portable && !p.pack && !p.seal);
    }

    #[test]
    fn finds_the_game_by_its_hearken_table() {
        let meta = game(
            serde_json::json!({}),
            serde_json::json!({ "portable": true }),
        );
        let p = Project::from_metadata(&meta, None).unwrap();
        assert_eq!((p.package.as_str(), p.bin.as_str()), ("parlor", "parlor"));
        assert_eq!(p.version, "0.2.0");
        assert!(p.portable);
        assert!(!p.pack);
        assert!(!p.seal);
        assert_eq!(p.seal_id, None);
        assert_eq!(p.include, ["sounds", "README.md", "LICENSE"]);
        assert_eq!(p.target_dir, Path::new("/games/parlor").join("target"));
        assert_eq!(p.rules, None);
        assert_eq!(p.app_name, "parlor");
        assert_eq!(p.bundle_id, "io.hearken.parlor");
        assert_eq!(p.icon, None);
    }

    #[test]
    fn reusable_sound_folders_are_opt_in_and_require_packing() {
        let parse = |metadata| Project::from_metadata(&game(Value::Null, metadata), None);
        assert!(
            !parse(serde_json::json!({"pack":true}))
                .unwrap()
                .pack_by_folder
        );
        assert!(
            parse(serde_json::json!({"pack":true,"pack-by-folder":true}))
                .unwrap()
                .pack_by_folder
        );
        assert!(parse(serde_json::json!({"pack-by-folder":true})).is_err());
        assert!(parse(serde_json::json!({"pack":true,"pack-by-folder":"yes"})).is_err());
    }

    #[test]
    fn reads_the_mac_app_settings() {
        let meta = game(
            serde_json::json!({}),
            serde_json::json!({ "app-name": "The Parlor", "bundle-id": "net.example.parlor",
                                "icon": "art/icon.png" }),
        );
        let p = Project::from_metadata(&meta, None).unwrap();
        assert_eq!(p.app_name, "The Parlor");
        assert_eq!(p.bundle_id, "net.example.parlor");
        assert_eq!(p.icon.as_deref(), Some("art/icon.png"));
        let bad = game(
            serde_json::json!({}),
            serde_json::json!({ "bundle-id": "net.example.parlor game" }),
        );
        assert!(Project::from_metadata(&bad, None).is_err());
    }

    #[test]
    fn finds_the_rules_crate() {
        let mut meta = game(
            serde_json::json!({}),
            serde_json::json!({ "rules": "parlor-core" }),
        );
        let err = Project::from_metadata(&meta, None).err().unwrap();
        assert!(err.contains("must be a cdylib"), "{err}");
        meta["packages"][0]["targets"][0]["kind"] = serde_json::json!(["cdylib", "rlib"]);
        let p = Project::from_metadata(&meta, None).unwrap();
        assert_eq!(
            p.rules,
            Some(Rules {
                package: "parlor-core".into(),
                lib: "parlor_core".into()
            })
        );
        let meta = game(
            serde_json::json!({}),
            serde_json::json!({ "rules": "missing" }),
        );
        assert!(Project::from_metadata(&meta, None).is_err());
    }

    #[test]
    fn builds_are_found_where_cargo_puts_them() {
        let mut meta = game(serde_json::json!({}), serde_json::json!({}));
        meta["target_directory"] = "/cache/cargo-target".into();
        let p = Project::from_metadata(&meta, None).unwrap();
        assert!(p
            .exe()
            .starts_with(Path::new("/cache/cargo-target").join("release")));
    }

    #[test]
    fn reads_the_update_settings() {
        let p = Project::from_metadata(&game(serde_json::json!({}), serde_json::json!({})), None)
            .unwrap();
        assert!(!p.update);
        assert_eq!(p.update_key, None);
        let hearken = serde_json::json!({ "update": true, "update-key": "ed25519:00" });
        let p = Project::from_metadata(&game(serde_json::json!({}), hearken), None).unwrap();
        assert!(p.update);
        assert_eq!(p.update_key.as_deref(), Some("ed25519:00"));
    }

    #[test]
    fn reads_the_prepare_step() {
        let none =
            Project::from_metadata(&game(serde_json::json!({}), serde_json::json!({})), None);
        assert!(none.unwrap().prepare.is_empty());
        let one = serde_json::json!({ "prepare": "tools/prepare.py" });
        let p = Project::from_metadata(&game(serde_json::json!({}), one), None).unwrap();
        assert_eq!(p.prepare, vec!["tools/prepare.py"]);
        let list = serde_json::json!({ "prepare": ["tools/prep.sh", "--quiet"] });
        let p = Project::from_metadata(&game(serde_json::json!({}), list), None).unwrap();
        assert_eq!(p.prepare, vec!["tools/prep.sh", "--quiet"]);
        let bad = serde_json::json!({ "prepare": 3 });
        assert!(Project::from_metadata(&game(serde_json::json!({}), bad), None).is_err());
    }

    #[test]
    fn reads_the_seal_settings() {
        let hearken = serde_json::json!({ "seal": true, "seal-id": "k1:0011223344556677" });
        let p = Project::from_metadata(&game(serde_json::json!({}), hearken), None).unwrap();
        assert!(p.seal);
        assert_eq!(p.seal_id.as_deref(), Some("k1:0011223344556677"));
    }

    #[test]
    fn a_release_leaves_the_agent_server_out() {
        let features = serde_json::json!({ "default": ["agent-server", "kira"] });
        let p = Project::from_metadata(&game(features, serde_json::json!({})), None).unwrap();
        let release = p.build_args(false);
        assert!(release.ends_with(&[
            "--no-default-features".into(),
            "--features".into(),
            "kira".into()
        ]));
        assert!(!p
            .build_args(true)
            .iter()
            .any(|a| a == "--no-default-features"));
    }

    #[test]
    fn a_game_without_an_agent_server_builds_as_it_is() {
        let features = serde_json::json!({ "default": ["kira"] });
        let p = Project::from_metadata(&game(features, serde_json::json!({})), None).unwrap();
        let mut release = p.build_args(false);
        assert_eq!(release.pop().as_deref(), Some("--locked"));
        assert_eq!(release, p.build_args(true));
    }
}
