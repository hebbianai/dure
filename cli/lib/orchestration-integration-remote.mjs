import { TextDecoder } from "node:util";
import { gzipSync } from "node:zlib";
import {
  loadBackendProfiles,
  selectBackendProfile,
  sshProfileReferences,
} from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { exchangeOverSshProfile } from "./backend-ssh-dial.mjs";
import {
  BackendTransportError,
  buildSshStdinShellArgv,
  exchangeSshBackendRequest,
  failSshExchange,
  performBackendProfileRequest,
} from "./backend-transport.mjs";
import { INSTALLABLE_PROVIDERS } from "./orchestration-integration-target.mjs";
import { createOrchestrationIntegrationDeliveryPackage } from "./orchestration-integration-bundle.mjs";
import {
  integrationStatusExpectation,
  isOrchestrationIntegrationReceipt,
  receiptMatchesInstall,
} from "./orchestration-integration.mjs";

const MAX_DELIVERY_RESPONSE_BYTES = 256 * 1024;
// What one delivery may spend of each part of its script. The decoded archive
// (the base64 payload, a third larger than its files) also bounds the
// worker's gunzip; the compressed archive is what crosses the wire. All are
// checked here, and the decoded one again inside the script sent with each
// delivery. Dure installed on the worker checks none, so an older worker
// accepts a newer bound. The script carries the compressed archive in base64,
// about 1.4 times its size, so the script's bound stays the outer one: the
// compressed archive's 448 KiB fills the script to about 91%. The payload grows
// with the CLI: #4519 took it past 80% of both archives' bounds, connecting
// to servers from Windows (#1954) past 80% of the compressed one's, and
// project redaction (#5696), delivery timelines (#5723), and quote verification
// (#5695) past 80% of that bound again.
const DELIVERY_BUDGETS = Object.freeze({
  decodedArchive: 1280 * 1024,
  compressedArchive: 448 * 1024,
  script: 672 * 1024,
});
const DELIVERY_KIND = "dure.orchestration.integration_delivery";
const DELIVERY_ERROR_KIND = "dure.orchestration.integration_delivery_error";
const MUTATIONS = new Set(["install", "update", "uninstall"]);
// The Node of the Dure CLI `dure install --global` put in the home, through its
// `current` pointer, which the integration also names for its lifecycle hook.
const INSTALLED_DURE_NODE = ".local/share/hebbian-ide-cli/current/bin/node";
const SHA256 = /^[a-f0-9]{64}$/;

const MESSAGES = Object.freeze({
  orchestration_integration_remote_capability_missing:
    "the SSH worker profile does not provide orchestration.invoke",
  orchestration_integration_remote_global_required:
    "SSH worker integration currently requires --global",
  orchestration_integration_remote_invalid:
    "the SSH worker integration request is invalid",
  orchestration_integration_remote_profile_required:
    "SSH worker integration requires an explicit SSH backend profile",
  orchestration_integration_remote_receipt_invalid:
    "the SSH worker returned an invalid integration receipt",
  orchestration_integration_remote_transport_required:
    "the selected integration profile is not an SSH transport",
});

class RemoteOrchestrationIntegrationError extends Error {
  constructor(code, options = {}) {
    super(
      options.message ?? MESSAGES[code] ?? "SSH worker integration failed",
      options,
    );
    this.code = code;
    this.details = options.details;
    this.name = "RemoteOrchestrationIntegrationError";
  }
}

function fail(code, options) {
  throw new RemoteOrchestrationIntegrationError(code, options);
}

/** The script that delivers a package to an SSH worker's shell, and the bytes
 * each of its parts spends of its budget in DELIVERY_BUDGETS. */
export function deliveryScript(deliveryPackage) {
  // Pin file count and decoded content bytes to the generated manifest. The
  // compressed wire budget must not also limit uncompressed file contents.
  const decodedArchive = Buffer.from(
    JSON.stringify({
      schemaVersion: deliveryPackage.schemaVersion,
      kind: deliveryPackage.kind,
      digest: deliveryPackage.digest,
      files: deliveryPackage.files,
    }),
    "utf8",
  );
  const contentBytes = deliveryPackage.files.reduce(
    (total, file) => total + Buffer.from(file.content, "base64").byteLength, 0,
  );
  const compressedArchive = gzipSync(decodedArchive);
  const chunks = compressedArchive
    .toString("base64")
    .match(/.{1,96}/gu)
    ?.map((chunk) => JSON.stringify(chunk)) ?? [];
  const encoded = `[${chunks.join(",")}].join("")`;
  const bootstrap = `const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const root = fs.realpathSync(process.argv[2]);
const archive = JSON.parse(require("node:zlib").gunzipSync(Buffer.from(${encoded}, "base64"), { maxOutputLength: ${DELIVERY_BUDGETS.decodedArchive} }).toString("utf8"));
if (archive?.schemaVersion !== 1 || archive?.kind !== "dure.orchestration.integration_package" || !Array.isArray(archive.files) || archive.files.length !== ${deliveryPackage.files.length} || !/^[a-f0-9]{64}$/.test(archive.digest)) process.exit(70);
const digest = crypto.createHash("sha256").update("dure.orchestration.integration-package/v1\\0");
const seen = new Set();
let previous = "";
let total = 0;
for (const file of archive.files) {
  if (!file || typeof file.path !== "string" || typeof file.content !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._+/-]{0,255}$/.test(file.path) || file.path.includes("//") || file.path.split("/").some((part) => part === "." || part === "..") || seen.has(file.path) || (previous && previous >= file.path)) process.exit(71);
  const content = Buffer.from(file.content, "base64");
  if (content.toString("base64") !== file.content) process.exit(72);
  total += content.byteLength;
  if (total > ${contentBytes}) process.exit(73);
  seen.add(file.path);
  previous = file.path;
  digest.update(file.path + "\\0").update(content).update("\\0");
  const destination = path.resolve(root, file.path);
  if (!destination.startsWith(root + path.sep)) process.exit(74);
  fs.mkdirSync(path.dirname(destination), { recursive: true, mode: 0o700 });
  fs.writeFileSync(destination, content, { flag: "wx", mode: 0o600 });
}
if (total !== ${contentBytes}) process.exit(73);
if (digest.digest("hex") !== archive.digest) process.exit(75);
`;
  const missingNode = JSON.stringify({
    schemaVersion: 1,
    kind: DELIVERY_ERROR_KIND,
    deliveryDigest: deliveryPackage.digest,
    error: {
      code: "orchestration_integration_remote_failed",
      message: "Node.js is unavailable on the SSH worker",
    },
  });
  const script = Buffer.from(
    `set -eu
umask 077
dure_stage_root=/tmp
dure_stage=$(mktemp -d "$dure_stage_root/dure-orchestration-delivery.XXXXXX")
case "$dure_stage" in "$dure_stage_root"/dure-orchestration-delivery.??????) ;; *) exit 65 ;; esac
cleanup() { rm -rf -- "$dure_stage"; }
trap cleanup EXIT HUP INT TERM
dure_node=$(command -v node || true)
if [ -z "$dure_node" ] && [ -s "$HOME/.nvm/nvm.sh" ]; then
  NVM_DIR="$HOME/.nvm"
  export NVM_DIR
  . "$NVM_DIR/nvm.sh"
  dure_node=$(command -v node || true)
fi
# A host set up by dure backend install has only the Node its Dure CLI bundles.
if [ -z "$dure_node" ] && [ -x "$HOME/${INSTALLED_DURE_NODE}" ]; then
  dure_node="$HOME/${INSTALLED_DURE_NODE}"
fi
if [ -z "$dure_node" ]; then
  printf '%s' '${missingNode}'
  exit 0
fi
"$dure_node" - "$dure_stage" <<'DURE_ORCHESTRATION_BOOTSTRAP_V1'
${bootstrap}
DURE_ORCHESTRATION_BOOTSTRAP_V1
DURE_INTEGRATION_DELIVERY_DIGEST='${deliveryPackage.digest}' "$dure_node" "$dure_stage/runner.mjs"
`,
    "utf8",
  );
  const parts = { decodedArchive, compressedArchive, script };
  return {
    script,
    budgets: Object.entries(DELIVERY_BUDGETS).map(([part, limit]) => ({
      part,
      bytes: parts[part].byteLength,
      limit,
    })),
  };
}

function bootstrapSource(deliveryPackage) {
  const { script, budgets } = deliveryScript(deliveryPackage);
  if (budgets.some(({ bytes, limit }) => bytes > limit)) {
    fail("orchestration_integration_remote_invalid");
  }
  return script;
}

async function negotiateWorkerProfile(
  profile,
  references,
  { requestBackend, signal },
) {
  const response = await requestBackend(
    profile,
    {
      body: { schemaVersion: 1 },
      operation: "backend.ping",
      requiredCapabilities: ["orchestration.invoke"],
    },
    {
      resolveSshReferences: () => references,
      signal,
    },
  );
  if (
    !exactKeys(response.result, new Set(["schemaVersion", "status"])) ||
    response.result.schemaVersion !== 1 ||
    response.result.status !== "ready"
  ) {
    throw new BackendTransportError("backend_transport_malformed_response");
  }
  return response.backend;
}

/** The install a receipt the worker calls current must be. An install or
 * update answers with exactly what it delivered. A status reads the server's
 * integration by content, as the worker did: the server's own Dure CLI may
 * have installed it, as another build (#3093). */
function currentInstall(action, identity, { channel, transportRef }) {
  return action === "status"
    ? integrationStatusExpectation({
        identity,
        digest: identity.payloadDigest,
        channel,
        transportRef,
        global: true,
        byContent: true,
      })
    : {
        scope: "global",
        globalConfigurationApproved: true,
        version: identity.version,
        cliDigest: identity.cliDigest,
        digest: identity.payloadDigest,
        transportRef,
      };
}

function matchesCurrentReceipt(receipt, expected) {
  return receipt.status === "current" && receiptMatchesInstall(receipt, expected.current);
}

function parseDelivery(source, expected) {
  let delivery;
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(source);
    delivery = JSON.parse(text);
  } catch {
    fail("orchestration_integration_remote_receipt_invalid");
  }
  if (
    !exactKeys(
      delivery,
      new Set(
        delivery?.kind === DELIVERY_KIND
          ? ["schemaVersion", "kind", "deliveryDigest", "receipts"]
          : ["schemaVersion", "kind", "deliveryDigest", "error"],
      ),
    ) ||
    delivery.schemaVersion !== 1 ||
    delivery.deliveryDigest !== expected.deliveryDigest ||
    !SHA256.test(delivery.deliveryDigest)
  ) {
    fail("orchestration_integration_remote_receipt_invalid");
  }
  if (delivery.kind === DELIVERY_ERROR_KIND) {
    if (
      !exactKeys(delivery.error, new Set(["code", "message"])) ||
      delivery.error?.code !== "orchestration_integration_remote_failed" ||
      typeof delivery.error?.message !== "string" ||
      delivery.error.message.length < 1 ||
      delivery.error.message.length > 1_024 ||
      /[\u0000-\u001f\u007f]/u.test(delivery.error.message)
    ) {
      fail("orchestration_integration_remote_receipt_invalid");
    }
    throw new RemoteOrchestrationIntegrationError(delivery.error.code, {
      message: delivery.error.message,
      details: { message: delivery.error.message },
    });
  }
  if (
    delivery.kind !== DELIVERY_KIND ||
    !Array.isArray(delivery.receipts) ||
    delivery.receipts.length !== expected.providers.length
  ) {
    fail("orchestration_integration_remote_receipt_invalid");
  }
  const providers = new Set();
  for (const receipt of delivery.receipts) {
    if (
      !isOrchestrationIntegrationReceipt(receipt) ||
      (receipt.scope !== null && receipt.scope !== "global") ||
      !expected.providers.includes(receipt.provider) ||
      providers.has(receipt.provider) ||
      typeof receipt.status !== "string" ||
      receipt.apiVersion !== expected.apiVersion
    ) {
      fail("orchestration_integration_remote_receipt_invalid");
    }
    providers.add(receipt.provider);
    if (expected.action === "install" || expected.action === "update") {
      if (!matchesCurrentReceipt(receipt, expected)) {
        fail("orchestration_integration_remote_receipt_invalid");
      }
    } else if (expected.action === "uninstall") {
      if (
        receipt.status !== "removed" ||
        receipt.scope !== "global" ||
        receipt.digest !== expected.payloadDigest ||
        receipt.transportRef !== expected.transportRef ||
        receipt.globalConfigurationApproved !== true
      ) {
        fail("orchestration_integration_remote_receipt_invalid");
      }
    } else {
      if (
        !new Set(["current", "outdated", "missing", "invalid"]).has(
          receipt.status,
        ) ||
        (receipt.status === "current" &&
          !matchesCurrentReceipt(receipt, expected))
      ) {
        fail("orchestration_integration_remote_receipt_invalid");
      }
    }
  }
  return delivery.receipts;
}

export async function runRemoteOrchestrationIntegration(
  {
    action,
    approval,
    backend,
    channel,
    cliScriptPath,
    global,
    provider,
  },
  {
    environment = process.env,
    exchange = exchangeSshBackendRequest,
    requestBackend = performBackendProfileRequest,
    resolveSshReferences = resolveBackendSshReferencesFromEnvironment,
    signal,
    sshCommand,
  } = {},
) {
  if (
    !new Set(["install", "update", "uninstall", "status"]).has(action) ||
    typeof backend !== "string" ||
    backend.length === 0 ||
    (provider !== undefined && !INSTALLABLE_PROVIDERS.includes(provider))
  ) {
    fail("orchestration_integration_remote_profile_required");
  }
  if (!global) fail("orchestration_integration_remote_global_required");
  if (MUTATIONS.has(action) && !approval) {
    throw new Error(
      "global provider configuration requires --approve-global-config",
    );
  }
  const selection = selectBackendProfile(
    loadBackendProfiles({ environment }),
    { explicitId: backend, environment },
  );
  const profile = selection.profile;
  if (profile.transport.kind !== "ssh") {
    fail("orchestration_integration_remote_transport_required");
  }
  if (!profile.expected.capabilities.includes("orchestration.invoke")) {
    fail("orchestration_integration_remote_capability_missing");
  }
  const references = resolveSshReferences(
    sshProfileReferences(profile),
    environment,
  );
  const backendIdentity = await negotiateWorkerProfile(profile, references, {
    requestBackend,
    signal,
  });
  const transportRef = `ssh-profile:${profile.id}@${backendIdentity.generation}`;
  const deliveryPackage = createOrchestrationIntegrationDeliveryPackage(
    cliScriptPath,
    {
      schemaVersion: 1,
      action,
      approval: Boolean(approval),
      channel,
      global: true,
      ...(provider === undefined ? {} : { provider }),
      transportRef,
    },
  );
  const result = await exchangeOverSshProfile(
    profile,
    references,
    (material, options) => buildSshStdinShellArgv(profile, material, options),
    bootstrapSource(deliveryPackage),
    {
      deadlineMs: profile.deadlineMs,
      maxResponseBytes: MAX_DELIVERY_RESPONSE_BYTES,
      signal,
      sshCommand,
      sshExchange: exchange,
    },
  );
  if (result.kind !== "success") failSshExchange(result);
  return parseDelivery(result.stdout, {
    action,
    apiVersion: deliveryPackage.identity.apiVersion,
    current: currentInstall(action, deliveryPackage.identity, { channel, transportRef }),
    deliveryDigest: deliveryPackage.digest,
    payloadDigest: deliveryPackage.identity.payloadDigest,
    providers: provider === undefined ? INSTALLABLE_PROVIDERS : [provider],
    transportRef,
  });
}
