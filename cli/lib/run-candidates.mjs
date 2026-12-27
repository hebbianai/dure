// The candidates of a selector that fits several Agents, as text shows them.
// A leaf, so a command that prints them needs none of the selection.
import { dureCommandLine } from "./dure-command-line.mjs";
import { iso, time } from "./owner-record.mjs";
import { nameOrShortId, shortIds } from "./short-id.mjs";

/** A backend as text says where an Agent runs. */
export const backendPlace = (id) => (id === "local" ? "this computer" : id);

/** What a candidate is called, and its handle where that is another word. */
function calledWithHandle({ name, givenName, handle = givenName ? name : undefined }) {
  const called = givenName ?? name ?? "-";
  return handle && handle !== called ? `${called} (handle ${handle})` : called;
}

/** Each candidate by name, with its handle where that differs, where it runs
 * when one runs on a server, and the command that selects only it: by its
 * `selector`, or, when no name can, by the Agent ID its exact `retry`
 * carries, whole unless `short` text asks for the beginning that fits no
 * other candidate and is none of the `besides` words, such as the one that
 * selected them all (short-id.mjs). A message --json also carries keeps it
 * whole. */
export function formatRunCandidates(candidates = [], { short = false, besides = [] } = {}) {
  const show = short ? shortIds(candidates.map((candidate) => candidate.agentId), besides) : (id) => id;
  const several = candidates.some(({ backendId }) => backendId && backendId !== "local");
  return candidates.flatMap((candidate) => [
    `  ${calledWithHandle(candidate)}\t${candidate.project ?? candidate.projectId ?? "-"}\t` +
      `${candidate.state ?? candidate.launchState ?? "-"}${candidate.startedAtMs === undefined ? "" : started(candidate.startedAtMs)}` +
      (several && candidate.backendId ? `\ton ${backendPlace(candidate.backendId)}` : ""),
    `    ${dureCommandLine(candidate.retry.map((arg) =>
      arg === candidate.agentId ? nameOrShortId(candidate.selector ?? arg, arg, show) : arg))}`,
  ]);
}

const started = (at) => `\tstarted ${time(at) === null ? "unknown" : iso(at)}`;
