//! `hearken new <name> [--template=blank|menu|multiplayer] [--title=TITLE]`: start a
//! game in a new folder.
//!
//! `menu` is `template/` (hello-hearken: a title menu, settings, help and a
//! practice room) with its names changed to the new game's. `blank` is one
//! screen that speaks, plays a sound and quits. `multiplayer` enables
//! the menu's live and lobby features by default. All come with a `sounds`
//! folder, the test that keeps the program from opening a console window,
//! and a CI workflow.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Blank,
    Menu,
    Multiplayer,
}

impl Template {
    pub fn parse(s: &str) -> Result<Template, String> {
        match s {
            "blank" => Ok(Template::Blank),
            "menu" => Ok(Template::Menu),
            "multiplayer" => Ok(Template::Multiplayer),
            _ => Err(format!(
                "No template called {s}. Choose menu, blank or multiplayer."
            )),
        }
    }
}

/// A game's names, each in the form its place in the code wants.
#[derive(Debug, PartialEq, Eq)]
pub struct Names {
    /// The package and program: `my-game`.
    pub package: String,
    /// The library crate: `my_game`.
    pub krate: String,
    /// Shown and spoken: `My Game`.
    pub title: String,
    /// Types and the save folder: `MyGame`.
    pub camel: String,
    /// Environment variables: `MY_GAME`.
    pub env: String,
}

impl Names {
    /// From a package name (`my-game`): lowercase letters, digits and
    /// hyphens, starting with a letter. The title defaults to its words.
    pub fn new(package: &str, title: Option<&str>) -> Result<Names, String> {
        let ok = package.starts_with(|c: char| c.is_ascii_lowercase())
            && package
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !package.ends_with('-')
            && !package.contains("--");
        if !ok {
            return Err(format!(
                "{package} can't be a game's name: use lowercase letters, digits and \
                 single hyphens, starting with a letter, like my-game."
            ));
        }
        let words: Vec<String> = package
            .split('-')
            .map(|w| {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            })
            .collect();
        Ok(Names {
            package: package.to_string(),
            krate: package.replace('-', "_"),
            title: title.map(str::to_string).unwrap_or_else(|| words.join(" ")),
            camel: words.concat(),
            env: package.replace('-', "_").to_ascii_uppercase(),
        })
    }

    /// The template's names replaced by this game's.
    fn apply(&self, text: &str) -> String {
        text.replace("hello-hearken", &self.package)
            .replace("hello_hearken", &self.krate)
            .replace("Hello Hearken", &self.title)
            .replace("HelloHearken", &self.camel)
            .replace("HELLO_HEARKEN", &self.env)
            .replace("HelloGame", &format!("{}Game", self.camel))
            .replace("HelloAction", &format!("{}Action", self.camel))
    }
}

/// `template/`, compiled in.
const MENU: [(&str, &str); 16] = [
    ("build.rs", include_str!("../../../template/build.rs")),
    ("MULTIPLAYER.md", include_str!("new/multiplayer.md")),
    ("tools/play-pair.mjs", include_str!("new/play-pair.mjs")),
    ("help.md", include_str!("../../../template/help.md")),
    (
        "help_touch.md",
        include_str!("../../../template/help_touch.md"),
    ),
    ("src/main.rs", include_str!("../../../template/src/main.rs")),
    ("src/lib.rs", include_str!("../../../template/src/lib.rs")),
    (
        "src/online.rs",
        include_str!("../../../template/src/online.rs"),
    ),
    (
        "src/harbor/mod.rs",
        include_str!("../../../template/src/harbor/mod.rs"),
    ),
    (
        "src/harbor/events.rs",
        include_str!("../../../template/src/harbor/events.rs"),
    ),
    (
        "src/harbor/controls.rs",
        include_str!("../../../template/src/harbor/controls.rs"),
    ),
    (
        "tests/online.rs",
        include_str!("../../../template/tests/online.rs"),
    ),
    (
        "src/title.rs",
        include_str!("../../../template/src/title.rs"),
    ),
    (
        "src/practice.rs",
        include_str!("../../../template/src/practice.rs"),
    ),
    (
        "src/sound.rs",
        include_str!("../../../template/src/sound.rs"),
    ),
    (
        "tests/walkthrough.rs",
        include_str!("../../../template/tests/walkthrough.rs"),
    ),
];

/// The blank game, in the menu template's names so `apply` renames both.
const BLANK: [(&str, &str); 4] = [
    ("help.md", include_str!("new/blank/help.md")),
    ("src/main.rs", include_str!("new/blank/main.rs")),
    ("src/lib.rs", include_str!("new/blank/lib.rs")),
    ("tests/start.rs", include_str!("new/blank/start.rs")),
];

/// Files every new game gets.
const COMMON: [(&str, &str); 4] = [
    (".gitignore", "/target\n/dist\n"),
    ("sounds/README.md", include_str!("new/sounds-readme.md")),
    (
        "tests/windows_subsystem.rs",
        include_str!("new/windows_subsystem.rs"),
    ),
    (".github/workflows/ci.yml", include_str!("new/ci.yml")),
];

const UPSTREAM: &str = r#"# Cargo.lock pins the engine commit. Update it with `cargo update -p hearken`.
hearken = { git = "https://github.com/orinks-games/hearken", branch = "main" }"#;

/// A preview can use a local checkout before its features reach main.
/// Validate the path before creating any files. This never edits the checkout.
fn engine_dependency(root: Option<&Path>) -> Result<String, String> {
    let Some(root) = root else {
        return Ok(UPSTREAM.into());
    };
    let dir = std::path::absolute(root)
        .map_err(|e| format!("Could not resolve HEARKEN_NEW_ENGINE_DIR ({e})."))?
        .join("crates/hearken");
    if !dir.join("Cargo.toml").is_file() {
        return Err(format!(
            "HEARKEN_NEW_ENGINE_DIR must name a Hearken checkout. Missing {}.",
            dir.join("Cargo.toml").display()
        ));
    }
    let path =
        serde_json::to_string(&dir).map_err(|e| format!("Cannot write the engine path ({e})."))?;
    Ok(format!("# Local engine checkout. Switch to a shared dependency before publishing.\nhearken = {{ path = {path} }}"))
}

fn cargo_toml(names: &Names, template: Template, engine: &str) -> String {
    let defaults = if template == Template::Multiplayer {
        "default = [\"live\", \"lobby\"]\n"
    } else {
        ""
    };
    let optional = match template {
        Template::Blank => String::new(),
        Template::Menu | Template::Multiplayer => {
            r#"serde_json = { version = "1", optional = true }

[features]
# The sample screens appear when you configure a server.
online = ["hearken/online"]
live = ["online", "hearken/live", "dep:serde_json"]
lobby = ["online"]
report = ["hearken/report"]
"#
            .to_owned()
                + defaults
        }
    };
    let description = match template {
        Template::Blank => "A Hearken game",
        Template::Menu => "A Hearken game: a title menu, settings, help and a practice room",
        Template::Multiplayer => "A Hearken game with a shared harbor, radio and a friends lobby",
    };
    format!(
        r#"[package]
name = "{package}"
description = "{description}"
version = "0.1.0"
edition = "2021"
rust-version = "{rust}"
publish = false
build = "build.rs"

[dependencies]
{engine}
{optional}
[package.metadata.hearken]
# Shipped beside the program in a release.
include = ["sounds"]
"#,
        package = names.package,
        rust = env!("CARGO_PKG_RUST_VERSION"),
    )
}

/// Every file of a new game, as (path in the game folder, contents).
fn files(template: Template, names: &Names, engine: &str) -> Vec<(String, String)> {
    let own: &[(&str, &str)] = match template {
        Template::Blank => &BLANK,
        Template::Menu | Template::Multiplayer => &MENU,
    };
    let mut out = vec![(
        "Cargo.toml".to_string(),
        cargo_toml(names, template, engine),
    )];
    if template == Template::Blank {
        out.push(("build.rs".to_string(), MENU[0].1.to_string()));
    }
    out.extend(
        own.iter()
            .chain(COMMON.iter())
            .map(|(path, text)| (path.to_string(), names.apply(text))),
    );
    out
}

/// Write a new game into `dir`, which must not exist or be empty.
fn create(
    dir: &Path,
    template: Template,
    names: &Names,
    engine: &str,
) -> Result<Vec<PathBuf>, String> {
    if dir.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!(
            "{} already has files in it. Choose a new folder.",
            dir.display()
        ));
    }
    let mut written = Vec::new();
    for (rel, text) in files(template, names, engine) {
        let path = dir.join(&rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, text)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

/// The `hearken new` command.
pub fn run(name: &str, flags: &[&str]) -> Result<(), String> {
    let mut template = Template::Menu;
    let mut title = None;
    for flag in flags {
        if let Some(t) = flag.strip_prefix("--template=") {
            template = Template::parse(t)?;
        } else if let Some(t) = flag.strip_prefix("--title=") {
            title = Some(t);
        } else {
            return Err(crate::USAGE.to_string());
        }
    }
    let names = Names::new(name, title)?;
    let dir = PathBuf::from(&names.package);
    let root = std::env::var_os("HEARKEN_NEW_ENGINE_DIR").filter(|s| !s.is_empty());
    let engine = engine_dependency(root.as_deref().map(Path::new))?;
    create(&dir, template, &names, &engine)?;
    println!(
        "Made {} in {}. Start it with: cd {} && hearken play",
        names.title,
        dir.display(),
        names.package
    );
    if template == Template::Multiplayer {
        println!("For two local players, open MULTIPLAYER.md and run node tools/play-pair.mjs in the game folder.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_take_every_form_and_bad_names_are_refused() {
        let n = Names::new("cave-run2", None).unwrap();
        assert_eq!(
            (
                n.krate.as_str(),
                n.title.as_str(),
                n.camel.as_str(),
                n.env.as_str()
            ),
            ("cave_run2", "Cave Run2", "CaveRun2", "CAVE_RUN2")
        );
        assert_eq!(Names::new("x", Some("The X")).unwrap().title, "The X");
        for bad in ["My-Game", "2fast", "a--b", "a-", "a_b", ""] {
            assert!(Names::new(bad, None).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_template_name_survives_in_a_new_game() {
        let names = Names::new("cave-run", None).unwrap();
        for template in [Template::Blank, Template::Menu, Template::Multiplayer] {
            let files = files(template, &names, UPSTREAM);
            for (path, text) in &files {
                for old in ["hello", "Hello", "HELLO"] {
                    assert!(!text.contains(old), "{template:?} {path} still says {old}");
                }
            }
            let main = &files.iter().find(|(p, _)| p == "src/main.rs").unwrap().1;
            assert!(main.starts_with("#![cfg_attr(windows, windows_subsystem = \"windows\")]"));
            let test = &files
                .iter()
                .find(|(p, _)| p == "tests/windows_subsystem.rs")
                .unwrap()
                .1;
            assert!(test.contains("CARGO_BIN_EXE_cave-run"));
        }
    }

    #[test]
    fn multiplayer_enables_both_features_and_menu_leaves_them_optional() {
        let names = Names::new("cave-run", None).unwrap();
        let files = files(Template::Menu, &names, UPSTREAM);
        let manifest = &files[0].1;
        for feature in ["online", "live", "lobby", "report"] {
            assert!(manifest.contains(&format!("\n{feature} = [")));
        }
        assert!(manifest.contains("hearken/live"));
        assert!(manifest.contains("dep:serde_json"));
        assert!(!manifest.contains("default ="));
        let template = Template::parse("multiplayer").unwrap();
        assert_eq!(template, Template::Multiplayer);
        let game = super::files(template, &names, UPSTREAM);
        assert!(game[0].1.contains("default = [\"live\", \"lobby\"]"));
        assert!(game
            .iter()
            .any(|(p, s)| p == "MULTIPLAYER.md" && s.contains("CAVE_RUN_ONLINE_URL")));
        assert!(game
            .iter()
            .any(|(p, s)| p == "tools/play-pair.mjs" && s.contains("cave-run")));
        for path in [
            "src/online.rs",
            "src/harbor/mod.rs",
            "src/harbor/events.rs",
            "src/harbor/controls.rs",
            "tests/online.rs",
        ] {
            assert!(files.iter().any(|(p, _)| p == path), "{path}");
        }
        let blank = super::files(Template::Blank, &names, UPSTREAM);
        assert!(!blank[0].1.contains("hearken/live"));
        assert!(!blank.iter().any(|(p, _)| p.starts_with("src/harbor/")));
    }

    #[test]
    fn create_refuses_a_folder_with_files() {
        let dir = tempfile::tempdir().unwrap();
        let names = Names::new("cave-run", None).unwrap();
        std::fs::write(dir.path().join("keep.txt"), "mine").unwrap();
        assert!(create(dir.path(), Template::Blank, &names, UPSTREAM).is_err());
        let fresh = dir.path().join("game");
        let written = create(&fresh, Template::Blank, &names, UPSTREAM).unwrap();
        assert!(written.iter().all(|p| p.is_file()));
        assert!(fresh.join("sounds/README.md").is_file());
    }

    #[test]
    fn local_preview_requires_a_checkout_and_quotes_its_path() {
        assert_eq!(engine_dependency(None).unwrap(), UPSTREAM);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("local engine");
        assert!(engine_dependency(Some(&root)).is_err());
        let facade = root.join("crates/hearken");
        std::fs::create_dir_all(&facade).unwrap();
        std::fs::write(facade.join("Cargo.toml"), "").unwrap();
        let engine = engine_dependency(Some(&root)).unwrap();
        assert!(engine.contains(&serde_json::to_string(&facade).unwrap()));
        assert!(!engine.contains("branch ="));
    }
}
