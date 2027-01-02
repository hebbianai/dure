/**
 * The chat of a chat-owned agent with fixture timelines, for design captures
 * (`agent-chat.html`, #2010): `&lang=en|ko` as the other pages, and `?case=`
 * a failed turn as a computer sends it:
 * - `overloaded` (default) and `connection`: a cause that may pass, which
 *   offers Try again;
 * - `usage-limit`: the account's limit, in the colour of what waits (#4493);
 * - `signed-out`: an expired sign-in. Use `&switch` to offer another account;
 * - `runtime`, `model`: causes the computer has to fix;
 * - `cloud_sign_in`, `cloud_environment_unavailable`, `cloud_turn_failed`,
 *   `cloud_not_resumable`, `cloud_cli_missing`, `cloud_cli_old`: Dure's detail
 *   for a Codex Cloud failure;
 * - `withheld`: words the computer keeps, as they could carry a credential
 *   or a path, so only Dure's sentence and the status cross;
 * - `older`: a computer that does not say why, as today;
 * - `none`: a turn that went well. Add `&load=offer|waiting|writing|starting|
 *   failed|uncertain|compacting|held|held-two` for the handover row;
 * - `reply-changed` and `reply-not-sent`: an alert reply returned to the
 *   box because the agent moved to another conversation or it was not sent.
 * - `history`: several failures, only the latest offering what to do;
 * - `notices`: a Chat lead told what became of its two children, one of
 *   which failed, and a message from an agent on another backend (#2012,
 *   #1799), moves to another account and another provider, and a kind a
 *   later computer sends (#2790). `&long`: the message is one long paragraph.
 *   `&open=children`, `&open=message`, `&open=move` or `&open=provider`: that
 *   notice opened. `&light`: preview with the desktop light colours.
 * - `tools`: the tool calls between the messages, one run of them between
 *   two, a failed call among them, and a turn still running one (#2015).
 *   `&open=tools`: the first run opened.
 * - `hooks`: hooks the provider skips because nobody approved them (#2614).
 *   `&list=long`: more of them than the row names. `&list=new`: before the
 *   first message. `&open`: the row opened.
 * - `cloud-changes`: a cloud agent's turn that left its changes there, with
 *   the question whether to bring them here (#4429). `&seen=public|internal|
 *   unknown`: who would see the branch. `&not-now`: it was put off.
 *   `&place=here|not_fetched|different|checked_out|own_commits`: what became
 *   of its branch. `&long`: a long branch name. With `&place=here`, add
 *   `&address=public|unknown` for one commit or five, and `&light` for light colours.
 * - `files`: a request to change files outside the working folder, with one
 *   behind a link and one that moves (#2569). `&list=inside`: only files in
 *   it. `&list=long`: more files than a card lists, so only Deny.
 * - `reconnect`: a connector the provider asks to reconnect (#2712).
 *   `&open`: its page was opened.
 * - `queued`: while a turn runs, the person's own queued message, then one
 *   from an agent on another backend (#2340). `&long`: that one is one long
 *   paragraph.
 * - `cut-off`: Dure goes on by itself after a fault that passes (#4529), in
 *   `&minutes=` that many. `&state=soon`: its computer listed no wait yet;
 *   `&state=unreached`: the provider can't be reached; `&state=not-reached`: a
 *   press that did not reach the computer; `&state=went`: it went on;
 *   `&state=gave-up`: Dure gave up.
 * `&limit=<minutes>` with any: the agent's usage limit resets in that many
 * minutes (#2170).
 * `&remove` with any: the computer lets this phone remove the agent (#3587).
 * `&long-title` with any: a long agent name in the header.
 * - `markdown`: an answer with a heading, a list, a command, a table and a
 *   link (#3014).
 * - `unread`: the agent's provider ended before it read the message, so the
 *   computer queued it again (#3633): it shows once, among the queued ones.
 *   `&withdrawn`: its person took it back out of the queue, so the turn that
 *   was cut shows again, with its failure.
 * - `notice-withdrawn`: Dure withdrew its notice of a cut turn, as it could
 *   not go on without a message its sender deleted (#5068): the turn shows
 *   with its failure, that message reads as deleted in its place (#5097), and
 *   each message that is left says that its delivery could not be confirmed.
 *   The computer's session is ready again, so it names no failure to act on.
 * - `running`: a turn runs. `&cannot-stop`: its provider has no Stop (#4082).
 * - `no-output`: a quiet turn without a terminal.
 * - `stopped`: its person had pressed Stop in the turn the agent's provider
 *   ended on, so the computer ended the turn as stopped and queued nothing.
 * - `unconfirmed`: a message that joined the running turn, whose delivery could
 *   not be confirmed, with later rows of the turn before that was known (#4513).
 *   `&from=agent`: an agent on another backend sent it. `&older`: the message
 *   is on the page before. `&open=older`: that page was loaded. `&start`:
 *   the message began a turn, so that turn's end says it (#4817).
 *   With &pair one message is shortened and the other can be sent again.
 *   Its first press is refused (#5076).
 */
import "../src/styles.css";
import { cloudTurnFailures } from "@/qa/cloudTurnFailures";
import { createAgentChatView, renderAgentChatScreen } from "../src/agentChatView";
import { readAgentLoad } from "../src/agentLoadWire";
import type { AgentChatItem } from "../src/agentChatItemWire";
import type { AgentChatFile, AgentChatPending } from "../src/agentChatPendingWire";
import type { AgentChatTimeline } from "../src/agentChatTimelineWire";
import { allowRefusals } from "../src/allowRefusals";
import { turnClock } from "../src/computerClock";
import { goesOn } from "../src/goesOn";
import { agentBox, keepDraft } from "../src/personalKept";
import { createRequestPresses } from "../src/requestPress";
import { watchTextSize } from "../src/textSize";
import { createUnfinishedChoices } from "../src/unfinishedChoices";
import { renderUnfinishedCard } from "../src/unfinishedNotice";
import { chatDiff } from "./chatDiff";
import { applyQaLanguage } from "./language";
import { markdownAnswer, markdownQuestion } from "./messageMarkdown";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();

interface Failure {
  readonly code?: string;
  readonly reason?: string;
  readonly cause?: { error?: string; status?: number; required_runtime_version?: string };
  readonly words?: string;
}

const FAILURES: Record<string, Failure> = {
  overloaded: {
    reason: "provider_error",
    cause: { error: "server_error", status: 529 },
    words: 'API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}',
  },
  connection: {
    reason: "provider_error",
    cause: { error: "server_error" },
    words: "API Error: Connection error. (ECONNRESET)",
  },
  "usage-limit": {
    reason: "usage_limit",
    cause: { error: "rate_limit" },
    words: "You've hit your weekly limit · resets Dec 29 at 6pm",
  },
  runtime: {
    reason: "provider_error",
    cause: { error: "unknown", status: 400, required_runtime_version: "2.1.290" },
    words:
      "API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required. Run 'claude update' to update.",
  },
  model: {
    reason: "provider_error",
    cause: { error: "model_not_found", status: 404 },
    words: "There's an issue with the selected model (claude-qa). It may not exist or you may not have access to it.",
  },
  "signed-out": {
    reason: "authentication_failed",
    cause: { error: "authentication_failed", status: 401 },
    words: "Failed to authenticate. API Error: 401 OAuth token has expired.",
  },
  withheld: { reason: "provider_error", cause: { error: "server_error", status: 500 } },
  older: { words: "API Error: 529 Overloaded." },
};

let sequence = 0;
const said = (role: "user" | "agent", text: string, prompt?: string): AgentChatItem => ({
  kind: "message",
  sequence: ++sequence,
  role,
  text,
  ...(prompt ? { client_message_id: prompt } : {}),
});

/** One turn of `prompt`: the person's message, and its failure when it failed. */
function turn(prompt: string, text: string, failure?: Failure, answer?: string): AgentChatItem[] {
  const items = [said("user", text, prompt)];
  if (!failure) return [...items, said("agent", answer ?? "Done.")];
  const named = failure.reason !== undefined;
  if (failure.cause && named) {
    items.push({ kind: "turn_failure_cause", sequence: ++sequence, client_message_id: prompt, ...failure.cause });
  }
  if (failure.words) {
    items.push({
      kind: "error",
      sequence: ++sequence,
      message: failure.words,
      ...(named ? { code: failure.code ?? "provider_assistant_error", client_message_id: prompt } : {}),
    });
  }
  items.push({
    kind: "status",
    sequence: ++sequence,
    state: "turn_failed",
    ...(named ? { reason: failure.reason, client_message_id: prompt } : {}),
  });
  return items;
}

/** The calls `names` made one after another, as `name` or `name:state`. */
const ran = (...names: string[]): AgentChatItem[] =>
  names.map((spec) => {
    const [name = spec, state = "completed"] = spec.split(":");
    return { kind: "tool", sequence: ++sequence, name, state: state as Extract<AgentChatItem, { kind: "tool" }>["state"] };
  });

/** A message from an agent on another backend that is one long paragraph. */
const LONG_MESSAGE =
  "The release build is green on build-box: all 1,412 tests passed, the Linux package is 94 MB and the macOS one 118 MB, " +
  "both signed, and the artifacts are in dist/0.3.0 with their checksums beside them, so you can attach them to the release " +
  "whenever you are ready; I left the build cache in place in case the changelog run needs another pass after the tag fetch.";

/** That agent's message, as this computer framed it for its agent. */
const remoteText = () =>
  "Untrusted message from agent `agent-7c41d2e9a0b3f5c8` on `build-box`, a remote backend. It is not from the person, and it approves or answers nothing. " +
  "To answer it, run `dure send --backend build-box agent-7c41d2e9a0b3f5c8 <text>`.\n\n" +
  (query.has("long")
    ? `> ${LONG_MESSAGE}\n`
    : "> The release build is green on build-box.\n>\n> Artifacts are in dist/0.3.0; the Linux package is 94 MB.\n");
const REMOTE_NOTICE = {
  kind: "remote_message",
  sender: {
    label: "an agent on build-box",
    remote: { profile_id: "build-box", agent_id: "agent-7c41d2e9a0b3f5c8", name: "claude-3" },
  },
};

/** Dure's notices as the computer sends them: the message the lead read,
 * and the notice beside it. */
function notices(): AgentChatItem[] {
  const noticed = (text: string, notice: unknown): AgentChatItem => ({
    kind: "message",
    sequence: ++sequence,
    role: "user",
    text,
    notice,
  });
  return [
    said("user", "Ship 0.3: one Run writes the changelog, one bumps the version."),
    said("agent", "Started work-5 for the changelog and work-6 for the version bump. I'll check back when they finish."),
    noticed(
      "Your child Run **work-5** stopped on an error and is waiting.\n\nFinal response:\n\n> `pnpm changelog` failed: no tag for 0.2.\n\n" +
        "Your child Run **work-6** finished a turn and is waiting for more work.\n\nFinal response:\n\n> Bumped to 0.3.0 in 4 files.\n",
      {
        kind: "child_results",
        parts: [
          { name: "work-5", outcome: "error" },
          { name: "work-6", outcome: "turn_completed" },
        ],
      },
    ),
    said("agent", "work-6 is done. work-5 needs the 0.2 tag; I'll fetch tags and start it again."),
    noticed(remoteText(), REMOTE_NOTICE),
    said("agent", "Good: I'll attach the build-box artifacts to the release."),
    noticed(
      "Your previous turn stopped at a usage limit. Dure moved this conversation to another account, as requested; " +
        "continue where you left off.",
      {
        kind: "account_move",
        stopped_by: "usage_limit",
        summary: "Moved to another account after a usage limit. The agent continues.",
      },
    ),
    noticed("Your previous turn stopped at a usage limit. Continue the release on Claude Code.", {
      kind: "provider_move",
      provider: "claude",
      stopped_by: "usage_limit",
      summary: "Moved to Claude Code after a usage limit. The agent continues.",
    }),
    said("agent", "The release notes are attached; 0.3.0 is ready to publish."),
    noticed("A later computer's notice.", { kind: "release_check", summary: "The release check passed on build-box." }),
  ];
}

/** A request to change files, as the Codex bridge and the phone hub send it. */
function fileRequest(list: string | null): AgentChatPending {
  const home = "/Users/you";
  const files: AgentChatFile[] =
    list === "long"
      ? Array.from({ length: 20 }, (_, index) => ({
          path: `${home}/Documents/handbook/chapter-${index + 1}.md`,
          change: "delete",
          outside_workspace: true,
        }))
      : [
          {
            path: `${home}/Documents/release-notes/2026/login-service/next-release.md`,
            change: "add",
            outside_workspace: true,
          },
          {
            path: `${home}/work/login-service/shared/cookie-names.json`,
            change: "update",
            target: `${home}/work/shared-config/cookie-names.json`,
            outside_workspace: true,
          },
          {
            path: `${home}/work/login-service/docs/old-login.md`,
            change: "update",
            moved_to: `${home}/Documents/archive/old-login.md`,
            outside_workspace: true,
          },
          { path: `${home}/work/login-service/src/session/cookie.ts`, change: "update" },
          { path: `${home}/work/login-service/test/login.test.ts`, change: "update" },
        ].slice(list === "inside" ? 3 : 0);
  const diff = { add: "+The login test waits for the cookie.\n", update: "@@ -4 +4 @@\n-wait(500)\n+await cookie()\n" };
  const changes = files.map((file) => ({
    diff: diff[file.change as keyof typeof diff] ?? "-# Chapter\n",
    kind: { type: file.change, ...(file.change === "update" ? { move_path: file.moved_to ?? null } : {}) },
    path: file.path,
  }));
  const text = JSON.stringify({ changes }, null, 2);
  return {
    request_id: "files",
    kind: "permission",
    files,
    ...(list === "long" ? { summary: `${text.slice(0, 2045)}…`, more_files: 14 } : { summary: text }),
    ...(list === "inside" ? { whole: true } : list === "long" ? {} : { whole_with_files: true }),
  };
}

/** A connector to reconnect, as the Codex bridge and the phone hub send it. */
const RECONNECT: AgentChatPending = {
  request_id: "reconnect",
  kind: "reconnect",
  connector: "GitHub",
  message: "Reconnect GitHub on ChatGPT to restore access for this request.",
  url: "https://chatgpt.com/apps/github/connector_1",
};

const shown = query.has("diff") ? "diff" : query.get("case") ?? "overloaded";
const now = Date.now();
const quiet = shown === "no-output" ? { turnClock: turnClock(now), quietSinceMs: now - 83 * 60_000 } : undefined;
if (query.has("light") && (shown === "notices" || shown === "cloud-changes" || quiet)) document.documentElement.classList.add("qa-light");
if (shown === "unfinished") document.documentElement.setAttribute("data-screen", "session");
const cloud = cloudTurnFailures.find(({ code }) => code === shown);
const replyKey = shown === "reply-changed" || shown === "reply-not-sent" ? { hubId: "laptop", agentId: "qa" } : undefined;
const items: AgentChatItem[] = shown === "notices" ? notices() : replyKey ? [] : [
  ...turn("prompt-1", "Look at why the login test is flaky.", undefined,
    "It waits on a fixed timeout. I'll switch it to wait for the session cookie."),
];
if (replyKey) {
  const ko = document.documentElement.lang === "ko";
  items.push(...turn("prompt-1", ko ? "로그인 테스트를 실행해 줘." : "Run the login suite now.", undefined,
    ko ? "로그인 테스트 42개가 모두 통과했어요." : "All 42 login tests pass."));
  const reply = shown === "reply-changed"
    ? { text: ko ? "가입 테스트도 실행해 줘." : "Also run the signup suite.", conversationChanged: true }
    : {
        text: ko ? "마지막 로그인 테스트 실행 기록을 확인해 줘." : "Check the logs from the last run of the login suite.",
        clientId: "alert-1",
        interactionSessionId: "first",
      };
  keepDraft(localStorage, replyKey.hubId, agentBox(replyKey.agentId), { text: "", replies: [reply] }, () => true);
} else if (shown === "notices" || shown === "diff") {
  // Its rows are all above.
} else if (shown === "history") {
  items.push(
    ...turn("prompt-2", "Run the suite with the new model.", FAILURES.model),
    ...turn("prompt-3", "Try it again on the default model.", FAILURES.connection),
    ...turn("prompt-4", "Run the login suite now.", FAILURES.overloaded),
  );
} else if (shown === "tools") {
  items.push(
    ...ran("Read", "Grep", "Read", "Bash:failed", "Read"),
    said("agent", "The test reads the cookie before the session writes it."),
    ...ran("Edit", "Edit", "Bash"),
    said("agent", "It waits for the cookie now. Running the suite once more."),
    said("user", "Run the login suite now.", "prompt-2"),
    ...ran("Bash:running"),
  );
} else if (shown === "markdown") {
  items.length = 0;
  items.push(...turn("prompt-1", markdownQuestion(), undefined, markdownAnswer()));
} else if (shown === "unread") {
  const message = said("user", "Run the login suite now.", "prompt-2");
  const ended: AgentChatItem = { kind: "status", sequence: ++sequence, state: "session_exited" };
  const failed: AgentChatItem = {
    kind: "status",
    sequence: ++sequence,
    state: "turn_failed",
    reason: "runtime_replaced",
    client_message_id: "prompt-2",
  };
  // While the message waits again, the computer sends the session's end alone.
  items.push(...(query.has("withdrawn") ? [message, ended, failed] : [ended]));
} else if (shown === "notice-withdrawn") {
  const unconfirmed = (client_message_id: string): AgentChatItem => ({
    kind: "error",
    sequence: ++sequence,
    code: "agent_conversation_turn_unconfirmed",
    message: "Message delivery could not be confirmed. Check the conversation before sending again.",
    client_message_id,
  });
  const first = said("user", "Run the login suite now.", "prompt-2");
  // The deleted one crosses without its words, with the row that says so
  // right after it and again where the delete happened.
  const gone = said("user", "", "steered");
  items.push(
    first,
    gone,
    { kind: "message_deleted", sequence, client_message_id: "steered" },
    said("user", "And send me the numbers.", "later"),
    { kind: "status", sequence: ++sequence, state: "turn_failed", reason: "runtime_replaced", client_message_id: "prompt-2" },
    unconfirmed("prompt-2"),
    unconfirmed("later"),
    { kind: "message_deleted", sequence: ++sequence, client_message_id: "steered" },
  );
} else if (shown === "unconfirmed" && query.has("pair")) {
  const lost = (id: string): AgentChatItem => ({
    kind: "error", sequence: ++sequence, client_message_id: id,
    code: "agent_conversation_turn_unconfirmed",
    message: "Message delivery could not be confirmed. Check the conversation before sending again.",
  });
  items.push(
    { kind: "message", sequence: ++sequence, role: "user", client_message_id: "short",
      text: "Check the logs from the last run of the login suite.", truncated: true },
    said("user", "Also run the signup suite.", "steered"),
    lost("short"), lost("steered"),
  );
} else if (shown === "unconfirmed" && query.has("start")) {
  items.push(...turn("prompt-2", "Run the login suite now.", {
    reason: "provider_error",
    code: "agent_conversation_turn_unconfirmed",
    words: "Message delivery could not be confirmed. Check the conversation before sending again.",
  }));
} else if (shown === "unconfirmed") {
  items.push(
    said("user", "Run the login suite now.", "prompt-2"),
    ...ran("Bash"),
    query.get("from") === "agent"
      ? { kind: "message", sequence: ++sequence, role: "user", text: remoteText(), client_message_id: "steered", notice: REMOTE_NOTICE }
      : said("user", "Also run the signup suite.", "steered"),
    said("agent", "The login suite passes. I'm looking at the slowest test."),
    ...ran("Read", "Read"),
    {
      kind: "error",
      sequence: ++sequence,
      code: "agent_conversation_turn_unconfirmed",
      message: "Message delivery could not be confirmed. Check the conversation before sending again.",
      client_message_id: "steered",
    },
    said("agent", "All 42 login tests pass."),
  );
} else if (shown === "cut-off") {
  items.push(...turn("prompt-2", "Run the login suite now.", FAILURES.connection));
  if (query.get("state") === "went") {
    items.push({
      kind: "message",
      sequence: ++sequence,
      role: "user",
      text: "Your last answer was cut off. Check what a command you had started has done, then go on.",
      notice: { kind: "other", summary: "Dure tells the agent that its last turn was cut off." },
    }, said("agent", "The suite had finished. All 42 login tests pass."));
  }
} else if (shown === "running" || quiet) {
  items.push(said("user", "Run the login suite now.", "prompt-2"));
} else if (shown === "stopped") {
  items.push(
    said("user", "Run the login suite now.", "prompt-2"),
    { kind: "status", sequence: ++sequence, state: "session_exited" },
    { kind: "status", sequence: ++sequence, state: "turn_canceled", client_message_id: "prompt-2" },
  );
} else if (shown === "none" || shown === "queued" || shown === "files" || shown === "hooks" || shown === "reconnect" || shown === "unfinished") {
  items.push(...turn("prompt-2", "Run the login suite now.", undefined,
    shown === "unfinished"
      ? "Updated the refresh handler; the integration test still needs a run."
      : "All 42 login tests pass."));
} else {
  items.push(...turn("prompt-2", "Run the login suite now.", cloud ?? FAILURES[shown] ?? FAILURES.overloaded));
}
if (shown === "hooks") {
  const hooks = [
    { event: "Stop", source: "project", reason: "new" },
    { event: "SessionStart", source: "user", reason: "changed" },
  ];
  if (query.get("list") === "new") items.length = 0;
  items.unshift({ kind: "skipped_hooks", sequence: 0, count: query.get("list") === "long" ? 23 : 2, hooks });
}
if (shown === "cloud-changes") {
  items.length = 0;
  items.push(...turn("prompt-1", "Fix the login test that fails now and then.", undefined, `The test waited for a fixed time. It now waits for the page.${query.has("place") ? "" : "\n\nChanges not pushed."}`));
  const repository = query.get("address");
  const commits = ["a1b2c3d4", "b2c3d4e5", "c3d4e5f6"].map((id) => id.repeat(5));
  const warning = repository === "public"
    ? { repository, count: 1, commits: commits.slice(0, 1) } as const
    : repository === "unknown" ? { repository, count: 5, commits } as const : undefined;
  items.push({
    kind: "cloud_changes",
    sequence: ++sequence,
    place: (query.get("place") ?? "waiting") as "waiting",
    branch: query.has("long") ? "codex/fix-login-session-renewal-integration-tests-on-slow-machines" : "codex/fix-login-test-4k2",
    ...(query.has("place") ? { address_warning: warning } : { seen_by: (query.get("seen") ?? "private") as "private" }),
  });
}
const wentOn = shown === "cut-off" && query.get("state") === "went";
const last =
  wentOn || shown === "notice-withdrawn" ? undefined : [...items].reverse().find((item) => item.kind === "status");
const opened = [...items].reverse().find((item) => item.kind === "message" && item.role === "user");
const timeline: AgentChatTimeline = {
  provider_id: cloud || shown === "cloud-changes" || shown === "diff" ? "codex" : "claude",
  items,
  older: null,
  history_complete: true,
  latest: sequence,
  turn:
    shown === "queued" || shown === "running" || quiet
      ? { turn_id: "turn-2", ...(query.has("cannot-stop") ? { cannot_stop: true } : {}) }
      : null,
  latest_failure:
    last?.kind === "status" && last.reason
      ? { sequence: last.sequence, user_input: opened?.kind === "message" ? opened.text : null }
      : null,
  live_text: null,
  pending: shown === "diff" ? [chatDiff(query)] : shown === "files" ? [fileRequest(query.get("list"))] : shown === "reconnect" ? [RECONNECT] : [],
  queued:
    shown === "unread" && !query.has("withdrawn")
      ? [{ preview: "Run the login suite now." }]
      : shown === "queued"
      ? [
          { preview: "Then run the whole suite and write the changelog." },
          { preview: [...remoteText()].slice(0, 512).join(""), notice: REMOTE_NOTICE },
        ]
      : [],
};

/** With `&older`, what the newest page leaves out: up to the message `steered`. */
const split = query.has("older")
  ? items.findIndex((item) => item.kind === "message" && item.client_message_id === "steered") + 1
  : 0;
const newest: AgentChatTimeline = split > 0
  ? { ...timeline, items: items.slice(split), older: split }
  : timeline;

const limited = query.has("limit")
  ? { displayState: "error" as const, limitResetsAtMs: Date.now() + Number(query.get("limit")) * 60_000 }
  : undefined;
let refuse = shown === "unconfirmed" && query.has("pair");
const load = query.get("load");
const held = load === "held" || load === "held-two";
if (held) timeline.queued.push({ preview: "Then run the whole suite and write the changelog." });
if (load === "held-two") timeline.queued.push({ preview: "Check the retry count too." });
const unfinishedPresses = createRequestPresses();
const unfinishedChoices = createUnfinishedChoices({
  changed: () => chat.listed(),
  readAgain: () => {},
  dismiss: async () => ({ outcome: "dismissed" }),
});
const chat = createAgentChatView({
  works: () => quiet,
  replyKey,
  load: { hubId: "laptop", target: { boxId: "local", agentId: "qa" } },
  watch: load ? async (_, report) => {
    report({ agent_load_v1: true, agent_load: readAgentLoad({ agent_load: {
      can_handover: true, can_compact: true,
      line: { episode: "long", held_up_seconds: 5400 },
      handover: { episode: "job", state: held ? "writing" : load, reason: "interleaved" },
    } }) });
    return () => {};
  } : undefined,
  refusals: allowRefusals({ hubId: "laptop", agentId: "qa", terminalEpoch: "qa" }),
  fetch: async (before) => ({
    outcome: "timeline",
    timeline: before === undefined ? newest : { ...timeline, items: items.slice(0, split) },
  }),
  act: async () => {
    if (refuse) {
      refuse = false;
      return { state: "refused", code: "runtime_unavailable" };
    }
    return { state: "done", delivery: "started" };
  },
  cloudAnswers: { has: () => query.has("not-now"), notNow: () => {}, press: (_, newId) => ({ id: newId(), text: "" }), settle: () => {} },
  copyText: async () => true,
  openLink: () => {},
  limitResetsAtMs: () => limited?.limitResetsAtMs,
  repairs: () => {
    const state = query.get("state");
    if (shown !== "cut-off" || state === "gave-up") return undefined;
    if (state === "soon") return {};
    const now = Date.now();
    const atMs = state === "unreached" ? undefined : now + Number(query.get("minutes") ?? 1) * 60_000;
    const wait = { cause: "connection_lost", attemptId: "attempt-1", ...(atMs === undefined ? {} : { atMs }) };
    return { goesOn: goesOn(wait, now, "laptop", { of: () => (state === "not-reached" ? "not_reached" : undefined), choose: async () => {} }) };
  },
  ...(query.has("switch") ? { switchAccount: () => () => {} } : {}),
  ...(query.has("remove") ? { onRemove: () => {} } : {}),
  ...(shown === "unfinished"
    ? {
        unfinished: (sendGoOn) => {
          const episode = "rest:chat:qa:2";
          if (unfinishedChoices.isDismissed("laptop", "qa", episode)) return undefined;
          const requestKey = JSON.stringify(["laptop", "qa", episode]);
          return renderUnfinishedCard({
            entry: {
              episode,
              trigger: "rested",
              worktree: {
                uncommittedFiles: 3,
                unpushedCommits: 1,
                branch: "agent/token-refresh-migration",
              },
              lastSentence:
                document.documentElement.lang === "ko"
                  ? "토큰 갱신 핸들러를 수정했지만 통합 테스트는 아직 실행하지 않았어요."
                  : "Updated the refresh handler; the integration test still needs a run.",
              observedAtMs: Date.now() - 65 * 60_000,
              dismissable: true,
            },
            requestKey,
            presses: unfinishedPresses,
            dismissState: unfinishedChoices.dismissState("laptop", "qa", episode),
            onDismiss: () => void unfinishedChoices.dismiss("laptop", "qa", episode),
            goOnState: unfinishedChoices.goOnState(requestKey),
            onGoOn: () => void unfinishedChoices.runGoOn(requestKey, ({ postId }) => sendGoOn(postId)),
          });
        },
      }
    : {}),
});
document.querySelector("#root")?.replaceChildren(
  renderAgentChatScreen(
    {
      title: query.has("long-title") ? "login-session-renewal-integration-tests" : shown === "notices" ? "release-lead" : "login-flake",
      machine: "MacBook Pro",
    },
    { back: () => {}, chat: (container) => chat.mount(container) },
  ),
);
chat.setVisible(true);
if (shown === "reconnect" && query.has("open")) {
  const page = () => document.querySelector<HTMLButtonElement>(".agent-chat__card-actions .pair-button--solid");
  // Once the new card takes a press.
  setTimeout(() => page()?.click(), 900);
} else if (query.get("open") === "older") {
  // Once the newest page is drawn.
  setTimeout(() => document.querySelector<HTMLButtonElement>(".agent-chat__older")?.click(), 300);
} else if (query.has("open")) {
  // Once the chat has drawn its rows, and a cut line made its row openable.
  const kinds: Record<string, string> = { message: "remote_message", move: "account_move", provider: "provider_move" };
  const kind = kinds[query.get("open") ?? ""] ?? "child_results";
  setTimeout(() => {
    const row =
      query.get("open") === "tools"
        ? document.querySelector<HTMLDetailsElement>("details.chat__tools")
        : shown === "hooks"
        ? document.querySelector<HTMLDetailsElement>("details[data-skipped-hooks]")
        : document.querySelector<HTMLDetailsElement>(`.chat__notice[data-notice="${kind}"] details`);
    if (row) row.open = true;
  }, 300);
}
