import { describe, expect, it } from "vitest";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { type AgentRuntimeState, parseAgentRuntimeRecord } from "./agentRuntimeState";
import {
  agentReadiness,
  applyAnswerFrom,
  applyTranscriptAnswer,
  attachedFiles,
  attentionNotice,
  approvalAnswerProblem,
  approvalButtons,
  CHAT_TRANSCRIPT_LIMIT,
  type ChatRow,
  type ChatTranscript,
  chatLines,
  completedTurns,
  CONVERSATION_DEFAULT_VIEW,
  defaultSessionView,
  offersServerChat,
  opensChatOnly,
  resumableAgentId,
  promptAdmission,
  refreshMark,
  sendsNow,
  sendWaits,
  sentPrompt,
  sentPicturePaths,
  sentPromptSettled,
  serverChatOffers,
  SILENT_CLOSES_BEFORE_UPDATE,
  transcriptFailure,
} from "./chat";
import { isToolRun } from "./chatTools";
import type { ConversationEntry } from "./conversationEntryWire";
import type { ConversationCursor, ConversationTranscriptAnswer } from "./ipc";
import type { RemoteSession } from "./sessions";
import { t } from "./i18n";

function runtime(overrides: Partial<AgentRuntimeState> = {}): AgentRuntimeState {
  return {
    lifecycle: "running",
    activity: "waiting",
    attention: "none",
    revision: "10",
    turnCompletedCount: "2",
    ...overrides,
  };
}

function cursor(overrides: Partial<ConversationCursor> = {}): ConversationCursor {
  return {
    terminal_epoch: "terminal-1",
    conversation_id: "conversation-1",
    turn_completed_count: 2,
    turn_open: false,
    runtime_revision: 10,
    ...overrides,
  };
}

function transcriptAnswer(
  overrides: Partial<ConversationTranscriptAnswer> = {},
): ConversationTranscriptAnswer {
  return {
    outcome: "transcript",
    provider: "claude",
    conversation_id: "conversation-1",
    entries: [
      { role: "user", text: "Run the tests" },
      { role: "agent", text: "All **12** tests pass." },
    ],
    history_complete: true,
    cursor: cursor(),
    ...overrides,
  };
}

/** The chat's message rows, without the runs of calls between them. */
function chatRows(entries: readonly ConversationEntry[]): ChatRow[] {
  return chatLines({ entries }).filter((line): line is ChatRow => !isToolRun(line));
}

function shown(answer: ConversationTranscriptAnswer, previous?: ChatTranscript): ChatTranscript {
  const step = applyTranscriptAnswer(previous, answer);
  if (step.kind !== "show") throw new Error(`expected a transcript, got ${step.kind}`);
  return step.transcript;
}

describe("the default view", () => {
  it("opens a session that reports a conversation on Chat, anything else on Terminal", () => {
    expect(CONVERSATION_DEFAULT_VIEW).toBe("chat");
    expect(defaultSessionView(true)).toBe("chat");
    expect(defaultSessionView(false)).toBe("terminal");
  });
});

/** An agent session as a server's listing names it. */
const serverAgent = (overrides: Partial<RemoteSession> = {}): RemoteSession => ({
  session_id: "session-1",
  session_name: null,
  workspace_id: "workspace-1",
  session_class: "managed",
  lifecycle: "ready",
  provider_id: "claude",
  runner_principal: "server-user",
  runner_instance: "runner-1",
  channel_epoch: "1",
  host_instance_id: "host-1",
  terminal_epoch: "terminal-1",
  capabilities: [
    "terminal_surface_v1",
    "agent_runtime_state_v1",
    "provider_conversation_identity_v1",
    "agent_prompt_v1",
  ],
  ready: true,
  ...overrides,
});

describe("offersServerChat", () => {
  const agent = serverAgent;

  it("offers Chat for a managed Claude Code or Codex agent whose Host can serve it", () => {
    expect(offersServerChat(agent())).toBe(true);
    expect(offersServerChat(agent({ provider_id: "codex" }))).toBe(true);
  });

  it("keeps shells, other agents and Hosts without the capabilities on Terminal", () => {
    expect(offersServerChat(agent({ session_class: "standalone", provider_id: "shell" }))).toBe(false);
    expect(offersServerChat(agent({ provider_id: "gemini" }))).toBe(false);
    expect(offersServerChat(agent({ ready: false }))).toBe(false);
    for (const missing of [
      "agent_runtime_state_v1",
      "provider_conversation_identity_v1",
      "agent_prompt_v1",
    ]) {
      const capabilities = agent().capabilities.filter((capability) => capability !== missing);
      expect(offersServerChat(agent({ capabilities }))).toBe(false);
    }
  });
});

it("offers resume only for the current unexpected exit on a capable computer", () => {
  const failure = { code: "provider_exited", terminal_epoch: "terminal-1", occurred_unix_ms: "1000" };
  const ended = {
    ...serverAgent({ ready: false, lifecycle: "exited", failure }),
    last_conversation: true, resume_session: true, presentation: { agentId: "agent" },
  };
  expect(resumableAgentId(ended)).toBe("agent");
  expect(resumableAgentId({ ...ended, provider_id: "codebuff" })).toBeUndefined();
  for (const difference of [
    { resume_session: undefined }, { ready: true }, { agent_chat: true }, { last_conversation: false },
    { presentation: { ...ended.presentation, restingSinceMs: 100 } }, { presentation: undefined },
    { failure: { ...failure, code: "provider_exited_at_sign_in" } },
    { failure: null }, { terminal_epoch: "new" },
  ]) expect(resumableAgentId({ ...ended, ...difference })).toBeUndefined();
  expect(
    resumableAgentId({
      ...ended,
      failure: null,
      presentation: {
        agentId: "agent-1",
        unfinished: {
          episode: "rest:term:ep1:1",
          trigger: "ended",
          observedAtMs: 1_700_000_000_000,
          dismissable: true,
        },
      },
    }),
  ).toBe("agent-1");
  // Sign-in failures on the current epoch belong to account recovery, not unfinished resume.
  expect(
    resumableAgentId({
      ...ended,
      failure: {
        code: "provider_exited_at_sign_in",
        terminal_epoch: ended.terminal_epoch,
        occurred_unix_ms: "1700000000000",
      },
      presentation: {
        agentId: "agent-1",
        unfinished: {
          episode: "rest:term:ep1:0",
          trigger: "ended",
          cause: "no_completed_turn",
          observedAtMs: 1_700_000_000_000,
          dismissable: true,
        },
      },
    }),
  ).toBeUndefined();
});

describe("opensChatOnly", () => {
  it("opens a chat-owned agent, an ended agent with a last conversation, and an ended unfinished agent", () => {
    expect(opensChatOnly({ ready: true, agent_chat: true })).toBe(true);
    expect(opensChatOnly({ ready: false, last_conversation: true })).toBe(true);
    expect(
      opensChatOnly({
        ready: false,
        presentation: {
          unfinished: {
            episode: "rest:term:ep1:0",
            trigger: "ended",
            cause: "no_completed_turn",
            observedAtMs: 1_700_000_000_000,
          },
        },
      }),
    ).toBe(true);
  });

  it("attaches everything else: a running session, and an ended one on a computer that reads none", () => {
    expect(opensChatOnly({ ready: true })).toBe(false);
    expect(opensChatOnly({ ready: true, last_conversation: true })).toBe(false);
    expect(opensChatOnly({ ready: false })).toBe(false);
  });
});

describe("serverChatOffers", () => {
  const whileWorking = [...serverAgent().capabilities, "agent_prompt_while_working_v1"];

  it("takes a message during a turn where the adapter declares it and the server's Host negotiates it", () => {
    expect(serverChatOffers(serverAgent({ capabilities: whileWorking })).promptWhileWorking).toBe(true);
  });

  it("keeps a Host that predates it, and providers the adapter keeps idle-only, at the ready prompt", () => {
    expect(serverChatOffers(serverAgent()).promptWhileWorking).toBe(false);
    expect(serverChatOffers(serverAgent({ provider_id: "codex", capabilities: whileWorking })).promptWhileWorking).toBe(
      false,
    );
  });
});

describe("agentReadiness", () => {
  it("is idle only while running, waiting and at a prompt that takes a message", () => {
    expect(agentReadiness(runtime())).toBe("idle");
    expect(agentReadiness(runtime({ activity: "working" }))).toBe("working");
    expect(agentReadiness(runtime({ attention: "approval_required" }))).toBe("attention");
    expect(agentReadiness(runtime({ attention: "input_required" }))).toBe("attention");
    expect(agentReadiness(runtime({ attention: "input_required", startupGate: "login" }))).toBe("attention");
    // A dialog the program reports open would take the text as its answer.
    expect(agentReadiness(runtime({ programStatus: "blocked" }))).toBe("attention");
    expect(agentReadiness(runtime({ lifecycle: "starting" }))).toBe("starting");
    expect(agentReadiness(runtime({ lifecycle: "exited" }))).toBe("exited");
    expect(agentReadiness(undefined)).toBe("unknown");
  });
});

describe("attentionNotice", () => {
  it("names what the agent raised in its terminal, with the messages unsent text holds", () => {
    expect(
      attentionNotice(runtime({ attention: "input_required", inputReason: "terminal_dialog" })),
    ).toEqual({ kind: "dialog" });
    expect(
      attentionNotice(runtime({ attention: "input_required", inputReason: "resume_choice", attentionId: "resume-7" })),
    ).toEqual({ kind: "dialog" });
    expect(
      attentionNotice(runtime({ attention: "input_required", inputReason: "first_run_prompt" })),
    ).toEqual({ kind: "code_mode" });
    expect(
      attentionNotice(runtime({ attention: "input_required", inputReason: "start_held" })),
    ).toEqual({ kind: "start_held" });
    expect(
      attentionNotice(
        runtime({ attention: "input_required", inputReason: "held_prompts", heldPrompts: { count: 624 } }),
      ),
    ).toEqual({ kind: "held_prompts", count: 624 });
    // A count within the grace raises nothing on its own.
    expect(attentionNotice(runtime({ heldPrompts: { count: 2 } }))).toBeUndefined();
    expect(attentionNotice(runtime({ lifecycle: "exited", attention: "error" }))).toBeUndefined();
  });

  /** The Host admits a person's prompt after a failed turn: the provider is back at its prompt. */
  /** The Host settles a turn its account's limit stopped as an error, even
   * where the turn left work beside it: the chat never reads as working
   * there (#2662). */
  it("never reads a turn settled on its account's limit as working", () => {
    for (const background_work of [false, true]) {
      // As the Host sends it: a limit holds `activity` at waiting.
      const payload = {
        lifecycle: "running",
        activity: "waiting",
        attention: "error",
        attention_id: "limit-1",
        background_work,
        revision: "10",
        turn_completed_count: "2",
      };
      const record = { kind: "control", body: { kind: "agent_runtime_state", payload } };
      const atLimit = parseAgentRuntimeRecord(new TextEncoder().encode(JSON.stringify(record)));
      if (!atLimit) throw new Error("the Host's state at the limit must parse");
      expect(agentReadiness(atLimit)).toBe("idle");
      expect(attentionNotice(atLimit)).toEqual({ kind: "error" });
    }
  });

  it("takes a message after a turn that ended on a provider error", () => {
    const failed = runtime({ attention: "error", attentionId: "attention-7" });
    expect(agentReadiness(failed)).toBe("idle");
    expect(promptAdmission(failed, { whileWorking: false, unseen: false })).toBe("idle");
    expect(agentReadiness(runtime({ attention: "error", programStatus: "blocked" }))).toBe("attention");
  });

  it("says what the agent raised above the composer, a failed turn included", () => {
    expect(attentionNotice(runtime({ attention: "error" }))).toEqual({ kind: "error" });
    expect(attentionNotice(runtime({ attention: "error", turnFailure: "usage_limit" }))).toEqual({ kind: "limit" });
    expect(attentionNotice(runtime({ attention: "error", turnFailure: "rate_limit" }))).toEqual({ kind: "limit" });
    expect(attentionNotice(runtime({ attention: "error", turnFailure: "provider_error" }))).toEqual({ kind: "error" });
    expect(attentionNotice(runtime({ attention: "error", programStatus: "blocked" }))).toEqual({ kind: "error" });
    expect(attentionNotice(runtime({ attention: "approval_required" }))).toEqual({ kind: "asking" });
    expect(attentionNotice(runtime({ attention: "input_required" }))).toEqual({ kind: "asking" });
    expect(attentionNotice(runtime({ programStatus: "blocked" }))).toEqual({ kind: "asking" });
    expect(attentionNotice(runtime())).toBeUndefined();
    expect(attentionNotice(runtime({ activity: "working" }))).toBeUndefined();
    expect(attentionNotice(runtime({ lifecycle: "exited" }))).toBeUndefined();
    expect(attentionNotice(undefined)).toBeUndefined();
  });

  it("sends at once only when the agent takes it with nothing queued", () => {
    expect(sendsNow("idle", false)).toBe(true);
    expect(sendsNow("while_working", false)).toBe(true);
    expect(sendsNow("idle", true)).toBe(false);
    expect(sendsNow("while_working", true)).toBe(false);
    expect(sendsNow("later", false)).toBe(false);
  });
});

describe("promptAdmission", () => {
  const working = runtime({ activity: "working", programStatus: "working" });
  const offered = { whileWorking: true, unseen: false };

  it("takes a prompt at an idle prompt, whatever the computer offers", () => {
    expect(promptAdmission(runtime(), { whileWorking: false, unseen: true })).toBe("idle");
    expect(promptAdmission(runtime(), offered)).toBe("idle");
  });

  it("takes one during a turn where the computer offers it and the program says it works", () => {
    expect(promptAdmission(working, offered)).toBe("while_working");
    expect(promptAdmission(working, { ...offered, whileWorking: false })).toBe("later");
  });

  /** The Host admits during a turn only on that word: a dialog never takes the text. */
  it("waits while the program reports anything but working, or nothing", () => {
    for (const programStatus of ["blocked", "idle", "done", "error", undefined] as const) {
      expect(promptAdmission(runtime({ activity: "working", programStatus }), offered)).toBe("later");
    }
    expect(promptAdmission(runtime({ ...working, attention: "approval_required" }), offered)).toBe("later");
    expect(promptAdmission(runtime({ ...working, lifecycle: "starting" }), offered)).toBe("later");
    expect(promptAdmission(undefined, offered)).toBe("later");
  });

  it("holds a second prompt until the first one sent during the turn shows", () => {
    expect(promptAdmission(working, { ...offered, unseen: true })).toBe("later");
  });

  /** The Host admits a prompt there as at an idle prompt (#1203). */
  it("takes a prompt now when only background work runs after the turn ended", () => {
    const background = runtime({ activity: "working", backgroundWork: true });
    for (const programStatus of ["done", "working", undefined] as const) {
      for (const offer of [offered, { whileWorking: false, unseen: true }]) {
        expect(promptAdmission(runtime({ ...background, programStatus }), offer)).toBe("idle");
      }
    }
    // The agent is at its prompt, as after any turn (#2886), and a dialog
    // still holds the text.
    expect(agentReadiness(background)).toBe("idle");
    expect(promptAdmission(runtime({ ...background, programStatus: "blocked" }), offered)).toBe("later");
  });
});

describe("sendWaits", () => {
  const working = runtime({ activity: "working", programStatus: "working" });
  /** As the chat routes a message now. */
  const waits = (state: AgentRuntimeState | undefined, whileWorking: boolean, unseen = false) =>
    sendWaits(state, promptAdmission(state, { whileWorking, unseen }));

  it("says nothing while a message sent now goes at once", () => {
    expect(waits(runtime(), false)).toBe(false);
    expect(waits(working, true)).toBe(false);
    // Background work an ended turn left running is no turn.
    expect(waits(runtime({ activity: "working", backgroundWork: true }), false)).toBe(false);
  });

  it("waits while the agent works and takes no prompt during its turn", () => {
    expect(waits(working, false)).toBe(true);
    // The Host takes one during a turn only on the program's own word.
    expect(waits(runtime({ activity: "working", programStatus: "blocked" }), true)).toBe(true);
  });

  it("waits during a turn behind a message sent in it that the transcript does not show yet", () => {
    expect(waits(working, true, true)).toBe(true);
  });

  it("waits while the agent asks in its terminal or is still starting", () => {
    expect(waits(runtime({ attention: "approval_required" }), true)).toBe(true);
    expect(waits(runtime({ lifecycle: "starting" }), true)).toBe(true);
  });

  /** Neither is a wait: one cannot take a prompt, the other is not known yet. */
  it("says nothing for an agent that exited or one the phone has heard nothing from", () => {
    expect(waits(runtime({ lifecycle: "exited" }), false)).toBe(false);
    expect(waits(undefined, false)).toBe(false);
  });
});

describe("refreshMark", () => {
  it("moves when a turn completes or starts, not on progress inside a turn", () => {
    const idle = refreshMark(runtime());
    expect(refreshMark(runtime({ revision: "11" }))).toBe(idle);
    expect(refreshMark(runtime({ attention: "approval_required", revision: "12" }))).toBe(idle);
    expect(refreshMark(runtime({ turnCompletedCount: "3" }))).not.toBe(idle);
    expect(refreshMark(runtime({ activity: "working" }))).not.toBe(idle);
    expect(refreshMark(undefined)).toBeUndefined();
  });

  /** The Host keeps such a turn working and counts nothing (#2886). */
  it("moves when a turn ends with background work left, and when one starts from it", () => {
    const turn = refreshMark(runtime({ activity: "working" }));
    const background = refreshMark(runtime({ activity: "working", backgroundWork: true }));
    expect(background).not.toBe(turn);
    expect(refreshMark(runtime({ activity: "working", backgroundWork: true, revision: "13" }))).toBe(background);
  });
});

describe("applyTranscriptAnswer", () => {
  it("shows a first transcript with its cursor", () => {
    const step = applyTranscriptAnswer(undefined, transcriptAnswer());
    expect(step).toEqual({
      kind: "show",
      changed: true,
      transcript: {
        entries: transcriptAnswer().entries,
        historyComplete: true,
        cursor: cursor(),
        provider: "claude",
        conversationId: "conversation-1",
      },
    });
  });

  it("keeps the drawn messages on an unchanged answer and takes its cursor", () => {
    const previous = shown(transcriptAnswer());
    const next = cursor({ runtime_revision: 14 });
    const step = applyTranscriptAnswer(previous, {
      outcome: "unchanged",
      entries: [],
      history_complete: false,
      cursor: next,
      provider: "claude",
      conversation_id: "conversation-1",
    });
    expect(step).toEqual({ kind: "show", changed: false, transcript: { ...previous, cursor: next } });
  });

  it("does not repaint a re-read that found the same messages", () => {
    const previous = shown(transcriptAnswer());
    const step = applyTranscriptAnswer(
      previous,
      transcriptAnswer({ cursor: cursor({ turn_open: true }) }),
    );
    expect(step.kind === "show" && step.changed).toBe(false);
  });

  it("repaints when a message arrives or the conversation changes", () => {
    const previous = shown(transcriptAnswer());
    const longer = transcriptAnswer({
      entries: [...transcriptAnswer().entries, { role: "user", text: "Now lint" }],
    });
    expect(applyTranscriptAnswer(previous, longer)).toMatchObject({ kind: "show", changed: true });
    const other = transcriptAnswer({ conversation_id: "conversation-2" });
    expect(applyTranscriptAnswer(previous, other)).toMatchObject({ kind: "show", changed: true });
  });

  it("joins what was appended to the messages shown, at the answer's cursor", () => {
    const previous = shown(transcriptAnswer());
    const next = cursor({ runtime_revision: 14, transcript: { offset: 4096, file: "file-1" } });
    const step = applyTranscriptAnswer(previous, {
      outcome: "appended",
      entries: [{ role: "agent", text: "Reading the build log" }],
      history_complete: false,
      cursor: next,
      provider: "claude",
      conversation_id: "conversation-1",
    });
    expect(step).toEqual({
      kind: "show",
      changed: true,
      transcript: {
        ...previous,
        entries: [...previous.entries, { role: "agent", text: "Reading the build log" }],
        cursor: next,
      },
    });
  });

  it("keeps the newest messages when what was appended runs past the limit", () => {
    const previous = shown(transcriptAnswer());
    const appended = Array.from({ length: CHAT_TRANSCRIPT_LIMIT }, (_, index) => ({
      role: "agent" as const,
      text: `step ${index}`,
    }));
    const joined = shown(
      { outcome: "appended", entries: appended, history_complete: false, cursor: cursor() },
      previous,
    );
    expect(joined.entries).toEqual(appended);
    expect(joined.historyComplete).toBe(false);
  });

  it("asks again whole when an appended answer has nothing to join", () => {
    expect(
      applyTranscriptAnswer(undefined, {
        outcome: "appended",
        entries: [{ role: "agent", text: "orphan" }],
        history_complete: false,
        cursor: cursor(),
      }),
    ).toEqual({ kind: "wait", wait: "unknown" });
  });

  it("repaints when a message's images change under the same words", () => {
    const entries = transcriptAnswer().entries;
    const previous = shown(transcriptAnswer());
    const withImage = transcriptAnswer({
      entries: entries.map((entry, index) =>
        index === 0 ? { ...entry, images: [{ record: 1, index: 0, byte_size: 8, media_type: "image/png" }] } : entry,
      ),
    });
    expect(applyTranscriptAnswer(previous, withImage)).toMatchObject({ kind: "show", changed: true });
    expect(applyTranscriptAnswer(shown(withImage), withImage)).toMatchObject({ kind: "show", changed: false });
  });

  it("repaints when a compaction's summary changes, and keeps one with no text as its row", () => {
    const summary = transcriptAnswer({
      entries: [
        { role: "user", text: "Fix the menu" },
        { role: "user", text: "", summary: { text: "Summary", automatic: true } },
        { role: "user", text: "/compact keep the tests", summary: { text: "Kept" } },
      ],
    });
    const previous = shown(summary);
    const rows = chatRows(previous.entries);
    expect(rows.map((row) => [row.text, row.summary?.automatic === true, row.summary?.command ?? null])).toEqual([
      ["Fix the menu", false, null],
      ["", true, null],
      ["/compact keep the tests", false, "/compact keep the tests"],
    ]);
    const longer = transcriptAnswer({
      entries: summary.entries?.map((entry, index) =>
        index === 1 ? { ...entry, summary: { text: "Summary, longer", automatic: true } } : entry,
      ),
    });
    expect(applyTranscriptAnswer(previous, longer)).toMatchObject({ kind: "show", changed: true });
    expect(applyTranscriptAnswer(shown(longer), longer)).toMatchObject({ kind: "show", changed: false });
  });

  it("draws Dure's inbox wake as its row, and an older computer's or a later kind's as the message it was", () => {
    const prompt = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";
    const told = [{ interaction_id: "message.1", agent_id: "agent-lead", agent_name: "lead", title: "Merged", text: "" }];
    const wakes = transcriptAnswer({
      entries: [
        { role: "user", text: prompt, origin: { kind: "inbox_wake", messages: 1, told } },
        { role: "user", text: prompt, origin: { kind: "inbox_wake", messages: 5 } },
        { role: "user", text: prompt },
        { role: "user", text: prompt, origin: { kind: "unknown" } },
      ],
    });
    const previous = shown(wakes);
    expect(chatRows(previous.entries).map((row) => [row.inboxWake?.messages ?? null, row.text])).toEqual([
      [1, prompt],
      [5, prompt],
      [null, prompt],
      [null, prompt],
    ]);
    // A wake whose messages the computer names on a later read draws again.
    const named = transcriptAnswer({
      entries: wakes.entries?.map((entry, index) =>
        index === 1 ? { ...entry, origin: { kind: "inbox_wake" as const, messages: 5, told } } : entry,
      ),
    });
    expect(applyTranscriptAnswer(previous, named)).toMatchObject({ kind: "show", changed: true });
    expect(applyTranscriptAnswer(shown(named), named)).toMatchObject({ kind: "show", changed: false });
  });

  it("falls back to the terminal for remote and non-agent sessions", () => {
    for (const code of ["remote_unsupported", "unsupported_runtime"] as const) {
      expect(
        applyTranscriptAnswer(undefined, {
          outcome: "refused",
          entries: [],
          history_complete: false,
          code,
        }),
      ).toEqual({ kind: "fallback", fallback: "not_available" });
    }
  });

  it("keeps asking after a refusal that may pass", () => {
    for (const code of [
      "conversation_unknown",
      "transcript_unavailable",
      "probe_timeout",
      "unavailable",
      "session_not_found",
    ] as const) {
      expect(
        applyTranscriptAnswer(undefined, {
          outcome: "refused",
          entries: [],
          history_complete: false,
          code,
        }),
      ).toEqual({ kind: "wait", wait: code });
    }
    expect(
      applyTranscriptAnswer(undefined, {
        outcome: "refused",
        entries: [],
        history_complete: false,
        code: "not_idle",
      }),
    ).toEqual({ kind: "wait", wait: "unknown" });
  });
});

describe("applyAnswerFrom", () => {
  const at = (offset: number) => cursor({ transcript: { offset, file: "file-1" } });
  const shownAt = (offset: number) => shown(transcriptAnswer({ cursor: at(offset) }));
  const more = (offset: number) =>
    transcriptAnswer({
      outcome: "appended",
      entries: [{ role: "agent", text: "More." }],
      history_complete: false,
      cursor: at(offset),
    });

  it("joins an answer onto the read it continued, whatever else moved", () => {
    const step = applyAnswerFrom(shownAt(100), more(180), { ...at(100), runtime_revision: 99 });
    expect(step.kind).toBe("show");
    if (step.kind === "show") expect(step.transcript.entries[step.transcript.entries.length - 1]?.text).toBe("More.");
  });

  it("reads again rather than joining onto a read it did not continue", () => {
    expect(applyAnswerFrom(shownAt(300), more(180), at(100))).toEqual({ kind: "read" });
    expect(
      applyAnswerFrom(shownAt(100), transcriptAnswer({ outcome: "unchanged", entries: [] }), at(40)),
    ).toEqual({ kind: "read" });
    expect(
      applyAnswerFrom(shownAt(100), more(180), { ...at(100), transcript: { offset: 100, file: "file-2" } }),
    ).toEqual({ kind: "read" });
  });

  it("shows a whole answer over whatever was read before", () => {
    expect(applyAnswerFrom(shownAt(300), transcriptAnswer({ cursor: at(20) }), at(100)).kind).toBe("show");
  });

  it("replaces overlapping messages once and continues from the whole answer's position", () => {
    const previous = shownAt(100);
    const entries = [...previous.entries, { role: "agent" as const, text: "Checking." }];
    const whole = applyAnswerFrom(previous, transcriptAnswer({ entries, cursor: at(180) }), at(100));
    if (whole.kind !== "show") throw new Error("Expected the whole transcript");
    expect(whole.transcript.entries).toEqual(entries);
    expect(whole.transcript.cursor).toEqual(at(180));

    const next = applyAnswerFrom(whole.transcript, more(260), at(180));
    if (next.kind !== "show") throw new Error("Expected the append");
    expect(next.transcript.entries).toEqual([...entries, ...more(260).entries]);
    expect(next.transcript.cursor).toEqual(at(260));
    expect(applyAnswerFrom(next.transcript, more(260), at(180))).toEqual({ kind: "read" });
  });
});

describe("transcriptFailure", () => {
  const silent = { code: "conversation_no_answer", message: "closed" };

  it("reads one silent close as a failed ask, not as an old computer", () => {
    expect(transcriptFailure(silent, 0)).toEqual({
      silentCloses: 1,
      step: { kind: "wait", wait: "unreachable" },
    });
  });

  it("suggests updating only after silent closes in a row, and never forces the terminal", () => {
    let run = 0;
    let step = transcriptFailure(silent, run).step;
    for (let attempt = 0; attempt < SILENT_CLOSES_BEFORE_UPDATE; attempt += 1) {
      const failed = transcriptFailure(silent, run);
      run = failed.silentCloses;
      step = failed.step;
    }
    expect(step).toEqual({ kind: "wait", wait: "no_answer" });
    // Anything else ends the run.
    expect(transcriptFailure({ code: "hub_unreachable", message: "" }, run)).toEqual({
      silentCloses: 0,
      step: { kind: "wait", wait: "unreachable" },
    });
  });

  it("asks to update the phone when it cannot read the computer's answer", () => {
    expect(
      transcriptFailure({ code: "conversation_version_unsupported", message: "" }, 2).step,
    ).toEqual({ kind: "fallback", fallback: "update_phone" });
  });

  it("gives way to the terminal and asks to update a server whose Dure CLI predates Chat", () => {
    expect(
      transcriptFailure({ code: "conversation_server_update_required", message: "" }, 2),
    ).toEqual({ silentCloses: 0, step: { kind: "fallback", fallback: "update_server" } });
  });

  it("keeps asking when the computer could not be reached", () => {
    expect(transcriptFailure({ code: "hub_computer_offline", message: "" }, 0).step).toEqual({
      kind: "wait",
      wait: "unreachable",
    });
    expect(transcriptFailure(new Error("boom"), 0).step).toEqual({
      kind: "wait",
      wait: "unreachable",
    });
  });
});

describe("a sent prompt", () => {
  const before = shown(transcriptAnswer());

  it("counts turns from the session's runtime, as a decimal string", () => {
    expect(completedTurns(runtime({ turnCompletedCount: "7" }))).toBe(7);
    expect(completedTurns(undefined)).toBeUndefined();
  });

  it("settles when the transcript carries one more message with its text", () => {
    const sent = sentPrompt("Run  the tests\n", before, 2);
    expect(sent.matchesAtSend).toBe(1);
    expect(sentPromptSettled(sent, before)).toBe(false);
    const after = shown(
      transcriptAnswer({
        entries: [...before.entries, { role: "user", text: "Run the tests" }],
        cursor: cursor({ turn_open: true }),
      }),
    );
    expect(sentPromptSettled(sent, after)).toBe(true);
  });

  it("settles when the message comes back with a line naming each picture sent with it", () => {
    const sent = sentPrompt("look", before, 2);
    const after = shown(
      transcriptAnswer({
        entries: [
          ...before.entries,
          { role: "user", text: buildPromptWithAttachments("look", ["/home/a/.dure/chat-attachments/phone-1/0-image.png"]) },
        ],
        cursor: cursor({ turn_open: true }),
      }),
    );
    expect(sentPromptSettled(sent, after)).toBe(true);
  });

  it("finds where the computer saved a sent prompt's pictures, in the message that settled it", () => {
    const picture = { id: "p", mediaType: "image/png" as const, dataB64: "iVBORw0K" };
    const sent = sentPrompt("look", before, 2, "idle", [picture]);
    const saved = "/home/a/.dure/chat-attachments/phone-1/0-image.png";
    const after = shown(
      transcriptAnswer({
        entries: [
          ...before.entries,
          { role: "user", text: buildPromptWithAttachments("look", ["/elsewhere/0-image.png", "/elsewhere/1-image.png"]) },
          { role: "user", text: buildPromptWithAttachments("look", [saved]) },
        ],
      }),
    );
    // Two more messages with its words than when it was sent: which one is its own cannot be told.
    expect(sentPicturePaths(sent, after)).toBeUndefined();
    const one = shown(
      transcriptAnswer({ entries: [...before.entries, { role: "user", text: buildPromptWithAttachments("look", [saved]) }] }),
    );
    expect(sentPicturePaths(sent, one)).toEqual([saved]);
    expect(sentPicturePaths(sentPrompt("look", before, 2), one)).toBeUndefined();
    expect(sentPicturePaths(sentPrompt("other", before, 2, "idle", [picture]), one)).toBeUndefined();
    // Settled by its turn, from a read that was behind when it was sent: no message is named.
    expect(sentPicturePaths(sentPrompt("look", before, 5, "idle", [picture]), one)).toBeUndefined();
  });

  it("remembers that it was written during a turn", () => {
    expect(sentPrompt("Also lint", before, 2, "while_working").whileWorking).toBe(true);
    expect(sentPrompt("Also lint", before, 2, "idle").whileWorking).toBeUndefined();
    expect(sentPrompt("Also lint", before, 2).whileWorking).toBeUndefined();
  });

  it("settles once the prompt's own turn has completed, even if the text reads differently", () => {
    const sent = sentPrompt("Lint, please", before, 2);
    expect(sentPromptSettled(sent, shown(transcriptAnswer()))).toBe(false);
    const after = shown(transcriptAnswer({ cursor: cursor({ turn_completed_count: 3 }) }));
    expect(sentPromptSettled(sent, after)).toBe(true);
  });

  /**
   * A queued prompt goes out turns after the last read. Counting from that
   * read would settle the bubble at the next one, before the prompt is there.
   */
  it("does not settle on a read that only catches up with turns before it", () => {
    const stale = shown(transcriptAnswer({ cursor: cursor({ turn_completed_count: 2 }) }));
    // The session had completed 4 turns when the prompt went out.
    const sent = sentPrompt("Deploy", stale, 4);
    expect(sent.matchesAtSend).toBeUndefined();
    const caughtUp = shown(
      transcriptAnswer({
        entries: [
          ...stale.entries,
          { role: "user", text: "Deploy" },
          { role: "agent", text: "An earlier deploy." },
        ],
        cursor: cursor({ turn_completed_count: 4 }),
      }),
    );
    expect(sentPromptSettled(sent, caughtUp)).toBe(false);
    const done = shown(transcriptAnswer({ cursor: cursor({ turn_completed_count: 5 }) }));
    expect(sentPromptSettled(sent, done)).toBe(true);
  });

  it("settles when the agent moved to another conversation", () => {
    const sent = sentPrompt("Lint, please", before, 2);
    const after = shown(transcriptAnswer({ conversation_id: "conversation-2" }));
    expect(sentPromptSettled(sent, after)).toBe(true);
  });
});

describe("chatLines", () => {
  it("maps each entry to a row and leaves empty messages out", () => {
    expect(
      chatRows([
        { role: "user", text: "Run the tests" },
        { role: "agent", text: "   " },
        { role: "agent", text: "Done", truncated: true },
      ]),
    ).toEqual([
      { role: "user", text: "Run the tests", truncated: false, images: [], files: [] },
      { role: "agent", text: "Done", truncated: true, images: [], files: [] },
    ]);
  });

  it("shows a person's images where their tokens were, and keeps a message of only images", () => {
    const pasted = { record: 9, index: 0, media_type: "image/png", byte_size: 8, paste_id: 1 };
    expect(
      chatRows([
        { role: "user", text: "[Image #1] why is this red? [Image #7]", images: [pasted] },
        { role: "user", text: "[Image #1]", images: [pasted] },
        { role: "user", text: "[Image #1] from an older computer" },
      ]),
    ).toEqual([
      { role: "user", text: "why is this red? [Image #7]", truncated: false, images: [pasted], files: [] },
      { role: "user", text: "", truncated: false, images: [pasted], files: [] },
      { role: "user", text: "[Image #1] from an older computer", truncated: false, images: [], files: [] },
    ]);
  });

  it("names the files a person attached from the computer, out of the text, as the computer's chat does", () => {
    // The computer's composers reference attached files by path
    // (buildPromptWithAttachments); the phone cannot read those files, so it
    // names each one. These lines are as a conversation from before #3634
    // holds them: every file an image.
    const text = [
      "This is what CI shows",
      "",
      "Read the attached image 1 before starting: /tmp/drop/0-ci.png",
      "Read the attached image 2 before starting: /tmp/drop/1-build.log",
    ].join("\n");
    // The number the computer puts in front of each file of a message is not its name.
    const files = [
      { path: "/tmp/drop/0-ci.png", name: "ci.png", label: "ci.png" },
      { path: "/tmp/drop/1-build.log", name: "build.log", label: "build.log" },
    ];
    expect(chatRows([{ role: "user", text }, { role: "user", text: text.split("\n").slice(2).join("\n") }])).toEqual([
      { role: "user", text: "This is what CI shows", truncated: false, images: [], files },
      { role: "user", text: "", truncated: false, images: [], files },
    ]);
    // An agent's words are never read as attachments.
    expect(chatRows([{ role: "agent", text }])[0]?.files).toEqual([]);
    // Files not numbered in order keep their names whole.
    const kept = buildPromptWithAttachments("see", ["/kept/2024-report.pdf", "/kept/0-notes.txt"]);
    expect(chatRows([{ role: "user", text: kept }])[0]?.files.map((file) => file.name)).toEqual([
      "2024-report.pdf",
      "0-notes.txt",
    ]);
  });

  it("gives a file the picture the computer names for its line, and leaves the rest by name", () => {
    // The pictures' lines come first, and the computer's numbers leave the
    // names wherever their lines stand.
    const paths = ["/a/0-shot.png", "/a/1-build.log", "/a/2-chart.png"];
    const text = buildPromptWithAttachments("look", paths);
    const [row] = chatRows([{ role: "user", text, attachments: [{ record: 512, index: 1 }] }]);
    expect(row?.files).toEqual([
      { path: "/a/0-shot.png", name: "shot.png", label: "shot.png" },
      {
        path: "/a/2-chart.png",
        name: "chart.png",
        label: "chart.png",
        picture: { record: 512, index: 1, attached: true, label: "chart.png" },
      },
      { path: "/a/1-build.log", name: "build.log", label: "build.log" },
    ]);
    // A conversation from before that order: each file at its own line.
    const lines = paths.map((path, index) => `Read the attached image ${index + 1} before starting: ${path}`);
    const [older] = chatRows([{ role: "user", text: lines.join("\n"), attachments: [{ record: 512, index: 2 }] }]);
    expect(older?.files.map((file) => [file.name, file.picture?.index])).toEqual([
      ["shot.png", undefined],
      ["build.log", undefined],
      ["chart.png", 2],
    ]);
    // A pasted picture is called by its place among the message's pictures.
    const pasted = buildPromptWithAttachments("", ["/p/0-image.png", "/p/1-notes.txt", "/p/2-image.jpg"]);
    expect(chatRows([{ role: "user", text: pasted }])[0]?.files.map((file) => file.label)).toEqual([
      t("chat.pictures.picture", { n: 1 }),
      t("chat.pictures.picture", { n: 2 }),
      "notes.txt",
    ]);
    // A computer that names none: every file by name, as before.
    expect(chatRows([{ role: "user", text }])[0]?.files.every((file) => file.picture === undefined)).toBe(true);
  });
});

describe("a message with a picture and another file, split by the rule from before #3910", () => {
  // The rule a phone from before #3910 splits a message's lines by: one word,
  // from the last line up. Its computer may be newer and name the pictures by
  // their lines. The pairing is today's, which pairs by line as that phone did.
  function earlierRule(text: string): { path: string; fileName: string }[] {
    const taken = [];
    for (const line of text.split("\n").reverse()) {
      const path = /^Read the attached image \d+ before starting: ((?:\/|[A-Za-z]:[\\/]|\\\\).+)$/.exec(line)?.[1];
      if (path === undefined) break;
      taken.unshift({ path, fileName: path.slice(path.lastIndexOf("/") + 1) });
    }
    return taken;
  }
  const named = [
    { record: 512, index: 0 },
    { record: 512, index: 1 },
  ];

  it("takes none of the lines, so it shows no picture in another file's place", () => {
    const mixed = buildPromptWithAttachments("look", ["/a/0-a.png", "/a/1-notes.txt", "/a/2-b.png"]);
    expect(earlierRule(mixed)).toEqual([]);
    expect(attachedFiles(earlierRule(mixed), named)).toEqual([]);
  });

  it("takes every line of pictures alone, each with its own picture", () => {
    const pictures = buildPromptWithAttachments("look", ["/a/0-a.png", "/a/1-b.png"]);
    expect(attachedFiles(earlierRule(pictures), named).map((file) => [file.name, file.picture?.index])).toEqual([
      ["a.png", 0],
      ["b.png", 1],
    ]);
  });
});

describe("tool calls between the messages", () => {
  const call = (after_entries: number, id: string, name: string, state: string) => ({ after_entries, id, name, state });

  /** Each line as the chat draws it: a message's text, or a run's calls as `name:state`. */
  function lines(transcript: ChatTranscript): (string | string[])[] {
    return chatLines(transcript).map((line) =>
      isToolRun(line) ? line.calls.map(({ name, state }) => `${name}:${state}`) : line.text,
    );
  }

  const turns = transcriptAnswer({
    cursor: cursor({ turn_open: true }),
    entries: [
      { role: "user", text: "Fix the build" },
      { role: "agent", text: "Looking." },
      { role: "agent", text: "  " },
      { role: "agent", text: "Fixed." },
      { role: "user", text: "Now lint" },
    ],
    tools: [
      call(2, "toolu_1", "Read", "completed"),
      call(3, "toolu_2", "Bash", "failed"),
      call(3, "toolu_3", "Edit", "running"),
      call(5, "toolu_4", "Bash", "running"),
    ],
  });

  it("places each run of calls between the messages it was made between", () => {
    // A run goes on across a message the chat leaves out; a call left
    // running in an earlier turn was cut off.
    expect(lines(shown(turns))).toEqual([
      "Fix the build",
      "Looking.",
      ["Read:completed", "Bash:failed", "Edit:canceled"],
      "Fixed.",
      "Now lint",
      ["Bash:running"],
    ]);
  });

  it("reads the newest turn's call as running while it waits on an approval", () => {
    // The Host reports no open turn while the agent waits for the person;
    // the call it asks about still runs, as the desktop shows it.
    const asking = shown(transcriptAnswer({ ...turns, cursor: cursor({ turn_open: false }) }));
    expect(lines(asking).slice(-1)).toEqual([["Bash:running"]]);
  });

  it("shows the messages only from a computer that sends no calls", () => {
    const older = shown(transcriptAnswer());
    expect(older.tools).toBeUndefined();
    expect(lines(older)).toEqual(["Run the tests", "All **12** tests pass."]);
  });

  it("leaves out a call it cannot read, and keeps the rest", () => {
    const odd = shown(
      transcriptAnswer({
        tools: [call(1, "toolu_1", "Bash", "paused"), call(9, "toolu_2", "Bash", "completed"), call(2, "toolu_3", "Read", "completed")],
      }),
    );
    expect(lines(odd)).toEqual(["Run the tests", "All **12** tests pass.", ["Read:completed"]]);
  });

  it("repaints when a call's state moves, though the messages did not", () => {
    const previous = shown(turns);
    const settled = transcriptAnswer({
      ...turns,
      tools: turns.tools?.map((each) => (each.id === "toolu_4" ? { ...each, state: "completed" } : each)),
    });
    expect(applyTranscriptAnswer(previous, settled)).toMatchObject({ kind: "show", changed: true });
    expect(applyTranscriptAnswer(shown(settled), settled)).toMatchObject({ kind: "show", changed: false });
  });

  it("joins calls appended without a message, and ends earlier calls by their results", () => {
    const previous = shown(turns);
    const step = applyTranscriptAnswer(previous, {
      outcome: "appended",
      entries: [],
      tools: [call(0, "toolu_5", "Grep", "running")],
      tool_results: [{ id: "toolu_4", state: "failed" }],
      history_complete: false,
      cursor: cursor({ runtime_revision: 14, turn_open: true }),
    });
    expect(step).toMatchObject({ kind: "show", changed: true });
    if (step.kind !== "show") return;
    expect(lines(step.transcript).slice(-1)).toEqual([["Bash:failed", "Grep:running"]]);
    // An unchanged answer keeps the calls shown.
    const kept = applyTranscriptAnswer(step.transcript, {
      outcome: "unchanged",
      entries: [],
      history_complete: false,
      cursor: cursor({ runtime_revision: 15, turn_open: true }),
    });
    expect(kept.kind === "show" && kept.transcript.tools).toEqual(step.transcript.tools);
  });

  it("drops the calls of the messages that leave the window", () => {
    const previous = shown(turns);
    const appended = Array.from({ length: CHAT_TRANSCRIPT_LIMIT - 2 }, (_, index) => ({
      role: "agent" as const,
      text: `step ${index}`,
    }));
    const joined = shown(
      { outcome: "appended", entries: appended, history_complete: false, cursor: cursor({ turn_open: true }) },
      previous,
    );
    // Three messages left: the calls after them went too; the one after
    // "Now lint", which stays, now follows the window's second message.
    expect(joined.entries[0]?.text).toBe("Fixed.");
    expect(lines(joined).slice(0, 3)).toEqual(["Fixed.", "Now lint", ["Bash:running"]]);
  });
});

describe("a pending approval in the chat", () => {
  const request = { toolName: "Bash", summary: "ls", choices: ["approve", "approve_always", "deny"] } as const;

  it("offers the provider's answers, least committal first", () => {
    // "Always allow" only beside the rule it saves (#2078).
    expect(approvalButtons(request)).toEqual(["deny", "approve"]);
    const always = { ...request, choices: ["approve", "deny"] as const, alwaysRule: "Bash(npm test *)" };
    expect(approvalButtons(always)).toEqual(["deny", "approve_always", "approve"]);
    expect(approvalButtons({ ...always, choices: [] })).toEqual([]);
    expect(approvalButtons({ ...request, choices: ["approve", "deny"] })).toEqual(["deny", "approve"]);
  });

  it("names why an answer did not land", () => {
    expect(approvalAnswerProblem({ state: "written_to_pty" })).toBeUndefined();
    expect(approvalAnswerProblem({ state: "unknown" })).toBe("chat.approval.unconfirmed");
    expect(approvalAnswerProblem({ state: "refused", code: "attention_changed" })).toBe("chat.approval.changed");
    expect(approvalAnswerProblem({ state: "refused", code: "unsupported_runtime" })).toBe("chat.approval.unavailable");
    expect(approvalAnswerProblem({ state: "refused", code: "phone_not_allowed" })).toBe("answer.phoneNotAllowed");
    expect(approvalAnswerProblem({ state: "refused", code: "probe_timeout" })).toBe("chat.approval.failed");
  });
});
