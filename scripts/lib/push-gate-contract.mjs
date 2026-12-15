import { buildsGhosttyProof } from "../ensure-ghostty-vt-proof.mjs";

export const PUSH_GATE_ORDER = Object.freeze([
  // The all-JS gate substitution in scriptForPushGateScope assumes frontend
  // is the first scope; keep frontend first.
  "frontend",
  "design-coverage",
  "tooling",
  "qa-tooling",
  "script-tests",
  "app-core",
  "process",
  "sampler",
  // The wire definitions the phone and the computer link, and the deployed
  // service that links them. The classifier (`push-gate-scope.mjs`) names
  // both; a name missing here stops every change to those crates with
  // "unknown local verification push gate scope".
  "hub-protocol",
  "hub-client",
  "team-qa",
  "relay",
  // A deployed service that no crate of the repository links, so it is its
  // only consumer; without its name here the runner would not know the scope
  // the classifier names.
  "feedback",
  "hmux-core",
  "terminal-state-protocol",
  "hmux-mobile-compat",
  "desktop",
  "mobile-web",
  "mobile-rust",
]);

export const PUSH_GATE_SCRIPTS = Object.freeze({
  "design-coverage": "verify:push:design-coverage",
  frontend: "verify:push:frontend",
  tooling: "verify:push:tooling",
  "qa-tooling": "verify:push:qa-tooling",
  "script-tests": "verify:push:script-tests",
  "app-core": "verify:push:app-core",
  process: "verify:push:process",
  sampler: "verify:push:sampler",
  "hub-protocol": "verify:push:hub-protocol",
  "hub-client": "verify:push:hub-client",
  "team-qa": "verify:push:team-qa",
  relay: "verify:push:relay",
  feedback: "verify:push:feedback",
  "hmux-core": "verify:push:hmux-core",
  "terminal-state-protocol": "verify:push:terminal-state-protocol",
  "hmux-mobile-compat": "verify:push:hmux-mobile-compat",
  desktop: "verify:push:desktop",
  "mobile-web": "verify:push:mobile-web",
  "mobile-rust": "verify:push:mobile-rust",
});

// What each suite needs besides Node and the installed dependencies, so that
// `pnpm gate:scope` can say where it runs. `host` names the computers it is
// limited to: "unix" (macOS or Linux) or "apple-silicon" (it builds the pinned
// Ghostty terminal core, which only a Mac with Apple silicon can prepare); null
// is no known limit. `rust` lists the toolchains it runs, "pinned" being the
// one rust-toolchain.toml names. `onLinux` is the script that runs the part of
// an Apple-silicon suite that Linux can check.
const NODE_ONLY = Object.freeze({ host: null, rust: Object.freeze([]) });
const PINNED_RUST = Object.freeze({ host: null, rust: Object.freeze(["pinned"]) });
const GHOSTTY_CORE = Object.freeze({
  host: "apple-silicon",
  rust: Object.freeze(["pinned", "1.85.0"]),
  onLinux: "verify:push:rust-linux",
});
export const PUSH_GATE_NEEDS = Object.freeze({
  frontend: NODE_ONLY,
  "design-coverage": NODE_ONLY,
  tooling: NODE_ONLY,
  // It parses the QA shell and Python scripts with sh and python3.
  "qa-tooling": Object.freeze({ host: "unix", rust: Object.freeze([]) }),
  // Some fixtures run cargo and rustc, others zsh and python3, and the runner
  // starts corepack without a shell, which finds no command file on Windows.
  "script-tests": Object.freeze({ host: "unix", rust: Object.freeze(["pinned"]) }),
  "app-core": PINNED_RUST,
  process: PINNED_RUST,
  sampler: Object.freeze({ host: "unix", rust: Object.freeze(["pinned"]) }),
  "hub-protocol": PINNED_RUST,
  "hub-client": PINNED_RUST,
  "team-qa": PINNED_RUST,
  relay: PINNED_RUST,
  feedback: PINNED_RUST,
  "hmux-core": GHOSTTY_CORE,
  // Its package script is POSIX shell.
  "terminal-state-protocol": Object.freeze({ host: "unix", rust: Object.freeze(["1.85.0"]) }),
  "hmux-mobile-compat": PINNED_RUST,
  desktop: GHOSTTY_CORE,
  "mobile-web": NODE_ONLY,
  "mobile-rust": PINNED_RUST,
});

const HOST_NAMES = Object.freeze({
  unix: "macOS or Linux",
  "apple-silicon": "a Mac with Apple silicon",
});
// From no limit to the narrowest.
const HOSTS = Object.freeze([null, "unix", "apple-silicon"]);

/** Whether a computer with this Node `platform` and `arch` meets these needs. */
export function pushGateRunsOn({ host }, { platform, arch }) {
  if (host === "apple-silicon") return buildsGhosttyProof({ platform, arch });
  if (host === "unix") return platform !== "win32";
  return true;
}

/** The needs as a phrase, or "" when Node is enough. */
export function describePushGateNeeds({ host, rust }) {
  const toolchains = rust.map((toolchain) =>
    toolchain === "pinned" ? "from rust-toolchain.toml" : toolchain,
  );
  return [
    host ? HOST_NAMES[host] : null,
    toolchains.length > 0 ? `Rust ${toolchains.join(" and ")}` : null,
  ]
    .filter(Boolean)
    .join("; ");
}

export function pushGateNeeds(scope) {
  const needs = PUSH_GATE_NEEDS[scope];
  if (!needs) throw new Error(`missing needs for scope: ${scope}`);
  return needs;
}

/** What a script that runs the checks of all these scopes needs. */
function combinedPushGateNeeds(scopes) {
  const needs = scopes.map(pushGateNeeds);
  if (needs.length === 1) return needs[0];
  const host = HOSTS[Math.max(...needs.map(({ host }) => HOSTS.indexOf(host)))];
  const rust = Object.freeze([...new Set(needs.flatMap(({ rust }) => rust))]);
  const onLinux = needs.find((need) => need.onLinux)?.onLinux;
  return Object.freeze(onLinux ? { host, rust, onLinux } : { host, rust });
}

export const ALL_JAVASCRIPT_GATE_SCRIPT = "verify:push:all-js:checks";

const ALL_JAVASCRIPT_COVERED_GATE_SCRIPTS = Object.freeze({
  tooling: "verify:push:tooling:syntax",
  "qa-tooling": "verify:push:qa-tooling:syntax",
  "script-tests": null,
});

export function scriptForPushGateScope(scope, allScopes = false) {
  const directScript = PUSH_GATE_SCRIPTS[scope];
  if (typeof directScript !== "string") {
    throw new Error(`missing verification script for scope: ${scope}`);
  }
  if (scope === "frontend" && allScopes) return ALL_JAVASCRIPT_GATE_SCRIPT;
  if (
    allScopes &&
    Object.hasOwn(ALL_JAVASCRIPT_COVERED_GATE_SCRIPTS, scope)
  ) {
    return ALL_JAVASCRIPT_COVERED_GATE_SCRIPTS[scope];
  }
  return directScript;
}

// The scopes whose checks the all-JavaScript gate runs instead of a script of
// their own.
const ALL_JAVASCRIPT_ABSORBED_SCOPES = Object.freeze(
  Object.keys(ALL_JAVASCRIPT_COVERED_GATE_SCRIPTS).filter(
    (scope) => ALL_JAVASCRIPT_COVERED_GATE_SCRIPTS[scope] === null,
  ),
);

/** Each script to run for these scopes, with what it needs (PUSH_GATE_NEEDS). */
export function pushGatePlan(scopes) {
  const allScopes =
    scopes.length === PUSH_GATE_ORDER.length &&
    scopes.every((scope, index) => scope === PUSH_GATE_ORDER[index]);
  return scopes.flatMap((scope) => {
    const script = scriptForPushGateScope(scope, allScopes);
    if (!script) return [];
    const runs =
      script === ALL_JAVASCRIPT_GATE_SCRIPT
        ? [scope, ...ALL_JAVASCRIPT_ABSORBED_SCOPES]
        : [scope];
    return [{ scope, script, needs: combinedPushGateNeeds(runs) }];
  });
}

export function fullPushGateScriptNames() {
  return PUSH_GATE_ORDER.flatMap((scope) =>
    scriptForPushGateScope(scope, true) ?? [],
  );
}
