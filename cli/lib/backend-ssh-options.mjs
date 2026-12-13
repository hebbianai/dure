/**
 * The fixed `ssh -o` options every backend profile connection runs with, in
 * the order passed. The connection runs under `-F /dev/null`, so these are the
 * whole configuration apart from the profile's own port, user, timeout, known
 * hosts file and key.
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
]);
