// A project as people type it and as text names it (#2924). `--project`
// takes a project's whole ID, its name when exactly one project has that
// name, or a beginning of 6 or more characters of its ID (short-id.mjs).
// Text names a project by the word that selects it, so a printed command
// works as it is. `--json`, the store and the protocol keep whole IDs.
import { collectProjectCommand } from "./project-client.mjs";
import { beginsWith, idBeginning, shortForm, shortId, shortIds } from "./short-id.mjs";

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

/** A command's arguments as text prints them: the project after `--project`
 * by the beginning of its ID, which `--project` takes back. */
export const shownProjectArguments = (args) =>
  args.map((argument, at) => (args[at - 1] === "--project" ? shortId(argument) : argument));

/** The projects `backend` has, or null when it cannot list them. A profile
 * that doesn't declare `projects.list` isn't asked, as the transport refuses
 * to send it there. */
export async function backendProjects({ backend, requestBackend }) {
  if (backend?.profile?.expected?.capabilities?.includes("projects.list") !== true) return null;
  const report = await collectProjectCommand({ action: "list", backend, requestBackend });
  return report.kind === "dure.projects.list" ? report.projects : null;
}

/** selectProject over the projects of `backend`. `typed` is kept when there
 * is none, or when they cannot be listed, as by a backend before
 * `projects.list`. */
export async function wholeProjectId(typed, scope) {
  if (typeof typed !== "string" || typed === "") return { projectId: typed, word: typed };
  return selectProject(await backendProjects(scope) ?? [], typed);
}
