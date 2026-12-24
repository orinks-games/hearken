//! `hearken release`: a player's zip of the game, without the agent server.
//! On a Mac the zip holds an app (see `macos_app`).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::macos_app::Layout;
use crate::project::Project;

/// The file that makes a copy portable: `hearken_app::paths::PORTABLE_MARKER`.
/// (This crate stays free of the engine, so the name is repeated here.)
const PORTABLE_MARKER: &str = "portable.txt";

/// The folder the engine reads sounds from, which `pack = true` ships as
/// `sounds.pak`.
pub(crate) const SOUNDS: &str = "sounds";

/// The variable `hearken-pack`'s build script reads the release's key from.
const PACK_KEY_VAR: &str = "HEARKEN_PACK_KEY";

/// What a portable copy's marker file says to whoever opens it.
const PORTABLE_NOTE: &str = "This copy of the game is portable: its settings, saves and log \
are kept in the saves folder beside it. Delete this file to keep them in your user folder \
instead.\n";

/// What `hearken release` was asked for beyond the game itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The update channel this release is published on.
    pub channel: String,
    /// A Markdown file of release notes for the update manifest.
    pub notes: Option<PathBuf>,
    /// Added to the package's file names, after the platform, so copies of
    /// one version built for different channels can be published side by
    /// side in one GitHub release: `my-game-1.2.0-windows-x64-for-beta.zip`.
    pub label: Option<String>,
    /// Build as portable (`Some(true)`) or installed (`Some(false)`) for this
    /// release only, whatever the game's `portable` setting says.
    pub portable: Option<bool>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            channel: hearken_update::DEFAULT_CHANNEL.to_string(),
            notes: None,
            label: None,
            portable: None,
        }
    }
}

/// Which kind of copy a release is, and the part of its name that tells it
/// apart from the game's usual kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kind {
    /// Whether the copy carries `portable.txt`.
    portable: bool,
    /// `portable` or `installed` when this release is not the kind the game's
    /// `Cargo.toml` asks for, so both kinds can sit in `dist/` and on one
    /// GitHub release. The game's own kind has none.
    suffix: Option<&'static str>,
}

/// The kind a release is: the game's setting, unless `requested` overrides
/// it. A Mac app ignores `portable`, so on a Mac the kinds are one build and
/// never differ in name.
fn release_kind(game_portable: bool, requested: Option<bool>, mac_app: bool) -> Kind {
    let portable = requested.unwrap_or(game_portable);
    let suffix = match (mac_app || portable == game_portable, portable) {
        (true, _) => None,
        (false, true) => Some("portable"),
        (false, false) => Some("installed"),
    };
    Kind { portable, suffix }
}

/// Builds the release, stages it under `dist/` and archives it. Returns the
/// archive's path.
pub fn release(project: &Project, options: &Options) -> Result<PathBuf, String> {
    if !hearken_update::manifest::is_channel(&options.channel) {
        return Err(format!(
            "The channel {:?} may hold only lowercase letters, digits and hyphens, like beta.",
            options.channel
        ));
    }
    if let Some(label) = &options.label {
        if !hearken_update::manifest::is_channel(label) {
            return Err(format!(
                "The label {label:?} may hold only lowercase letters, digits and hyphens, like for-beta."
            ));
        }
    }
    let notes = match &options.notes {
        Some(path) => read_notes(path)?,
        None => String::new(),
    };
    if cfg!(target_os = "macos") {
        crate::macos_sign::check()?;
    }
    // A packed release gets a key of its own, built into its program. Any
    // other build is made with none, so it reads loose sounds.
    if project.pack {
        engine_reads_packs(&project.dir)?;
    }
    let key = if project.pack {
        Some(hearken_pack::new_key().map_err(|e| format!("Could not make a pack key: {e}"))?)
    } else {
        None
    };
    let hex = key.as_ref().map(hearken_pack::key_hex).unwrap_or_default();
    // Always passed, empty when the game does not seal, so a key in the
    // developer's shell never reaches a release by accident.
    let seal_key = crate::seal_key::release_key(project)?;
    let seed = folder_seed(project, seal_key.as_ref())?;
    let seal = seal_key.map(|k| k.to_hex());
    // The public half goes into the game; the secret signs the manifest.
    let update = crate::update_key::release_key(project)?;
    let kind = release_kind(
        project.portable,
        options.portable,
        cfg!(target_os = "macos"),
    );
    if let Some(suffix) = kind_check_for(update.is_some(), kind) {
        updater_keeps_kind(&project.dir, suffix)?;
    }
    let identity = match &update {
        Some(key) => UpdateIdentity {
            key: key.public().to_string(),
            game: project.package.clone(),
            version: project.version.clone(),
            channel: options.channel.clone(),
        },
        None => UpdateIdentity::default(),
    };
    // The rules module first: its ID goes into the game.
    let rules = match &project.rules {
        Some(rules) => Some(crate::rules_module::build(project, rules)?),
        None => None,
    };
    let rules_id = rules.as_ref().map(|m| m.id.clone()).unwrap_or_default();
    project.build_with(
        false,
        &key_env(&hex, &seal.unwrap_or_default(), &rules_id, &identity),
    )?;
    // The platform part of the name, the one `hearken play --download`
    // looks for and the update manifest names.
    let platform = hearken_update::platform::current();
    let stem = archive_stem(
        &project.package,
        &project.version,
        &platform,
        kind,
        options.label.as_deref(),
    );
    let dist = project.dir.join("dist");
    // An earlier release's module is not this one's.
    let stale = format!("{}-{}-rules-", project.package, project.version);
    for entry in std::fs::read_dir(&dist).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&stale) && name.ends_with(".wasm") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if let Some(module) = &rules {
        // Beside the archive, not in it: players never need it, and the
        // server is given it to publish the build.
        std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
        let name = rules_file_name(&project.package, &project.version, &module.id);
        copy(&module.path, &dist.join(&name))?;
        println!(
            "Rules module: dist/{name}\nRules ID: {}\nPublish this module on the game's server, or \
             runs from this build are refused.",
            module.id
        );
    }
    let stage = dist.join(&stem);
    if stage.exists() {
        std::fs::remove_dir_all(&stage)
            .map_err(|e| format!("Could not clear {}: {e}", stage.display()))?;
    }
    // On a Mac the release is an app, so a player opens it from Finder
    // rather than a Terminal window.
    let layout = Layout::new(&stage, project, cfg!(target_os = "macos"));
    layout.create()?;

    let exe = project.exe();
    copy(
        &exe,
        &layout.programs.join(exe.file_name().unwrap_or_default()),
    )?;
    let mut packed = false;
    for item in &project.include {
        let from = project.dir.join(item);
        if let (Some(key), SOUNDS) = (&key, item.as_str()) {
            if from.is_dir() {
                pack_sounds(&from, &layout.resources, key, seed.as_ref())?;
                packed = true;
                continue;
            }
        }
        if from.exists() {
            copy(&from, &layout.place(item).join(item))?;
        } else {
            println!("Skipping {item}: it is not in the workspace.");
        }
    }
    if let (Some(key), false) = (&key, packed) {
        // A packed build reads only its pack, so it still gets one.
        println!("Nothing to pack: the release includes no {SOUNDS} folder.");
        pack_sounds(
            &stage.join(".nothing-to-pack"),
            &layout.resources,
            key,
            seed.as_ref(),
        )?;
    }
    if cfg!(windows) {
        windows_runtime(&project.release_dir(), &stage)?;
    }
    if kind.portable {
        if layout.app.is_some() {
            // An app is replaced whole on update, and macOS may run it from
            // a read-only copy, so its saves go in Application Support.
            println!("The Mac app keeps its saves in Application Support: `portable` is for the other platforms.");
        } else {
            std::fs::write(stage.join(PORTABLE_MARKER), PORTABLE_NOTE)
                .map_err(|e| e.to_string())?;
        }
    }
    if let Some(app) = &layout.app {
        crate::macos_app::finish(project, app)?;
    }
    let signed = match &layout.app {
        Some(app) => crate::macos_sign::sign(&stage, app)?,
        None => false,
    };

    let archive = make_archive(&dist, &stem)?;
    if let (true, Some(app)) = (signed, &layout.app) {
        if crate::macos_sign::notarize(&archive)? {
            // Apple's ticket goes into the app, so it opens offline too;
            // the zip is made again to carry it.
            crate::macos_sign::staple(app)?;
            make_archive(&dist, &stem)?;
        }
    }
    if let (Some(_), Some(suffix)) = (&update, kind.suffix) {
        // The manifest's name is the usual build's, which older copies ask
        // for, so this build gets none: an update keeps each copy's kind
        // whichever kind of archive it installs.
        println!("{}", other_kind_note(suffix));
    } else if let Some(key) = &update {
        let manifest = write_manifest(
            &archive,
            &ManifestFor {
                game: &project.package,
                version: &project.version,
                channel: &options.channel,
                platform: &platform,
                notes: &notes,
            },
            key,
        )?;
        let name = manifest
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let index = archive
            .file_name()
            .and_then(|n| hearken_update::index::index_name(&n.to_string_lossy()))
            .filter(|n| dist.join(n).is_file());
        match index {
            Some(index) => println!(
                "Update manifest: dist/{name}\nFile index: dist/{index}\n\
                 Publish both beside the archive, under these names: as assets of the same \
                 GitHub release, or in the folder the game's manifest URL points at. The \
                 index lets players download only the files that changed."
            ),
            None => println!(
                "Update manifest: dist/{name}\n\
                 Publish it beside the archive, under this name: as assets of the same GitHub \
                 release, or in the folder the game's manifest URL points at."
            ),
        }
    }
    Ok(archive)
}

/// What `hearken release` says about the update manifest of a build of the
/// other kind, `portable` or `installed`.
fn other_kind_note(suffix: &str) -> String {
    format!(
        "No update manifest is written for this {suffix} build. Its copies update from the \
         manifest of the game's usual build, and each update keeps a copy {suffix}, with its \
         saves where they were. Publish this archive as an extra download, beside the usual \
         build for this platform."
    )
}

/// Whether every copy of `hearken-update` in a game's `cargo metadata`
/// (with its dependencies) keeps a copy portable or installed when it
/// updates: those that do say so in their package metadata.
fn keeps_kind(meta: &serde_json::Value) -> bool {
    let mut updaters = meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == "hearken-update")
        .peekable();
    updaters.peek().is_some()
        && updaters.all(|p| p["metadata"]["hearken-update"]["keeps-kind"] == true)
}

/// Whether a release must have an updater that keeps a copy's kind, and if
/// so the kind's suffix to name in the refusal. Every copy applies the next
/// update with the updater this release ships, and copies of both kinds
/// update from the usual manifest. So every update-enabled release, the
/// usual kind included, must keep each copy's kind: one older updater in any
/// later release would turn the other kind into the usual one and leave its
/// saves behind.
fn kind_check_for(update: bool, kind: Kind) -> Option<Option<&'static str>> {
    update.then_some(kind.suffix)
}

/// Refuses an update-enabled release when the game's Hearken is too old to
/// keep a copy's kind on update. `suffix` is `portable` or `installed` for a
/// build of the other kind, and `None` for the game's usual kind.
fn updater_keeps_kind(dir: &Path, suffix: Option<&str>) -> Result<(), String> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("Could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Could not read the game's dependencies: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Could not read cargo metadata: {e}"))?;
    kind_check(keeps_kind(&meta), suffix)
}

/// What `hearken release` says when the game's updater does (`keeps`) or
/// does not keep a copy's kind, for a build of kind `suffix`.
fn kind_check(keeps: bool, suffix: Option<&str>) -> Result<(), String> {
    if keeps {
        return Ok(());
    }
    let build = match suffix {
        Some(suffix) => {
            let article = if suffix.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            };
            format!("{article} {suffix} build")
        }
        None => "a release with update = true".to_string(),
    };
    Err(format!(
        "This game's Hearken is too old to keep a copy portable or installed when it \
         updates, which {build} needs: with an older updater, a player's copy of the \
         other kind could change kind on its next update and leave its saves behind. \
         Update it with `hearken update`."
    ))
}

/// The update identity a release is built with. Empty, every variable is
/// still set, so none in the developer's shell reaches a release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateIdentity {
    key: String,
    game: String,
    version: String,
    channel: String,
}

/// What a release's update manifest says, besides its archive.
struct ManifestFor<'a> {
    game: &'a str,
    version: &'a str,
    channel: &'a str,
    platform: &'a str,
    notes: &'a str,
}

/// Signs the update manifest for `archive` and writes it beside it, as
/// `update-<channel>-<platform>.json`.
fn write_manifest(
    archive: &Path,
    what: &ManifestFor,
    key: &hearken_update::SecretKey,
) -> Result<PathBuf, String> {
    let name = archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let size = std::fs::metadata(archive)
        .map_err(|e| format!("Could not read {name}: {e}"))?
        .len();
    let sha256 = hearken_update::download::sha256_file(archive)
        .map_err(|e| format!("Could not read {name}: {e}"))?;
    let index = write_index(archive)?;
    let manifest = hearken_update::Manifest {
        format: hearken_update::manifest::FORMAT,
        game: what.game.to_string(),
        version: what.version.to_string(),
        channel: what.channel.to_string(),
        platform: what.platform.to_string(),
        archive: name,
        url: None,
        size,
        sha256,
        notes: what.notes.to_string(),
        published: Some(utc_now()),
        index,
        // The copy in the archive was built for this channel.
        built: Some(what.channel.to_string()),
    };
    let text = hearken_update::manifest::sign(&manifest, key)
        .map_err(|e| format!("Could not sign the update manifest: {e}"))?;
    let path = archive.with_file_name(hearken_update::source::manifest_name(
        what.channel,
        what.platform,
    ));
    std::fs::write(&path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// For a zip, writes its file index beside it (so a player's copy can
/// download only the files that changed) and returns what the manifest
/// signs about it. A tar.gz has none.
fn write_index(archive: &Path) -> Result<Option<hearken_update::IndexRef>, String> {
    let name = archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let Some(file) = hearken_update::index::index_name(&name) else {
        return Ok(None);
    };
    let index = hearken_update::index::build(archive)
        .map_err(|e| format!("Could not read the files in {name}: {e}"))?;
    let text = index.to_json();
    let size = text.len() as u64;
    if size > hearken_update::index::MAX_INDEX_BYTES {
        return Err(format!("{name} holds too many files to index."));
    }
    let path = archive.with_file_name(&file);
    std::fs::write(&path, &text).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    let sha256 = hearken_update::download::sha256_file(&path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    Ok(Some(hearken_update::IndexRef { file, size, sha256 }))
}

/// Release notes for the manifest, from a Markdown file.
fn read_notes(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read the notes {}: {e}", path.display()))?;
    if text.len() > hearken_update::manifest::MAX_NOTES_BYTES {
        return Err(format!(
            "The notes in {} are longer than {} KB.",
            path.display(),
            hearken_update::manifest::MAX_NOTES_BYTES / 1024
        ));
    }
    Ok(text)
}

/// Now, in UTC, as RFC 3339: `2026-10-30T02:12:20Z`.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rfc3339(secs)
}

/// Seconds since 1970 as an RFC 3339 UTC time (Hinnant's civil-from-days).
fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Archives `dist/stem` as `dist/stem.zip`, or `.tar.gz` on Linux.
fn make_archive(dist: &Path, stem: &str) -> Result<PathBuf, String> {
    let archive = if cfg!(target_os = "linux") {
        format!("{stem}.tar.gz")
    } else {
        format!("{stem}.zip")
    };
    let _ = std::fs::remove_file(dist.join(&archive));
    let mut cmd = if cfg!(target_os = "macos") {
        // ditto keeps an app whole: its symlinks, permissions and
        // signature.
        let mut ditto = Command::new("ditto");
        ditto
            .args(["-c", "-k", "--keepParent"])
            .arg(stem)
            .arg(&archive);
        ditto
    } else {
        let mut tar = Command::new("tar");
        if cfg!(target_os = "linux") {
            tar.arg("-czf");
        } else {
            // bsdtar, on Windows, writes a zip when the name ends .zip.
            tar.args(["-a", "-cf"]);
        }
        tar.arg(&archive).arg(stem);
        tar
    };
    let packed = cmd.current_dir(dist).status().is_ok_and(|s| s.success());
    if !packed {
        return Err(format!("Could not pack {archive}."));
    }
    Ok(dist.join(archive))
}

/// The keys, rules ID and update identity a release's build gets: all
/// always set, empty when unused, so none in the developer's shell reaches
/// a release.
pub(crate) fn key_env<'a>(
    pack: &'a str,
    seal: &'a str,
    rules: &'a str,
    update: &'a UpdateIdentity,
) -> [(&'static str, &'a str); 8] {
    [
        (PACK_KEY_VAR, pack),
        (crate::seal_key::BUILD_VAR, seal),
        (crate::rules_module::RULES_VAR, rules),
        // A release, with or without rules: no developer override is read.
        (crate::rules_module::RELEASE_VAR, "1"),
        (crate::update_key::KEY_VAR, &update.key),
        (crate::update_key::GAME_VAR, &update.game),
        (crate::update_key::VERSION_VAR, &update.version),
        (crate::update_key::CHANNEL_VAR, &update.channel),
    ]
}

/// The rules module's name in `dist`: the game, its version, and the
/// start of its ID, since each platform's release may build its own.
/// The package's file name without its extension: `my-game-1.2.0-windows-x64`,
/// with `-portable` or `-installed` after it for the other kind, and then the
/// label: `my-game-1.2.0-windows-x64-for-beta`.
fn archive_stem(
    package: &str,
    version: &str,
    platform: &str,
    kind: Kind,
    label: Option<&str>,
) -> String {
    let mut stem = format!("{package}-{version}-{platform}");
    for part in [kind.suffix, label].into_iter().flatten() {
        stem.push('-');
        stem.push_str(part);
    }
    stem
}

fn rules_file_name(package: &str, version: &str, id: &str) -> String {
    format!("{package}-{version}-rules-{}.wasm", &id[..id.len().min(12)])
}

/// Refuses a packed release of a game whose Hearken predates sound packs:
/// its program could not read `sounds.pak` and would play no sounds.
pub(crate) fn engine_reads_packs(dir: &Path) -> Result<(), String> {
    let lock = std::fs::read_to_string(dir.join("Cargo.lock")).unwrap_or_default();
    if lock.contains("name = \"hearken-pack\"") {
        Ok(())
    } else {
        Err(
            "This game's Hearken is too old to read a sound pack. Update it with \
             `cargo update -p hearken`, or turn `pack` off."
                .to_string(),
        )
    }
}

/// Grouped packs require a reader that understands the new catalog.
/// Fail before building rather than shipping an old program with no audio.
fn folder_seed(
    project: &Project,
    seal: Option<&hearken_seal::Key>,
) -> Result<Option<[u8; 32]>, String> {
    if !project.pack_by_folder {
        return Ok(None);
    }
    let lock = std::fs::read_to_string(project.dir.join("Cargo.lock"))
        .map_err(|e| format!("Cannot check the game's pack reader: {e}"))?;
    let mut readers = lock.split("[[package]]").filter(|entry| {
        entry
            .lines()
            .any(|line| line.trim() == "name = \"hearken-pack\"")
    });
    let supported = readers.next().is_some_and(|entry| {
        entry
            .lines()
            .any(|line| line.trim().starts_with("version = \"0.2."))
    });
    if !supported || readers.next().is_some() {
        return Err("pack-by-folder requires a single hearken-pack 0.2.x reader. Update the game's Hearken pin and lockfile.".into());
    }
    if let Some(key) = seal {
        return Ok(Some(key.sound_pack_seed(&project.package)));
    }
    let key = std::env::var("HEARKEN_PACK_SECRET")
        .ok()
        .and_then(|hex| hearken_seal::Key::from_hex(&hex))
        .ok_or("For pack-by-folder without sealed saves, set HEARKEN_PACK_SECRET to the same 64 random hex digits on each build.")?;
    Ok(Some(key.sound_pack_seed(&project.package)))
}

/// Writes the sound pack, checks it opens with
/// `key`, and copies any file in it that is not a sound (credits, say) loose
/// into the stage's `sounds` folder.
pub(crate) fn pack(sounds: &Path, stage: &Path, key: &[u8; 32]) -> Result<(), String> {
    pack_sounds(sounds, stage, key, None)
}

fn pack_sounds(
    sounds: &Path,
    stage: &Path,
    key: &[u8; 32],
    seed: Option<&[u8; 32]>,
) -> Result<(), String> {
    let out = stage.join(hearken_pack::FILE_NAME);
    let written = match seed {
        Some(seed) => hearken_pack::write_grouped(sounds, &out, key, seed),
        None => hearken_pack::write(sounds, &out, key),
    }
    .map_err(|e| format!("Could not pack {}: {e}", sounds.display()))?;
    let pack = hearken_pack::Pack::open(&out, key)
        .map_err(|e| format!("The sound pack does not open: {e}"))?;
    if pack.len() != written.sounds {
        return Err("The sound pack lost sounds while it was written.".to_string());
    }
    for other in &written.others {
        copy(&sounds.join(other), &stage.join(SOUNDS).join(other))?;
    }
    println!(
        "Packed {} sounds into {}.",
        written.sounds,
        hearken_pack::FILE_NAME
    );
    Ok(())
}

/// SDL2 and any other library the build put beside the exe, and the Visual
/// C++ runtime, which a player's PC may not have.
fn windows_runtime(target: &Path, stage: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(target)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        {
            copy(&path, &stage.join(entry.file_name()))?;
        }
    }
    require_sdl2(stage)?;
    directml_notices(stage)?;
    match vc_runtime() {
        Some(crt) => {
            for entry in std::fs::read_dir(&crt)
                .map_err(|e| e.to_string())?
                .flatten()
            {
                copy(&entry.path(), &stage.join(entry.file_name()))?;
            }
        }
        None => println!(
            "Could not find the Visual C++ runtime to ship; players without it installed \
             will need it."
        ),
    }
    Ok(())
}

/// Every Hearken game on Windows loads `SDL2.dll` at start, so a release
/// without it does not run at all. hearken-app's build script puts it
/// beside the build; refuse to pack a release when it is not there.
fn require_sdl2(stage: &Path) -> Result<(), String> {
    if stage.join("SDL2.dll").is_file() {
        return Ok(());
    }
    Err(
        "SDL2.dll is not beside the built game, and the game cannot start without it. \
         Run `cargo clean -p hearken-app` and release again."
            .to_string(),
    )
}

/// Microsoft's DirectML licence (1.15.4, the redistributable ONNX Runtime
/// 1.22 is built against) and its third-party notices.
const DIRECTML_LICENSE: &str = include_str!("../licenses/directml/LICENSE.txt");
const DIRECTML_NOTICES: &str = include_str!("../licenses/directml/ThirdPartyNotices.txt");

/// A game with AI voices ships `DirectML.dll`. Its licence allows that
/// inside a game for Windows, and its third-party notices (Zstandard's BSD
/// licence among them) must travel with it, so both go beside the DLL.
fn directml_notices(stage: &Path) -> Result<(), String> {
    if !stage.join("DirectML.dll").is_file() {
        return Ok(());
    }
    for (name, text) in [
        ("DirectML-LICENSE.txt", DIRECTML_LICENSE),
        ("DirectML-ThirdPartyNotices.txt", DIRECTML_NOTICES),
    ] {
        std::fs::write(stage.join(name), text)
            .map_err(|e| format!("Could not write {name}: {e}"))?;
    }
    Ok(())
}

/// The newest `Microsoft.VC*.CRT` folder of the installed Visual Studio,
/// for the processor the game was built for.
fn vc_runtime() -> Option<PathBuf> {
    let (arch, tools) = vc_arch(std::env::consts::ARCH)?;
    let vswhere = r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe";
    let out = Command::new(vswhere)
        .args(["-latest", "-products", "*", "-requires", tools])
        .args(["-property", "installationPath"])
        .output()
        .ok()?;
    let vs = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let mut versions: Vec<PathBuf> = std::fs::read_dir(vs.join(r"VC\Redist\MSVC"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    versions.sort_by_key(|p| {
        let name = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        name.split('.')
            .map(|n| n.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>()
    });
    std::fs::read_dir(versions.pop()?.join(arch))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            name.starts_with("Microsoft.VC") && name.ends_with(".CRT")
        })
}

/// Visual Studio's redist folder for `arch`, and the C++ tools component
/// that builds for it.
fn vc_arch(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "x86_64" => Some(("x64", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64")),
        "x86" => Some(("x86", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64")),
        "aarch64" => Some(("arm64", "Microsoft.VisualStudio.Component.VC.Tools.ARM64")),
        _ => None,
    }
}

/// Copies a file, or a folder and everything in it.
pub(crate) fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("Could not copy {}: {e}", from.display());
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(fail)?;
        for entry in std::fs::read_dir(from).map_err(fail)?.flatten() {
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(fail)?;
        }
        std::fs::copy(from, to).map(|_| ()).map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        archive_stem, directml_notices, engine_reads_packs, keeps_kind, key_env, kind_check,
        kind_check_for, other_kind_note, read_notes, release_kind, require_sdl2, rfc3339,
        rules_file_name, vc_arch, write_manifest, Kind, ManifestFor, UpdateIdentity,
    };

    #[test]
    fn a_release_is_the_games_kind_unless_asked_otherwise() {
        let kind = |game, asked, mac| release_kind(game, asked, mac);
        let plain = |portable| Kind {
            portable,
            suffix: None,
        };
        assert_eq!(kind(true, None, false), plain(true));
        assert_eq!(kind(false, None, false), plain(false));
        // Asking for what the game already is changes nothing, name included.
        assert_eq!(kind(true, Some(true), false), plain(true));
        assert_eq!(kind(false, Some(false), false), plain(false));
        assert_eq!(
            kind(false, Some(true), false),
            Kind {
                portable: true,
                suffix: Some("portable")
            }
        );
        assert_eq!(
            kind(true, Some(false), false),
            Kind {
                portable: false,
                suffix: Some("installed")
            }
        );
        // A Mac app is the same build either way, so the name stays.
        assert_eq!(kind(false, Some(true), true).suffix, None);
        assert_eq!(kind(true, Some(false), true).suffix, None);
    }

    #[test]
    fn the_other_kind_needs_an_updater_that_keeps_kinds() {
        let updater = |keeps: serde_json::Value| serde_json::json!({ "name": "hearken-update", "metadata": keeps });
        let game = serde_json::json!({ "name": "my-game", "metadata": null });
        let keeps = serde_json::json!({ "hearken-update": { "keeps-kind": true } });
        let meta = |packages: Vec<serde_json::Value>| serde_json::json!({ "packages": packages });
        assert!(keeps_kind(&meta(vec![
            game.clone(),
            updater(keeps.clone())
        ])));
        // One that predates it says nothing, and says it in no other way.
        assert!(!keeps_kind(&meta(vec![
            game.clone(),
            updater(serde_json::Value::Null)
        ])));
        assert!(!keeps_kind(&meta(vec![
            game.clone(),
            updater(serde_json::json!({ "hearken-update": { "keeps-kind": "yes" } }))
        ])));
        // Two copies in one game must both keep it, and a game with none
        // cannot update at all.
        assert!(!keeps_kind(&meta(vec![
            updater(keeps.clone()),
            updater(serde_json::Value::Null)
        ])));
        assert!(!keeps_kind(&meta(vec![game])));
        assert!(!keeps_kind(&serde_json::json!({})));
    }

    /// Every update-enabled release is checked, the usual kind too: a later
    /// usual build with an older updater would turn copies of the other kind
    /// into the usual one on the update after it.
    #[test]
    fn every_update_enabled_release_needs_an_updater_that_keeps_kinds() {
        for suffix in [None, Some("portable"), Some("installed")] {
            assert!(kind_check(true, suffix).is_ok());
            let err = kind_check(false, suffix).unwrap_err();
            assert!(err.contains("hearken update"), "{err}");
            assert!(err.contains("saves"), "{err}");
            // Building without a flag is no way out any more.
            assert!(!err.contains("--portable"), "{err}");
            assert!(!err.contains('\u{2014}'), "{err}");
        }
        assert!(kind_check(false, None)
            .unwrap_err()
            .contains("a release with update = true needs"));
        assert!(kind_check(false, Some("installed"))
            .unwrap_err()
            .contains("an installed build needs"));
        assert!(kind_check(false, Some("portable"))
            .unwrap_err()
            .contains("a portable build needs"));
    }

    /// The check runs for every release with an update key, whatever its
    /// kind, and for none without one.
    #[test]
    fn the_kind_check_is_not_limited_to_the_other_kind() {
        for (game, asked) in [
            (true, None),
            (false, None),
            (true, Some(false)),
            (false, Some(true)),
        ] {
            let kind = release_kind(game, asked, false);
            assert_eq!(kind_check_for(true, kind), Some(kind.suffix));
            assert_eq!(kind_check_for(false, kind), None);
        }
        // A Mac app has one kind, and is checked too.
        let mac = release_kind(true, None, true);
        assert_eq!(kind_check_for(true, mac), Some(None));
    }

    /// This workspace's own updater says it keeps kinds, as a game's
    /// `cargo metadata` shows it.
    #[test]
    fn this_updater_says_it_keeps_kinds() {
        // A Windows checkout may have CRLF line endings.
        let manifest = include_str!("../../hearken-update/Cargo.toml").replace("\r\n", "\n");
        assert!(manifest.contains("\n[package.metadata.hearken-update]\nkeeps-kind = true\n"));
    }

    #[test]
    fn the_other_kinds_note_says_it_updates_from_the_usual_manifest() {
        for suffix in ["portable", "installed"] {
            let note = other_kind_note(suffix);
            assert!(note.contains(&format!("keeps a copy {suffix}")), "{note}");
            assert!(note.contains("usual build"), "{note}");
            assert!(!note.contains("Take care") && !note.contains('\u{2014}'));
        }
    }

    #[test]
    fn the_other_kind_gets_its_own_archive_name() {
        let usual = release_kind(false, None, false);
        let other = release_kind(false, Some(true), false);
        assert_eq!(
            archive_stem("my-game", "1.4.0", "windows-x64", usual, None),
            "my-game-1.4.0-windows-x64"
        );
        assert_eq!(
            archive_stem("my-game", "1.4.0", "windows-x64", other, None),
            "my-game-1.4.0-windows-x64-portable"
        );
        let installed = release_kind(true, Some(false), false);
        assert_eq!(
            archive_stem("my-game", "1.4.0", "linux-x64", installed, None),
            "my-game-1.4.0-linux-x64-installed"
        );
    }

    #[test]
    fn a_windows_release_without_sdl2_is_refused() {
        let stage = tempfile::tempdir().unwrap();
        let err = require_sdl2(stage.path()).unwrap_err();
        assert!(err.contains("SDL2.dll"), "{err}");
        std::fs::write(stage.path().join("SDL2.dll"), b"dll").unwrap();
        assert!(require_sdl2(stage.path()).is_ok());
    }

    #[test]
    fn a_build_without_keys_still_clears_them() {
        assert_eq!(
            key_env("", "", "", &UpdateIdentity::default()),
            [
                ("HEARKEN_PACK_KEY", ""),
                ("HEARKEN_SEAL_KEY", ""),
                ("HEARKEN_RULES_ID", ""),
                ("HEARKEN_RELEASE", "1"),
                ("HEARKEN_UPDATE_KEY", ""),
                ("HEARKEN_UPDATE_GAME", ""),
                ("HEARKEN_UPDATE_VERSION", ""),
                ("HEARKEN_UPDATE_CHANNEL", ""),
            ]
        );
    }

    #[test]
    fn the_update_manifest_is_signed_beside_its_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("my-game-1.2.0-linux-x64.tar.gz");
        std::fs::write(&archive, b"archive bytes").unwrap();
        let key = hearken_update::SecretKey::generate().unwrap();
        let path = write_manifest(
            &archive,
            &ManifestFor {
                game: "my-game",
                version: "1.2.0",
                channel: "beta",
                platform: "linux-x64",
                notes: "- Faster.",
            },
            &key,
        )
        .unwrap();
        assert_eq!(path, dir.path().join("update-beta-linux-x64.json"));
        let text = std::fs::read(&path).unwrap();
        let manifest = hearken_update::manifest::open(&text, &key.public()).unwrap();
        assert_eq!(manifest.archive, "my-game-1.2.0-linux-x64.tar.gz");
        assert_eq!(manifest.size, 13);
        assert_eq!(
            manifest.sha256,
            hearken_update::download::sha256_file(&archive).unwrap()
        );
        assert_eq!(
            (manifest.channel.as_str(), manifest.version.as_str()),
            ("beta", "1.2.0")
        );
        assert_eq!(manifest.notes, "- Faster.");
        assert_eq!(manifest.built.as_deref(), Some("beta"));
        assert!(manifest.published.is_some());
        // A tar.gz cannot be read in parts: no index.
        assert_eq!(manifest.index, None);
        // The secret never lands in the file.
        assert!(!String::from_utf8(text).unwrap().contains(&key.to_hex()));
    }

    #[test]
    fn a_zip_gets_a_signed_file_index_beside_it() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("my-game-1.2.0-windows-x64.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("my-game-1.2.0-windows-x64/my-game.exe", options)
            .unwrap();
        zip.write_all(b"MZ").unwrap();
        zip.finish().unwrap();
        let key = hearken_update::SecretKey::generate().unwrap();
        let path = write_manifest(
            &archive,
            &ManifestFor {
                game: "my-game",
                version: "1.2.0",
                channel: "stable",
                platform: "windows-x64",
                notes: "",
            },
            &key,
        )
        .unwrap();
        let manifest =
            hearken_update::manifest::open(&std::fs::read(&path).unwrap(), &key.public()).unwrap();
        let signed = manifest.index.expect("an index");
        assert_eq!(signed.file, "my-game-1.2.0-windows-x64.index.json");
        let written = dir.path().join(&signed.file);
        let bytes = std::fs::read(&written).unwrap();
        assert_eq!(signed.size, bytes.len() as u64);
        assert_eq!(
            signed.sha256,
            hearken_update::download::sha256_file(&written).unwrap()
        );
        let index = hearken_update::index::Index::parse(&bytes).unwrap();
        assert_eq!(index.archive_sha256, manifest.sha256);
        assert_eq!(
            index.entries[0].path,
            "my-game-1.2.0-windows-x64/my-game.exe"
        );
    }

    #[test]
    fn notes_are_read_whole_or_refused() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("NOTES.md");
        std::fs::write(&notes, "## New\n- A thing.").unwrap();
        assert_eq!(read_notes(&notes).unwrap(), "## New\n- A thing.");
        std::fs::write(&notes, "x".repeat(70_000)).unwrap();
        assert!(read_notes(&notes).is_err());
        assert!(read_notes(&dir.path().join("missing.md")).is_err());
    }

    #[test]
    fn times_are_written_as_rfc3339() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_793_326_340), "2026-10-30T02:12:20Z");
    }

    #[test]
    fn a_rules_module_is_named_for_its_build() {
        assert_eq!(
            rules_file_name("wickets", "1.2.0", &"ab".repeat(32)),
            "wickets-1.2.0-rules-abababababab.wasm"
        );
    }

    #[test]
    fn ships_the_runtime_for_the_build_processor() {
        assert_eq!(vc_arch("x86_64").map(|a| a.0), Some("x64"));
        assert_eq!(vc_arch("aarch64").map(|a| a.0), Some("arm64"));
        assert_eq!(vc_arch("riscv64"), None);
    }

    #[test]
    fn directml_ships_with_its_licence() {
        let dir = tempfile::tempdir().unwrap();
        directml_notices(dir.path()).unwrap();
        assert!(!dir.path().join("DirectML-LICENSE.txt").exists());
        std::fs::write(dir.path().join("DirectML.dll"), "").unwrap();
        directml_notices(dir.path()).unwrap();
        let licence = std::fs::read_to_string(dir.path().join("DirectML-LICENSE.txt")).unwrap();
        assert!(licence.contains("games that run on Windows and Xbox"));
        let notices =
            std::fs::read_to_string(dir.path().join("DirectML-ThirdPartyNotices.txt")).unwrap();
        assert!(notices.contains("Zstandard"));
    }

    #[test]
    fn packing_needs_an_engine_that_reads_packs() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("Cargo.lock");
        std::fs::write(&lock, "[[package]]\nname = \"hearken\"\n").unwrap();
        assert!(engine_reads_packs(dir.path()).is_err());
        std::fs::write(&lock, "[[package]]\nname = \"hearken-pack\"\n").unwrap();
        assert!(engine_reads_packs(dir.path()).is_ok());
    }

    #[test]
    fn a_label_follows_the_platform() {
        let usual = release_kind(false, None, false);
        let other = release_kind(false, Some(true), false);
        assert_eq!(
            archive_stem("my-game", "1.2.0", "windows-x64", other, Some("for-beta")),
            "my-game-1.2.0-windows-x64-portable-for-beta"
        );
        assert_eq!(
            archive_stem("my-game", "1.2.0", "windows-x64", usual, None),
            "my-game-1.2.0-windows-x64"
        );
        assert_eq!(
            archive_stem("my-game", "1.2.0", "windows-x64", usual, Some("for-beta")),
            "my-game-1.2.0-windows-x64-for-beta"
        );
        assert_eq!(
            hearken_update::index::index_name("my-game-1.2.0-windows-x64-for-beta.zip").as_deref(),
            Some("my-game-1.2.0-windows-x64-for-beta.index.json")
        );
    }

    #[test]
    fn names_match_what_play_downloads() {
        let platform = hearken_update::platform::name;
        assert_eq!(platform("windows", "x86_64"), "windows-x64");
        assert_eq!(platform("linux", "x86_64"), "linux-x64");
        assert_eq!(platform("linux", "aarch64"), "linux-arm64");
        assert_eq!(platform("macos", "aarch64"), "macos-arm64");
        assert_eq!(platform("macos", "x86_64"), "macos");
    }
}

#[cfg(test)]
mod pack_tests;
