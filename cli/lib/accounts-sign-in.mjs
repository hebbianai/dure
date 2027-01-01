// `dure accounts add`: sign a provider in on a backend's host (#1803).
//
// The backend owns the sign-in: it creates the account folder in its accounts
// root, runs the provider's own sign-in there and keeps it. This adapter starts
// it, shows the person the page and code it reads back, passes the code a page
// shows back to the provider, and registers the folder once the provider signed
// in. Only the page, the codes, the sign-in's state and the provider's own short
// lines cross to this computer; the login stays in the provider's own files on
// the host. Each start has an ID that every later request names, and a command
// that ends before the sign-in does cancels it, since nothing would register
// what it signs in; the backend cancels one no command reads any more.
import { join } from "node:path";
import { createInterface } from "node:readline";
import { REGISTER_OPERATION, signInByHand } from "./accounts-by-hand.mjs";
import { warnBeforeCodexAdd } from "./accounts-login.mjs";
import { appRootDirectory } from "./app-control-location.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendCapabilityUnsupported, backendRequestFailure } from "./backend-request-failure.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { validAnswer, validProfileDirectory, validSignIn } from "./contracts/provider-sign-in.mjs";
import { accountRows, onThisComputer, readRegisteredAccounts, SIGN_IN_CAPABILITY, SIGN_IN_PROVIDERS, wordList }
  from "./recovery-accounts.mjs";
import {
  CHANGEABLE_BY_OTHERS, MULTIPLE_ACCOUNTS_UNSUPPORTED, ONE_SIGN_IN_ON_WINDOWS, takeAccessAway,
} from "./spawn-credential-refusal.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";

const OPERATIONS = {
  start: "provider_credential_profile.sign_in.start",
  read: "provider_credential_profile.sign_in.read",
  answer: "provider_credential_profile.sign_in.answer",
  cancel: "provider_credential_profile.sign_in.cancel",
};
const FINISHED = new Set(["signed_in", "failed"]);
// A read waits on the backend for a change, well inside the request deadline.
const MAX_READ_WAIT_MS = 4_000;
const MIN_READ_INTERVAL_MS = 1_000;
// Reads that fail in a row before the command gives up, canceling the sign-in.
const MAX_READ_FAILURES = 3;
// How long a provider's word on a code sent with --code has to stand while it
// keeps running before the code counts as not taken: a provider may say it
// signed in a moment before it exits.
const CODE_VERDICT_MS = 5_000;

class SignInResponseError extends Error {
  constructor() {
    super("The backend returned an invalid sign-in.");
    this.failure = { code: "accounts_add_response_invalid", message: this.message };
  }
}

/** What a Windows backend means that refused a second account: this release may
 * know more of Windows than that backend does. */
export function oneSignInGuidance(providerId, profile) {
  return PROVIDERS[providerId]?.accountsOnWindows
    ? `Backend ${profile?.id} predates several ${providerId} accounts on Windows. ${backendUpdateAdvice(profile)}.`
    : ONE_SIGN_IN_ON_WINDOWS;
}

/** What a sign-in failure or a refused request means for the person, by code. */
export function signInGuidance(failure, { providerId, directory, signInId }, profile) {
  const backendId = profile?.id;
  const code = failure.remoteCode ?? failure.code;
  const name = directory?.slice(providerId.length + 1);
  const again = `dure accounts add ${providerId}${name ? ` --name ${name}` : ""} --backend ${backendId}`;
  const said = failure.message && failure.code !== "backend_transport_remote_error" ? ` ${failure.message}` : "";
  const capability = failure.capability ?? failure.details?.capability;
  // An update helps only with a provider this client's release signs in.
  const cannotSignIn = (command) => [
    SIGN_IN_PROVIDERS.includes(providerId)
      ? `Backend ${backendId} predates ${command}. ${backendUpdateAdvice(profile)}.`
      : `Backend ${backendId} can't sign ${providerId} in. dure accounts add signs in ` +
        `${wordList(SIGN_IN_PROVIDERS, "and")}.`,
    signInByHand({ providerId, directory }, profile),
  ].filter(Boolean).join("\n");
  switch (code) {
    case "backend_capability_unsupported":
    case "backend_transport_capability_missing":
    case "backend_transport_profile_capability_missing":
      if (capability !== SIGN_IN_CAPABILITY) return undefined;
      return cannotSignIn("dure accounts add");
    case "provider_sign_in_unsupported":
      return cannotSignIn(`dure accounts add ${providerId}`);
    case "provider_sign_in_busy":
      return `Backend ${backendId} already runs as many sign-ins as it allows. Finish one, then run ${again}`;
    case "provider_sign_in_not_found":
    case "provider_sign_in_not_waiting":
      return `No ${providerId} sign-in${signInId ? ` ${signInId}` : ""} on backend ${backendId} waits for a ` +
        `code. Start one: ${again}`;
    case "provider_sign_in_code_not_taken":
      return `${providerId} did not take that code:${said} The sign-in still waits; send the whole code the ` +
        `page shows: ${answerCommand({ providerId, signInId }, backendId)}`;
    case "provider_sign_in_name_conflict":
      return `Backend ${backendId} can't sign ${providerId} in as ${directory}.${said} Choose another --name.`;
    case "provider_sign_in_abandoned":
      return `The sign-in in ${directory} on backend ${backendId} stopped because no command followed it ` +
        `for a minute. For a new page, run ${again}`;
    case "provider_sign_in_unavailable":
      return `${providerId}'s sign-in couldn't start on backend ${backendId}.${said} Try again: ${again}`;
    case "provider_sign_in_refused":
      return `${providerId} did not sign in on backend ${backendId}.${said} For a new page, run ${again}`;
    case "provider_sign_in_expired":
      return `The sign-in expired before it was finished. For a new page, run ${again}`;
    case "provider_sign_in_canceled":
      return `The sign-in in ${directory} on backend ${backendId} was canceled.`;
    case "provider_credential_profile_unavailable":
      if (failure.message?.includes(CHANGEABLE_BY_OTHERS)) {
        return takeAccessAway(failure.message,
          { computer: `backend ${backendId}'s computer`, uses: `what ${directory} uses` });
      }
      if (failure.message?.includes(MULTIPLE_ACCOUNTS_UNSUPPORTED)) return oneSignInGuidance(providerId, profile);
      return `Folder ${directory} can't be signed in on backend ${backendId}.${said}`;
    case "provider_executable_not_found":
    case "provider_executable_not_executable":
    case "provider_executable_lookup_failed":
    case "provider_executable_path_missing":
      return `${providerId} can't run on backend ${backendId}'s host.${said}`;
    default:
      return undefined;
  }
}

/** The command that sends the code a page shows to the sign-in `signInId`. */
function answerCommand({ providerId, signInId }, backendId) {
  return `dure accounts add ${providerId} --sign-in ${signInId} --code CODE --backend ${backendId}`;
}

/** Who may act on the page: whoever started the sign-in, and nobody a link or
 * a code was passed to. */
function caution(signIn) {
  if (signIn.code) return "Enter the code only if you started this sign-in.";
  return signIn.asksForCode ? "Sign in and send the code back only if you started this sign-in." : undefined;
}

/** What the person has to do, as one block an agent can relay as it is. */
function personLines(signIn, target, { backendId, interactive, nowMs }) {
  const minutes = Math.max(1, Math.round((signIn.expiresAtMs - nowMs) / 60_000));
  const lines = [`To sign ${target.providerId} in on backend ${backendId}, open this page` +
    `${signIn.code ? " and enter the code" : " and sign in"}:`, `  ${signIn.url}`];
  if (signIn.code) lines.push(`  Code: ${signIn.code}`);
  if (signIn.asksForCode) {
    lines.push(interactive ? "Then paste the code the page shows here."
      : `Then send the code the page shows: ${answerCommand(target, backendId)}`);
  }
  const warning = caution(signIn);
  if (warning) lines.push(warning);
  if (signIn.notice) lines.push(`${target.providerId}: ${signIn.notice}`);
  lines.push(`The sign-in expires in ${minutes} minute${minutes === 1 ? "" : "s"}. Waiting for it…`);
  return lines;
}

function waitingRecord(signIn, target, backendId) {
  const warning = caution(signIn);
  return { schemaVersion: 1, kind: "dure.accounts.add", complete: false, stage: signIn.stage,
    backend: backendId, providerId: target.providerId, signInId: signIn.signInId,
    accountId: signIn.registeredAs ?? target.directory, url: signIn.url,
    ...(signIn.code ? { code: signIn.code } : {}), asksForCode: signIn.asksForCode,
    ...(signIn.asksForCode ? { answerCommand: answerCommand(target, backendId) } : {}),
    ...(warning ? { caution: warning } : {}),
    ...(signIn.notice ? { notice: signIn.notice } : {}),
    expiresAt: new Date(signIn.expiresAtMs).toISOString() };
}

/** Reads the code a page shows from this terminal, or undefined when no
 * person types here. */
export function terminalCodeReader({ input = process.stdin, output = process.stdout } = {}) {
  if (!input.isTTY) return undefined;
  return ({ onInterrupt }) => {
    let lines;
    return {
      next: () => new Promise((resolve) => {
        if (!lines) {
          lines = createInterface({ input, output });
          lines.on("SIGINT", onInterrupt);
        }
        lines.question("Code from the page: ", (line) => resolve(line.trim()));
      }),
      close: () => lines?.close(),
    };
  };
}

/** Follows a sign-in on the backend until it finishes, showing the person
 * each new thing to do and sending the code they type. Returns the finished
 * sign-in, or null once interrupted. Ending any other way before the sign-in
 * finishes, by a signal or an error, cancels it on the backend too.
 * With `codeSent`, it follows a code this command sent: the person already
 * has the page, so it shows nothing, and the provider's word on the code
 * ends the wait once it stands, leaving the sign-in waiting for another. */
async function followSignIn(first, target, context, { codeSent = false } = {}) {
  const { backendId, json, output, request, codeReader, onInterrupt, sleep, now, readWaitMs } = context;
  let current = first;
  let shownPage;
  let shownNotice;
  // What the provider had asked when the person last answered it.
  let answeredAsk;
  let typed;
  let failures = 0;
  let interrupt;
  const interrupted = new Promise((resolve) => { interrupt = () => resolve({ interrupted: true }); });
  const stopListening = onInterrupt(interrupt);
  // A person types a code only into the command that shows the page.
  const reader = json || codeSent ? undefined : codeReader?.({ onInterrupt: interrupt });
  let noticeSince;
  // The sign-in is left running only for another code, after the provider's
  // word on this one.
  let leftWaiting = false;
  try {
    while (!FINISHED.has(current.stage)) {
      if (codeSent && current.notice) {
        noticeSince ??= now();
        if (now() - noticeSince >= CODE_VERDICT_MS) {
          leftWaiting = true;
          break;
        }
      } else noticeSince = undefined;
      const page = JSON.stringify([current.url, current.code, current.asksForCode]);
      const asked = JSON.stringify([page, current.notice]);
      if (!codeSent && current.stage === "waiting_for_person" &&
        asked !== JSON.stringify([shownPage, shownNotice])) {
        // A new page shows the whole block; the provider's word on an answer
        // is one line under it.
        if (json) output(JSON.stringify(waitingRecord(current, target, backendId)));
        else if (page !== shownPage) {
          output(personLines(current, target, { backendId, interactive: Boolean(reader), nowMs: now() }).join("\n"));
        } else if (current.notice) output(`${target.providerId}: ${current.notice}`);
        shownPage = page;
        shownNotice = current.notice;
      }
      // After an answer, the person is asked again only once the provider
      // says something new about it.
      if (current.asksForCode && reader && !typed && asked !== answeredAsk) {
        typed = reader.next().then((code) => ({ code }));
      }
      const startedAt = now();
      const reading = request("read", { afterRevision: current.revision, waitMs: readWaitMs })
        .then((signIn) => ({ signIn }), (error) => ({ error }));
      const next = await Promise.race([reading, interrupted, ...(typed ? [typed] : [])]);
      if (next.interrupted) return null;
      if (next.code !== undefined) {
        typed = undefined;
        if (validAnswer(next.code)) {
          try {
            current = await request("answer", { answer: next.code });
            answeredAsk = asked;
          } catch (error) {
            // Said at once; the person is asked for the code again.
            const failure = error instanceof SignInResponseError ? error.failure
              : backendRequestFailure(error, context.backend.profile);
            output(`Couldn't send the code to ${target.providerId}: ` +
              `${signInGuidance(failure, target, context.backend.profile) ?? failure.message}`);
          }
        } else if (next.code) output("A code is one word without spaces: paste the whole code the page shows.");
        continue;
      }
      if (next.error) {
        if (next.error instanceof SignInResponseError || ++failures > MAX_READ_FAILURES) throw next.error;
        await sleep(MIN_READ_INTERVAL_MS);
        continue;
      }
      failures = 0;
      if (next.signIn.revision === current.revision) {
        await sleep(Math.max(0, MIN_READ_INTERVAL_MS - (now() - startedAt)));
      }
      current = next.signIn;
    }
    return current;
  } finally {
    stopListening();
    reader?.close();
    if (!FINISHED.has(current.stage) && !leftWaiting) await request("cancel", {}).catch(() => {});
  }
}

/** Registers a signed-in folder as any login, by default with the folder as
 * its account ID. */
export async function requestRegistration({ providerId, directory, referenceId = directory },
  { backend, requestBackend }) {
  const { result } = await requestBackend(backend.profile, {
    operation: REGISTER_OPERATION, requiredCapabilities: [REGISTER_OPERATION],
    body: { schemaVersion: 1, providerId, referenceId, profileDirectoryName: directory },
  }, backend.transportOptions);
  const profile = result?.profile;
  const valid = result?.schemaVersion === 1 && profile?.schemaVersion === 1 &&
    profile.providerId === providerId && profile.referenceId === referenceId &&
    isDureDomainIdV1(profile.credentialGeneration);
  return valid ? result : null;
}

/** The account `accountId` names as dure accounts list shows it, or null
 * when the backend does not list it. */
async function listedAccount(providerId, accountId, context) {
  try {
    const listing = await readRegisteredAccounts({ providerId, backend: context.backend,
      requestBackend: context.requestBackend, environment: context.environment,
      homeDirectory: context.homeDirectory });
    const account = listing.accounts?.find(({ referenceId, aliasReferenceIds }) =>
      referenceId === accountId || aliasReferenceIds.includes(accountId));
    return account ? { listing, account } : null;
  } catch {
    return null;
  }
}

/** How long a read waits on the backend, inside this request's deadline. */
function readWait(backend) {
  const deadlineMs = Math.min(backend.profile.deadlineMs ?? Infinity,
    backend.transportOptions?.deadlineMs ?? Infinity);
  return Number.isFinite(deadlineMs)
    ? Math.max(0, Math.min(MAX_READ_WAIT_MS, Math.floor(deadlineMs / 2) - 1_000)) : MAX_READ_WAIT_MS;
}

/** Why a sign-in that ended did not sign in. */
function ended(signIn) {
  const { code = "provider_sign_in_refused", message } = signIn.failure ?? {};
  return { code, ...(message ? { message } : {}) };
}

/** Starts a sign-in, or with --code answers the one --sign-in names, follows
 * it to its end and registers the folder it signed in. */
export async function addAccount(command, context) {
  const { providerId, json } = command;
  const { backend, requestBackend, output, refuse, now } = context;
  const backendId = backend.profile.id;
  const target = { providerId, directory: command.directory, signInId: command.signInId };
  const failed = (failure) => refuse(failure, target);
  const unsupported = backendCapabilityUnsupported(backend, SIGN_IN_CAPABILITY, "sign a provider in");
  if (unsupported) return failed(unsupported);
  const request = async (action, fields) => {
    const { result } = await requestBackend(backend.profile, {
      operation: OPERATIONS[action], requiredCapabilities: [SIGN_IN_CAPABILITY],
      body: { schemaVersion: 1, providerId, ...(action === "start"
        ? (target.directory ? { profileDirectoryName: target.directory } : {})
        : { signInId: target.signInId }), ...fields },
    }, backend.transportOptions);
    const signIn = validSignIn(result, target);
    if (!signIn) throw new SignInResponseError();
    target.directory = signIn.profileDirectoryName;
    target.signInId ??= signIn.signInId;
    return signIn;
  };
  try {
    let signIn;
    if (command.code) {
      const waiting = await request("read", {});
      // A sign-in that already ended says how.
      if (waiting.stage === "failed") return failed(ended(waiting));
      if (waiting.stage !== "waiting_for_person" || !waiting.asksForCode) {
        return failed({ code: "provider_sign_in_not_waiting",
          message: `sign-in ${target.signInId} waits for no code` });
      }
      signIn = await request("answer", { answer: command.code });
    } else {
      if (providerId === "codex" && target.directory && onThisComputer(backend.profile)) {
        const root = appRootDirectory(context.environment, context.homeDirectory);
        warnBeforeCodexAdd(join(root, "accounts", target.directory), context);
      }
      signIn = await request("start", {});
      if (!json && signIn.stage === "starting") {
        output(`Starting ${providerId}'s sign-in in ${target.directory} on backend ${backendId}…`);
      }
    }
    const finished = await followSignIn(signIn, target, { ...context, backendId, json, request,
      readWaitMs: readWait(backend) }, { codeSent: Boolean(command.code) });
    if (!finished) {
      return failed({ code: "provider_sign_in_canceled", message: "the sign-in was canceled" });
    }
    if (!FINISHED.has(finished.stage)) {
      return failed({ code: "provider_sign_in_code_not_taken", message: finished.notice });
    }
    if (finished.stage === "failed") return failed(ended(finished));
    // A folder registered before keeps its account ID, which may be one the
    // desktop app chose; a new folder takes its name. Registering again also
    // binds a folder that was replaced since, and changes nothing otherwise.
    const accountId = finished.registeredAs ?? target.directory;
    if (!await requestRegistration({ ...target, referenceId: accountId }, context)) {
      return failed({ code: "accounts_register_response_invalid",
        message: "The backend returned an invalid account registration." });
    }
    const listed = await listedAccount(providerId, accountId, context);
    output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.add", complete: true,
      stage: "signed_in", backend: backendId, providerId, accountId,
      newlyRegistered: !finished.registeredAs, account: listed?.account ?? null }) : [
      finished.registeredAs
        ? `Signed ${providerId} in again on backend ${backendId}, in account ${accountId}.`
        : `Signed ${providerId} in on backend ${backendId} and registered it as account ${accountId}.`,
      ...(listed ? accountRows({ accounts: [listed.account], boundary: listed.listing.boundary, providerId, backendId }, now()) : []),
      `Switch a Run to it: dure runs switch-account RUN --account ${accountId} --backend ${backendId} --confirm-restart`,
    ].join("\n"));
    return true;
  } catch (error) {
    return failed(error instanceof SignInResponseError ? error.failure
      : backendRequestFailure(error, backend.profile));
  }
}
