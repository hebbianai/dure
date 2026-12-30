import { existsSync } from "node:fs";
import { win32 } from "node:path";

/**
 * The fixed `ssh -o` options every backend profile connection runs with, in
 * the order passed. The app's backend client passes the same ones
 * (crates/dure-app/backend-client/testdata/profile-ssh-options.json). The
 * connection runs under `-F /dev/null`, so these are the whole configuration
 * apart from the profile's own port, user, timeout, known hosts file and key.
 */
export const PROFILE_SSH_OPTIONS = Object.freeze([
  "BatchMode=yes",
  "StrictHostKeyChecking=yes",
  "GlobalKnownHostsFile=/dev/null",
  // Only the profile's own file vouches for the host key, and nothing is
  // written to it: no DNS record, no address check, no keys the server offers
  // later. With `-F /dev/null` no KnownHostsCommand or GSSAPI key exchange can
  // be configured either.
  "VerifyHostKeyDNS=no",
  "CheckHostIP=no",
  "UpdateHostKeys=no",
  "PasswordAuthentication=no",
  "KbdInteractiveAuthentication=no",
  "GSSAPIAuthentication=no",
  "HostbasedAuthentication=no",
  "PreferredAuthentications=publickey",
  "PubkeyAuthentication=yes",
  "NumberOfPasswordPrompts=0",
  "ConnectionAttempts=1",
  "ClearAllForwardings=yes",
  "PermitLocalCommand=no",
  "LogLevel=ERROR",
  // A link that went quiet (a laptop's sleep, a NAT that forgot it) ends about
  // a minute after the server last answered, once three keepalives 15 s apart
  // went unanswered, rather than holding a request, such as a backend
  // install, until its deadline.
  "ServerAliveInterval=15",
  "ServerAliveCountMax=3",
]);

/**
 * The `ssh` a backend profile connects with. On Windows it is the system's
 * own, by its full path, whatever PATH names first: it is the one that knows
 * Windows' key agent, and it refuses a private key that other accounts can
 * open. Null where that optional part of Windows is missing.
 */
export function profileSshProgram({
  platform = process.platform,
  systemRoot = process.env.SystemRoot,
  exists = existsSync,
} = {}) {
  if (platform !== "win32") return "ssh";
  const program = win32.join(systemRoot || "C:\\Windows", "System32", "OpenSSH", "ssh.exe");
  return exists(program) ? program : null;
}

/**
 * `path` as the value of an ssh option that names a file. ssh splits such a
 * value at spaces and expands `%` and `${…}` in it. Unix paths reach it under
 * plain names of Dure's own (`pinBackendSshMaterial`). A Windows path is
 * quoted, with `/` and each `%` doubled; null for one that ssh would read as
 * another, since nothing escapes `${`.
 */
export function sshOptionPath(path, platform = process.platform) {
  if (platform !== "win32") return path;
  return path.includes("${") || path.includes('"')
    ? null
    : `"${path.replaceAll("\\", "/").replaceAll("%", "%%")}"`;
}

/**
 * The known_hosts name a profile's pinned keys are filed under: the address
 * it was saved with, bracketed with its port unless that is 22. A profile
 * that follows an SSH config alias names this address too and takes only the
 * way there from the alias, so the same pins still decide.
 */
export function profileKnownHostsName(host, port) {
  const name = host.toLowerCase();
  return port === 22 ? name : `[${name}]:${port}`;
}

/**
 * The bytes of a profile's pinned copy of host keys: one
 * `<name> <type> <blob>` line per key, in the order given. The app writes
 * the same bytes (crates/dure-app/backend-client/src/pinned_keys.rs, held to
 * these by testdata/profile-pins.json), and this computer's backend seals
 * their digest into each consent for a remote backend's messages.
 */
export function pinnedCopy(name, keys) {
  return keys.map(({ keyType, blob }) => `${name} ${keyType} ${blob}\n`).join("");
}

/** The lines of a copy's bytes that pin something a connection could trust, in
 * words: any but a blank one, a comment, or a key marked `@revoked`. A key
 * Dure stops trusting stays in a copy as a comment naming it (#2232). */
function pinningLines(source) {
  return Buffer.from(source)
    .toString("utf8")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "" && !line.startsWith("#"))
    .map((line) => line.split(/\s+/))
    .filter(([first]) => first !== "@revoked");
}

/** How many lines of a copy's bytes pin something a connection could trust. */
export function pinnedKeyCount(source) {
  return pinningLines(source).length;
}

/** The host keys a copy's bytes pin, in one order whatever theirs is, or null
 * where a line isn't as `pinnedCopy` writes it, such as a certificate
 * authority: a server could then prove a key that isn't named. */
export function pinnedHostKeys(source) {
  const lines = pinningLines(source);
  return lines.every((line) => line.length === 3 && !/^[@|*]/.test(line[0]))
    ? [...new Set(lines.map(([, keyType, blob]) => `${keyType} ${blob}`))].sort()
    : null;
}

/** Whether a copy's bytes pin anything a connection could trust. */
export function pinsAKey(source) {
  return pinnedKeyCount(source) > 0;
}
