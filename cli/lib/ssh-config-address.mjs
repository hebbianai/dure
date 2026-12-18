// What `ssh` takes as one host name, as the app's own alias check has it
// (hmux-ssh-transport `validate_word`): a bounded word that is not an
// option, with no white space, control character, or character that a shell
// or OpenSSH would act on. U+FFFD stands for bytes that were not UTF-8.
const MAX_HOST_WORD_BYTES = 512;
const HOST_WORD_REFUSED = /[\p{White_Space}\p{Cc}\uFFFD'`"$\\;&<>|(){}]/u;

export function isSshHostWord(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    Buffer.byteLength(value, "utf8") <= MAX_HOST_WORD_BYTES &&
    !value.startsWith("-") &&
    !HOST_WORD_REFUSED.test(value)
  );
}
