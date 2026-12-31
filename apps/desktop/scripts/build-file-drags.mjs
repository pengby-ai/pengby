// Builds native/file-drags.mm, which the app loads on macOS (see
// src/main/file-drags.ts). One universal module, as for the voice helper: a
// Mac packages both architectures' apps from this same resources folder.
import { spawnSync } from "node:child_process";
import { mkdir, rename, stat } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
if (process.platform === "darwin") {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const source = join(root, "native/file-drags.mm");
  const output = join(root, "resources/pengby-file-drags.node");
  const time = (path) => stat(path).then((info) => info.mtimeMs, () => 0);
  if ((await time(output)) < Math.max(await time(source), await time(fileURLToPath(import.meta.url)))) {
    await mkdir(join(root, "resources"), { recursive: true });
    const result = spawnSync(
      "xcrun",
      [
        "clang++", "-std=c++17", "-O2", "-fobjc-arc", "-fvisibility=hidden", "-Wall", "-Wextra", "-Werror",
        "-arch", "arm64", "-arch", "x86_64", "-mmacosx-version-min=12.0",
        // Node-API is in the app that loads it.
        "-bundle", "-undefined", "dynamic_lookup",
        "-framework", "AppKit", source, "-o", output + ".new",
      ],
      { stdio: "inherit" },
    );
    if (result.status !== 0) process.exit(result.status || 1);
    // In one step: an app running from this folder has the old one mapped.
    await rename(output + ".new", output);
  }
}
