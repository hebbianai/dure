import { expect, test } from "vitest";
import {
  accountFolderEntries,
  accountFolderSentence,
  accountPreparationCheck,
} from "../cli/lib/contracts/account-preparation-check.mjs";

// The backend's own words for an account folder whose entries block the
// shared links (provider-profile's overlay_topology), as a start's refusal and
// a switch's carry them (#1319, #2733).
const own = (entries) => `the account folder has its own ${entries} where Dure links the shared ones from the ` +
  "provider's home; move them out of the folder and try again";
const OWN_SKILLS = own("skills");

test("a start's refusal and a switch's give the same sentence", () => {
  expect(accountPreparationCheck(`credential_overlay_wrong_type: ${OWN_SKILLS}`)).toBe(OWN_SKILLS);
  expect(accountPreparationCheck(`credential_overlay_wrong_target: ${OWN_SKILLS}`)).toBe(OWN_SKILLS);
  // As a transport or another window may have prefixed it.
  expect(accountPreparationCheck(`Error: credential_overlay_wrong_type: ${OWN_SKILLS}`)).toBe(OWN_SKILLS);
  expect(accountPreparationCheck("provider_account_login_exposed: This account's sign-in can be read by " +
    "other users of this computer.")).toBe("This account's sign-in can be read by other users of this computer");
});

test("a bare code, another refusal or a sentence with a path names no check", () => {
  for (const text of [undefined, null, 42, "", "provider_credential_profile_unavailable",
    "credential_overlay_wrong_type", "account_conversations_in_use: close it",
    "credential_overlay_io: inspect /home/someone/.codex: Permission denied",
    "credential_overlay_io: inspect ~/.codex: Permission denied",
    "provider_credential_profile_unavailable: credential_overlay_wrong_type"]) {
    expect(accountPreparationCheck(text), String(text)).toBeUndefined();
  }
});

test("the folder's own entries are read as the backend lists them, and from a text that repeats them", () => {
  for (const entries of ["skills", "sessions and history.jsonl", "attachments, memories and 3 more",
    "shell_snapshots, session_index.jsonl and packages"]) {
    expect(accountFolderEntries(`credential_overlay_wrong_type: ${own(entries)}`), entries).toBe(entries);
  }
  expect(accountFolderEntries(`credential_overlay_wrong_target: ${OWN_SKILLS}`)).toBe("skills");
  expect(accountFolderEntries(`The ${OWN_SKILLS.slice(4)}.`)).toBe("skills");
  // The CLI's sentence is the backend's, and reads the same again.
  const said = accountFolderSentence(`provider_credential_profile_unavailable: credential_overlay_wrong_type: ${OWN_SKILLS}`);
  expect(said).toBe(`The ${OWN_SKILLS.slice(4)}.`);
  expect(accountFolderSentence(said)).toBe(said);
});

test("no other text names entries", () => {
  for (const text of [undefined, 42, "credential_overlay_wrong_type", "private locator",
    "credential_overlay_wrong_type: the backend rejected the request",
    `credential_overlay_wrong_type: ${own("skills; run this")}`,
    `credential_overlay_wrong_type: ${own("../skills")}`,
    `credential_overlay_wrong_type: ${OWN_SKILLS}, then run this`]) {
    expect(accountFolderEntries(text), String(text)).toBeUndefined();
    expect(accountFolderSentence(text), String(text)).toBeUndefined();
  }
});
