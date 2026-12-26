import { parseIntegrationFault, validIntegrationFile } from "./backend-transport-error.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { spawnSync } from "./program-launch.mjs";

// Native terminal launches read the Dure-managed integration document. A
// Dure app publishes it; on a host where none did, the backend publishes the
// same providers' when it starts. The control plane owns the check; this
// module names its requirement tokens and runs it for doctor.

const PROVIDER_RUNTIME_INTEGRATION_FILE = "managed-provider-integrations-v1.json";

const REQUIREMENT_TEXT = Object.freeze({
  integration_channel_invalid: "DURE_APP_CHANNEL does not name a valid channel",
  integration_directory_unsafe: "its directory must be owned by this user and closed to others",
  integration_document_missing: "neither a Dure app nor the backend has published it",
  integration_document_unsafe: "it must be a regular file owned by this user and closed to others",
  integration_document_invalid: "it is not a valid integration document",
  integration_channel_mismatch: "it was published for another Dure channel",
  integration_provider_unpublished: "it does not list this provider",
  integration_reference_unavailable:
    "a file it lists for this provider is missing, not owner-only, or outside the Dure directory",
});

/** Why the integration check failed, for a known requirement token. */
export function integrationRequirementText(requirement) {
  return Object.hasOwn(REQUIREMENT_TEXT, requirement)
    ? REQUIREMENT_TEXT[requirement]
    : null;
}

const TERMINAL_INTEGRATION_MISSING =
  "The execution host has no Dure-managed integration for this provider's terminal sessions.";

/** The unmet requirement a current backend names, and where to look. Doctor
 * checks the providers in STATUS_PROVIDERS. */
function terminalIntegrationRequirement(request, detail) {
  if (typeof detail.requirement !== "string") return "";
  const file = validIntegrationFile(detail.integrationFile)
    ? detail.integrationFile
    : PROVIDER_RUNTIME_INTEGRATION_FILE;
  const text = integrationRequirementText(detail.requirement);
  return ` Failed check: ${detail.requirement} for ${file} in that host's Dure home` +
    `${text === null ? "" : ` (${text})`}.` +
    (STATUS_PROVIDERS.includes(request.providerId) ? " dure doctor on that host reports the same check." : "");
}

/** The providers whose terminal launches stop without their integration.
 * A backend of this release publishes theirs when it starts, where no app
 * has published any; an older one, or one that names no requirement, does
 * not. An earlier backend's document listed only Claude's, or Claude's and
 * Codex's. */
const BACKEND_PUBLISHED = new Set(["claude", "codex", "pi", "gemini", "qwen-code"]);

function backendPublishes(request, detail) {
  const provider = request.providerId;
  if (!BACKEND_PUBLISHED.has(provider)) return "";
  const missing = detail.requirement === undefined || detail.requirement === "integration_document_missing" ||
    (provider !== "claude" && detail.requirement === "integration_provider_unpublished");
  if (!missing) return "";
  const leftOut = provider === "codex"
    ? " A backend that cannot read the Codex config there leaves Codex out, and its log says why."
    : provider === "claude"
      ? ""
      : " A backend that cannot write its hooks directory there leaves this provider out, and its log says why.";
  return " The backend of this Dure release publishes each provider's integration when it starts: update Dure on " +
    "that host, or restart its backend if it already runs this release." + leftOut;
}

const CODEX_CONFIG = "~/.codex/config.toml";

const FAULT_TEXT = Object.freeze({
  unreadable: "it can't be read. Check its permissions",
  unwritable: "it can't be written. Check the permissions of its folder and the free disk space",
  unsafe: "it must be a directory owned by this user and closed to others",
});

/** The file that made the host's backend leave `providerId` out when it
 * started, and what is wrong with it. The backend looks again only when it
 * starts. A newer backend's problem that this CLI has no words for stays in
 * the JSON report alone. */
function integrationFaultText(providerId, { file, problem }) {
  const provider = PROVIDERS[providerId]?.label ?? providerId;
  const place = file === CODEX_CONFIG ? `${file} on that host` : `${file} in that host's Dure home`;
  const why = file === CODEX_CONFIG && problem === "invalid"
    ? "it isn't valid TOML, or its notify isn't a list of strings"
    : Object.hasOwn(FAULT_TEXT, problem) ? FAULT_TEXT[problem] : "it couldn't be used";
  return ` When its backend started, it couldn't set up ${provider}'s terminal integration because of ${place}: ${why}. ` +
    "Fix that, then restart the backend there.";
}

/** What a refused terminal plan for `request` tells the person: the check
 * the backend named, and how to get a terminal or chat instead. The Dure app
 * publishes every provider's integration, and a backend publishes the same
 * where no app did. A named file is the whole reason, so it stands alone. */
export function terminalIntegrationGuidance(request, detail) {
  const fault = parseIntegrationFault(detail.integrationFault);
  const missing = TERMINAL_INTEGRATION_MISSING + (fault
    ? integrationFaultText(request.providerId, fault)
    : terminalIntegrationRequirement(request, detail) + backendPublishes(request, detail));
  const changes = [
    ...(request.setupCommand === undefined
      ? []
      : ["remove --setup-command, which needs a terminal session"]),
    // A conversation resume needs the terminal; only a new Run can choose chat.
    ...(request.interactionPreference === "native_cli" && request.providerConversationRef === undefined
      ? ["run it with --runtime chat"]
      : []),
  ];
  if (changes.length > 0) return `${missing} To use chat instead, ${changes.join(" and ")}, then retry this request.`;
  return fault
    ? `${missing} Then retry this request.`
    : `${missing} Open the Dure app on that host once if it can run there, or choose a provider with a chat runtime, then retry this request.`;
}

const STATUS_PROVIDERS = Object.freeze(["claude", "codex"]);

function validStatus(report, providers) {
  return (
    report?.schemaVersion === 1 &&
    report.kind === "dure.provider_runtime_integration_status" &&
    (report.channel === null || typeof report.channel === "string") &&
    (report.document === null || typeof report.document === "string") &&
    Array.isArray(report.providers) &&
    report.providers.length === providers.length &&
    report.providers.every(
      (entry, index) =>
        entry?.providerId === providers[index] &&
        ((entry.status === "current" && entry.requirement === null) ||
          (entry.status === "unavailable" &&
            typeof entry.requirement === "string" &&
            /^[a-z0-9_]{1,64}$/.test(entry.requirement))),
    )
  );
}

/**
 * Runs the control plane's own integration check for doctor. Returns null
 * when this CLI's control plane cannot run it (not installed, or older than
 * the check), so doctor reports the check as unknown rather than failing.
 */
export function inspectProviderRuntimeIntegrations({
  controlPlanePath,
  dureHome,
  providers = STATUS_PROVIDERS,
  environment = process.env,
  run = spawnSync,
}) {
  let result;
  try {
    result = run(
      controlPlanePath,
      [
        "provider-integration-status",
        "--home",
        dureHome,
        ...providers.flatMap((provider) => ["--provider", provider]),
      ],
      {
        encoding: "utf8",
        env: environment,
        timeout: 5_000,
        killSignal: "SIGKILL",
        maxBuffer: 64 * 1024,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
  } catch {
    return null;
  }
  if (result?.error || result?.status !== 0 || typeof result.stdout !== "string") {
    return null;
  }
  let report;
  try {
    report = JSON.parse(result.stdout);
  } catch {
    return null;
  }
  return validStatus(report, providers) ? report : null;
}
