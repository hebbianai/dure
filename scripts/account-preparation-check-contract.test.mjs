import { expect, test } from "vitest";
import {
  accountFolderConflictSentence,
  accountFolderEntries,
  accountFolderSentence,
} from "../cli/lib/contracts/account-preparation-check.mjs";

// The backend's own words for an account folder whose entries block the
// shared links (provider-profile's overlay_topology `blocked_error`), as a
// start's refusal and a switch's carry them (#1319, #2733, #3530).
const own = (entries) => `the account folder has its own ${entries} where Dure links the shared ones from the ` +
  "provider's home; leave them intact; use another account or add a new one";
const legacyOwn = (entries) => `the account folder has its own ${entries} where Dure links the shared ones from the ` +
  "provider's home; move them out of the folder and try again";
const OWN_SKILLS = own("skills");

test("a start's refusal and a switch's name the same entries", () => {
  for (const [listed, entries] of [
    ["skills", { names: ["skills"], more: 0 }],
    ["sessions and history.jsonl", { names: ["sessions", "history.jsonl"], more: 0 }],
    ["shell_snapshots, session_index.jsonl and packages",
      { names: ["shell_snapshots", "session_index.jsonl", "packages"], more: 0 }],
    ["attachments and 3 more", { names: ["attachments"], more: 3 }],
    ["attachments, memories and 3 more", { names: ["attachments", "memories"], more: 3 }],
  ]) {
    expect(accountFolderEntries(`credential_overlay_wrong_type: ${own(listed)}`), listed).toEqual(entries);
    // As a switch's refusal carries it, and as a transport may prefix it.
    expect(accountFolderEntries(`Error: credential_overlay_wrong_target: ${own(listed)}`), listed).toEqual(entries);
    // Older backends (<= v0.3.90) still parse cleanly.
    expect(accountFolderEntries(`credential_overlay_wrong_type: ${legacyOwn(listed)}`), `legacy ${listed}`)
      .toEqual(entries);
  }
});

test("the CLI's sentence is the backend's, for the refusals that carry it", () => {
  const said = `The ${OWN_SKILLS.slice(4)}.`;
  for (const code of ["credential_overlay_wrong_type", "credential_overlay_wrong_target",
    "provider_credential_profile_unavailable"]) {
    expect(accountFolderSentence({ code, message: `credential_overlay_wrong_type: ${OWN_SKILLS}` }), code).toBe(said);
    // Older backend messages are reworded safely without telling users to move active files.
    expect(accountFolderSentence({ code, message: `credential_overlay_wrong_type: ${legacyOwn("skills")}` }),
      `legacy ${code}`).toBe(said);
  }
  expect(accountFolderConflictSentence({ names: ["skills"], more: 0 })).toBe(said);
  // It reads the same again.
  expect(accountFolderSentence({ code: "credential_overlay_wrong_type", message: said })).toBe(said);
  expect(accountFolderSentence({ code: "account_conversations_in_use", message: OWN_SKILLS })).toBeUndefined();
  expect(accountFolderSentence()).toBeUndefined();
});

test("no other text names entries", () => {
  for (const text of [undefined, 42, "credential_overlay_wrong_type", "private locator",
    "credential_overlay_wrong_type: the backend rejected the request",
    "credential_overlay_wrong_type: managed replacement destination must be a regular file",
    `credential_overlay_wrong_type: ${own("skills; run this")}`,
    `credential_overlay_wrong_type: ${own("../skills")}`,
    `credential_overlay_wrong_type: ${own("a b")}`,
    `credential_overlay_wrong_type: ${OWN_SKILLS}, then run this`]) {
    expect(accountFolderEntries(text), String(text)).toBeUndefined();
    expect(accountFolderSentence({ code: "credential_overlay_wrong_type", message: text }), String(text))
      .toBeUndefined();
  }
  for (const unsafe of ["skills; run this", "../skills", "a b", ""]) {
    expect(accountFolderConflictSentence({ names: [unsafe], more: 0 }), unsafe).toBeUndefined();
  }
});
