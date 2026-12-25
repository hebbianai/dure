// Main's Windows test target does not compile: three tests written for Unix
// are built on Windows too. This leaves them out, in this throwaway run only,
// so that the tests of the changed modules can run. Not for main.
import { readFileSync, writeFileSync } from "node:fs";

const changes = [
  [
    "src-tauri/src/ssh/host_location.rs",
    "#[cfg(test)]\nmod tests {\n    use super::*;\n    use std::os::unix::fs::{symlink, PermissionsExt};",
    "#[cfg(all(test, unix))]\nmod tests {\n    use super::*;\n    use std::os::unix::fs::{symlink, PermissionsExt};",
  ],
  [
    "src-tauri/src/team/join_record_tests.rs",
    "    answered as answer_frame, client, member, opens, saves_fail, Member, TestHost,\n};",
    "    answered as answer_frame, client, member, opens, Member, TestHost,\n};\n#[cfg(unix)]\nuse super::super::test_host::saves_fail;",
  ],
  [
    "src-tauri/src/app_channel.rs",
    "    #[test]\n    fn stable_channel_rejects_a_file_without_replacing_it() {",
    "    #[cfg(unix)]\n    #[test]\n    fn stable_channel_rejects_a_file_without_replacing_it() {",
  ],
];
for (const [file, from, to] of changes) {
  const text = readFileSync(file, "utf8");
  const windowsLines = text.includes("\r\n");
  const plain = text.replaceAll("\r\n", "\n");
  if (!plain.includes(from)) throw new Error("not found in " + file + ": " + from.split("\n")[0]);
  const changed = plain.replace(from, () => to);
  writeFileSync(file, windowsLines ? changed.replaceAll("\n", "\r\n") : changed);
  console.log("changed " + file);
}
