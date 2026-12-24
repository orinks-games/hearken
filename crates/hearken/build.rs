//! Pass Prism's link arguments on to the game.
//!
//! hearken-speech publishes them as `DEP_HEARKEN_SPEECH_LINK_ARGS`, but
//! Cargo hands that to its direct dependents only, and a game depends on
//! `hearken` alone. Republishing them under this crate's `links` name gives
//! the game's build.rs `DEP_HEARKEN_LINK_ARGS`.

fn main() {
    println!("cargo:rerun-if-env-changed=DEP_HEARKEN_SPEECH_LINK_ARGS");
    let mut args = std::env::var("DEP_HEARKEN_SPEECH_LINK_ARGS").unwrap_or_default();
    if let Some(runtime) = ios_clang_runtime() {
        if !args.is_empty() {
            args.push(';');
        }
        args.push_str(&runtime);
    }
    println!("cargo:link_args={args}");
}

/// iPhone and iPad: clang's own runtime. SDL2's and Prism's `@available`
/// checks compile to `__isPlatformVersionAtLeast`, which lives there, and
/// rustc links with `-nodefaultlibs`, so clang does not add it by itself.
/// It is a fat archive, which rustc cannot bundle into a library, so it
/// goes to the game's final link as an argument.
fn ios_clang_runtime() -> Option<String> {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return None;
    }
    let simulator = std::env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("sim");
    let output = std::process::Command::new("xcrun")
        .args(["clang", "-print-resource-dir"])
        .output()
        .ok()?;
    let resource_dir = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if resource_dir.is_empty() {
        println!("cargo:warning=hearken: xcrun clang not found; not linking clang_rt");
        return None;
    }
    Some(format!(
        "{resource_dir}/lib/darwin/libclang_rt.{}.a",
        if simulator { "iossim" } else { "ios" }
    ))
}
