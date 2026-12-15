// The shape of a heavy user's app that the heavy-agent seed recreates in a
// disposable QA home: how many agents, how many of them work at once, and
// where they sit among projects, Spaces and panes. Pure, so the counts and
// the layout are tested without starting the app.

/** Files in the disposable HOME the seed's parts hand each other: the plan
 * the home setup wrote, and what the client started, for the in-app probe. */
export const SEED_PLAN_FILE = "heavy-agent-seed-plan.json";
export const SEED_STARTED_FILE = "heavy-agent-seed-started.json";

/** Defaults: a few hundred agents, most of them stopped, tens of them live. */
export const SEED_DEFAULTS = Object.freeze({
  agents: 300,
  working: 20,
  waiting: 20,
  stoppedPanes: 12,
  projects: 4,
  spaces: 6,
  concurrency: 4,
  toolSeconds: 20,
  idleWindows: 3,
  idleSeconds: 30,
  idleView: "spaces",
  holdSeconds: 0,
});

/** What the app can hold: the CLI reads at most 64 Spaces, 128 panes in one
 * Space and 512 panes in all from the app's saved projection. */
const MAX_SPACES = 64;
const MAX_PANES_PER_SPACE = 128;
const MAX_PANES = 512;

const SETTINGS = Object.freeze({
  agents: { variable: "DURE_QA_SEED_AGENTS", minimum: 1, maximum: 2_000 },
  working: { variable: "DURE_QA_SEED_WORKING", minimum: 0, maximum: 200 },
  waiting: { variable: "DURE_QA_SEED_WAITING", minimum: 0, maximum: 200 },
  stoppedPanes: { variable: "DURE_QA_SEED_STOPPED_PANES", minimum: 0, maximum: MAX_PANES },
  projects: { variable: "DURE_QA_SEED_PROJECTS", minimum: 1, maximum: 16 },
  spaces: { variable: "DURE_QA_SEED_SPACES", minimum: 1, maximum: MAX_SPACES },
  concurrency: { variable: "DURE_QA_SEED_CONCURRENCY", minimum: 1, maximum: 16 },
  toolSeconds: { variable: "DURE_QA_SEED_TOOL_SECONDS", minimum: 1, maximum: 600 },
  idleWindows: { variable: "DURE_QA_SEED_IDLE_WINDOWS", minimum: 1, maximum: 20 },
  idleSeconds: { variable: "DURE_QA_SEED_IDLE_SECONDS", minimum: 5, maximum: 600 },
  holdSeconds: { variable: "DURE_QA_SEED_HOLD_SECONDS", minimum: 0, maximum: 3_600 },
});
const IDLE_VIEWS = new Set(["spaces", "work"]);

const PROJECT_NAMES = ["api", "web", "mobile", "infra", "billing", "search", "docs", "data"];
const SPACE_NAMES = ["Release", "Billing", "Search", "Mobile", "Infra", "Docs", "Support", "Growth"];

/** The seed's settings from `DURE_QA_SEED_*`, each an integer in its range,
 * or the default when unset. Throws on anything else, and on a layout the
 * app cannot hold. */
export function seedConfig(environment = process.env) {
  const config = { ...SEED_DEFAULTS };
  for (const [name, { variable, minimum, maximum }] of Object.entries(SETTINGS)) {
    const raw = environment[variable]?.trim();
    if (!raw) continue;
    if (!/^\d+$/u.test(raw) || Number(raw) < minimum || Number(raw) > maximum) {
      throw new Error(`${variable} must be a whole number from ${minimum} to ${maximum}`);
    }
    config[name] = Number(raw);
  }
  const view = environment.DURE_QA_SEED_IDLE_VIEW?.trim();
  if (view) {
    if (!IDLE_VIEWS.has(view)) throw new Error("DURE_QA_SEED_IDLE_VIEW must be spaces or work");
    config.idleView = view;
  }
  const panes = config.working + config.waiting + config.stoppedPanes;
  if (config.working + config.waiting > config.agents) {
    throw new Error("DURE_QA_SEED_WORKING and DURE_QA_SEED_WAITING together exceed DURE_QA_SEED_AGENTS");
  }
  if (panes > config.agents) {
    throw new Error("the live agents and DURE_QA_SEED_STOPPED_PANES together exceed DURE_QA_SEED_AGENTS");
  }
  if (panes > MAX_PANES || Math.ceil(panes / config.spaces) > MAX_PANES_PER_SPACE) {
    throw new Error(`the seed asks for ${panes} panes; the app holds ${MAX_PANES_PER_SPACE} in a Space and ${MAX_PANES} in all`);
  }
  return Object.freeze(config);
}

const pad = (value, width) => String(value).padStart(width, "0");

/** The prompt each role starts with. The QA stand-in for Claude reads its
 * scenario from the first word of its first prompt: `work` keeps the turn
 * going and runs a tool every few seconds, `ok` answers and waits, and
 * `exit 0` ends the provider as soon as the prompt arrives. */
export function rolePrompt(role, config) {
  if (role === "working") return `work ${config.toolSeconds}`;
  if (role === "waiting") return "ok";
  if (role === "stopped") return "exit 0";
  throw new Error(`unknown seed role: ${role}`);
}

/** Every project, Space and agent the seed creates, in launch order.
 *
 * Live agents (working, then waiting) and the stopped agents that keep a
 * pane go round-robin over the Spaces, so every Space shows a mix and none
 * holds more than its share. Each Space belongs to one project, round-robin
 * over the projects, and its panes' agents work there. The remaining
 * stopped agents are headless and go round-robin over the projects. Agents
 * with panes start first: they are the only ones that need the app's Space
 * list, which the CLI stops reading once the app's saved agent list grows
 * past its size cap. */
export function seedPlan(config) {
  const projects = Array.from({ length: config.projects }, (_, index) => {
    const slug = PROJECT_NAMES[index] ?? `project-${index + 1}`;
    return Object.freeze({ id: `seed-${slug}`, directory: `projects/${slug}` });
  });
  const spaces = Array.from({ length: config.spaces }, (_, index) => Object.freeze({
    key: `space-${index + 1}`,
    name: SPACE_NAMES[index] ?? `Space ${index + 1}`,
    project: projects[index % projects.length].id,
  }));
  const stopped = config.agents - config.working - config.waiting;
  const width = String(config.agents).length;
  const agents = [];
  const add = (role, ordinal, space, project) => agents.push(Object.freeze({
    name: `${{ working: "work", waiting: "wait", stopped: "done" }[role]}-${pad(ordinal, width)}`,
    role,
    project,
    space: space?.key ?? null,
    prompt: rolePrompt(role, config),
  }));
  let paned = 0;
  const panedRoles = [
    ["working", config.working],
    ["waiting", config.waiting],
    ["stopped", config.stoppedPanes],
  ];
  for (const [role, count] of panedRoles) {
    for (let ordinal = 1; ordinal <= count; ordinal += 1) {
      const space = spaces[paned % spaces.length];
      add(role, ordinal, space, space.project);
      paned += 1;
    }
  }
  for (let ordinal = config.stoppedPanes + 1; ordinal <= stopped; ordinal += 1) {
    add("stopped", ordinal, null, projects[(ordinal - config.stoppedPanes - 1) % projects.length].id);
  }
  const panesPerSpace = Object.fromEntries(spaces.map((space) =>
    [space.key, agents.filter((agent) => agent.space === space.key).length]));
  return Object.freeze({
    projects,
    spaces,
    agents: Object.freeze(agents),
    expected: Object.freeze({
      agents: config.agents,
      working: config.working,
      waiting: config.waiting,
      stopped,
      panes: paned,
      headless: config.agents - paned,
      projects: config.projects,
      spaces: config.spaces,
      panesPerSpace: Object.freeze(panesPerSpace),
    }),
  });
}

/** The display state each role must reach in the app. */
export const ROLE_DISPLAY_STATE = Object.freeze({
  working: "working",
  waiting: "waiting",
  stopped: "exited",
});

/** Where the app falls short of the plan, from the probe's `counted`
 * report: one line per mismatch, none when the app shows the whole seed.
 * `observed.roles[role]` tallies the display states of the seeded agents
 * with that role; `observed.spaces[key]` counts the panes the app holds in
 * that planned Space. */
export function seedCountFailures(plan, observed) {
  const failures = [];
  const { expected } = plan;
  if (observed?.listed !== expected.agents) {
    failures.push(`the app lists ${observed?.listed ?? 0} of the ${expected.agents} seeded agents`);
  }
  for (const [role, state] of Object.entries(ROLE_DISPLAY_STATE)) {
    const want = expected[role];
    const tally = observed?.roles?.[role] ?? {};
    const got = tally[state] ?? 0;
    if (got !== want) {
      const others = Object.entries(tally).filter(([name]) => name !== state)
        .map(([name, count]) => `${count} ${name}`).join(", ");
      failures.push(`${got} of ${want} ${role} agents read ${state}${others ? ` (${others})` : ""}`);
    }
  }
  for (const space of plan.spaces) {
    const want = expected.panesPerSpace[space.key];
    const got = observed?.spaces?.[space.key];
    if (got !== want) failures.push(`Space ${space.name} holds ${got ?? "no"} panes, not ${want}`);
  }
  return failures;
}

/** Median, 95th percentile and maximum of a list of durations. */
export function durationStats(values) {
  const sorted = values.filter(Number.isFinite).sort((a, b) => a - b);
  if (sorted.length === 0) return { count: 0, medianMs: null, p95Ms: null, maxMs: null };
  const at = (fraction) => sorted[Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1)];
  return {
    count: sorted.length,
    medianMs: Math.round(at(0.5)),
    p95Ms: Math.round(at(0.95)),
    maxMs: Math.round(sorted.at(-1)),
  };
}
