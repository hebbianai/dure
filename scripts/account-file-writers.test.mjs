import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");

/** A file of a provider's settings or sign-in, or the CLI's way to them. */
const NAMES =
  /auth\.json|\.credentials\.json|config\.toml|hooks\.json|\.claude\.json|settings\.json|CREDENTIAL_FILE|orchestration-integration-target\.mjs|checkpoint-hook\.mjs/u;
/** Anything that can put new content where a file stands. */
const WRITES =
  /fs::(?:rename|write|copy|hard_link)\(|File::create\(|truncate\(true\)|\breplace_file\(|replace_keeping_access\(|write_local(?:_from)?\(|write_owner_only_file\(|private_record::(?:replace|replace_bytes|write|write_bytes)\(|(?<!self)\.persist\(|\b(?:writeFileSync|renameSync|copyFileSync|writeFileAtomic|writeWhole|writeFile|rename|copyFile)\(/u;
const TESTS = /tests?(?:\.rs|\.mjs|\/|_)|fixture|_smoke|\/examples\/|\/benches\/|test_support/u;
const TEST_MODULE = /^#\[cfg\((?:all\()?test[^\n]*\n(?:#\[[^\n]*\n)*(?:pub(?:\([a-z]+\))? )?mod \w+ \{[\s\S]*?^\}$/gmu;

/**
 * Every source file that writes directly and can reach a provider's settings or
 * sign-in, and why a file that others may change doesn't pass for the person's
 * own there (#1954). On Windows a file that is moved keeps the access of the
 * folder it comes from, and a new file in its place hides that.
 */
const WRITERS = [
  // The crate's one way to replace a file. Each caller says whether anything of
  // the old one goes on, and then it asks who may change that. The others keep
  // the old file as a copy and put it back.
  "crates/dure-app/provider-profile/src/lib.rs",
  // Only where no file is yet.
  "crates/dure-app/provider-profile/src/antigravity_trust.rs",
  "crates/dure-app/provider-profile/src/claude_memory.rs",
  "crates/dure-app/provider-profile/src/trust_file.rs",
  // Copies Dure keeps, and folders that are set aside.
  "crates/dure-app/provider-profile/src/kept_settings.rs",
  "crates/dure-app/provider-profile/src/regenerated_copy.rs",
  // Conversations and their index, which hold no settings.
  "crates/dure-app/provider-profile/src/codex_session_index.rs",
  "crates/dure-app/provider-profile/src/conversation_files.rs",
  "crates/dure-app/provider-profile/src/conversation_sharing.rs",
  "crates/dure-app/provider-profile/src/overlay_topology.rs",
  // Dure's own files, in folders of its own.
  "crates/dure-app/control-plane/src/gemini_extension.rs",
  "crates/dure-app/provider-profile/src/platform/unix.rs",
  "crates/dure-app/provider-profile/src/project_accounts.rs",
  "crates/dure-app/provider-profile/src/usage_check/collector.rs",
  "crates/dure-app/provider-runtime/src/provider_extension/backend_integration.rs",
  "src-tauri/src/managed_hooks.rs",
  "src-tauri/src/managed_hooks/claude.rs",
  "src-tauri/src/plugin_catalog.rs",
  "cli/lib/backend-remove-here.mjs",
  "cli/lib/tracked-message.mjs",
  // A new sign-in, which takes nothing over from the one before.
  "crates/dure-app/provider-runtime/src/provider_sign_in/staging.rs",
  "cli/lib/accounts-login.mjs",
  // `require_replaceable` asks right before.
  "src-tauri/src/codex_trust.rs",
  // `refuseSettingsOthersMayChange` asks before the first write into the
  // person's own settings. What an install for a project writes is the project's.
  "cli/lib/orchestration-integration.mjs",
  "cli/lib/orchestration-integration-remote.mjs",
  // These write into the file itself, or keep its access list.
  "cli/lib/orchestration-integration-removal.mjs",
  "cli/dure.mjs",
  "src-tauri/src/claude_collector.rs",
];

function writers() {
  const files = execFileSync("git", ["ls-files", "crates/dure-app", "src-tauri/src", "cli"], { cwd: ROOT, encoding: "utf8" })
    .split("\n")
    .filter((file) => /\.(?:rs|mjs)$/u.test(file) && !TESTS.test(file));
  return files.filter((file) => {
    const text = readFileSync(resolve(ROOT, file), "utf8");
    if (!file.includes("provider-profile/src/") && !NAMES.test(text)) return false;
    return text
      .replace(TEST_MODULE, "")
      .split("\n")
      .some((line) => WRITES.test(line) && !/^\s*(?:\/\/|\*|import\b)|\b(?:fn|function) /u.test(line));
  });
}

describe("writers of providers' settings and sign-ins", () => {
  it("are all on the list", () => {
    expect(
      writers().sort(),
      "A source file writes directly and can reach a provider's file. Replace that through `atomic_replace_regular_file` " +
        "of dure-provider-profile, which refuses on Windows what other accounts may change. Where that isn't " +
        "possible, ask the same question right before the write, test it with a file moved in from a shared " +
        "folder (moved_file_tests.rs), and add the file here with the reason.",
    ).toEqual([...WRITERS].sort());
  });
});
