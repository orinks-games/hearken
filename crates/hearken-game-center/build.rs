//! Compiles the iOS Objective-C GameKit shim (`ios/hk_game_center.m`) and
//! links GameKit when building for iOS with the `ios` feature enabled.

use std::env;

fn main() {
    let source = "ios/hk_game_center.m";
    println!("cargo:rerun-if-changed={source}");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }
    if env::var_os("CARGO_FEATURE_IOS").is_none() {
        return;
    }

    cc::Build::new()
        .file(source)
        .flag("-fobjc-arc")
        .flag("-fmodules")
        .compile("hearken_game_center_ios");

    for framework in ["Foundation", "UIKit", "GameKit"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-lib=objc");
}
