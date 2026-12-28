// `dure backend remove <ID> --plan <token>`: carries a plan out. The token is
// what the person saw, in short: it holds for ten minutes and for one use, and
// only while everything that would stop or go is still the same. The removal
// itself runs on the server, by the release in use there
// (backend-remove-here.mjs); this takes the profiles off this computer last, so
// one that is cut off can always be started again.

import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { HOST_BUSY_EXIT, hostText, INSTALL_ROOT } from "./backend-install-host.mjs";
import { withPinnedProfileHost } from "./backend-profile-add.mjs";
import { removeSshProfile } from "./backend-profile-files.mjs";
import { appHome } from "./backend-profiles.mjs";
import { HOST_LEFTOVERS_SCRIPT, hostRemoveScript, inHome } from "./backend-remove-host.mjs";
import { BackendRemoveError, planBackendRemoval, releaseUseText } from "./backend-remove.mjs";
import { describeSshFailure } from "./backend-ssh-dial.mjs";
import { stopsDigest } from "./backend-stops.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";

const TOKEN_HOLDS_MS = 10 * 60_000;
const TOKEN = /^([0-9a-z]{6,10})-([0-9a-f]{32})$/;
const SPENT = "backend-removals";
/** The backend gets half a minute to stop, and gigabytes to delete take time. */
const REMOVE_DEADLINE_MS = 10 * 60_000;
const MAX_REPORT_BYTES = 1024 * 1024;
const GENERATION = /^local-v1-[a-f0-9]{32}$/;

/** What would stop, go and stay, without what changes by itself: sizes, and
 * the programs that run at the moment. */
function covered({ profileId, destination, generation, refusal, continues, stops, removes, keeps, here }) {
  const sorted = (list) => list && [...list].sort();
  return {
    profileId, destination, generation, refusal: refusal?.code ?? null, continues,
    stops: {
      agents: sorted(stops.agents?.map(({ sessionId }) => sessionId)),
      schedules: sorted(stops.schedules), phones: sorted(stops.phones), teams: sorted(stops.teams),
    },
    removes: {
      ...removes,
      releases: sorted(removes.releases.map(({ name }) => name)),
      leftovers: sorted(removes.leftovers.map(({ name }) => name)),
      chatRuntime: removes.chatRuntime !== null,
    },
    releases: keeps.releases.map(({ name, uses, changed }) => ({ name, changed, uses: uses.map(({ use }) => use) })),
    profiles: sorted(here.profiles),
  };
}

const digest = (plan, until) =>
  createHash("sha256").update(JSON.stringify([until, covered(plan)])).digest("hex").slice(0, 32);

/** The token that carries `plan` out, or null when nothing can. */
export function removalToken(plan, now = Date.now()) {
  if (plan.refusal !== null) return null;
  const until = (now + TOKEN_HOLDS_MS).toString(36);
  return `${until}-${digest(plan, until)}`;
}

/** Throws unless `token` still holds, and spends it: a second use finds its
 * file there. The files of tokens that don't hold any more go. */
function spend(token, { profileId, environment, now }) {
  const [, until, sum] = TOKEN.exec(token ?? "") ?? [];
  if (until === undefined) throw new BackendRemoveError("backend_remove_token_invalid", { profileId });
  const expires = Number.parseInt(until, 36);
  if (!(expires > now && expires <= now + TOKEN_HOLDS_MS)) throw new BackendRemoveError("backend_remove_token_expired", { profileId });
  const folder = join(appHome(environment), SPENT);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  for (const name of readdirSync(folder)) {
    const [, held] = TOKEN.exec(name) ?? [];
    if (held !== undefined && Number.parseInt(held, 36) <= now) rmSync(join(folder, name), { force: true });
  }
  try {
    writeFileSync(join(folder, token), "", { flag: "wx", mode: 0o600 });
  } catch (error) {
    if (error?.code === "EEXIST") throw new BackendRemoveError("backend_remove_token_spent", { profileId });
    throw error;
  }
  return { until, sum };
}

/** What one line of the removal on the server says, or null for any other. */
function readLine(line) {
  try {
    const said = JSON.parse(line);
    return said && typeof said === "object" ? said : null;
  } catch {
    return null;
  }
}

const SAID = "dure.backend.remove_here";
/** Its steps that this computer knows, in the order they run. */
const STEPS = Object.freeze(["settings", "service", "phones", "backend", "files"]);

/** The lines the removal on the server said: its steps, and how it ended. */
function readLines(stdout) {
  const lines = (stdout ?? "").toString("utf8").split("\n").map(readLine);
  const of = (kind) => lines.filter((line) => line?.kind === `${SAID}${kind}`);
  return { step: hostText(of(".step").at(-1)?.step), error: of(".error").at(-1)?.error ?? null, report: of("").at(-1) ?? null };
}

/** Tells `onStep` each step as the server's line for it comes. */
function stepsAsTheyCome(onStep) {
  let begun = "";
  return (chunk) => {
    const lines = (begun + chunk.toString("utf8")).split("\n");
    begun = lines.pop();
    for (const said of lines.map(readLine)) {
      if (said?.kind === `${SAID}.step` && STEPS.includes(said.step)) onStep(said.step);
    }
  };
}

const records = (value) => (Array.isArray(value) ? value.filter((entry) => entry !== null && typeof entry === "object") : []);
const texts = (value) => (Array.isArray(value) ? value.map((entry) => hostText(String(entry))) : []);

/** For a person who would rather keep the backend that a removal left running
 * when it stopped at `step`: what it has lost by then, each with the command
 * that brings it back and whether that runs `there`, on the server. Empty once
 * nothing of it is left to keep, or while it lost nothing. */
function lostBy(step, { profileId, stops, removes }) {
  const began = STEPS.indexOf(step);
  if (began < 0 || step === "files") return [];
  return [
    began >= 1 && removes.service && { what: "service", command: `dure backend update ${profileId}` },
    removes.providerSettings.length > 0 &&
      { what: "settings", command: "dure integration install --global --approve-global-config", there: true },
    // That step gives them up first and then waits for them to hear it.
    began >= 2 && stops.phones.length > 0 && { what: "phones" },
  ].filter(Boolean);
}

const LOST = Object.freeze({
  service: "no longer starts with the server",
  settings: "has lost Dure's entries in Claude's and Codex's settings",
  phones: "may have given up its phones",
});

/** The same in a person's words; nothing where nothing was lost. */
function waysToKeep(lost) {
  if (lost.length === 0) return undefined;
  const back = lost.map(({ command, there }) =>
    command === undefined ? "pair its phones again" : `${there ? "on that server, " : ""}${command}`);
  return `Its backend may still run, but it ${new Intl.ListFormat("en").format(lost.map(({ what }) => LOST[what]))}. ` +
    `To keep it after all: ${back.join("; ")}`;
}

async function removeThere(host, plan, onStep) {
  const { continues, generation, stops } = plan;
  if (!GENERATION.test(generation) || host.profile.expected.generation !== generation) {
    throw new BackendRemoveError("backend_remove_plan_changed");
  }
  if (continues === "files") onStep("files");
  const script = continues === "files" ? HOST_LEFTOVERS_SCRIPT : hostRemoveScript(generation, stopsDigest(stops));
  const exchange = await host.run(SSH_STDIN_SHELL, Buffer.from(script, "utf8"), {
    deadlineMs: REMOVE_DEADLINE_MS,
    maxResponseBytes: MAX_REPORT_BYTES,
    onStdout: stepsAsTheyCome(onStep),
  });
  if (exchange?.kind === "nonzero" && exchange.code === HOST_BUSY_EXIT) throw new BackendRemoveError("backend_remove_host_busy");
  if (continues === "files") {
    if (exchange?.kind === "success") return null;
    const left = (exchange?.stdout ?? "").toString("utf8").split("\n").filter((line) => line.startsWith("left="));
    const detail = left.length > 0
      ? `these couldn't be deleted: ${left.map((line) => hostText(line.slice(5))).join(", ")}. Delete them yourself, then try again`
      : describeSshFailure(exchange);
    // Without a reason the connection ended, and the server may have finished.
    const reason = left.length > 0 ? "backend_remove_files_left" : undefined;
    throw new BackendRemoveError("backend_remove_stopped", { detail, step: "files", reason });
  }
  const { step, error, report } = readLines(exchange?.stdout);
  if (exchange?.kind === "success" && report !== null) return report;
  // It says each step as it begins one, so before the first nothing has changed.
  const lost = lostBy(step, plan);
  throw new BackendRemoveError(error !== null && step === null ? "backend_remove_refused" : "backend_remove_stopped", {
    detail: hostText(error?.message) || describeSshFailure(exchange),
    then: waysToKeep(lost),
    lost,
    step: step ?? null,
    reason: hostText(error?.code),
  });
}

/**
 * Removes the backend that `profileId` reaches, as the plan `token` stands for
 * said: from its server, and then its profiles from this computer. `onStep`
 * hears each step as it begins there.
 */
export async function removeBackend(
  { profileId, token },
  { environment = process.env, now = Date.now(), onStep = () => {}, ...given } = {},
) {
  const { until, sum } = spend(token, { profileId, environment, now });
  const plan = await planBackendRemoval({ profileId }, { environment, ...given });
  if (plan.refusal !== null) return plan;
  if (digest(plan, until) !== sum) throw new BackendRemoveError("backend_remove_plan_changed");
  const [report, destination] = await withPinnedProfileHost({ profileId }, { environment, ...given },
    async (host) => [await removeThere(host, plan, onStep), host.profile.transport]);
  const release = ({ id, folder, uses }) => ({
    name: hostText(id), folder: hostText(folder),
    uses: records(uses).map(({ use, by }) => ({ use: hostText(use) ?? "", by: texts(by) })),
  });
  const releases = report?.releases ?? {};
  // One that is gone here already is no failure: the report has what stays there.
  const profilesLeft = plan.here.profiles.filter((id) => {
    try {
      removeSshProfile(id, { environment }, destination);
      return false;
    } catch (error) {
      return error?.code !== "backend_profiles_selection_not_found";
    }
  });
  return {
    schemaVersion: 1,
    apiVersion: plan.apiVersion,
    kind: "dure.backend.remove.done",
    profileId,
    destination: plan.destination,
    removed: {
      releases: records(releases.removed).map(({ id }) => hostText(id)),
      profiles: plan.here.profiles.filter((id) => !profilesLeft.includes(id)),
    },
    /** This computer still has these, as they couldn't be removed. */
    profilesLeft,
    keeps: {
      data: plan.keeps.data && plan.keeps.data.path,
      lingering: plan.keeps.lingering,
      /** The ones the plan named, and one that the removal made. */
      settingsCopies: [...new Set([...plan.keeps.settingsCopies, ...texts(report?.settingsCopies)])],
      releases: report === null
        // Nothing there could say more of them than the plan did.
        ? plan.keeps.releases.map(({ name, uses }) => ({ name, folder: null, uses }))
        : records(releases.kept).map(release).filter(({ name }) => !texts(releases.changed).includes(name)),
      changedReleases: texts(releases.changed),
      /** Out of their place, and in use. */
      misplaced: records(releases.misplaced).map(({ path }) => hostText(path)),
    },
    phones: texts(report?.phones),
    untoldPhones: texts(report?.untoldPhones),
  };
}

/** The removal in words: what went, and what stays there for the person. */
export function formatBackendRemoved({ destination, removed, profilesLeft, keeps, phones, untoldPhones }) {
  return [
    `Removed the Dure backend from ${destination}${
      removed.profiles.length > 0
        ? `, and backend ${removed.profiles.length === 1 ? "profile" : "profiles"} ${removed.profiles.join(", ")} from this computer`
        : ""}.`,
    ...profilesLeft.map((id) => `Backend profile ${id} couldn't be removed here. Check its destination with dure profiles show ${id} --json before removing it.`),
    ...(phones.length > 0 ? [`These phones can't reach it any more: ${phones.join(", ")}.`] : []),
    ...(untoldPhones.length > 0
      ? [`Not told yet, so they show it as unreachable until it's removed there: ${untoldPhones.join(", ")}.`]
      : []),
    ...(keeps.data
      ? [`Sign-ins and history stay in ${keeps.data} on the server. Delete that folder yourself before you give the server to someone else.`]
      : []),
    ...keeps.releases.map(({ name, folder, uses }) =>
      `Dure ${name} stays: ${uses.map(releaseUseText).join(", and ")}. Delete ${
        folder === null ? `its folder in ${inHome(INSTALL_ROOT)} once nothing does` : `${folder} once that has ended`}.`),
    ...keeps.changedReleases.map((name) => `Dure ${name} stays: its files changed since Dure installed it.`),
    ...keeps.misplaced.map((path) => `${path} stays: something there uses it. Delete it once that has ended.`),
    ...(keeps.settingsCopies.length > 0
      ? [`Your settings as they were before Dure changed them stay in ${keeps.settingsCopies.join(", ")}.`]
      : []),
    ...(keeps.lingering
      ? ["Your programs there keep running after you sign out (lingering). To turn that off there: loginctl disable-linger"]
      : []),
  ].join("\n");
}
