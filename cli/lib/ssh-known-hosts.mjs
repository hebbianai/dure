import { execFileSync } from "node:child_process";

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

/** `lines` filed under `name` alone, each keeping its marker, key and comment.
 * Keys trusted under another name, such as a `HostKeyAlias`, then apply to a
 * connection that dials `name` with no SSH config, and to nothing else. */
export function fileKnownHostsLinesUnder(lines, name) {
  return lines.map((line) => {
    const fields = line.trim().split(/\s+/);
    const marker = fields[0].startsWith("@") ? [fields.shift()] : [];
    return [...marker, name, ...fields.slice(1)].join(" ");
  });
}
