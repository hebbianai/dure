// Production guidance, sidebar and composers over a disposable, read-only backend.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { createRoot } from "react-dom/client";
import { Sidebar } from "@/components/sidebar/Sidebar";
import { WorkMain } from "@/components/work/WorkMain";
import { DesktopWatermark } from "@/components/workspace/DesktopWatermark";
import { LazyQuickDispatchOverlay } from "@/components/agents/quickDispatch/LazyQuickDispatchOverlay";
import { useStore } from "@/store";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { describeLaunchAccount } from "@/lib/work/launchAccountNotice";
import type { ChosenPlace } from "../../cli/lib/contracts/start-place.mjs";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { ensureLangLoaded, langSettingFrom, resolveLang, setLang, t } from "@/lib/i18n";
import "@/index.css";

const params = new URLSearchParams(location.search);
const asked = params.get("scene") ?? "new";
const scene = asked.replace(/-ko$/, "");
const lang = resolveLang(langSettingFrom(params.get("lang") ?? (asked === scene ? "en" : "ko")));
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
document.documentElement.classList.toggle("dark", params.get("theme") === "dark");
const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> } }).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
const answer = (result: unknown) => ({ schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route, result });
// Where Dure sent a start that asked for the cloud if possible.
const places: Record<string, ChosenPlace> = {
 "place-cloud": { kind: "cloud", leftPercent: 82, resetsAtMs: Date.now() + 2 * 86_400_000 },
 "place-unpushed": { kind: "here", why: { reason: "unpublished", files: 3, commits: 0 } },
 "place-files": { kind: "here", why: { reason: "files" } },
 "place-picked": { kind: "here", why: { reason: "picked", picked: ["model", "branch"] } },
 "place-setup": { kind: "here", why: { reason: "setup", code: "cloud_sign_in" } },
 "place-unused": { kind: "here", why: { reason: "unused" } },
};
const chosenPlace = places[scene];
// The question after a start that stayed here, and what a yes to it leaves.
const offer = { "place-busy": { repository: "sample/repository-with-a-long-name", also: false }, "place-also": { repository: "sample/repo", also: true }, "place-kept": { repository: "sample/repo", also: false } }[scene];
const asksFor = scene === "place-also" ? "claude" as const : "codex" as const;
const launch = scene.startsWith("account-") || chosenPlace !== undefined || offer !== undefined;
const ids = launch ? ["target"] : scene === "reply" || scene === "phone" ? ["target", "other"] : [];
const messages = (id: string) => [
 { id: `${id}-1`, conversation: `cnv-${id}`, seq: 1, author: "prn-person", body: t("onboarding.firstSteps.scene.note"), mentions: [], clientId: `start-${id}`, createdAtMs: Date.now() - 60000 },
 { id: `${id}-2`, conversation: `cnv-${id}`, seq: 2, author: `prn-${id}`, body: t("onboarding.firstSteps.scene.question"), mentions: [], clientId: `answer-${id}`, createdAtMs: Date.now() - 30000 },
 ...(scene === "phone" ? [{ id: `${id}-3`, conversation: `cnv-${id}`, seq: 3, author: "prn-person", body: t("onboarding.firstSteps.scene.reply"), mentions: [], clientId: `reply-${id}`, createdAtMs: Date.now() - 10000 }] : []),
].slice(0, launch && scene !== "account-switched" ? 1 : undefined);
bridge.invoke = async (command, args = {}) => {
 if (command === "hub_devices") return [];
 if (command === "hub_personal") {
  const body = args.body as Record<string, any>;
  if (args.operation === "status") return { schemaVersion: 1, personal: { on: true, organizationId: "org-qa", person: "prn-person", features: ["kept_notices.v1", "conversations.recent.v1", "conversations.ask.v1"] } };
  if (args.operation === "watch") return body.cursor ? new Promise(() => {}) : { schemaVersion: 1, answer: { answer: "watched", with: { gap: true, events: [], cursor: "qa-1" } } };
  if (args.operation === "command") {
   if (body.command.do === "post") throw new Error("Capture never sends a message");
   return { schemaVersion: 1, reply: { reply: "done" } };
  }
  if (args.operation === "query") {
   const q = body.query;
   let value: unknown = {};
   let kind = q.read;
   if (q.read === "recent") value = { items: ids.map(id => { const last = messages(id).at(-1)!; return {
    conversation: `cnv-${id}`, kind: "dm", with: [{ principal: `prn-${id}`, kind: "agent", agentId: id, name: id === "target" ? "find-slow-tests" : "review-cache", here: true }],
    newest: { seq: last.seq, atMs: last.createdAtMs, author: last.author, text: last.body, files: 0 }, unread: id === "target" && scene === "reply" ? 1 : 0, lastReadSeq: 1,
   }; }) };
   if (q.read === "timeline") { kind = "messages"; value = { messages: messages(String(q.conversation).slice(4)), more: false }; }
   if (q.read === "conversations") value = { items: ids.map(id => ({ conversation: { id: `cnv-${id}`, kind: "dm", visibility: "private", parties: ["prn-person", `prn-${id}`], lastSeq: messages(id).length }, lastReadSeq: 1, unread: 1, mentions: 0 })) };
   if (q.read === "granted") value = ["message.post"];
   return { schemaVersion: 1, answer: { answer: kind, with: value } };
  }
 }
 if (command === "dure_backend_route_assert") return route;
 if (command === "dure_backend_request") {
  if (args.operation === "agent_spawn.start") throw new Error("Capture never starts an agent");
  if (args.operation === "agent_spawn.cloud_offer") return answer({ schemaVersion: 1, offer });
  if (args.operation === "agent_spawn.suggest_name") return answer({ schemaVersion: 1, name: "Find slow tests" });
  if (args.operation === "provider_recovery.get") return answer({ schemaVersion: 1, providerId: "codex", policy: null, profiles: [{ schemaVersion: 1, providerId: "codex", referenceId: "codex-personal", credentialGeneration: "credential-1" }], logins: [{ credentialGeneration: "credential-1", signedIn: true }] });
  if (args.operation === "provider_catalog.read") return answer({ schemaVersion: 1, models: [] });
 }
 if (command === "cloud_use_allow" && offer) return undefined;
 if (command === "app_caps" && offer) {
  const capabilities = await original(command, args) as { features: string[] };
  return { ...capabilities, features: [...capabilities.features, "cloud-use.declined-v1"] };
 }
 return original(command, args);
};
await useStore.persist.rehydrate();
useStore.setState(state => ({ projects: [], agents: [], sshHosts: [],
 accounts: [{ id: "codex-personal", name: "Personal", provider: "codex", dir: "/qa/accounts/codex-personal" }],
 installedAgents: ["codex"], activeAccounts: { codex: "codex-personal" },
 uiPrefs: { ...state.uiPrefs, defaultProvider: "codex", onboardingDismissed: false, firstStartHintsSeen: [], interfaceMode: "pro" },
}));
useWindowSidebarStore.setState({ tab: scene === "new" || scene === "minimum" ? "spaces" : "work", open: true, width: scene === "minimum" ? 207 : 300 });
useWorkNewStore.setState({ open: scene === "empty", choices: { projectId: null, hostId: null, provider: "codex", accountId: "codex-personal", model: null, effort: null, permission: "inherit", name: null, reportsTo: null } });
if (launch) {
 const own = scene.startsWith("account-default");
 const cloud = scene === "account-cloud" || chosenPlace?.kind === "cloud";
 const first = scene === "account-first";
 const switched = first || scene.endsWith("-switched");
 const fixed = scene.endsWith("-picked");
 const selected = own ? null : "work";
 const chosen = switched ? "home" : selected;
 useStore.setState({
  projects: [{ id: "cedar", name: "cedar", kind: "local", path: "/qa/cedar", isRepo: true }],
  agents: cloud ? [] : [{ id: "target", name: "find-slow-tests", nameSupplied: true, provider: "codex", projectId: "cedar",
   sessionId: "session-target", sessionKind: "pty", worktreePath: "/qa/cedar", branch: "main",
   executionProfile: chosen ? { kind: "credential_reference", reference_id: chosen } : { kind: "provider_default" } }],
  accounts: [{ id: "work", name: "Work", provider: "codex", dir: "/qa/work" },
   { id: "home", name: "Home", provider: "codex", dir: "/qa/home" }],
  activeAccounts: own ? {} : { codex: "work" },
 });
 useAgentAttention.setState({ displayStates: { target: "working" } });
 const reset = new Date(Date.now() + (switched ? 24 : 2) * 3600_000);
 reset.setUTCMinutes(0, 0, 0);
 useWorkNewStore.getState().setStarted({
  requestId: "start-target", agentId: "target", profile: "local", name: "find-slow-tests",
  conversation: "cnv-target", seq: 1, place: cloud ? cloudProvider("codex")!.name : "cedar",
  ...(scene === "account-auto" ? { providerNotice: { provider: "codex" as const, notice: {
   reason: "room" as const, leftPercent: 77, window: "weekly" as const, accountName: "Work", resetsAtMs: Date.now() + 3_600_000,
  } } } : offer ? { cloudOffer: { provider: asksFor, body: {} } } : chosenPlace ? { placeNotice: { place: chosenPlace, provider: "codex" as const, account: "Work" } } : { accountNotice: describeLaunchAccount(first ? { reason: "first", leftPercent: 43, resetsAtMs: Date.now() + 21.5 * 3600_000 } : {
   reason: "limit", limit: { window: switched ? "weekly" : "5h", ...(switched ? { scope: "Fable" } : {}), resetsAtMs: reset.getTime() },
   ...(fixed ? { alternative: "home" } : {}),
  }, selected, chosen, "codex", useStore.getState().accounts, undefined,
   cloud ? { kind: "cloud", environmentId: "asenvcfg_qa" } : undefined) }),
 });
}
useWorkConversationStore.setState({ selected: launch ? "local\ntarget" : ids.length ? "local\nother" : null });
useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body: "", files: [] }));
function Fixture() {
 const tab = useWindowSidebarStore(state => state.tab);
 return <div className="flex h-screen bg-background text-foreground">{(!launch || window.innerWidth > 500) && <Sidebar />}<main className="relative min-w-0 flex-1 m-2">{tab === "work" ? <WorkMain /> : <DesktopWatermark />}</main><LazyQuickDispatchOverlay /></div>;
}
const conversations = directConversations();
conversations.setSources([{ profile: "local" }]);
const stop = conversations.watch();
await new Promise<void>(resolve => {
 const unwatch = conversations.subscribe(() => {
  if (conversations.getState().sources.every(source => source.state === "ready")) { unwatch(); resolve(); }
 });
});
window.addEventListener("pagehide", stop, { once: true });
createRoot(document.getElementById("root")!).render(<Fixture />);
if (scene === "place-kept") {
 const name = t("work.place.always", { repository: offer!.repository });
 const press = setInterval(() => {
  const yes = [...document.querySelectorAll("button")].find(button => button.textContent === name);
  if (yes) { clearInterval(press); yes.click(); }
 }, 50);
}

Object.assign(window, { firstStartFixture: () => ({ direct: directConversations().getState(), hydrated: useStore.persist.hasHydrated(), seen: useStore.getState().uiPrefs.firstStartHintsSeen, selected: useWorkConversationStore.getState().selected }) });
