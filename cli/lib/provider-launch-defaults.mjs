import {
  backendCapabilityUnsupported,
  backendRequestFailure,
} from "./backend-request-failure.mjs";
import { permissionNotice, permissionRefusal } from "./permission-override.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { exactKeys, record } from "./contracts/wire-validation.mjs";

const PROVIDER_ID = /^[a-z][a-z0-9]*(?:[._-][a-z0-9]+)*$/;
const SHA256 = /^sha256:[a-f0-9]{64}$/;
const MODES = ["require_approvals", "bypass_approvals"];
const MAX_OUTPUT_BYTES = 256 * 1024;
/** Launch features (wire version 2) need this capability on the backend. */
const FEATURES_CAPABILITY = "provider_launch_defaults.features.v1";
const FEATURE_ID = /^[a-z][a-z0-9_]{0,63}$/;
const MAX_FEATURES = 16;

function featureList(entry) {
  return entry?.features ?? [];
}

function sameDefaults(left, right) {
  if (!record(left) || !record(right)) return false;
  const leftProviders = Object.keys(left).sort();
  const rightProviders = Object.keys(right).sort();
  return (
    leftProviders.length === rightProviders.length &&
    leftProviders.every(
      (providerId, index) =>
        providerId === rightProviders[index] &&
        left[providerId]?.permissionMode === right[providerId]?.permissionMode &&
        featureList(left[providerId]).join() ===
          featureList(right[providerId]).join(),
    )
  );
}

function validFeatures(features) {
  return (
    Array.isArray(features) &&
    features.length > 0 &&
    features.length <= MAX_FEATURES &&
    features.every(
      (feature, index) =>
        typeof feature === "string" &&
        FEATURE_ID.test(feature) &&
        (index === 0 || features[index - 1] < feature),
    )
  );
}

/** The document a reader of `readerVersion` accepts: version 2 adds each
 * provider's launch features, present only when some are on. */
function document(value, readerVersion = 1) {
  if (
    !exactKeys(value, ["schemaVersion", "revision", "defaults", "fingerprint"]) ||
    !Number.isSafeInteger(value.schemaVersion) ||
    value.schemaVersion < 1 ||
    value.schemaVersion > readerVersion ||
    !Number.isSafeInteger(value.revision) ||
    value.revision < 0 ||
    !record(value.defaults) ||
    Object.keys(value.defaults).length > 64 ||
    !SHA256.test(value.fingerprint)
  ) {
    return null;
  }
  for (const [providerId, entry] of Object.entries(value.defaults)) {
    const hasFeatures = record(entry) && Object.hasOwn(entry, "features");
    if (
      providerId.length > 128 ||
      !PROVIDER_ID.test(providerId) ||
      !exactKeys(
        entry,
        hasFeatures ? ["permissionMode", "features"] : ["permissionMode"],
      ) ||
      !MODES.includes(entry.permissionMode) ||
      (hasFeatures && (value.schemaVersion < 2 || !validFeatures(entry.features)))
    ) {
      return null;
    }
  }
  return value;
}

/** The wire version this CLI reads and writes on the selected backend. */
function readerVersion(backend) {
  return backend?.profile?.expected?.capabilities?.includes(FEATURES_CAPABILITY)
    ? 2
    : 1;
}

/** One provider's entry with `feature` turned on or off. */
function withFeature(entry, feature, enabled) {
  const features = featureList(entry).filter((name) => name !== feature);
  if (enabled) features.push(feature);
  features.sort();
  return {
    permissionMode: entry?.permissionMode ?? "require_approvals",
    ...(features.length > 0 ? { features } : {}),
  };
}

function errorReport(action, error, profile) {
  return {
    schemaVersion: 1,
    apiVersion: "dure.provider-launch-defaults/v1",
    kind: "dure.provider_launch_defaults.error",
    action,
    complete: false,
    source: { kind: "backend_profile", appDaemonRequired: false },
    error: { ...error, ...(profile ? { profileId: profile.id } : {}) },
  };
}

function backendErrorReport(action, error, profile) {
  return errorReport(action, backendRequestFailure(error, profile), profile);
}

async function request(requestBackend, backend, operation, body) {
  return requestBackend(
    backend.profile,
    {
      operation,
      requiredCapabilities:
        body.schemaVersion >= 2 ? [operation, FEATURES_CAPABILITY] : [operation],
      body,
    },
    {
      ...backend.transportOptions,
      deadlineMs: backend.profile.deadlineMs ?? 2_500,
      maxResponseBytes: MAX_OUTPUT_BYTES,
    },
  );
}

export async function collectProviderLaunchDefaults({
  action,
  providerId,
  permissionMode,
  feature,
  enabled,
  idempotencyKey,
  backend,
  requestBackend = performBackendProfileRequest,
} = {}) {
  const profile = backend?.profile;
  const writes = action === "set" || action === "feature";
  if (
    !["get", "set", "feature"].includes(action) ||
    (writes &&
      ((providerId?.length ?? 0) > 128 ||
        !PROVIDER_ID.test(providerId ?? "") ||
        !isDureDomainIdV1(idempotencyKey))) ||
    (action === "set" && !MODES.includes(permissionMode)) ||
    (action === "feature" &&
      (!FEATURE_ID.test(feature ?? "") || typeof enabled !== "boolean"))
  ) {
    return errorReport(
      action,
      { code: "provider_launch_defaults_request_invalid" },
      profile,
    );
  }
  const refusal = action === "set" && permissionRefusal(providerId, permissionMode, action);
  if (refusal) return errorReport(action, refusal, profile);
  if (backend?.error || !profile) {
    return backendErrorReport(action, backend?.error, profile);
  }
  const version = readerVersion(backend);
  if (action === "feature" && version < 2) {
    // A backend that predates launch features is named, not written v1.
    return errorReport(
      action,
      backendCapabilityUnsupported(
        backend,
        FEATURES_CAPABILITY,
        "turn on provider launch features",
      ),
      profile,
    );
  }
  try {
    const read = await request(
      requestBackend,
      backend,
      "provider_launch_defaults.get",
      { schemaVersion: version },
    );
    const current =
      exactKeys(read.result, ["schemaVersion", "document"]) &&
      read.result.schemaVersion === 1
        ? document(read.result.document, version)
        : null;
    if (!current) {
      return errorReport(
        action,
        { code: "provider_launch_defaults_payload_invalid" },
        profile,
      );
    }
    let receipt = null;
    let selected = current;
    let backendIdentity = read.backend;
    const existing = current.defaults[providerId];
    // Turning a feature to the state it already has writes nothing.
    const unchanged =
      action === "feature" &&
      featureList(existing).includes(feature) === enabled;
    if (writes && !unchanged) {
      // A permission change keeps the provider's launch features.
      const requestedEntry =
        action === "set"
          ? {
              permissionMode,
              ...(featureList(existing).length > 0
                ? { features: featureList(existing) }
                : {}),
            }
          : withFeature(existing, feature, enabled);
      const requestedDefaults = {
        ...current.defaults,
        [providerId]: requestedEntry,
      };
      const write = await request(
        requestBackend,
        backend,
        "provider_launch_defaults.put",
        {
          schemaVersion: version,
          idempotencyKey,
          expectedRevision: current.revision,
          defaults: requestedDefaults,
        },
      );
      const writtenDocument = document(write.result?.receipt?.document, version);
      const disposition = write.result?.receipt?.disposition;
      const exactWrite = disposition === "created" || disposition === "updated";
      const revisionMatches =
        (disposition === "created" &&
          current.revision === 0 &&
          writtenDocument?.revision === 1) ||
        (disposition === "updated" &&
          writtenDocument?.revision === current.revision + 1) ||
        (disposition === "preserved_existing" &&
          current.revision === 0 &&
          Number(writtenDocument?.revision) > 0);
      if (
        write.backend.id !== read.backend.id ||
        write.backend.generation !== read.backend.generation ||
        !exactKeys(write.result, ["schemaVersion", "receipt"]) ||
        write.result.schemaVersion !== 1 ||
        !exactKeys(write.result.receipt, [
          "schemaVersion",
          "idempotencyKey",
          "expectedRevision",
          "disposition",
          "document",
          "updatedAtMs",
        ]) ||
        write.result.receipt.schemaVersion !== version ||
        write.result.receipt.idempotencyKey !== idempotencyKey ||
        write.result.receipt.expectedRevision !== current.revision ||
        !["created", "updated", "preserved_existing"].includes(
          write.result.receipt.disposition,
        ) ||
        !Number.isSafeInteger(write.result.receipt.updatedAtMs) ||
        write.result.receipt.updatedAtMs < 0 ||
        !writtenDocument ||
        !revisionMatches ||
        (exactWrite && !sameDefaults(writtenDocument.defaults, requestedDefaults))
      ) {
        return errorReport(
          action,
          { code: "provider_launch_defaults_payload_invalid" },
          profile,
        );
      }
      const written = writtenDocument.defaults[providerId];
      if (
        written?.permissionMode !== requestedEntry.permissionMode ||
        featureList(written).join() !== featureList(requestedEntry).join()
      ) {
        return errorReport(
          action,
          { code: "provider_launch_defaults_revision_conflict" },
          profile,
        );
      }
      selected = writtenDocument;
      receipt = write.result.receipt;
      backendIdentity = write.backend;
    }
    const notices = Object.create(null);
    for (const [id, entry] of Object.entries(selected.defaults)) {
      if ((action === "get" && entry.permissionMode === "bypass_approvals") || (action === "set" && id === providerId)) {
        const notice = permissionNotice(id, entry.permissionMode, profile);
        if (notice) notices[id] = notice;
      }
    }
    return {
      schemaVersion: 1,
      apiVersion: "dure.provider-launch-defaults/v1",
      kind: `dure.provider_launch_defaults.${action}`,
      action,
      complete: true,
      source: {
        kind: "backend_profile",
        appDaemonRequired: false,
        profileId: profile.id,
        transport: profile.transport.kind,
        backend: backendIdentity,
      },
      document: selected,
      ...(Object.keys(notices).length && { permissionNotices: notices }),
      ...(receipt ? { receipt } : {}),
    };
  } catch (error) {
    return backendErrorReport(action, error, profile);
  }
}

/** The request a `dure provider-defaults` command line names, or null when it
 * names none. */
export function providerLaunchDefaultsCommand(action, rest) {
  const [, providerId, value, extra] = rest;
  if (action === "get") return rest.length === 1 ? { action } : null;
  if (action === "set") {
    return rest.length === 3 && providerId && MODES.includes(value)
      ? { action, providerId, permissionMode: value }
      : null;
  }
  if (action === "feature") {
    return rest.length === 4 && providerId && value && ["on", "off"].includes(extra)
      ? { action, providerId, feature: value, enabled: extra === "on" }
      : null;
  }
  return null;
}

export function providerLaunchDefaultsExitCode(report) {
  return report.complete ? 0 : 2;
}

export function formatProviderLaunchDefaults(report) {
  if (!report.complete) {
    const { profileId, message } = report.error;
    return [
      `Provider launch defaults unavailable${profileId ? ` on ${profileId}` : ""}: ${report.error.remoteCode ?? report.error.code}`,
      ...(message ? [message] : []),
    ].join("\n");
  }
  return [
    `revision\t${report.document.revision}`,
    ...Object.entries(report.document.defaults).map(([providerId, value]) => {
      const columns = [providerId, value.permissionMode, ...featureList(value)];
      const notice = report.permissionNotices?.[providerId];
      if (report.action === "get" && notice) columns.push(notice);
      return columns.join("\t");
    }),
    ...(report.action === "set" ? Object.values(report.permissionNotices ?? {}) : []),
  ].join("\n");
}
