import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { exactKeys, exactKeysWithOptional, record } from "./wire-validation.mjs";
import { validAccountLimit } from "./launch-account.mjs";

export const PROVIDER_CHOICE = "agent_spawn.provider_choice.v1";

const safeName = (name) => name == null || (typeof name === "string" && name.length <= 256 &&
  !/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(name));
const validTime = (at) => Number.isSafeInteger(at) && at > 0 && at <= 8.64e15;
const validReason = (reason) => typeof reason === "string" && /^[a-z][a-z0-9_]{0,63}$/.test(reason);

export { validReason as validProviderReason };

export function validProviderNotice(notice) {
  return exactKeysWithOptional(notice, ["reason"], ["accountName", "window", "leftPercent", "resetsAtMs", "leftOut"]) &&
    (notice.leftOut === undefined || (Array.isArray(notice.leftOut) &&
      notice.leftOut.every((entry) => validLogin(entry) && entry.reason === "unconfirmed"))) &&
    validReason(notice.reason) && safeName(notice.accountName) &&
    (notice.resetsAtMs == null || validTime(notice.resetsAtMs)) &&
    (notice.reason === "room" ?
      Number.isInteger(notice.leftPercent) && notice.leftPercent >= 0 && notice.leftPercent <= 100 &&
      ["5h", "weekly", "usage"].includes(notice.window) :
      notice.leftPercent === undefined && notice.window === undefined);
}

function validLogin(entry) {
  if (!exactKeysWithOptional(entry, ["providerId", "executionProfile", "reason"], ["accountName", "limit"]) ||
      !isDureDomainIdV1(entry.providerId) || !validReason(entry.reason) || !safeName(entry.accountName) ||
      (entry.reason === "limit" ? !validAccountLimit(entry.limit, { allowUnknownReset: true }) : entry.limit !== undefined)) return false;
  const profile = entry.executionProfile;
  if (profile?.kind === "provider_default") return Object.keys(profile).length === 1;
  return profile?.kind === "credential_reference" && isDureDomainIdV1(profile.reference_id) &&
    exactKeysWithOptional(profile, ["kind", "reference_id"], ["credential_generation"]) &&
    (["unconfirmed", "not_installed"].includes(entry.reason) && profile.credential_generation == null ||
      isDureDomainIdV1(profile.credential_generation));
}

// A listed service with no eligible login cannot offer a direct start.
// Read the two lists independently to keep usable rows from older hosts.
export function providerRefusal(value) {
  if (!record(value)) return {};
  const { logins, services, nextRoomAtMs } = value;
  const validService = (entry) => exactKeys(entry, ["providerId", "reason"]) &&
    isDureDomainIdV1(entry.providerId) && validReason(entry.reason);
  const servicesValid = Array.isArray(services) && services.every(validService);
  // A broken list might hide a service that has room.
  const canReportReset = !Object.hasOwn(value, "services") || servicesValid;
  return {
    ...(Array.isArray(logins) && logins.every(validLogin) ? { logins } : {}),
    ...(servicesValid ? { services } : {}),
    ...(canReportReset && validTime(nextRoomAtMs) ? { nextRoomAtMs } : {}),
  };
}

// A known reset for one login says nothing about an unreadable second login.
export function allFullUntil({ logins, services, nextRoomAtMs }, now) {
  if (services?.length) return;
  if (nextRoomAtMs > now && logins?.some((entry) => entry.limit?.resetsAtMs === nextRoomAtMs) &&
      logins.every((entry) => entry.reason === "limit" && entry.limit?.resetsAtMs >= nextRoomAtMs)) {
    return nextRoomAtMs;
  }
}

export const PROVIDER_CHECKING = "agent_spawn_provider_checking";

// A completed check may still have an unconfirmed login, even on
// current targets. Show its reason and any known reset without retrying.
export function providerCheckIncomplete(code) {
  return code === PROVIDER_CHECKING;
}

const CHECK_DELAY_MS = 3_000;

export function waitForProviderCheck(signal) {
  return new Promise((resolve, reject) => {
    signal?.throwIfAborted();
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", cancel);
      resolve();
    }, CHECK_DELAY_MS);
    function cancel() {
      clearTimeout(timer);
      reject(signal.reason);
    }
    signal?.addEventListener("abort", cancel, { once: true });
  });
}

// A checking answer to Auto preparation is a refusal before any plan.
// A transport timeout leaves the outcome unknown and must pass through.
export async function prepareWithProviderCheck(body, send, { refusalCode, signal, deadlineMs, onChecking }) {
  signal?.throwIfAborted();
  const key = body.idempotencyKey;
  const canRepeat = () => body.prepareOnly === true && body.providerId === "auto" &&
    typeof key === "string" && key.length > 0 && body.idempotencyKey === key &&
    body.accountChoice === undefined && body.executionProfile === undefined;
  const automatic = canRepeat();
  const started = performance.now();
  const remaining = () => deadlineMs === undefined ? undefined : Math.floor(deadlineMs - (performance.now() - started));
  try {
    return await send(body, deadlineMs);
  } catch (error) {
    if (!automatic || !providerCheckIncomplete(refusalCode(error)) || !canRepeat() ||
        (deadlineMs !== undefined && remaining() <= CHECK_DELAY_MS)) throw error;
    onChecking?.();
    await waitForProviderCheck(signal);
    signal?.throwIfAborted();
    const budget = remaining();
    if (!canRepeat() || (budget !== undefined && budget <= 0)) throw error;
    return send(body, budget);
  }
}
