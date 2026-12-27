// A project as people type it and as text names it (#2924). `--project`
// takes a project's whole ID, its name when exactly one project has that
// name, or a beginning of 6 or more characters of its ID (short-id.mjs).
// Text names a project by the word that selects it, so a printed command
// works as it is. `--json`, the store and the protocol keep whole IDs.
import { MAX_AGENT_SPAWN_DEADLINE_MS } from "./agent-spawn-preview.mjs";
import { collectProjectCommand } from "./project-client.mjs";
import { beginsWith, idBeginning, shortForm, shortIds } from "./short-id.mjs";

/** The projects among `projects` that `typed` selects: the one it is the
 * whole ID of, else those named so, else those whose ID begins with it. */
function fitting(projects, typed) {
  const whole = projects.filter((project) => project.id === typed);
  if (whole.length > 0) return { fits: whole };
  const named = projects.filter((project) => project.displayName === typed);
  if (named.length > 0) return { fits: named, how: "are named" };
  const beginning = shortForm(typed) ? idBeginning(typed) : null;
  return { fits: beginning ? projects.filter((project) => beginsWith(project.id, beginning)) : [], how: "begin with" };
}

const selects = (projects, word, id) => {
  const { fits } = fitting(projects, word);
  return fits.length === 1 && fits[0].id === id;
};

/** How text names each of `projects` by ID: its name when that selects it
 * alone, else its ID as text shows it (shortIds), else its whole ID. A name
 * that reads as an option is never used. */
export function projectWords(projects) {
  const show = shortIds(projects.map((project) => project.id));
  return (id) => {
    const name = projects.find((project) => project.id === id)?.displayName;
    if (name && !name.startsWith("-") && selects(projects, name, id)) return name;
    return selects(projects, show(id), id) ? show(id) : id;
  };
}

/** The project `typed` selects among `projects`, as `{ projectId, word }`
 * with the word text names it by (projectWords). One that fits none is kept
 * as typed, so the backend answers for it as before; several that fit are
 * refused with each one, since nothing is guessed. */
export function selectProject(projects, typed) {
  const { fits, how } = fitting(projects, typed);
  const word = projectWords(projects);
  if (fits.length === 1) return { projectId: fits[0].id, word: word(fits[0].id) };
  if (fits.length === 0) return { projectId: typed, word: typed };
  // Each is shown by its ID, as many characters as tell it from the others.
  const show = shortIds(projects.map((project) => project.id));
  return { error: { code: "backend_projects_request_invalid", message: [
    `${fits.length} projects ${how} ${typed}. Retry with one of them:`,
    ...fits.map((project) => `  ${show(project.id)}  ${project.displayName}`)].join("\n") } };
}

/** The projects on `backend` as projects.list gives them, as `{ projects }`,
 * or `{ error }`: the one read of them for selecting by name. */
export async function listProjects({ backend, requestBackend, previewWait }) {
  // Transport uses the smaller of the profile and request deadlines. Use
  // the preview limit for this list alone, leaving the launch profile intact.
  const timing = previewWait ? {
    backend: { ...backend, profile: { ...backend.profile, deadlineMs: previewWait.deadlineMs } },
    deadlineMs: previewWait.deadlineMs, maxListDeadlineMs: MAX_AGENT_SPAWN_DEADLINE_MS,
  } : { backend };
  const report = await collectProjectCommand({ action: "list", requestBackend, ...timing });
  return report.kind === "dure.projects.list" ? { projects: report.projects } : { error: report.error };
}

/** Keep the typed selector for backends that cannot list projects. During
 * a Run preview, a timeout must stop the command before it tries a name as
 * an ID. Other commands keep their best-effort lookup. */
export async function wholeProjectId(typed, scope) {
  if (typeof typed !== "string" || typed === "" ||
      !scope.backend?.profile?.expected?.capabilities?.includes("projects.list")) return { projectId: typed, word: typed };
  const { previewWait } = scope;
  const listing = previewWait ? await previewWait.waitFor(() => listProjects(scope)) : await listProjects(scope);
  const error = previewWait?.timeout(listing.error);
  return error ? { error } : selectProject(listing.projects ?? [], typed);
}
