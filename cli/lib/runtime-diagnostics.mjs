import {
  accessSync,
  constants,
  lstatSync,
  readFileSync,
} from "node:fs";
import {
  basename,
  delimiter,
  dirname,
  isAbsolute,
  join,
  resolve,
} from "node:path";
import { realPath } from "./owner-file.mjs";
import { programPath } from "./program-launch.mjs";
import { formatAppExitLines, inspectAppExit } from "./app-run-record.mjs";
import { runtimeIdentityFindings } from "./app-bundle-identity.mjs";
import { loopbackFetch } from "./loopback-fetch.mjs";
import { formatHubRunLines } from "./hub-run-records.mjs";
import { formatRefusalLines } from "./local-refusals.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { resolveChannelCommand, validAppIdentity } from "./dure-cli-channel-launcher.mjs";
import { parseWebviewDiagnostics } from "./contracts/webview-diagnostics.mjs";
import { parsePaneRecoveryDiagnostics } from "./contracts/pane-recovery-diagnostics.mjs";
import { parseDictationDiagnostics } from "./contracts/dictation-diagnostics.mjs";
import { parseLocalApiHealth } from "./contracts/local-api-health.mjs";
import { processExists } from "./process-exists.mjs";

const DEPRECATED_COMMANDS = new Set(["hebbian-ade", "hebbian-ide"]);
const MAX_JSON_BYTES = 64 * 1024;
const MAX_DIAGNOSTIC_RESPONSE_BYTES = 128 * 1024;
const SAFE_BUILD_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/;
const SAFE_PACKAGE_VERSION =
  /^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?$/;
const APP_COMPATIBILITY_MODES = new Set([
  "current",
  "version-skew",
  "degraded",
  "legacy",
]);
const APP_COMPATIBILITY_BASES = new Set([
  "none",
  "runtime-fingerprint",
  "build-id-fallback",
  "fingerprint-unavailable",
]);
const FRONTEND_WORKTREE_OVERLAYS = new Set(["clean", "present", "unknown"]);
const DEFAULT_DIAGNOSTIC_REQUIREMENTS = ["app", "hmux", "path"];
const DIAGNOSTIC_REQUIREMENTS = new Set([...DEFAULT_DIAGNOSTIC_REQUIREMENTS, "cli"]);

export function supportsHmuxCapability(manifest, capability) {
  return (
    Number.isInteger(manifest?.schemaVersion) &&
    manifest.schemaVersion >= 1 &&
    Array.isArray(manifest.capabilities) &&
    manifest.capabilities.includes(capability)
  );
}

function regularJson(pathname) {
  try {
    const stat = lstatSync(pathname);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size > MAX_JSON_BYTES) {
      return null;
    }
    return JSON.parse(readFileSync(pathname, "utf8"));
  } catch {
    return null;
  }
}

function realpath(pathname) {
  try {
    return realPath(pathname);
  } catch {
    return null;
  }
}

function absolutePath(pathname) {
  if (!pathname) return null;
  return isAbsolute(pathname) ? pathname : resolve(pathname);
}

function pathCommand(command, environment) {
  if (process.platform === "win32") {
    try {
      const path = programPath(command, { env: environment });
      return { path, resolvedPath: realpath(path) };
    } catch {
      return null;
    }
  }
  for (const directory of String(environment.PATH || "").split(delimiter)) {
    if (!directory) continue;
    const candidate = join(directory, command);
    try {
      accessSync(candidate, constants.X_OK);
      const resolvedPath = realpath(candidate);
      if (resolvedPath) return { path: candidate, resolvedPath };
    } catch {}
  }
  return null;
}

function pathSelectsCli(discovered, resolvedPath, environment) {
  if (!discovered?.resolvedPath) return false;
  if (discovered.resolvedPath === resolvedPath) return true;
  try {
    return (
      resolveChannelCommand({
        launcherPath: discovered.resolvedPath,
        environment,
      }).resolvedTarget === resolvedPath
    );
  } catch {
    return false;
  }
}

function installedIdentity(resolvedScriptPath) {
  const descriptorPath = join(dirname(dirname(resolvedScriptPath)), "install.json");
  const descriptor = regularJson(descriptorPath);
  if (
    descriptor?.schemaVersion !== 3 ||
    descriptor.command !== "dure" ||
    !SAFE_PACKAGE_VERSION.test(descriptor.packageVersion || "") ||
    !SAFE_BUILD_ID.test(descriptor.buildId || "")
  ) {
    return null;
  }
  const app = validAppIdentity(descriptor.bundle?.app) ? descriptor.bundle.app : null;
  return {
    packageVersion: descriptor.packageVersion,
    buildId: descriptor.buildId,
    // The build ID's suffix is a content digest; this is the Git commit.
    sourceRevision: app?.sourceRevision ?? null,
    channel: app?.channel ?? null,
    installation: "immutable",
    installDescriptorPath: descriptorPath,
  };
}

/**
 * The Dure release of the installed version whose `bin/` holds
 * `executablePath` (its CLI script or its control plane), or null when that
 * is no release. A development channel's build carries main's package
 * version, which lags the release it follows, so only the stable channel's
 * versions can be ordered against each other.
 */
export function installedRelease(executablePath) {
  const resolvedPath = realpath(absolutePath(executablePath));
  if (resolvedPath === null || basename(dirname(resolvedPath)) !== "bin") return null;
  const identity = installedIdentity(resolvedPath);
  return identity?.channel === "stable" ? identity.packageVersion : null;
}

function sourceIdentity(resolvedScriptPath) {
  const packagePath = join(dirname(resolvedScriptPath), "package.json");
  const manifest = regularJson(packagePath);
  if (
    manifest?.name !== "dure-cli" ||
    !SAFE_PACKAGE_VERSION.test(manifest.version || "")
  ) {
    return null;
  }
  return {
    packageVersion: manifest.version,
    buildId: null,
    sourceRevision: null,
    installation: "source",
    installDescriptorPath: null,
  };
}

/** The two layouts a `dure` script can be running from, in precedence order,
 *  with a stable fallback. An installed channel has `install.json` a level
 *  above `bin/`; a source checkout has `cli/package.json` beside the script.
 *  Anything else genuinely cannot say which build this is. */
function identityMetadata(resolvedScriptPath) {
  return (
    installedIdentity(resolvedScriptPath) ||
    sourceIdentity(resolvedScriptPath) || {
      packageVersion: "unknown",
      buildId: null,
      sourceRevision: null,
      installation: "unknown",
      installDescriptorPath: null,
    }
  );
}

function inspectChannelLauncher(scriptPath, installation, environment) {
  if (installation !== "immutable") return null;
  const versions = dirname(dirname(dirname(scriptPath)));
  if (basename(versions) !== "versions") return null;
  const launcherPath = join(dirname(versions), "launcher", "dure.mjs");
  try {
    const selected = resolveChannelCommand({ launcherPath, environment });
    return { path: launcherPath, channel: selected.channel,
      packageVersion: selected.metadata.packageVersion, buildId: selected.metadata.buildId };
  } catch {
    return null;
  }
}

/**
 * The running CLI's own version, resolved exactly the way `dure --version`
 * resolves it — both layouts, not just the source checkout.
 *
 * Callers that only need the version string should use this rather than
 * reading `cli/package.json` themselves: that manifest is not shipped into an
 * installed channel, so reading it directly answers "unknown" on every real
 * install while working perfectly in the repository and in tests. See #923.
 */
export function cliPackageVersion(scriptPath) {
  return cliScriptIdentity({ scriptPath }).packageVersion;
}

/**
 * The verified launcher of this CLI's channel when it selects another build
 * than the script running now, or null. A managed Session keeps the CLI it
 * started with on its PATH; after an update, this launcher runs the current one.
 */
export function currentChannelLauncher(scriptPath, environment = process.env) {
  if (!scriptPath) return null;
  const { resolvedPath, installation, buildId } = cliScriptIdentity({ scriptPath });
  const launcher = inspectChannelLauncher(resolvedPath, installation, environment);
  return launcher && launcher.buildId !== buildId ? launcher : null;
}

/** The running script and its build, independent of what PATH or a launcher selects. */
export function cliScriptIdentity({
  scriptPath,
  invocationPath = scriptPath,
  invokedAs = basename(invocationPath || "dure"),
}) {
  const safeInvokedAs = /^[A-Za-z0-9._-]{1,64}$/.test(invokedAs || "")
    ? invokedAs
    : "unknown";
  const absoluteScriptPath = absolutePath(scriptPath);
  const resolvedPath = realpath(absoluteScriptPath) || absoluteScriptPath;
  const metadata = identityMetadata(resolvedPath);
  return {
    schemaVersion: 1,
    command: "dure",
    invokedAs: safeInvokedAs,
    deprecatedInvocation: DEPRECATED_COMMANDS.has(safeInvokedAs),
    packageVersion: metadata.packageVersion,
    buildId: metadata.buildId,
    sourceRevision: metadata.sourceRevision,
    installation: metadata.installation,
    invocationPath: absolutePath(invocationPath),
    resolvedPath,
    installDescriptorPath: metadata.installDescriptorPath,
  };
}

/** Diagnostics also verify what PATH and the channel launcher would run. */
export function inspectCliIdentity({ environment = process.env, ...invocation }) {
  const identity = cliScriptIdentity(invocation);
  const discovered = pathCommand("dure", environment);
  return {
    ...identity,
    pathCommand: discovered?.path ?? null,
    pathResolvedPath: discovered?.resolvedPath ?? null,
    pathMatchesCurrent: pathSelectsCli(discovered, identity.resolvedPath, environment),
    channelLauncher: inspectChannelLauncher(identity.resolvedPath, identity.installation, environment),
  };
}

function validateServerDescriptor(descriptor) {
  if (
    descriptor?.schemaVersion !== 1 ||
    !Number.isInteger(descriptor.port) ||
    descriptor.port < 1 ||
    descriptor.port > 65_535 ||
    typeof descriptor.token !== "string" ||
    descriptor.token.length < 1 ||
    descriptor.token.length > 512 ||
    typeof descriptor.channel !== "string" ||
    !/^[a-z0-9-]{1,64}$/.test(descriptor.channel) ||
    typeof descriptor.generation !== "string" ||
    !/^[A-Za-z0-9._-]{1,256}$/.test(descriptor.generation) ||
    !Number.isSafeInteger(descriptor.processId) ||
    descriptor.processId < 1 ||
    !Number.isSafeInteger(descriptor.startedAtUnixMs) ||
    descriptor.startedAtUnixMs < 0
  ) {
    return null;
  }
  const packageVersion = SAFE_PACKAGE_VERSION.test(
    descriptor.packageVersion || "",
  )
    ? descriptor.packageVersion
    : null;
  const buildId = SAFE_BUILD_ID.test(descriptor.buildId || "")
    ? descriptor.buildId
    : null;
  const apiVersion =
    Number.isSafeInteger(descriptor.apiVersion) && descriptor.apiVersion > 0
    ? descriptor.apiVersion
    : null;
  return {
    token: descriptor.token,
    public: {
      descriptorPath: null,
      channel: descriptor.channel,
      generation: descriptor.generation,
      processId: descriptor.processId,
      startedAtUnixMs: descriptor.startedAtUnixMs,
      packageVersion,
      buildId,
      apiVersion,
    },
    fence: {
      channel: descriptor.channel,
      generation: descriptor.generation,
      processId: descriptor.processId,
    },
    port: descriptor.port,
  };
}

async function requestJson(fetchImpl, url, init, timeoutMs) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  timer.unref?.();
  try {
    const response = await fetchImpl(url, { ...init, signal: controller.signal });
    const text = await response.text();
    let body = null;
    if (Buffer.byteLength(text, "utf8") <= MAX_DIAGNOSTIC_RESPONSE_BYTES) {
      try {
        body = JSON.parse(text);
      } catch {}
    }
    return { status: response.status, ok: response.ok, body };
  } catch (error) {
    return {
      error: error?.name === "AbortError" ? "timeout" : "connection_failed",
    };
  } finally {
    clearTimeout(timer);
  }
}

function safeToken(value, maximum = 256) {
  return typeof value === "string" && value.length > 0 && value.length <= maximum
    ? value.replace(/[\u0000-\u001f\u007f]/g, "?")
    : null;
}

function normalizeBackend(backend) {
  if (!backend || typeof backend !== "object") return null;
  const name = safeToken(backend.name);
  const packageVersion = safeToken(backend.packageVersion, 64);
  const buildId = safeToken(backend.buildId);
  if (
    !name ||
    !packageVersion ||
    !buildId ||
    !Number.isSafeInteger(backend.protocolVersion) ||
    backend.protocolVersion < 0 ||
    !Array.isArray(backend.features)
  ) {
    return null;
  }
  return {
    name,
    packageVersion,
    protocolVersion: backend.protocolVersion,
    buildId,
    runtimeFingerprint: safeToken(backend.runtimeFingerprint) || null,
    features: backend.features
      .slice(0, 128)
      .map((feature) => safeToken(feature, 128))
      .filter(Boolean),
  };
}

function normalizeCompatibility(value) {
  if (
    !value ||
    !APP_COMPATIBILITY_MODES.has(value.mode) ||
    !APP_COMPATIBILITY_BASES.has(value.comparisonBasis) ||
    !Array.isArray(value.missingFeatures)
  ) {
    return null;
  }
  const frontendBuildId = safeToken(value.frontendBuildId);
  if (!frontendBuildId) return null;
  const backend = normalizeBackend(value.backend);
  if ((value.backend !== null && !backend) || (value.mode !== "legacy" && !backend)) {
    return null;
  }
  return {
    mode: value.mode,
    comparisonBasis: value.comparisonBasis,
    frontendBuildId,
    frontendSourceRevision:
      typeof value.frontendSourceRevision === "string" &&
      /^[0-9a-f]{12}$/.test(value.frontendSourceRevision)
        ? value.frontendSourceRevision
        : null,
    frontendWorktreeOverlay: FRONTEND_WORKTREE_OVERLAYS.has(
      value.frontendWorktreeOverlay,
    )
      ? value.frontendWorktreeOverlay
      : "unknown",
    frontendRuntimeFingerprint:
      safeToken(value.frontendRuntimeFingerprint) || null,
    backend,
    missingFeatures: value.missingFeatures
      .slice(0, 128)
      .map((feature) => safeToken(feature, 128))
      .filter(Boolean),
  };
}

function pingMatchesFence(ping, fence) {
  return (
    ping?.ok === true &&
    ping.channel === fence.channel &&
    ping.generation === fence.generation &&
    ping.processId === fence.processId
  );
}

export async function inspectAppRuntime({
  descriptorPath,
  fetchImpl = loopbackFetch,
  timeoutMs = 2_500,
  isAlive = processExists,
}) {
  const rawDescriptor = regularJson(descriptorPath);
  if (!rawDescriptor) {
    let exists = false;
    try {
      exists = lstatSync(descriptorPath) !== undefined;
    } catch {}
    return {
      state: exists ? "invalid_descriptor" : "not_running",
      descriptorPath,
      compatibility: { state: "unavailable", mode: null },
    };
  }
  const descriptor = validateServerDescriptor(rawDescriptor);
  if (!descriptor) {
    return {
      state: "invalid_descriptor",
      descriptorPath,
      compatibility: { state: "unavailable", mode: null },
    };
  }
  descriptor.public.descriptorPath = descriptorPath;
  const baseUrl = `http://127.0.0.1:${descriptor.port}`;
  const headers = { Authorization: `Bearer ${descriptor.token}` };
  const ping = await requestJson(
    fetchImpl,
    `${baseUrl}/ping`,
    { method: "GET", headers },
    timeoutMs,
  );
  if (ping.error || !ping.ok || !pingMatchesFence(ping.body, descriptor.fence)) {
    // An app whose listener gave up says so in its descriptor, which outlives
    // the app if it then quits.
    const localApi = parseLocalApiHealth(rawDescriptor.localApi);
    const listenerFailed = localApi?.state === "failed" && isAlive(descriptor.public.processId);
    return {
      state: listenerFailed ? "listener_failed" : "stale_descriptor",
      ...descriptor.public,
      ...(localApi ? { localApi } : {}),
      compatibility: { state: "unavailable", mode: null },
    };
  }
  const localApi = parseLocalApiHealth(ping.body.localApi);
  const running = {
    state: "running",
    ...descriptor.public,
    ...(localApi ? { localApi } : {}),
  };
  const diagnostics = await requestJson(
    fetchImpl,
    `${baseUrl}/diagnostics`,
    {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: "{}",
    },
    timeoutMs,
  );
  if (diagnostics.status === 404) {
    return { ...running, compatibility: { state: "unsupported", mode: null } };
  }
  const compatibility = normalizeCompatibility(diagnostics.body?.compatibility);
  if (
    diagnostics.error ||
    !diagnostics.ok ||
    diagnostics.body?.ok !== true ||
    diagnostics.body?.schemaVersion !== 1 ||
    !compatibility
  ) {
    return { ...running, compatibility: { state: "unavailable", mode: null } };
  }
  return {
    ...running,
    webviewDiagnostics: parseWebviewDiagnostics(diagnostics.body.webviewDiagnostics) ?? {
      schemaVersion: 1, state: "unavailable", events: [],
    },
    paneRecoveryDiagnostics: parsePaneRecoveryDiagnostics(diagnostics.body.paneRecoveryDiagnostics) ?? {
      schemaVersion: 1, state: "unavailable", events: [],
    },
    dictationDiagnostics: parseDictationDiagnostics(diagnostics.body.dictationDiagnostics) ?? {
      schemaVersion: 1, state: "unavailable", events: [],
    },
    compatibility: {
      state: "available",
      mode: compatibility.mode,
      detail: compatibility,
    },
  };
}

/** The running app, and how the last one ended: both live in the channel's control directory. */
export async function inspectApp({ controlDirectory }) {
  const app = await inspectAppRuntime({ descriptorPath: join(controlDirectory, "server.json") });
  return { ...app, lastExit: inspectAppExit({ controlDirectory, app }) };
}

/** Package freshness is independent of the app's frontend/backend protocol check. */
function cliFreshness(cli, app) {
  const comparedTo = app.state === "running" &&
    comparePackageVersions(app.packageVersion, app.packageVersion) === 0 ? app.packageVersion : null;
  const order = comparePackageVersions(cli.packageVersion, comparedTo);
  if (order === null) return { state: "unknown", comparedTo };
  return { state: order < 0 ? "older" : order > 0 ? "newer" : "current", comparedTo: app.packageVersion };
}

export function createDiagnosticReport({
  cli,
  app,
  hmux,
  hub = null,
  runtimeIdentity = null,
  refusals = null,
  selectedChannel = app.channel ?? null,
  now = Date.now(),
}) {
  const issues = [];
  const identity = runtimeIdentityFindings(runtimeIdentity);
  const freshness = cliFreshness(cli, app);
  if (freshness.state === "older") issues.push("cli_older_than_app");
  if (!cli.pathMatchesCurrent) issues.push("cli_path_mismatch");
  if (app.state !== "running") {
    issues.push(`app_${app.state}`);
  } else if (app.compatibility.state !== "available") {
    issues.push(`app_compatibility_${app.compatibility.state}`);
  } else if (app.compatibility.mode !== "current") {
    issues.push(`app_${String(app.compatibility.mode).replaceAll("-", "_")}`);
  }
  if (!hmux.compatible) issues.push("hmux_incompatible");
  issues.push(...identity.issues);
  return {
    schemaVersion: 1,
    generatedAtMs: now,
    status: issues.length === 0 ? "ok" : "degraded",
    issues,
    cli: { ...cli, freshness },
    app,
    hmux,
    ...(hub ? { hub } : {}),
    ...(runtimeIdentity ? { runtimeIdentity } : {}),
    ...(refusals ? { refusals } : {}),
    selectedChannel,
    recovery: {
      backendHealth: "not_inspected",
      sessionState: "not_inspected",
      checks: ["dure backend health --json", "dure runs ls --json"],
      steps: [
        ...(freshness.state === "older" ? [
          "This session is using an older Dure CLI and bundled agent guides than the running app. App compatibility describes the frontend/backend pair, not this CLI's freshness.",
          "Use the selected app channel's stable channel launcher for subsequent commands, or open a new terminal in that same app to get its current tool PATH. Existing agents can keep running without restarting. Check dure version, dure diagnostics --json and dure skills get dure through that launcher; do not change the app channel or replay pending operations.",
          ...(cli.channelLauncher && cli.channelLauncher.channel === selectedChannel
            ? [`Verified channel launcher: ${cli.channelLauncher.path} (package ${cli.channelLauncher.packageVersion}).`]
            : []),
        ] : []),
        // Which Dure copy owns the app, this session and other live process
        // trees comes before any advice to reopen or restart the app.
        ...identity.steps,
        "An unreachable app is not proof that sessions exited. Hmux compatibility checks the executable, not live session health.",
        "Keep the same Dure executable, app channel and backend selection for these read-only checks. Inspect the affected session with dure inspect <session-id> --workspace <workspace-id> --json.",
        ...(app.state === "listener_failed" ? [
          "The app is still running, but it stopped restarting its local API listener after repeated failures; app.localApi.lastFailure says why. Save unsent drafts, then quit and reopen the app to restore it.",
        ] : []),
        ...(app.state !== "running" ? [
          "Reopen the selected app channel if it is stopped. For a development app, use pnpm app:dev from its owning checkout. A different running channel does not repair this channel.",
          "Managed sessions run independently of the app. Reopening the app reconnects presentation; it does not itself stop those sessions. Save unsent drafts before closing a running app; do not stop Hosts, reset data or create replacement Runs to repair app reachability.",
        ] : []),
        "Do not resend after an uncertain message result. Keep its receipt or idempotency key and inspect the original delivery first.",
      ],
    },
  };
}

export function parseDiagnosticRequirements(value) {
  if (value === undefined) return [...DEFAULT_DIAGNOSTIC_REQUIREMENTS];
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new Error(
      "--require must specify one or more comma-separated values from app,hmux,path,cli.",
    );
  }
  const requirements = [];
  for (const requirement of value.split(",").map((item) => item.trim())) {
    if (!DIAGNOSTIC_REQUIREMENTS.has(requirement)) {
      throw new Error(
        "Unknown diagnostics requirement. Supported values: app,hmux,path,cli",
      );
    }
    if (!requirements.includes(requirement)) requirements.push(requirement);
  }
  return requirements;
}

export function evaluateDiagnosticCheck(report, required) {
  const passed = {
    cli: ["current", "newer"].includes(report.cli?.freshness?.state),
    app:
      report.app?.state === "running" &&
      report.app.compatibility?.state === "available" &&
      report.app.compatibility.mode === "current",
    hmux: report.hmux?.compatible === true,
    path: report.cli?.pathMatchesCurrent === true,
  };
  const failed = required.filter((requirement) => !passed[requirement]);
  return {
    required: [...required],
    failed,
    passed: failed.length === 0,
  };
}

function label(value) {
  if (value === true) return "yes";
  if (value === false) return "no";
  return typeof value === "string"
    ? value.replace(/[\u0000-\u001f\u007f]/g, "?")
    : (value ?? "unknown");
}

export function formatVersion(identity) {
  const build = identity.buildId ? ` (${identity.buildId})` : " (source)";
  return `dure ${identity.packageVersion}${build}`;
}

/** `dure version --json`. */
export function versionReport(identity) {
  return {
    schemaVersion: 1,
    command: identity.command,
    packageVersion: identity.packageVersion,
    buildId: identity.buildId,
    sourceRevision: identity.sourceRevision,
    installation: identity.installation,
    binary: identity.resolvedPath,
  };
}

function bundleLine(bundle) {
  return `${label(bundle.bundlePath)} (${label(bundle.version)}) [${label(bundle.location)}]`;
}

function formatRuntimeIdentity(identity) {
  if (!identity) return [];
  if (identity.state === "unsupported_platform") return ["runtime_identity:", "  state: unsupported_platform"];
  const backups = identity.retainedBackups;
  return [
    "runtime_identity:",
    `  state: ${label(identity.state)}`,
    `  current_bundle: ${label(identity.currentBundlePath)}`,
    `  app_bundle: ${identity.app ? `${bundleLine(identity.app)} pid ${identity.app.processId}` : "unknown"}`,
    ...(identity.backend
      ? [
          `  backend_launch: ${label(identity.backend.launchMode)} (pid ${identity.backend.processId}${
            identity.backend.starterProcessId !== null
              ? `, starter pid ${identity.backend.starterProcessId}`
              : ""
          })`,
        ]
      : []),
    `  session_bundle: ${identity.session
      ? `${bundleLine(identity.session)} via ${label(identity.session.role)} pid ${identity.session.processId} (${label(identity.session.attribution)})`
      : "none"}`,
    ...(identity.session?.launchMode ? [`  session_launch: ${label(identity.session.launchMode)}`] : []),
    ...((identity.sessions?.length ?? 0) > 0
      ? [
          "  sessions:",
          ...identity.sessions.map((entry) =>
            `    - host pid ${entry.processId}: ${label(entry.launchMode)}${
              entry.starterProcessId !== null ? ` (starter pid ${entry.starterProcessId})` : ""
            }`),
        ]
      : []),
    ...(identity.otherBundles ?? []).flatMap((group) => [
      `  other_bundle: ${bundleLine(group)}`,
      ...group.processes.map((entry) =>
        `    - pid ${entry.processId} ${label(entry.role)}: ${entry.descendantCount} descendants${
          entry.descendantCommands.length > 0 ? ` (${entry.descendantCommands.map(label).join(", ")})` : ""}`),
    ]),
    ...(identity.integrationFiles ?? []).map((file) => `  integration_file: ${label(file.name)} -> ${
      file.bundlePath ? `${label(file.bundlePath)} [${label(file.location)}]${file.exists ? "" : " (missing)"}` : "no app bundle"}`),
    `  retained_backups: ${label(backups?.root)} (${label(backups?.state)})`,
    ...(backups?.entries ?? []).map((entry) => `    - ${label(entry.name)}: ${label(entry.state)}${
      entry.processIds.length > 0 ? ` pids ${entry.processIds.join(",")}` : ""}`),
  ];
}

function formatLocalApi(localApi) {
  if (!localApi) return ["  local_api: unknown"];
  const failure = localApi.lastFailure;
  return [
    `  local_api: ${localApi.state} (restarts ${localApi.restarts}, skipped probes ${localApi.skippedProbes})`,
    ...(failure ? [
      `  local_api_last_failure: ${label(failure.reason)} (open descriptors ${label(failure.openDescriptors)}, threads ${label(failure.threads)}, at ${new Date(failure.atUnixMs).toISOString()})`,
    ] : []),
  ];
}

export function formatDiagnosticReport(report) {
  const compatibility = report.app.compatibility;
  const webview = report.app.webviewDiagnostics;
  const paneRecovery = report.app.paneRecoveryDiagnostics;
  const dictation = report.app.dictationDiagnostics;
  const checkLines = report.check
    ? [
        "check:",
        `  required: ${report.check.required.join(",")}`,
        `  passed: ${label(report.check.passed)}`,
        `  failed: ${report.check.failed.join(",") || "none"}`,
      ]
    : [];
  return [
    `Dure diagnostics: ${report.status}`,
    "cli:",
    `  version: ${report.cli.packageVersion}`,
    `  build: ${label(report.cli.buildId)}`,
    `  invoked_as: ${report.cli.invokedAs}`,
    `  deprecated_invocation: ${label(report.cli.deprecatedInvocation)}`,
    `  binary: ${label(report.cli.resolvedPath)}`,
    `  path_binary: ${label(report.cli.pathResolvedPath)}`,
    `  path_matches: ${label(report.cli.pathMatchesCurrent)}`,
    `  freshness: ${label(report.cli.freshness?.state)}`,
    `  compared_app_version: ${label(report.cli.freshness?.comparedTo)}`,
    "app:",
    `  status: ${report.app.state}`,
    `  channel: ${label(report.selectedChannel ?? report.app.channel)}`,
    `  version: ${label(report.app.packageVersion)}`,
    `  build: ${label(report.app.buildId)}`,
    `  source_revision: ${label(compatibility.detail?.frontendSourceRevision)}`,
    `  worktree_overlay: ${label(compatibility.detail?.frontendWorktreeOverlay)}`,
    `  compatibility: ${compatibility.mode ?? compatibility.state}`,
    ...formatLocalApi(report.app.localApi),
    ...formatAppExitLines(report.app.lastExit),
    "webview:",
    `  state: ${webview?.state ?? "unavailable"}`,
    `  retained_events: ${webview?.events.length ?? 0}`,
    ...(webview?.events.slice(-8).map((event) =>
      `  - ${event.windowLabel}: ${event.level} ${event.code} (${event.source}, count ${event.count})`) ?? []),
    "pane_recovery:",
    `  state: ${paneRecovery?.state ?? "unavailable"}`,
    `  retained_events: ${paneRecovery?.events.length ?? 0}`,
    ...(paneRecovery?.events.slice(-8).map((event) =>
      `  - ${event.agentId ?? "unidentified"}: ${event.stage} ${event.code} (count ${event.count}, last ${new Date(event.lastSeenMs).toISOString()})`) ?? []),
    "dictation:",
    `  state: ${dictation?.state ?? "unavailable"}`,
    `  retained_events: ${dictation?.events.length ?? 0}`,
    ...(dictation?.events.slice(-8).map((event) =>
      `  - ${event.fault} (count ${event.count}, last ${new Date(event.lastSeenMs).toISOString()})`) ?? []),
    "hmux:",
    `  command: ${label(report.hmux.command)}`,
    `  version: ${label(report.hmux.version)}`,
    `  compatible: ${label(report.hmux.compatible)}`,
    ...formatHubRunLines(report.hub),
    ...formatRuntimeIdentity(report.runtimeIdentity),
    ...formatRefusalLines(report.refusals),
    ...checkLines,
    "issues:",
    ...(report.issues.length === 0
      ? ["  none"]
      : report.issues.map((issue) => `  - ${issue}`)),
    ...(report.recovery ? [
      "recovery:",
      `  backend_health: ${report.recovery.backendHealth}`,
      `  session_state: ${report.recovery.sessionState}`,
      ...report.recovery.checks.map((command) => `  check: ${command}`),
      ...report.recovery.steps.map((step) => `  - ${step}`),
    ] : []),
  ].join("\n");
}
