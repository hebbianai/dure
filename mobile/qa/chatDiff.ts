/** On agent-chat.html, home.html and work.html use ?diff=small|three|long|opened|two|partial|tabs|empty
 * with &lang=en|ko and optionally &light. The app ships dark. */
import "./device.css";
import type { AgentChatFile, AgentChatPending } from "../src/agentChatPendingWire";
import type { CensusModel } from "../src/censusView";
import { homeRows } from "../src/homeProjection";

export function chatDiff(query: URLSearchParams): AgentChatPending {
  const scene = query.get("diff");
  if (query.has("light")) document.documentElement.classList.add("qa-light");
  if (scene === "opened") requestAnimationFrame(() => {
    document.querySelector<HTMLButtonElement>(".agent-chat__show-changes")?.click();
  });
  const edit: AgentChatFile = {
    path: "test/login.test.ts",
    change: "update",
    diff: "@@ -4 +4 @@\n-wait(500)\n+await cookie()\n",
  };
  const files = [edit];
  if (scene === "three") {
    files.unshift({
      path: "/shared/notes.md", change: "add", outside_workspace: true,
      diff: "@@ -0,0 +1,1 @@\n+Wait for the session cookie.\n",
    });
    files.push({ path: "test/timer.ts", change: "delete", diff: "@@ -1,1 +0,0 @@\n-export const delay = 500\n" });
  } else if (scene === "partial") {
    files.push({ path: "test/login.png", change: "update" });
  } else if (scene === "tabs") {
    files[0] = {
      path: "Makefile", change: "update",
      diff: "@@ -8,4 +8,4 @@\n test:\n-\tgo test ./...\n+\tgo test -race ./...\n \n build:\n",
    };
  } else if (scene === "empty") {
    files[0] = { path: "test/fixtures/.gitkeep", change: "add", diff: "" };
  } else if (scene === "long" || scene === "opened" || scene === "two") {
    edit.diff = [
      "@@ -1,5 +1,17 @@", ' import { login } from "./login"', "-const delay = 500",
      '+const name = "session"', "+async function cookie() {", "+  return page.waitForFunction(",
      "+    key => document.cookie", '+      .split("; ")', '+      .some(c => c.startsWith(key + "=")),',
      "+    name,", "+  )", "+}", ' test("login", async () => {', "-  await wait(delay)",
      "+  await login()", "+  await cookie()", "+  expect(page.url()).toContain(", '+    "/account/preferences/notifications"', "+  )", " })",
    ].join("\n");
    if (scene === "two") {
      files.push({
        path: "test/session.ts", change: "add",
        diff: [
          "@@ -0,0 +1,13 @@", "+export function session() {", "+  return {", '+    name: "session",',
          '+    path: "/",', "+    httpOnly: true,", "+    secure: true,", "+  }", "+}", "+",
          "+export async function clear() {", "+  const context = page.context()", "+  await context.clearCookies()", "+}",
        ].join("\n"),
      });
    }
  }
  return { kind: "permission", request_id: "edit", files, whole_with_files: scene !== "partial" };
}

/** The same Chat request in the list's own first session. */
export function withChatDiff(model: CensusModel, query: URLSearchParams): CensusModel {
  if (!query.has("diff")) return model;
  const hub = model.hubs[0];
  const session = {
    ...hub.sessions[0], session_class: "chat_owned" as const, session_name: "login-fix", agent_chat: true,
    provider_id: "codex", presentation: { displayState: "blocked" as const, activityAt: Date.now() },
  };
  const listing = { ...model, census: [], said: [], hubs: [{ ...hub, sessions: [session] }] };
  const key = homeRows(listing).rows[0].row.key;
  return { ...listing, chatPending: { [key]: [chatDiff(query)] } };
}
