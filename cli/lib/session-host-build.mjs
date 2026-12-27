import { agentDisplayName } from "./client-registry.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { calledNow } from "./run-agent-selection.mjs";
import { namingProjection } from "./session-naming.mjs";

// The Dure build each session's Host runs, against the build installed on the
// computer whose Hmux a listing reads (#2694). A Host keeps the build it was
// started with: an update installs a new build for the Hosts that start after
// it, so a session that was already running keeps every bug fixed since,
// until it moves to a new Host. A build id is the Dure release that made it,
// then `+` and build metadata: 0.2.136+f384a6bb3981.

// How Hmux names an installed build (hmux-client `safe_build_id`).
const BUILD_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/;

function buildId(value) {
  return typeof value === "string" && BUILD_ID.test(value) ? value : null;
}

/** The release a person knows a build by: its id up to `+`. */
function release(id) {
  return id.split("+", 1)[0];
}

/** The build Hmux starts new Hosts from, as its capability manifest
 * (`hmux capabilities --json`) names it, or null. */
export function installedHostBuild(manifest) {
  return buildId(manifest?.buildInfo?.buildId);
}

/** `current` on the installed build, `older` on an older release, `other` on
 * any other build, and `unknown` when the installed build is not known. */
function hostBuildState(id, installedId) {
  if (installedId === null) return "unknown";
  if (id === installedId) return "current";
  return comparePackageVersions(id, installedId) < 0 ? "older" : "other";
}

/** A row's `hostBuild` from its Host record's `host_build_version`, or null
 * when the record names no build. */
export function sessionHostBuild(hostBuildVersion, installedId = null) {
  const id = buildId(hostBuildVersion);
  if (id === null) return null;
  const installed = buildId(installedId);
  return {
    id,
    version: release(id),
    installedId: installed,
    installedVersion: installed === null ? null : release(installed),
    state: hostBuildState(id, installed),
  };
}

const COLUMN_NOTE = { older: " (older)", other: " (not installed)" };

/** The `HOST` column: the version, marked when it is not the installed one. */
export function hostBuildColumn(session) {
  const build = session.hostBuild;
  return build ? `${build.version}${COLUMN_NOTE[build.state] ?? ""}` : "-";
}

const isLiveOffInstalled = (session) =>
  session.liveness.state === "alive" && ["older", "other"].includes(session.hostBuild?.state);

/** The command that previews moving a row's Agent to a new Host, naming it
 * when the row names exactly one Agent with a project. With
 * `--confirm-restart` it does what the preview says: a restart between the
 * Agent's turns where its backend can, or what it does instead. */
function rehostPreview(agents) {
  const [agent] = agents;
  const name = agent && calledNow({ givenName: agent.givenName, name: agentDisplayName(agent) });
  return agents.length === 1 && agent.project && name
    ? dureCommandLine(["hmux", "rehost", "--name", `${agent.project}/${name}`])
    : "dure hmux rehost --name <project/agent>";
}

/** One line for the live rows whose Host is not on the installed build, if
 * there are any. */
export function hostBuildNotices(sessions) {
  const off = sessions.filter(isLiveOffInstalled);
  if (off.length === 0) return [];
  const installed = off[0].hostBuild.installedVersion;
  const subject = off.length === 1 ? "1 live session runs" : `${off.length} live sessions run`;
  const preview = rehostPreview(off.length === 1 ? namingProjection(off[0]).agents : []);
  return [`${subject} a Host other than the installed Dure ${installed} (HOST). ` +
    "A Host keeps the build it started with, and its bugs, until its session moves to a new Host. " +
    `Preview moving an agent, between its turns where its backend can, and add --confirm-restart to do what the preview says: ${preview}`];
}
