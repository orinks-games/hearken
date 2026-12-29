// Run from a generated game with Node 24. The optional argument names
// the Hearken checkout containing the example server and its dependencies.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const game = fileURLToPath(new URL("../", import.meta.url));
const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version=1"],
  { cwd: game, encoding: "utf8" }));
const pkg = metadata.packages.find(p => p.name === "hello-hearken");
const dependency = pkg?.dependencies.find(d => d.name === "hearken");
const explicitRoot = process.argv[2] || process.env.HEARKEN_NEW_ENGINE_DIR;
const root = explicitRoot ? resolve(explicitRoot)
  : dependency?.path ? dirname(dirname(dependency.path)) : null;

function fail(line) {
  console.error(line);
  process.exit(1);
}
function run(command, args) {
  const result = spawnSync(command, args, { cwd: game, stdio: "inherit" });
  if (result.error) fail(result.error.message);
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (!root) fail("Pass the Hearken checkout as an argument. See MULTIPLAYER.md.");
const server = join(root, "server");
const launcher = join(server, "bin", "harbor-pair.js");
if (!existsSync(launcher)) fail("This checkout needs a version of Hearken with Harbor relay.");
if (!existsSync(join(server, "node_modules", "ws", "package.json"))) {
  fail('Install the local server dependencies once with npm ci --omit=dev --prefix "' + server + '"');
}
const wasm = join(root, "target", "wasm32-unknown-unknown", "release", "examples", "pebbles.wasm");
if (!existsSync(wasm)) {
  run("cargo", ["build", "--locked", "--manifest-path", join(root, "Cargo.toml"),
    "--target-dir", join(root, "target"), "--target", "wasm32-unknown-unknown",
    "--release", "-p", "hearken-replay", "--example", "pebbles"]);
}
process.env.CMAKE_POLICY_VERSION_MINIMUM ??= "3.5";
run("cargo", ["build", "--features", "live,lobby", "--bin", "hello-hearken"]);
const binary = join(metadata.target_directory, "debug", "hello-hearken" + (process.platform === "win32" ? ".exe" : ""));
run(process.execPath, [launcher, binary, wasm, join(game, "target", "harbor-pair"), "HELLO_HEARKEN"]);
