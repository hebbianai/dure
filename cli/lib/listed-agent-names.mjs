// What the Agents of the app's list are called now (#2690): the names their
// backends keep, which `dure ls` shows, laid over the list for the commands
// that take an Agent's name. The selection itself is run-agent-selection.mjs
// and live-agent-choice.mjs; this is the one read they share.
import { keepsAgentNames, readAgentNames } from "./agent-name.mjs";
import { listedAgentBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentMayRunOn, matchingAgents } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { idBeginning, shortForm } from "./short-id.mjs";

/** What this process's selections learned from its backend of an Agent of the
 * app's list: `{ name }`, what the backend calls it now, undefined where it
 * keeps no name for it, or `{ unread: true }` where the backend keeps names
 * and could not say. An Agent has an entry once its backend was asked. */
const keptNames = new WeakMap();
/** An Agent of the app's list under the name its backend keeps, where the
 * list has another: one copy for the whole process. */
const renamedAgents = new WeakMap();
/** The name reads of this process, one after the other, so that a selection
 * inside another finds what the outer one asked instead of asking again. */
let namesRead = Promise.resolve();

/** Whether `selector` is typed as an exact ID: a listed Agent's or Session's,
 * or any whole generated ID. Such a word is no name, and asks for none. */
const typedId = (registry, selector) => (idBeginning(selector) !== null && !shortForm(selector)) ||
  registry.agents.some((agent) => agent.id === selector || agent.sessionId === selector);

/** The app's Agent list with each Agent under the name its backend keeps for
 * it now (#2690), which is what `dure ls` shows and so what a command takes:
 * the app writes its list only while it runs, and `dure runs rename` or
 * another computer renames an Agent while it doesn't. The one rule is
 * calledNow (run-agent-selection.mjs): the backend's name, else the list's. An Agent's earlier name in
 * the list no longer selects it, as a Run's earlier name selects no Run; its
 * handle (the name it is registered under) still does (goesBy), and a word
 * that is one Agent's handle and another's name selects neither.
 *
 * Asked is the backend of each Agent the list has by `selector`, or, where
 * none has it then, the backend that takes a word the list does not have
 * (`backendOf()`): each once in a process, in one request for up to 128 of
 * the listed Agents that may run on it. A word typed as an ID asks nothing
 * (typedId), nor does a backend that predates kept names. Where a backend
 * cannot say, its Agents stay as listed (nameUnconfirmed). The list itself is
 * returned when no name differs; it is never written. */
export function listedNow({ registry, selector, backendOf = listedAgentBackend, requestBackend = performBackendProfileRequest }) {
  if (!Array.isArray(registry?.agents) || registry.agents.length === 0 || typeof selector !== "string" ||
      typedId(registry, selector)) return Promise.resolve(registry);
  const read = namesRead.then(() => nameListedAgents({ registry, selector, backendOf, requestBackend }));
  namesRead = read.catch(() => {});
  return read;
}

async function nameListedAgents({ registry, selector, backendOf, requestBackend }) {
  const listed = registry.agents.filter((agent) => isDureDomainIdV1(agent?.id));
  const unasked = () => listed.filter((agent) => !keptNames.has(agent));
  /** Asks the backends of `places` (listed Agents, or undefined for the
   * backend of a word the list does not have) about the Agents not asked yet. */
  const ask = async (places) => {
    if (unasked().length === 0) return;
    const found = await Promise.all(places.map((agent) => Promise.resolve().then(() => backendOf(agent)).catch(() => null)));
    const backends = new Map(found.filter(keepsAgentNames).map((backend) => [backend.profile.id, backend]));
    await Promise.all(Array.from(backends.values(), async (backend) => {
      const agents = unasked().filter((agent) => agentMayRunOn(agent, backend));
      if (agents.length === 0) return;
      const names = await readAgentNames(backend, agents.map((agent) => agent.id), { requestBackend });
      for (const agent of agents) {
        if (keptNames.get(agent)?.name === undefined) keptNames.set(agent, names ? { name: names.get(agent.id) } : { unread: true });
      }
    }));
  };
  const named = () => {
    const agents = registry.agents.map((agent) => {
      const name = agent && keptNames.get(agent)?.name;
      if (name === undefined || name === agentDisplayName(agent)) return agent;
      if (!renamedAgents.has(agent)) {
        const renamed = { ...agent, displayName: name };
        keptNames.set(renamed, { name });
        renamedAgents.set(agent, renamed);
      }
      return renamedAgents.get(agent);
    });
    return agents.every((agent, index) => agent === registry.agents[index]) ? registry : { ...registry, agents };
  };
  // The backends of the Agents the list has by the word say whether they
  // still have it, and which other of their Agents has it now. Where none
  // has it, the backend that takes an unlisted word says which Agent does.
  const matches = matchingAgents(registry, selector);
  await ask(matches.length ? matches : [undefined]);
  if (matches.length && matchingAgents(named(), selector).length === 0) await ask([undefined]);
  return named();
}

/** What `select(registry)` answers for the app's list under the names its
 * backends keep now (listedNow). The selection by the list as it is starts
 * while the backends are asked, so asking adds no wait to one whose backend
 * does not answer, and its answer stands unless a name differs: then the
 * selection is made again by the names kept now. `select` only reads. */
export async function underNamesNow({ registry, selector, backendOf, requestBackend }, select) {
  // Asked first, so that the selection finds the read it may wait for.
  const reading = listedNow({ registry, selector, backendOf, requestBackend });
  const first = select(registry).then((value) => ({ value }), (error) => ({ error }));
  const now = await reading;
  if (now !== registry) return select(now);
  const { value, error } = await first;
  if (error) throw error;
  return value;
}

/** Whether nothing says what the listed `agent` is called now: its backend
 * keeps names, was asked in this process, and could not say. Then another
 * Agent may have the name the list still gives this one. */
export async function nameUnconfirmed(agent) {
  await namesRead;
  return keptNames.get(agent)?.unread === true;
}
