const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const HMUX_OPAQUE_ID = /^[A-Za-z0-9._:+-]{1,256}$/;
const PROVIDER_CONVERSATION_REF = /^[A-Za-z0-9._:/-]{1,160}$/;
const WIRE_TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,511}$/;
// Lower-case names people choose: agent, worktree and project names.
const SLUG = /^[a-z0-9](?:[a-z0-9._-]{0,62}[a-z0-9])?$/;
/** That grammar in words, for a refusal or a help text to end a sentence with. */
export const DURE_SLUG_RULE = "1 to 64 lowercase letters, digits, dots, underscores or hyphens, beginning and ending with a letter or digit";
// Backend profile IDs use the slug grammar today but are their own identity.
const BACKEND_PROFILE_ID = SLUG;
// An SSH Host ID as the app makes them (src-tauri ssh/accepted.rs
// `valid_host_id`): one registered from an SSH config alias carries the alias
// in hex, and aliases run to 512 bytes. Never one that reads as an option.
const SSH_HOST_ID = /^[A-Za-z0-9_][A-Za-z0-9_-]{0,2047}$/;

export function isDureDomainIdV1(value) {
  return typeof value === "string" && DOMAIN_ID.test(value);
}

/** Hmux's opaque identities include session IDs, workspace IDs, runner
 * and host identities, terminal epochs and conversation IDs. */
export function isHmuxOpaqueId(value) {
  return typeof value === "string" && HMUX_OPAQUE_ID.test(value);
}

/** Provider references may start with punctuation and contain path segments. */
export function isDureProviderConversationRefV1(value) {
  return typeof value === "string" && PROVIDER_CONVERSATION_REF.test(value);
}

export function isDureWireTokenV1(value) {
  return typeof value === "string" && WIRE_TOKEN.test(value);
}

export function isDureSlugV1(value) {
  return typeof value === "string" && SLUG.test(value);
}

export function isDureBackendProfileIdV1(value) {
  return typeof value === "string" && BACKEND_PROFILE_ID.test(value);
}

export function isDureSshHostIdV1(value) {
  return typeof value === "string" && SSH_HOST_ID.test(value);
}
