import path from "node:path";

// The discovery roots a script reads Hmux sessions from, in the order Hmux
// itself resolves them: an explicit HMUX_DISCOVERY_ROOT alone, otherwise the
// canonical Dure root followed by the bounded legacy roots.
export function defaultDiscoveryRoots(environment = process.env, platform = process.platform) {
  if (environment.HMUX_DISCOVERY_ROOT !== undefined) {
    if (!environment.HMUX_DISCOVERY_ROOT) {
      throw new Error("HMUX_DISCOVERY_ROOT must not be empty");
    }
    return [path.resolve(environment.HMUX_DISCOVERY_ROOT)];
  }
  const home = environment.HOME;
  const roots = [];
  if (environment.DURE_HOME) {
    roots.push(path.join(environment.DURE_HOME, "state/hmux-hosts"));
  } else if (home) {
    roots.push(path.join(home, ".dure/state/hmux-hosts"));
  } else {
    throw new Error("HMUX_DISCOVERY_ROOT, DURE_HOME, or HOME is required");
  }
  if (environment.HEBBIAN_HOME) {
    roots.push(path.join(environment.HEBBIAN_HOME, "state/hebbian-agent/hmux-hosts"));
  }
  if (home && platform === "darwin") {
    roots.push(
      path.join(home, "Library/Application Support/hebbian/hebbian-agent/hmux-hosts"),
    );
  }
  if (home && platform !== "darwin") {
    roots.push(
      path.join(
        environment.XDG_STATE_HOME || path.join(home, ".local/state"),
        "hebbian/hebbian-agent/hmux-hosts",
      ),
    );
  }
  return [...new Set(roots.map((root) => path.resolve(root)))];
}
