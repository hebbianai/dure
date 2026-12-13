import { execFileSync } from "./program-launch.mjs";

/** The name OpenSSH files the key of `host` under when it dials it at `port`
 * with no `HostKeyAlias`: the host in lowercase, with the port when it is not
 * 22. */
export function knownHostsName(host, port) {
  const name = host.toLowerCase();
  return port === 22 ? name : `[${name}]:${port}`;
}

/** The lines of the known_hosts file `file` that apply to `name`, as
 * `ssh-keygen -F` finds them: patterns, hashed names and markers included.
 * None when the file is missing or holds nothing for it. */
export function readKnownHostsLines(name, file) {
  let output;
  try {
    output = execFileSync("ssh-keygen", ["-F", name, "-f", file], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
  } catch {
    return [];
  }
  return output.split("\n").filter((line) => line && !line.startsWith("#"));
}

/** The lines found under the name `from`, filed under the name `to` alone,
 * each keeping its marker, key and comment. Keys trusted under another name,
 * such as a `HostKeyAlias`, then apply to a connection that dials `to` with no
 * SSH config, and to nothing else. A certificate authority vouches only for
 * the names its certificates list, which OpenSSH checks against the name it
 * looks the key up under, so its lines are kept only under that same name. */
export function fileKnownHostsLinesUnder(lines, { from, to }) {
  return lines.flatMap((line) => {
    const fields = line.trim().split(/\s+/);
    const marker = fields[0].startsWith("@") ? [fields.shift()] : [];
    if (marker[0] === "@cert-authority" && from !== to) return [];
    return [[...marker, to, ...fields.slice(1)].join(" ")];
  });
}
