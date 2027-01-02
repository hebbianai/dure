// The one error a backend request fails with, and the words each code says.
// Its own module so that the steps of a request each can throw it without
// importing the whole transport.

import { normalizeBackgroundWork } from "./background-work-summary.mjs";
import { accountFolderSentence, firstSetupLogin } from "./contracts/account-preparation-check.mjs";
import { moveBackgroundDetails } from "./contracts/move-background-details.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { sharingRefusalSentence } from "./contracts/conversation-sharing-refusal.mjs";
import { privateFinding } from "./contracts/start-place.mjs";
import { heldWake } from "./contracts/conversation-writer-reasons.mjs";

export const GIT_FOR_WINDOWS_MISSING = "Git for Windows is missing, so install it to run this command.";

const MAX_TOKEN_LENGTH = 128;
const TOKEN = /^[a-z0-9](?:[a-z0-9._:-]{0,126}[a-z0-9])?$/;

/** A capability, requirement or reason code a refusal may name. */
export function validTransportToken(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_TOKEN_LENGTH &&
    TOKEN.test(value)
  );
}

const MESSAGES = Object.freeze({
  backend_transport_aborted: "the backend request was aborted",
  backend_transport_backend_mismatch:
    "the backend identity does not match the selected profile",
  backend_transport_backend_stale:
    "the backend handshake is older than the allowed freshness window",
  backend_transport_capability_missing:
    "the backend does not provide a required capability",
  backend_transport_endpoint_unsupported:
    "the backend endpoint is not supported by this transport",
  backend_transport_generation_mismatch:
    "the backend this profile pins was replaced on its host",
  backend_transport_host_key_not_pinned:
    "this backend profile pins no host key, so Dure won't connect to it",
  backend_transport_invalid_request: "the backend request is invalid",
  backend_transport_jump_host_untrusted:
    "a jump host on the route this backend profile follows isn't trusted yet",
  backend_transport_malformed_response: "the backend response is malformed",
  backend_transport_other_rights:
    "only one of the Dure backend and this command runs as administrator or in a sandbox; start both the same way",
  backend_transport_output_limit:
    "the backend response exceeded its byte bound",
  backend_transport_peer_untrusted: "the local backend peer is not trusted",
  backend_transport_profile_capability_missing:
    "the selected backend profile does not declare a required capability",
  backend_transport_protocol_incompatible:
    "the backend protocol is incompatible with the selected profile",
  backend_transport_reference_unavailable:
    "the backend transport reference could not be resolved",
  backend_transport_remote_error: "the backend rejected the request",
  backend_transport_ssh_failed: "the SSH backend transport failed",
  backend_transport_ssh_missing:
    "Windows' OpenSSH Client is missing; add it in Settings > System > Optional features, then try again",
  backend_transport_ssh_route_failed:
    "the route of the SSH config alias this backend profile follows didn't reach the server",
  backend_transport_ssh_route_refused:
    "the SSH config alias this backend profile follows no longer leads where its Host was saved",
  backend_transport_ssh_route_unresolved:
    "the route of the SSH config alias this backend profile follows can't be resolved",
  backend_transport_ssh_route_unsupported:
    "this Dure's Hmux can't follow the SSH config route this backend profile takes; update Dure",
  backend_transport_ssh_route_windows:
    "Dure on Windows can't follow an SSH config alias yet; save this Host with the server's own address",
  backend_transport_ssh_unavailable: "the SSH executable is unavailable",
  backend_transport_timeout: "the backend request exceeded its deadline",
  backend_transport_trust_outside_home:
    "a file that says which server is the right one is outside Dure's own folder, so Dure on Windows doesn't use it (`dure profiles add <ID> --host <SSH host ID>` saves it there)",
  backend_transport_unavailable: "the backend endpoint is unavailable",
});

const RELEASE = /^\d{1,9}\.\d{1,9}\.\d{1,9}$/;

/** A backend's wait for the older one it replaced: its length `waitedMs`, that
 * one's `release` when it is known, and the code of its `refusal` when it
 * refused to stop; null for anything else. */
export function parseWaitsForPrevious(value) {
  if (!Number.isSafeInteger(value?.waitedMs) || value.waitedMs < 0) return null;
  return {
    waitedMs: value.waitedMs,
    ...(RELEASE.test(value.release ?? "") ? { release: value.release } : {}),
    ...(validTransportToken(value.refusal) ? { refusal: value.refusal } : {}),
  };
}

/** What waits at the bound that made a backend refuse a message for a computer:
 * which `limit`, how many, since when, and when that computer last read that
 * backend, if it says; null for anything else (#4288). */
function parseOutboxFull(value) {
  const time = (at) => Number.isSafeInteger(at) && at >= 0;
  if (!["recipient", "computer", "sender"].includes(value?.limit) || !Number.isSafeInteger(value.count) ||
      value.count < 1 || !time(value.oldestCreatedAtMs)) return null;
  return {
    limit: value.limit, count: value.count, oldestCreatedAtMs: value.oldestCreatedAtMs,
    ...(time(value.computerLastReadAtMs) ? { computerLastReadAtMs: value.computerLastReadAtMs } : {}),
  };
}

/** Why the backend behind `profile` can't change anything, and what shows it. */
export function waitsForPreviousSentence({ transport }, { waitedMs, release }) {
  const server = transport?.kind === "ssh" ? transport.alias ?? transport.host : null;
  const minutes = Math.floor(waitedMs / 60_000);
  const waited = minutes < 120 ? `${minutes} min` : `${Math.floor(minutes / 60)} h`;
  return `The new Dure backend${server === null ? "" : ` on ${server}`} has been waiting ${waited} ` +
    `for the older one${release ? ` (Dure ${release})` : ""} to end. ` +
    "Until then it can't change anything, such as start an agent. " +
    `To see why, run${server === null ? "" : ` this on ${server}`}: dure backend previous`;
}

// The managed integration document, relative to the execution host's Dure home.
const INTEGRATION_FILE =
  /^(?:channels\/[a-z0-9-]{1,64}\/)?managed-provider-integrations-v1\.json$/;

export function validIntegrationFile(value) {
  return typeof value === "string" && INTEGRATION_FILE.test(value);
}

// The file that made the backend leave a provider out: the person's Codex
// config, or one of Dure's own relative to the execution host's Dure home.
const INTEGRATION_FAULT_FILE =
  /^(?:~\/\.codex\/config\.toml|(?:channels\/[a-z0-9-]{1,64}\/)?managed-[a-z0-9.-]{1,120}(?:\/managed-[a-z0-9.-]{1,120})?)$/;

/** That file and what is wrong with it, or null for anything else. */
export function parseIntegrationFault(value) {
  return typeof value?.file === "string" && INTEGRATION_FAULT_FILE.test(value.file) && validTransportToken(value.problem)
    ? { file: value.file, problem: value.problem }
    : null;
}

/** A refused managed integration names its unmet requirement and document, and
 * the file that made the backend leave the provider out. */
export function integrationRefusalDetails(details) {
  const integrationFault = parseIntegrationFault(details?.integrationFault);
  return {
    ...(validTransportToken(details?.requirement) ? { requirement: details.requirement } : {}),
    ...(validIntegrationFile(details?.integrationFile)
      ? { integrationFile: details.integrationFile }
      : {}),
    ...(integrationFault ? { integrationFault } : {}),
  };
}

/** A provider's failure as the CLI says it: its code, then its own sentence,
 * as the app's Chat shows them. Control characters become spaces, so the
 * provider's words can't steer the terminal. */
export function providerFailureText(code, detail) {
  return [code, detail].filter(Boolean).join(": ").replace(/\p{Cc}+/gu, " ");
}

const PROVIDER_FAILED = "agent_conversation_provider_failed";

/** Why a Chat's provider failed a command the backend refused (#2653). */
function providerFailure({ code, message, details }) {
  const providerCode = details?.providerCode;
  if (code !== PROVIDER_FAILED || !validTransportToken(providerCode)) return undefined;
  // The backend says `provider command <code>: <the provider's sentence>`.
  const prefix = `provider command ${providerCode}: `;
  const sentence = message.startsWith(prefix) ? message.slice(prefix.length) : "";
  return { providerCode, remoteMessage: providerFailureText(providerCode, sentence) };
}

// Refused environment recipe identifiers and field paths: names and paths only,
// never recipe values or secrets (#2267).
const ENVIRONMENT_RECIPE_ID = /^[A-Za-z0-9._-]{1,160}$/;
const ENVIRONMENT_RECIPE_FIELD = /^[A-Za-z0-9._\[\]-]{1,256}$/;

export function environmentRecipeRefusalDetails(details) {
  return {
    ...(typeof details?.recipe === "string" && ENVIRONMENT_RECIPE_ID.test(details.recipe)
      ? { recipe: details.recipe }
      : {}),
    ...(typeof details?.field === "string" && ENVIRONMENT_RECIPE_FIELD.test(details.field)
      ? { field: details.field }
      : {}),
  };
}

function safeShortLabel(value) {
  return typeof value === "string" && value.length <= 160 && !/[\u0000-\u001f\u007f]/.test(value);
}

function parseQueueWaitReason(reason) {
  if (!reason || typeof reason !== "object" || Array.isArray(reason) || !validTransportToken(reason.kind)) {
    return undefined;
  }
  return {
    kind: reason.kind,
    ...(validTransportToken(reason.providerId) ? { providerId: reason.providerId } : {}),
    ...(safeShortLabel(reason.accountName) ? { accountName: reason.accountName } : {}),
    ...(Number.isSafeInteger(reason.resetsAtMs) ? { resetsAtMs: reason.resetsAtMs } : {}),
    ...(safeShortLabel(reason.model) ? { model: reason.model } : {}),
    ...(typeof reason.trustRequired === "boolean" ? { trustRequired: reason.trustRequired } : {}),
    ...(validTransportToken(reason.code) ? { code: reason.code } : {}),
    ...(Number.isSafeInteger(reason.workingAgents) ? { workingAgents: reason.workingAgents } : {}),
    ...(Number.isSafeInteger(reason.maxWorking) ? { maxWorking: reason.maxWorking } : {}),
    ...(typeof reason.loadCritical === "boolean" ? { loadCritical: reason.loadCritical } : {}),
    ...(typeof reason.memoryCritical === "boolean" ? { memoryCritical: reason.memoryCritical } : {}),
  };
}

function moveRefusal({ code, details }) {
  if (!isDureDomainIdV1(details?.workerId)) return {};
  const { workerId, workerName, parentId, parentName, host } = details;
  const label = (name) => typeof name === "string" && name.trim() && /^[^\p{C}]{1,256}$/u.test(name);
  const worker = label(workerName) && workerName !== workerId ? workerName : undefined;
  if (code === "agent_manager_client_link" && worker) return { worker, ...(label(host) ? { host } : {}) };
  const parent = isDureDomainIdV1(parentId) && label(parentName) && parentName !== parentId ? parentName : undefined;
  if (code === "agent_manager_start_gone" && worker) return parent ? { worker, parent } : { worker };
  if (!isDureDomainIdV1(parentId)) return {};
  if (code === "agent_manager_not_parent") return {
    parent: parent ? `${parent} (${parentId})` : parentId,
    worker: worker ? `${worker} (${workerId})` : workerId,
  };
  return worker && parent && code === "agent_manager_steer_pending"
    ? { worker, parent } : {};
}

/** Keep the same reason fields when reading a refusal and reporting it as JSON. */
export function refusalReasonDetails(details) {
  const { reasonCode, reasonCheck, accountId, alternative, reasonLogin, keptCause, pendingCheck } = details ?? {};
  return {
    ...(Array.isArray(details?.findings) ? { findings: details.findings.slice(0, 20)
      .filter((finding) => finding && privateFinding(finding)).map(({ kind, line }) => ({ kind, line })) } : {}),
    ...(validTransportToken(reasonCode) ? { reasonCode } : {}),
    // The check of an account's folder a refused login failed, beside the
    // code: a reader words only a check it knows (#2662).
    ...(validTransportToken(reasonCheck) ? { reasonCheck } : {}),
    // The registered account whose folder failed a launch check (#5218).
    ...(isDureDomainIdV1(accountId) ? { accountId } : {}),
    // Another registered account with room offered beside an occupied-folder
    // refusal (#3530). Account referenceIds use the domain-ID grammar.
    ...(isDureDomainIdV1(alternative) ? { alternative } : {}),
    // The login a kept source's reason is about, when it isn't the
    // session's own: the codes are the same for both (#2662).
    ...(validTransportToken(reasonLogin) ? { reasonLogin } : {}),
    // What kept a session no reason explains, for a report: nothing to act
    // on, so a reader words the refusal as it does without one (#4040).
    ...(validTransportToken(keptCause) ? { keptCause } : {}),
    // The check a change the backend already admitted waits on (#2662).
    ...(validTransportToken(pendingCheck) ? { pendingCheck } : {}),
  };
}

/** What the CLI keeps of the refusal `error` that the backend behind `profile`
 * answered with. The transport has checked its shape and its disposition. */
export function remoteRefusalDetails(profile, error, readProviderRefusal) {
  const { disposition, throughProfileId, queueId } = error.details ?? {};
  const provider = providerFailure(error);
  const held = heldWake(error.details, profile?.id);
  // Remote text stays private but for sentences a reviewed contract reads.
  const remoteMessage = error.code === "environment_git_for_windows_missing" ? GIT_FOR_WINDOWS_MISSING
    : error.code === "project_accounts_not_allowed" && /^[^\p{C}]+ is kept for [^\p{C}]+\.$/u.test(error.message)
      ? error.message
    : held && held.code === error.code ? held.message
    : firstSetupRefusal(error) ?? sharingRefusalSentence(error) ?? accountFolderSentence(error) ?? provider?.remoteMessage;
  const backgroundWork = normalizeBackgroundWork(error.details?.backgroundWork);
  const waits = parseWaitsForPrevious(error.details?.waitsForPrevious);
  const outboxFull = parseOutboxFull(error.details?.outboxFull);
  const waitReason = parseQueueWaitReason(error.details?.waitReason);
  return {
    code: error.code,
    ...moveRefusal(error),
    ...(waits ? { waitsForPrevious: waits, nextStep: waitsForPreviousSentence(profile, waits) } : {}),
    ...(disposition ? { disposition } : {}),
    ...refusalReasonDetails(error.details),
    // What a refused project move names for `claude stop` (#3893).
    ...moveBackgroundDetails(error.details),
    ...(error.code === "agent_spawn_no_provider_room" ? readProviderRefusal?.(error.details) : {}),
    ...(provider ? { providerCode: provider.providerCode } : {}),
    ...integrationRefusalDetails(error.details),
    ...environmentRecipeRefusalDetails(error.details),
    ...(remoteMessage ? { remoteMessage } : {}),
    ...(held?.holder && held.code === error.code ? { conversationHolderSessionId: held.sessionId, conversationHolder: held.holder } : {}),
    // Who else can sign in to a Windows computer whose folder was refused.
    ...(error.code === "backend_project_root_writable_by_others" && error.details?.otherAccount &&
      safeShortLabel(error.details.otherAccount) ? { otherAccount: error.details.otherAccount } : {}),
    ...(backgroundWork ? { backgroundWork } : {}),
    // When the usage limit a resting agent waits for resets (#3928).
    ...(Number.isSafeInteger(error.details?.limitResetsAtMs) ? { limitResetsAtMs: error.details.limitResetsAtMs } : {}),
    ...(outboxFull ? { outboxFull } : {}),
    // Why a queued start could not launch immediately (#4858).
    ...(validTransportToken(queueId) ? { queueId } : {}),
    ...(waitReason ? { waitReason } : {}),
    // The profile a consent refused for another of its backend's is on through.
    ...(validTransportToken(throughProfileId) ? { throughProfileId } : {}),
  };
}

export class BackendTransportError extends Error {
  constructor(code, options = {}) {
    super(transportErrorMessage(code, options.details), options);
    this.code = code;
    this.details = options.details;
    this.name = "BackendTransportError";
  }
}

/** A refusal of a file Dure trusts a server by that says what to do: where the
 * file must be, or who can open the Dure home. */
export const saysWhatToDo = (error) =>
  error?.code === "backend_transport_trust_outside_home" || String(error?.code).startsWith("dure_root_");

/** The code of the backend's own refusal, when `error` is the backend
 * answering a request with one; undefined for every other failure. */
export function backendRefusalCode(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_remote_error"
    ? error.details?.code
    : undefined;
}

/** A refusal over one capability names it, so text output says what JSON
 * output does. Besides a capability token, only what the CLI itself dialled
 * and how ssh ended are named, never ssh's own output. A next step the CLI
 * knows comes last, so the reason is read first. */
function transportErrorMessage(code, details) {
  const message = MESSAGES[code] ?? "backend transport operation failed";
  const stated = validTransportToken(details?.capability)
    ? `${message} (${details.capability})`
    : typeof details?.context === "string"
      ? `${message}: ${details.context}`
      : message;
  if (code === "backend_transport_ssh_route_refused") {
    return `${stated}. Restore the SSH alias and run dure profiles test ID. ` +
      "If the move was intentional, verify the new host in the app and create a new profile with " +
      "dure profiles add NEW_ID --host APP_SSH_HOST_ID.";
  }
  return typeof details?.nextStep === "string" ? `${stated}. ${details.nextStep}` : stated;
}

function firstSetupRefusal({ code, details }) {
  if (code !== "antigravity_first_setup_open") return;
  const login = firstSetupLogin(details ?? {}) ?? (validTransportToken(details?.accountId) ? details.accountId : "the default account");
  const reason = "Antigravity's first setup is still open for " + login + ".";
  return details?.unchanged
    ? "Nothing changed. " + reason + " Start an agent on it without a task and answer its questions in its terminal. Then try again."
    : reason + " Start this one as a Chat (--runtime chat).";
}

/** Null for a backend that gave no answer, which a later try can still get.
 * One that refuses this command's rights runs, and only the person can start
 * both the same way, so that error goes on to them. */
export function noAnswer(error) {
  if (error?.code === "backend_transport_other_rights") throw error;
  return null;
}
