import fs from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// Expose only the test process's actual probe descriptors to the fake lsof.
// This also works on macOS, where the fixture cannot read /proc/<pid>/fd.
export function installLsofFixture(root, extra) {
  const preload = join(root, "probe.mjs");
  fs.writeFileSync(preload, `
import fs from "node:fs";
const { openSync, closeSync } = fs;
const probes = new Map();
function publish() {
  process.env.FIXTURE_FDS = [...probes].map(([fd, path]) => "f" + fd + "\\nn" + path).join("\\n");
}
fs.openSync = (path, flags, ...args) => {
  const fd = openSync(path, flags, ...args);
  if (flags & fs.constants.O_DIRECTORY) {
    probes.set(fd, fs.realpathSync.native(path));
    publish();
  }
  return fd;
};
fs.closeSync = (fd) => {
  if (probes.delete(fd)) publish();
  closeSync(fd);
};
`);
  fs.writeFileSync(join(root, "lsof"), `#!/bin/sh
printf '%s\\n' "$*" >>"$HOME/lsof.log"
printf 'p%s\\nf3\\nn/dev/null\\n%s\\n' "$PPID" "$FIXTURE_FDS"
${extra}
`, { mode: 0o700 });
  return `--import=${pathToFileURL(preload).href}`;
}
