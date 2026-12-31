import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const program = (path: string, text: string) => {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
  chmodSync(path, 0o755);
};

/**
 * A stand-in for OpenSSH in `folder`: "another computer" is this one with a
 * home of its own, where `pengby` is installed only once `install` is called.
 * The folders every account shares are left out of the script it is sent, or
 * it would find the Pengby of whoever runs the test.
 * Ports are led on by a small relay, as `ssh -L` leads them. While a file
 * named `refuse` is there, every call fails with its words.
 */
export function fakeSsh(folder: string, pengby: string) {
  const home = join(folder, "home");
  mkdirSync(join(home, "code/app"), { recursive: true });
  const relay = join(folder, "relay.mjs");
  writeFileSync(
    relay,
    `import { connect, createServer } from "node:net";
const lead = process.argv.find((item) => /^127\\.0\\.0\\.1:\\d+:/.test(item));
const [, local, host, port] = /^127\\.0\\.0\\.1:(\\d+):(.+):(\\d+)$/.exec(lead);
createServer((near) => {
  const far = connect(Number(port), host);
  near.pipe(far).pipe(near);
  for (const end of [near, far]) end.on("error", () => (near.destroy(), far.destroy()));
}).listen(Number(local), "127.0.0.1", () => console.log("pengby-tunnel-ready"));
`,
  );
  const ssh = join(folder, "ssh");
  program(
    ssh,
    `#!/bin/sh
[ -f '${folder}/refuse' ] && { cat '${folder}/refuse' >&2; exit 255; }
case $1 in -N) echo $$ > '${folder}/tunnel'; exec '${process.execPath}' '${relay}' "$@" ;; esac
exec env -i HOME='${home}' PATH=/usr/bin:/bin PENGBY_HOME='${home}' PENGBY_DATA_DIR='${folder}/data' PENGBY_TEST_PROVIDER=1 PENGBY_TELEMETRY=0 PENGBY_SCHEDULE_SKIP_INSTALL=1 \\
  sh -c "$(sed -e 's#/usr/local/bin#/nowhere#g' -e 's#/opt/homebrew/bin#/nowhere#g' -e 's#/Applications/Pengby.app#/nowhere#g')"
`,
  );
  return {
    ssh,
    home,
    /** Puts `pengby` on the other computer. */
    install: () => program(join(home, ".local/bin/pengby"), `#!/bin/sh\nexec '${pengby}' "$@"\n`),
  };
}

/** A stand-in for GitHub's `gh`: `pull` is what it says of the branch of the same name. */
export function fakeGh(folder: string, branch: string, pull: Record<string, unknown>) {
  const answer = join(folder, "pull.json");
  writeFileSync(answer, JSON.stringify(pull));
  const gh = join(folder, "gh");
  program(
    gh,
    `#!/bin/sh
case "$1 $2" in
  "pr list") echo '[]' ;;
  "pr view")
    now=$(git symbolic-ref --short HEAD)
    [ "$now" = '${branch}' ] && exec cat '${answer}'
    echo "no pull requests found for branch \\"$now\\"" >&2; exit 1 ;;
  *) exit 1 ;;
esac
`,
  );
  return gh;
}
