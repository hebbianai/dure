// What `ssh` takes as one host name, as the app's own alias check has it
// (hmux-ssh-transport `validate_word`): a bounded word that is not an
// option, with no white space, control character, or character that a shell
// or OpenSSH would act on. U+FFFD stands for bytes that were not UTF-8.
const MAX_HOST_WORD_BYTES = 512;
const HOST_WORD_REFUSED = /[\p{White_Space}\p{Cc}\uFFFD'`"$\\;&<>|(){}]/u;

/** An `ssh -G` answer is a few kilobytes. */
export const MAX_SSH_CONFIG_ANSWER_BYTES = 256 * 1024;

export function isSshHostWord(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    Buffer.byteLength(value, "utf8") <= MAX_HOST_WORD_BYTES &&
    !value.startsWith("-") &&
    !HOST_WORD_REFUSED.test(value)
  );
}

/** The argv that asks the person's SSH configuration about `alias`. It
 * prints the configuration and connects to nothing. */
export function sshConfigLookupArgv(sshCommand, alias) {
  return [sshCommand, "-G", "--", alias];
}

/** The `hostname` and `port` lines of an `ssh -G` answer, or null when it
 * has no usable pair. Nothing else of the configuration is taken. */
export function sshConfigAddressOf(answer) {
  let host;
  let port;
  for (const line of answer.split("\n")) {
    // Trimmed as Rust's `str::trim` does, which the app's reader uses.
    const [key, value, extra] = line.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "").split(" ");
    if (extra !== undefined) continue;
    if (key === "hostname") host = value;
    if (key === "port") port = /^[1-9][0-9]{0,4}$/.test(value ?? "") ? Number(value) : undefined;
  }
  return isSshHostWord(host) && port <= 65_535 ? { host, port } : null;
}
