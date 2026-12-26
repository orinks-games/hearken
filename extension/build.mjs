// Makes target/extension/hearken.mcpb, the Claude Desktop extension:
//
//   node extension/build.mjs
//
// Windows only: a program Claude Desktop starts on a Mac does not get the
// PATH that finds cargo, and would also need signing.
import { execSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "win32") throw new Error("The extension is built on Windows.");
const root = fileURLToPath(new URL("..", import.meta.url));
const run = (command, options) => execSync(command, { cwd: root, ...options });

run("cargo build --release --locked -p hearken-cli", { stdio: "inherit" });
const cargo = JSON.parse(
  run("cargo metadata --no-deps --format-version 1", { maxBuffer: 1 << 26 }).toString(),
);
const version = cargo.packages.find((p) => p.name === "hearken-cli").version;

const out = join(cargo.target_directory, "extension");
const files = join(out, "files");
rmSync(out, { recursive: true, force: true });
mkdirSync(files, { recursive: true });
copyFileSync(join(cargo.target_directory, "release", "hearken.exe"), join(files, "hearken.exe"));
for (const name of ["LICENSE-MIT", "LICENSE-APACHE"]) copyFileSync(join(root, name), join(files, name));
const manifest = JSON.parse(readFileSync(join(root, "extension", "manifest.json"), "utf8"));
writeFileSync(join(files, "manifest.json"), JSON.stringify({ ...manifest, version }, null, 2));

run(`npx --yes @anthropic-ai/mcpb@2.1.2 pack "${files}" "${join(out, "hearken.mcpb")}"`, { stdio: "inherit" });
