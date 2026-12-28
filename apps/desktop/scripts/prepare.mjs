import { spawnSync } from "node:child_process";
import { mkdir, copyFile, chmod, access, rm, symlink } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { resolve, join, delimiter, dirname } from "node:path";
const directory = fileURLToPath(new URL("..", import.meta.url));
const root = resolve(directory, "../..");
function run(command, args, cwd = root) {
  const result = spawnSync(command, args, {
    cwd,
    stdio: "inherit",
    shell: process.platform === "win32",
  });
  if (result.status !== 0) process.exit(result.status || 1);
}
const npm = process.platform === "win32" ? "npm.cmd" : "npm";
const windows = process.platform === "win32";
const name = windows ? "pengby.exe" : "pengby";
const formerName = windows ? "haarness.exe" : "haarness";
/** A setting under its name, or the name it had while Pengby was Haarness. */
const setting = (key) => process.env[`PENGBY_${key}`] ?? process.env[`HAARNESS_${key}`];
let binary = setting("BIN");
// A development build signs in to the local Cloud stack, never production;
// shipping one would give users an app that cannot sign in.
if (binary && /[\\/]target[\\/]debug[\\/]/.test(resolve(binary)) && setting("PACKAGE_DEBUG") !== "1") {
  console.error(
    `${binary} is a development build: it signs in to the local Cloud stack, not pengby.com.\n` +
      "Package a release build (unset PENGBY_BIN), or set PENGBY_PACKAGE_DEBUG=1 for a local-only package.",
  );
  process.exit(1);
}
if (!binary) {
  run("cargo", ["build", "--release", "-p", "haarness-cli"]);
  binary = join(root, "target/release", name);
}
await access(binary);
run(npm, ["run", "build"], join(root, "sdks/typescript"));
// Pengby for Chrome ships inside the app (resources/browser-extension/chrome),
// where `pengby browser setup` finds it next to the bundled binary.
// It links the shared browser driver, whose own dependencies must be installed first.
const extension = join(root, "apps/browser-extension");
for (const directory of [join(root, "packages/browser-driver"), extension]) {
  try {
    await access(join(directory, "node_modules"));
  } catch {
    run(npm, ["ci"], directory);
  }
}
run(npm, ["run", "build"], extension);
run(npm, ["run", "build"], directory);
await mkdir(join(directory, "resources"), { recursive: true });
await copyFile(resolve(binary), join(directory, "resources", name));
await chmod(join(directory, "resources", name), 0o755);

// The command's former name beside it: Chrome's connection, schedules and PATH
// links made before the rename run `haarness` from this folder.
const former = join(directory, "resources", formerName);
const alias = join(dirname(resolve(binary)), formerName);
await rm(former, { force: true });
if (alias !== resolve(binary) && (await access(alias).then(() => true, () => false))) {
  await copyFile(alias, former);
  await chmod(former, 0o755);
} else if (windows) {
  // Without the small program cargo builds for it, a second copy answers to the name.
  await copyFile(resolve(binary), former);
} else {
  await symlink(name, former);
}

// Bundle the JavaScript runtime used by extensions and workflows so installations
// launched from Finder or the Start menu do not depend on a developer shell.
const bunName = process.platform === "win32" ? "bun.exe" : "bun";
const bunCandidates = [
  setting("BUN"),
  ...(process.env.PATH ?? "")
    .split(delimiter)
    .map((path) => join(path, bunName)),
].filter(Boolean);
let bun;
for (const candidate of bunCandidates) {
  try {
    await access(candidate);
    bun = candidate;
    break;
  } catch {}
}
if (!bun)
  throw new Error(
    "Bun 1.4.3 is required to package extensions and workflows.",
  );
const version = spawnSync(bun, ["--version"], { encoding: "utf8" });
if (version.status !== 0 || version.stdout.trim() !== "1.4.3")
  throw new Error(
    "Package with Bun 1.4.3 to match the tested runtime and bundled license.",
  );
await copyFile(bun, join(directory, "resources", bunName));
await chmod(join(directory, "resources", bunName), 0o755);
await copyFile(
  join(directory, "assets/BUN-LICENSE.md"),
  join(directory, "resources/BUN-LICENSE.md"),
);

// The backend embeds ripgrep; ship its notices beside the other bundled tools.
for (const name of ["COPYING", "LICENSE-MIT", "UNLICENSE"])
  await copyFile(
    join(root, "vendor/ripgrep", name),
    join(directory, "resources", `RIPGREP-${name}.txt`),
  );
