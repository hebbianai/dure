// The actual full window over a disposable backend fixture. No agent starts.
import { createRoot } from "react-dom/client";
import App from "@/App";
import { TeamSpaceRoot } from "@/components/team/TeamSpaceRoot";
import { setLang } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { buttonDisabled } from "@/qa/buttonDisabled";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "dockview-react/dist/styles/dockview.css";
import "@/index.css";

setLang("en");
const ORG = "qa-personal";
const PERSON = "qa-person";
const SPACE = "qa-desk";
const PROJECT_SPACE = "qa-cedar";
const names = ["Conversation A", "Conversation B", "Conversation C"];
const ids = ["a", "b", "c"];
const now = Date.now();
const people = ids.map((id, i) => ({ kind: "agent" as const, id: `principal-${id}`, agentId: `agent-${id}`, name: names[i], handle: id }));
const messages = ids.map((id, i) => ({ id: `message-${id}`, conversation: `conversation-${id}`, seq: 1, author: `principal-${id}`, body: `The note in ${names[i]}.`, mentions: [], clientId: `client-${id}`, createdAtMs: now - (i + 1) * 60_000, replies: 0, verified: "agent" as const, reactions: [] }));
const seeded: FakeOrganization = {
  workspace: { id: ORG, name: "Personal", principal: PERSON, personal: true },
  granted: ["organization.read"],
  people: [{ kind: "person", id: PERSON, name: "You", handle: "you" }, ...people],
  conversations: ids.map((id, i) => ({ conversation: { id: `conversation-${id}`, name: names[i], kind: "dm", visibility: "private", lastSeq: 1 }, members: [PERSON, people[i].id], messages: [messages[i]], lastReadSeq: 1, granted: ["conversation.read", "message.post"] })),
};
const host = createFakeTeamHost([seeded]);
const available = new Set(["a", "b"]);
const newest = new Map(ids.map((id, i) => [id, messages[i]]));
const listeners = new Set<() => void>();
let state: DirectConversationsState;
let starts = 0;
function publish() {
  state = {
    rows: ids.filter((id) => available.has(id)).map((id) => {
      const i = ids.indexOf(id);
      const last = newest.get(id)!;
      return { key: `local conversation-${id}`, source: { profile: "local" }, conversation: `conversation-${id}`, kind: "dm" as const, with: [{ principal: people[i].id, kind: "agent" as const, agentId: people[i].agentId, name: names[i] }, { principal: PERSON, kind: "person" as const, name: "You" }], newest: { seq: last.seq, atMs: last.createdAtMs, author: last.author, text: last.body, files: 0 }, unread: 0, lastReadSeq: last.seq, notSent: false };
    }).sort((a, b) => b.newest.atMs - a.newest.atMs),
    sources: [{ profile: "local", state: "ready", notSent: [] }], unread: 0, asking: 0, more: false,
  };
  for (const listener of listeners) listener();
}
publish();
const command = host.client.command;
host.client.command = async (organization, asked) => {
  const reply = await command(organization, asked);
  if (asked.do === "post" && "reply" in reply && reply.reply === "posted") {
    const id = asked.conversation.replace("conversation-", "");
    newest.set(id, { ...newest.get(id)!, body: asked.body, author: PERSON, seq: reply.seq, createdAtMs: Date.now() });
    publish();
  }
  return reply;
};
Object.assign(directConversations(), {
  getState: () => state,
  subscribe: (listener: () => void) => { listeners.add(listener); return () => listeners.delete(listener); },
  watch: () => () => {},
  setSources: () => {},
  workspaceOf: () => ({ organization: ORG, person: PERSON, client: host.client }),
  heardReadMark: () => {},
  openWith: async (_profile: string, agentId: string) => ({ conversation: `conversation-${agentId.replace("agent-", "")}`, principal: `principal-${agentId.replace("agent-", "")}` }),
});

const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const answer = (result: unknown) => ({ schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route, result });
bridge.invoke = async (command, args = {}) => {
  if (command === "dure_backend_route_assert") return route;
  if (command === "dure_backend_request") {
    if (args.operation === "agent_spawn.suggest_name") return answer({ schemaVersion: 1, name: names[2] });
    if (args.operation === "provider_catalog.read") return answer({ schemaVersion: 1, models: [] });
    if (args.operation === "provider_recovery.get") return answer({ schemaVersion: 1, providerId: "codex", policy: null, profiles: [], logins: [] });
    if (args.operation === "agent_spawn.start") {
      starts++;
      available.add("c");
      const note = String((args.body as { note: string }).note);
      await host.client.command(ORG, { do: "post", conversation: "conversation-c", body: note, mentions: [], clientId: "new-note" });
      return answer({ schemaVersion: 1, receipt: { schemaVersion: 1, operationId: "qa-start", state: "succeeded", terminalCode: null, recovery: { kind: "none", error_code: null }, plan: { agentId: "agent-c", request: { agentName: names[2] }, authority: { backendId: route.backend.id, backendGeneration: route.backend.generation } } }, place: { kind: "no_project", path: "/qa/Agents/conversation-c" }, conversation: { conversation: "conversation-c", seq: 2 } });
    }
  }
  const result = await original(command, args);
  if (command === "read_file") {
    const file = result as { content: string };
    return { ...file, size: new TextEncoder().encode(file.content).length, truncated: false };
  }
  return result;
};

useStore.setState((before) => ({
  projects: [{ id: "cedar", name: "Cedar", path: "/qa/cedar", kind: "local", isRepo: true }],
  agents: [], spaces: [{ id: SPACE, name: "Desk" }, { id: PROJECT_SPACE, name: "Cedar" }], activeSpaceId: SPACE,
  accounts: [], installedAgents: ["codex"], sshHosts: [], layouts: {},
  uiPrefs: { ...before.uiPrefs, language: "en", theme: "light", defaultProvider: "codex" },
}));
useWindowSidebarStore.setState({ tab: "work", spacesTab: "spaces", open: true, width: 300 });
useWorkConversationStore.setState({ selected: "local\nagent-a", opening: null, all: true });
useWorkNewStore.setState({ open: false });

const qa = {
  instance: crypto.randomUUID(),
  ready: false,
  snapshot() {
    const store = useStore.getState();
    return { instance: qa.instance, starts, tab: useWindowSidebarStore.getState().tab, selected: useWorkConversationStore.getState().selected, newOpen: useWorkNewStore.getState().open, space: store.activeSpaceId, panel: getDockview(store.activeSpaceId)?.activePanel?.title ?? null, heading: document.querySelector('[data-slot="work-main"] h1')?.textContent ?? null, backDisabled: buttonDisabled(document.querySelector<HTMLButtonElement>('button[aria-label="Back"]')), forwardDisabled: buttonDisabled(document.querySelector<HTMLButtonElement>('button[aria-label="Forward"]')) };
  },
  diagnostics() { const s = useStore.getState(); return { scrolled: [...document.querySelectorAll<HTMLElement>("*")].filter((el) => el.scrollTop > 0 || el.scrollLeft > 0).map((el) => ({ tag: el.tagName, id: el.id, class: el.className, top: el.scrollTop, left: el.scrollLeft, box: el.getBoundingClientRect().toJSON() })), spaces: s.spaces, layout: s.layouts[s.activeSpaceId], live: getDockview(s.activeSpaceId)?.toJSON() }; },
  reorder() { newest.set("a", { ...newest.get("a")!, createdAtMs: Date.now() + 5000 }); publish(); },
  closeConversation(id: string) { available.delete(id); publish(); },
  closePane() { const api = getDockview(useStore.getState().activeSpaceId); if (api?.activePanel) api.removePanel(api.activePanel); },
};
(window as unknown as { __DURE_PLACE_HISTORY_QA__: typeof qa }).__DURE_PLACE_HISTORY_QA__ = qa;
createRoot(document.getElementById("root")!).render(<TeamSpaceRoot><App /></TeamSpaceRoot>);

const preparePanes = () => {
  const desk = getDockview(SPACE);
  const project = getDockview(PROJECT_SPACE);
  if (!desk) { setTimeout(preparePanes, 50); return; }
  if (!project) { useStore.setState({ activeSpaceId: PROJECT_SPACE }); setTimeout(preparePanes, 50); return; }
  if (!desk.getPanel("qa-first")) desk.addPanel({ id: "qa-first", component: "fileviewer", title: "first.md", params: { source: "local", path: "/qa/desk/first.md" } });
  if (!desk.getPanel("qa-second")) desk.addPanel({ id: "qa-second", component: "fileviewer", title: "second.md", params: { source: "local", path: "/qa/desk/second.md" }, position: { referencePanel: "qa-first", direction: "right" } });
  if (!project.getPanel("qa-readme")) project.addPanel({ id: "qa-readme", component: "fileviewer", title: "README.md", params: { source: "local", path: "/qa/cedar/README.md" } });
  useStore.setState({ activeSpaceId: SPACE });
  qa.ready = true;
};
preparePanes();
