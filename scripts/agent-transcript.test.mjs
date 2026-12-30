import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import {
  agentTranscriptFromProvider,
  collectAgentTranscript,
  formatAgentTranscript,
  nativeAgentTranscriptSource,
  recordedAgentTranscriptSource,
  recordedConversationId,
} from "../cli/lib/agent-transcript.mjs";

const binding = {
  schemaVersion: 1,
  interactionSessionId: "interaction-1",
  agentId: "agent-1",
  providerId: "codex",
  executionProfile: { kind: "provider_default" },
  providerConversationRef: "thread-1",
  runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
  timelineEpoch: "timeline-1",
  bindingRevision: 1,
  historyComplete: true,
  createdAtMs: 1,
  updatedAtMs: 1,
};

function row(sequence, body, itemId = `item-${sequence}`) {
  return {
    cursor: { epoch: "timeline-1", sequence },
    item: {
      itemId,
      turnId: null,
      clientMessageId: null,
      providerMessageId: null,
      body,
      createdAtMs: sequence,
    },
  };
}

function turnRow(sequence, turnId, clientMessageId, body) {
  const value = row(sequence, body);
  return { ...value, item: { ...value.item, turnId, clientMessageId } };
}

/** What the backend records when the agent holds a prompt (`prompt_state`). */
function promptState(sequence, clientMessageId, state) {
  return turnRow(sequence, null, clientMessageId, {
    type: "provider_evidence",
    namespace: "provider.claude",
    kind: "prompt_state",
    value: { state },
  });
}

function page(rows, { hasMore = false, liveText = [], finalSequence, activeTurn = null, pendingRequests = [] } = {}) {
  return {
    type: "page",
    page: {
      binding,
      rows,
      liveText,
      pendingRequests,
      activeTurn, latestFailure: null,
      finalCursor: {
        epoch: "timeline-1",
        sequence: finalSequence ?? rows.at(-1)?.cursor.sequence ?? 0,
      },
      hasMore,
    },
  };
}

describe("agent transcript policy", () => {
  it.each(["refused_steer", "unconfirmed"])("prints no blank entry for %s delivery evidence", async (kind) => {
    const evidence = row(1, { type: "provider_evidence", namespace: "dure.delivery",
      kind, value: { queuedClientMessageId: "remote-1-queued" } });
    // The CLI reads v7: the backend shapes a notice as its user message.
    const notice = row(2, { type: "message", role: "user", markdown: "The build is green." });
    const read = (rows) => collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit: null, readPage: async () => page(rows) });
    const plain = await read([notice]);
    const replaced = await read([evidence, notice]);
    expect(replaced.entries).toEqual(plain.entries);
    expect(formatAgentTranscript(replaced)).toEqual(formatAgentTranscript(plain));
    expect((await read([evidence])).entries).toEqual([]);
  });

  it("exports automatic goal input without assigning it to a human author", async () => {
    const transcript = await collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([row(1, { type: "goal_continuation", objective: "Finish the report", goal_revision: 2 })]),
    });
    expect(transcript.entries).toMatchObject([{ kind: "goal_continuation", text: "Finish the report" }]);
    expect(transcript.entries[0]).not.toHaveProperty("role");
    expect(formatAgentTranscript(transcript)).toContain("Finish the report");
    expect(formatAgentTranscript(transcript)).not.toContain("## User");
  });

  it("exports a confirmed question answer while masking secret input", async () => {
    const transcript = await collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([row(1, { type: "pending_answer", idempotency_key: "answer-1",
        request: { request: { kind: "question", payload: { input: { questions: [
          { id: "direction", question: "Which direction?", options: [] },
          { id: "secret", question: "Private value?", options: [], isSecret: true },
        ] } } } }, answer: { answers: { direction: "Finish the agreed report", secret: "fixture-secret-value" } },
      })]),
    });
    for (const json of [false, true]) {
      const output = formatAgentTranscript(transcript, { json });
      expect(output).toContain("Finish the agreed report");
      expect(output).not.toContain("fixture-secret-value");
    }
  });

  it("names the connector a person reconnected or is asked to, never its page", async () => {
    const request = { requestId: "reconnect-1", kind: "question", createdAtMs: 9, payload: {
      presentation: { description: "Reconnect GitHub on ChatGPT." },
      reconnect: { connector: "GitHub", url: "https://chatgpt.com/apps/github/connector_1" },
    } };
    const transcript = await collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([row(1, { type: "pending_answer", idempotency_key: "answer-1",
        request: { request }, answer: { decision: "allow" },
      })], { pendingRequests: [{ request }] }),
    });
    expect(transcript.entries.map(({ text }) => text)).toEqual([
      "allow\n\nReconnect GitHub", "Reconnect GitHub\n\nReconnect GitHub on ChatGPT.",
    ]);
    expect(formatAgentTranscript(transcript)).not.toContain("https://");
  });

  it("ends with what the agent waits for a person to answer", async () => {
    const waiting = (requestId, kind, payload) => ({
      interactionSessionId: "interaction-1", runtime: binding.runtime,
      request: { requestId, kind, turnId: "turn-1", clientMessageId: "message-1", payload, createdAtMs: 9 },
    });
    const read = (entryLimit) => collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit,
      readPage: async () => page([row(1, { type: "message", role: "user", markdown: "Which branch is this?" })], {
        liveText: [{ streamId: "stream-1", itemId: "item-live", kind: "assistant", text: "Let me look.", updatedAtMs: 8 }],
        pendingRequests: [
          waiting("approval-1", "permission", {
            presentation: { description: "Run it outside the sandbox?", blockedPath: "/work/tree" },
            input: { command: "git rev-parse --abbrev-ref HEAD" },
            providerRequest: { id: 7, method: "item/commandExecution/requestApproval", params: { itemId: "route-only" } },
          }),
          waiting("question-1", "question", { input: { questions: [
            { id: "base", question: "Which base?", options: [{ label: "main", description: "The default" }, { label: "next" }] },
          ] } }),
        ],
      }),
    });
    const transcript = await read(null);
    expect(transcript.entries.map(({ kind, text }) => [kind, text])).toEqual([
      ["message", "Which branch is this?"],
      ["message", "Let me look."],
      ["pending_request", 'Permission requested\n\nRun it outside the sandbox?\n\n/work/tree\n\n{\n  "command": "git rev-parse --abbrev-ref HEAD"\n}'],
      ["pending_request", "Which base?\n• main — The default\n• next"],
    ]);
    expect(transcript.entries.slice(2)).toMatchObject([{ id: "pending:approval-1", request: "permission" }, { id: "pending:question-1", request: "question" }]);
    const output = formatAgentTranscript(transcript);
    expect(output).toContain("## Waiting for approval (a person answers it in the Dure app)\n\nPermission requested");
    expect(output).toContain("## Waiting for an answer (a person answers it in the Dure app)\n\nWhich base?");
    // The last entries are what waits, however few are asked for.
    expect((await read(1)).entries.map(({ id }) => id)).toEqual(["pending:question-1"]);
  });

  it("keeps the transcript when it cannot read a waiting request", async () => {
    const transcript = await collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([row(1, { type: "message", role: "user", markdown: "Which branch is this?" })], {
        pendingRequests: [
          { request: { requestId: "request-1", kind: "other", payload: {}, createdAtMs: 9 } },
          { request: { requestId: "request-2", kind: "permission", payload: "text", createdAtMs: 9 } },
          { request: { kind: "question", payload: { input: { questions: [{ question: "Which base?", options: [] }] } } } },
          null,
        ],
      }),
    });
    const unreadable = "Dure could not display this request.";
    expect(transcript.entries).toEqual([
      expect.objectContaining({ kind: "message", text: "Which branch is this?" }),
      { id: "pending:request-1", createdAtMs: 9, kind: "pending_request", request: "unknown", text: unreadable },
      { id: "pending:request-2", createdAtMs: 9, kind: "pending_request", request: "permission", text: unreadable },
      { id: "pending:unreadable-2", createdAtMs: 0, kind: "pending_request", request: "question", text: "Which base?" },
      { id: "pending:unreadable-3", createdAtMs: 0, kind: "pending_request", request: "unknown", text: unreadable },
    ]);
    expect(formatAgentTranscript(transcript)).toContain(`## Waiting for an answer (a person answers it in the Dure app)\n\n${unreadable}`);
  });

  it("resolves the same exact native conversation source for UI and CLI", () => {
    const agent = {
      id: "agent-native",
      provider: "codex",
      sessionKind: "pty",
      conversationId: "observed-older",
      runtimeBinding: {
        source: "local",
        conversationIdentity: {
          providerId: "codex",
          conversationId: "host-owned-exact",
        },
      },
    };

    expect(nativeAgentTranscriptSource(agent)).toEqual({
      kind: "local",
      agentId: "agent-native",
      provider: "codex",
      conversationId: "host-owned-exact",
    });
    expect(
      nativeAgentTranscriptSource(agent, {
        source: "ssh",
        conversationIdentity: agent.runtimeBinding.conversationIdentity,
      }),
    ).toEqual({ kind: "remote" });
    expect(
      nativeAgentTranscriptSource({
        ...agent,
        runtimeBinding: { source: "local" },
      }),
    ).toEqual({ kind: "identity_unavailable" });
  });

  it("reads an ended Agent's recorded conversation only where its binding records none", () => {
    const agent = {
      id: "agent-ended",
      provider: "codex",
      sessionKind: "pty",
      conversationId: "recorded-thread",
      runtimeBinding: { source: "local" },
    };
    // A live binding without a record has none to show.
    expect(nativeAgentTranscriptSource(agent)).toEqual({
      kind: "identity_unavailable",
    });
    expect(recordedAgentTranscriptSource(agent)).toEqual({
      kind: "local",
      agentId: "agent-ended",
      provider: "codex",
      conversationId: "recorded-thread",
    });
    // The binding's own record wins, and one for another provider means the
    // Agent's recorded id may be that provider's: neither falls back.
    const projected = (providerId) => ({
      ...agent,
      runtimeBinding: {
        source: "local",
        conversationIdentity: { providerId, conversationId: "host-thread" },
      },
    });
    expect(recordedAgentTranscriptSource(projected("codex"))).toMatchObject({
      conversationId: "host-thread",
    });
    expect(recordedAgentTranscriptSource(projected("claude"))).toEqual({
      kind: "identity_unavailable",
    });
    expect(
      recordedAgentTranscriptSource({ ...agent, runtimeBinding: { source: "ssh" } }),
    ).toEqual({ kind: "remote" });
    expect(
      recordedAgentTranscriptSource({ ...agent, conversationId: "../escape" }),
    ).toEqual({ kind: "identity_unavailable" });
    // The same rule names the id for any provider, transcript or not.
    expect(recordedConversationId(projected("codex"))).toBe("host-thread");
    expect(recordedConversationId(projected("claude"))).toBe(undefined);
    expect(recordedConversationId(agent)).toBe("recorded-thread");
    expect(recordedConversationId(null)).toBe(undefined);
  });

  it("reads Pi's own session as it reads Claude's and Codex's transcripts", () => {
    const pi = {
      id: "agent-pi",
      provider: "pi",
      sessionKind: "pty",
      runtimeBinding: {
        source: "local",
        conversationIdentity: { providerId: "pi", conversationId: "pi-session" },
      },
    };
    expect(nativeAgentTranscriptSource(pi)).toEqual({
      kind: "local",
      agentId: "agent-pi",
      provider: "pi",
      conversationId: "pi-session",
    });
    expect(
      nativeAgentTranscriptSource({ ...pi, provider: "opencode" }),
    ).toEqual({ kind: "unsupported" });
  });

  it("reads Antigravity's own conversation as it reads Claude's and Codex's transcripts", () => {
    expect(
      nativeAgentTranscriptSource({
        id: "agent-agy",
        provider: "antigravity",
        sessionKind: "pty",
        runtimeBinding: {
          source: "local",
          conversationIdentity: {
            providerId: "antigravity",
            conversationId: "agy-conversation",
          },
        },
      }),
    ).toEqual({
      kind: "local",
      agentId: "agent-agy",
      provider: "antigravity",
      conversationId: "agy-conversation",
    });
  });

  it("applies the same last-entry selection to native provider transcripts", () => {
    const transcript = agentTranscriptFromProvider({
      source: {
        kind: "local",
        agentId: "agent-native",
        provider: "codex",
        conversationId: "conversation-1",
      },
      entryLimit: 2,
      transcript: {
        schemaVersion: 1,
        provider: "codex",
        conversationId: "conversation-1",
        historyComplete: true,
        entries: [
          { role: "user", text: "first" },
          { role: "agent", text: "second" },
          { role: "user", text: "third" },
        ],
      },
    });

    expect(transcript.entries.map((entry) => entry.text)).toEqual([
      "second",
      "third",
    ]);
    expect(formatAgentTranscript(transcript)).toContain(
      "Provider conversation: `conversation-1`",
    );
  });

  it("lists the person's attached files by name in Markdown and preserves the prompt in JSON", async () => {
    const reference = String.raw`Read the attached image 1 before starting: \\?\C:\drop\shot 1.png`;
    const markdown = `compare\n\n${reference}\nRead the attached image 2 before starting: /tmp/a\\b.log`;
    const transcript = await collectAgentTranscript({
      agentId: "agent-1", providerId: "codex", interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([
        row(1, { type: "message", role: "user", markdown }),
        row(2, { type: "message", role: "assistant", markdown: reference }),
      ]),
    });
    const output = formatAgentTranscript(transcript);
    expect(output).toContain("## User\n\ncompare\n\n### Attached files\n\n    shot 1.png\n    a\\b.log");
    expect(output).toContain(`## Assistant\n\n${reference}`);
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries[0].text).toBe(markdown);
  });

  it("reads a message sent in Work as the person's words in Markdown and whole in JSON", async () => {
    const { messages } = JSON.parse(
      readFileSync(new URL("../crates/dure-app/testdata/work-message-v1.json", import.meta.url), "utf8"),
    );
    const markdown = messages[0].prompt;
    const transcript = await collectAgentTranscript({
      agentId: "agent-1", providerId: "codex", interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([row(1, { type: "message", role: "user", markdown })]),
    });
    const output = formatAgentTranscript(transcript);
    expect(output).toContain("## User\n\nWhich one?");
    expect(output).not.toContain("dure notify");
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries[0].text).toBe(markdown);
  });

  it("keeps what a person attached as references beside their words", () => {
    const image = { kind: "image", record: 0, index: 0, mediaType: "image/png", byteSize: 8, pasteId: 1 };
    const transcript = agentTranscriptFromProvider({
      source: {
        kind: "local",
        agentId: "agent-native",
        provider: "claude",
        conversationId: "conversation-1",
      },
      entryLimit: null,
      transcript: {
        schemaVersion: 1,
        provider: "claude",
        conversationId: "conversation-1",
        historyComplete: true,
        entries: [
          { role: "user", text: "[Image #1] what is this?", attachments: [image, { kind: "file" }] },
          { role: "agent", text: "a chart" },
        ],
      },
    });

    expect(transcript.entries.map(({ attachments }) => attachments)).toEqual([
      [image],
      undefined,
    ]);
    // The text keeps the provider's words; no bytes ever reach the output.
    expect(formatAgentTranscript(transcript)).toContain("[Image #1] what is this?");
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries[0].attachments).toEqual([image]);
  });

  it("labels Dure's inbox wake as one, not as the person's message", () => {
    const wake = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";
    const origin = { kind: "inbox_wake", reference: "02cd4ff143f1", messages: 1 };
    const transcript = agentTranscriptFromProvider({
      source: { kind: "local", agentId: "agent-native", provider: "claude", conversationId: "conversation-1" },
      entryLimit: null,
      transcript: {
        schemaVersion: 1,
        provider: "claude",
        conversationId: "conversation-1",
        historyComplete: true,
        entries: [
          { role: "user", text: wake, origin },
          { role: "user", text: "What was that?" },
          { role: "user", text: "From a newer reader", origin: { kind: "something_new" } },
        ],
      },
    });

    expect(transcript.entries.map((entry) => entry.origin)).toEqual([origin, undefined, undefined]);
    const printed = formatAgentTranscript(transcript);
    expect(printed).toContain(`## Inbox wake\n\n${wake}`);
    expect(printed).toContain("## User\n\nWhat was that?");
    expect(printed).toContain("## User\n\nFrom a newer reader");
  });

  it("labels a compaction's summary as one, with its time when the provider recorded one", () => {
    const recordedAt = "2026-12-13T05:41:07.000Z";
    const transcript = agentTranscriptFromProvider({
      source: { kind: "local", agentId: "agent-native", provider: "claude", conversationId: "conversation-1" },
      entryLimit: null,
      transcript: {
        schemaVersion: 1,
        provider: "claude",
        conversationId: "conversation-1",
        historyComplete: true,
        entries: [
          { role: "agent", text: "Summary:\n1. Start", origin: { kind: "conversation_summary", recordedAt } },
          { role: "agent", text: "", origin: { kind: "conversation_summary", recordedAt: "not a time", trigger: "unheard of", command: 3 } },
          { role: "agent", text: "Summary", origin: { kind: "conversation_summary", trigger: "auto" } },
          { role: "agent", text: "Summary", origin: { kind: "conversation_summary", trigger: "manual", command: "/compact Keep\nthe menu" } },
          { role: "agent", text: "Summary", origin: { kind: "conversation_summary", trigger: "manual", command: "/compact" } },
          { role: "agent", text: "Rewound", origin: { kind: "conversation_summary", trigger: "manual" } },
        ],
      },
    });

    expect(transcript.entries.map((entry) => entry.origin)).toEqual([
      { kind: "conversation_summary", recordedAt },
      { kind: "conversation_summary" },
      { kind: "conversation_summary", trigger: "auto" },
      { kind: "conversation_summary", trigger: "manual", command: "/compact Keep\nthe menu" },
      { kind: "conversation_summary", trigger: "manual", command: "/compact" },
      { kind: "conversation_summary", trigger: "manual" },
    ]);
    const printed = formatAgentTranscript(transcript);
    expect(printed).toContain("## Conversation summary\n\nSummary:\n1. Start");
    expect(printed).toContain("## Conversation summary (automatic)\n\nSummary");
    expect(printed).toContain("## Conversation summary (/compact)\n\n/compact Keep\nthe menu\n\nSummary");
    expect(printed).toContain("## Conversation summary (/compact)\n\nSummary");
    expect(printed).toContain("## Conversation summary\n\nRewound");
    expect(printed).not.toContain("## Assistant");
  });

  it("shows a lost Codex Cloud client calmly instead of as an error or ended session", async () => {
    const cause = "Dure restarted while the turn was running.";
    const reason =
      `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${cause} Check the thread in Codex before asking again.`;
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        turnRow(1, "turn-1", "prompt-1", {
          type: "lifecycle",
          state: "session_exited",
          detail: JSON.stringify({ kind: "codex_cloud_contact_lost", reason, cause, resumable: true }),
        }),
        turnRow(2, "turn-1", "prompt-1", { type: "lifecycle", state: "session_ready", detail: null }),
      ]),
    });
    expect(transcript.entries).toMatchObject([{
      kind: "cloud_contact_lost",
      code: "cloud_client_lost",
      cause,
      resumable: true,
      followed: false,
      text: reason,
    }]);
    expect(transcript.entries[0]).not.toHaveProperty("lostAnswer");
    const rendered = formatAgentTranscript(transcript);
    expect(rendered).toContain("## Cloud contact lost (turn may still be running)");
    expect(rendered).toContain(`    ${cause}`);
    expect(rendered).toContain("Check the thread in Codex before asking again.");
    expect(rendered).toContain("`dure runs show agent-1`");
    expect(rendered).not.toContain("## Error");
    expect(rendered).not.toContain("Session ended");
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries).toMatchObject([{
      kind: "cloud_contact_lost",
      code: "cloud_client_lost",
      cause,
      resumable: true,
      followed: false,
      text: reason,
    }]);
  });

  it("distinguishes an active followed cloud disconnect from a real turn failure", async () => {
    const cause = "Codex CLI ended with exit status: 1.";
    const reason =
      `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${cause}`;
    const lost = turnRow(1, "turn-1", "prompt-1", {
      type: "lifecycle",
      state: "session_exited",
      detail: JSON.stringify({ kind: "codex_cloud_contact_lost", reason, cause, resumable: true, followed: true }),
    });
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        lost,
        turnRow(2, "turn-1", "prompt-1", { type: "lifecycle", state: "session_ready", detail: null }),
        turnRow(3, null, `cloud-answer-${lost.item.itemId}`, { type: "queued_input", state: "queued" }),
      ]),
    });
    expect(transcript.entries).toMatchObject([{
      kind: "cloud_contact_lost",
      code: "cloud_client_lost",
      cause,
      resumable: true,
      followed: true,
      text: reason,
    }]);
    expect(transcript.entries[0]).not.toHaveProperty("lostAnswer");
    const rendered = formatAgentTranscript(transcript);
    expect(rendered).toContain("## Cloud contact lost (turn may still be running)");
    expect(rendered).toContain(`    ${cause}`);
    expect(rendered).toContain("Dure will try to get its answer.");
    expect(rendered).toContain("`dure wait agent-1`");
    expect(rendered).toContain("`dure runs show agent-1`");
    expect(rendered).toContain("thread in Codex");
    expect(rendered).not.toContain("## Error");

    // A real provider/cloud failure row still renders as an error.
    const failed = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        turnRow(1, "turn-1", "prompt-1", { type: "error", code: "cloud_turn_failed", message: "The cloud task failed." }),
      ]),
    });
    expect(failed.entries).toMatchObject([{ kind: "error", code: "cloud_turn_failed", text: "The cloud task failed." }]);
    expect(formatAgentTranscript(failed)).toContain("## Error · cloud_turn_failed\n\nThe cloud task failed.");
  });

  it("quotes a refused start once in the transcript and preserves the stored detail", async () => {
    const failed = await collectAgentTranscript({
      agentId: "agent-1", providerId: "codex", interactionSessionId: "interaction-1", entryLimit: null,
      readPage: async () => page([
        turnRow(1, "turn-1", "prompt-1", { type: "error", code: "cloud_start_refused", message: "Not today" }),
      ]),
    });
    expect(failed.entries).toMatchObject([{ kind: "error", code: "cloud_start_refused", text: "Not today" }]);
    expect(formatAgentTranscript(failed)).toContain("Codex Cloud didn't start this task. Codex said: “Not today”");
  });

  it("reflects recovered, missed, and non-resumable cloud disconnects across pages", async () => {
    const cause = "Dure restarted while the turn was running.";
    const reason =
      `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${cause}`;
    const lost = turnRow(1, "turn-1", "prompt-1", {
      type: "lifecycle",
      state: "session_exited",
      detail: JSON.stringify({ kind: "codex_cloud_contact_lost", reason, cause, resumable: true, followed: true }),
    });
    const followId = `cloud-answer-${lost.item.itemId}`;
    const ready = turnRow(2, "turn-1", "prompt-1", { type: "lifecycle", state: "session_ready", detail: null });

    // Answer arrived on a newer page than the disconnect.
    const readArrived = vi
      .fn()
      .mockResolvedValueOnce(
        page(
          [
            turnRow(3, "turn-2", followId, { type: "lifecycle", state: "turn_started", detail: null }),
            turnRow(4, "turn-2", followId, { type: "message", role: "assistant", markdown: "Done." }),
            turnRow(5, "turn-2", followId, { type: "lifecycle", state: "turn_completed", detail: null }),
          ],
          { hasMore: true },
        ),
      )
      .mockResolvedValueOnce(page([lost, ready], { finalSequence: 1 }));
    const arrived = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: readArrived,
    });
    expect(arrived.entries[0]).toMatchObject({ kind: "cloud_contact_lost", code: "cloud_client_lost", lostAnswer: "arrived" });
    const arrivedText = formatAgentTranscript(arrived);
    expect(arrivedText).toContain("## Cloud contact lost\n\nDure lost contact");
    expect(arrivedText).toContain("Dure got its answer.");
    expect(arrivedText).not.toContain("turn may still be running");

    // Follow-up was canceled (missed): fall back to checking Codex and dure runs show.
    const missed = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        lost,
        ready,
        turnRow(3, null, followId, { type: "queued_input", state: "queued" }),
        turnRow(4, null, followId, { type: "queued_input", state: "canceled" }),
      ]),
    });
    expect(missed.entries[0]).toMatchObject({ kind: "cloud_contact_lost", code: "cloud_client_lost", lostAnswer: "missed" });
    const missedText = formatAgentTranscript(missed);
    expect(missedText).toContain("## Cloud contact lost (turn may still be running)");
    expect(missedText).toContain("Check the thread in Codex before asking again.");
    expect(missedText).toContain("`dure runs show agent-1`");
    expect(missedText).not.toContain("Dure will try to get its answer.");

    // Non-resumable disconnect without a cloud thread ID.
    const unconfirmed = "Codex Cloud did not confirm the turn.";
    const unresumable = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        turnRow(1, "turn-1", "prompt-1", {
          type: "lifecycle",
          state: "session_exited",
          detail: JSON.stringify({
            kind: "codex_cloud_contact_lost",
            reason: `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${unconfirmed} Dure can't continue this thread. Start a new agent to go on.`,
            cause: unconfirmed,
            resumable: false,
          }),
        }),
      ]),
    });
    const unresumableText = formatAgentTranscript(unresumable);
    expect(unresumableText).toContain("## Cloud contact lost (turn may still be running)");
    expect(unresumableText).toContain(`    ${unconfirmed}`);
    expect(unresumableText).toContain("Dure can't continue this thread. Start a new agent to go on.");
    expect(unresumableText).toContain("`dure runs show agent-1`");
    expect(unresumableText).not.toContain("## Error");
  });

  it("handles finite entryLimit pagination, multiple disconnects, edge-case causes, turnId undefined, and --backend formatting", async () => {
    const cause = "Codex CLI ended:\n```boom```";
    const reason =
      `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${cause}`;
    const detail = (overrides = {}) =>
      JSON.stringify({
        kind: "codex_cloud_contact_lost",
        reason,
        cause,
        resumable: true,
        followed: true,
        ...overrides,
      });

    // Finite entryLimit across pages: disconnect on older page, completion on newer page.
    const olderLost = turnRow(1, "turn-1", "prompt-1", {
      type: "lifecycle",
      state: "session_exited",
      detail: detail(),
    });
    const olderFollowId = `cloud-answer-${olderLost.item.itemId}`;
    const pagedLimit = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: 2,
      readPage: vi
        .fn()
        .mockResolvedValueOnce(
          page(
            [
              turnRow(3, "turn-2", `${olderFollowId}-queued`, { type: "lifecycle", state: "turn_started", detail: null }),
              turnRow(4, "turn-2", `${olderFollowId}-queued`, { type: "message", role: "assistant", markdown: "Recovered." }),
              turnRow(5, "turn-2", `${olderFollowId}-queued`, { type: "lifecycle", state: "turn_completed", detail: null }),
            ],
            { hasMore: true },
          ),
        )
        .mockResolvedValueOnce(
          page(
            [
              olderLost,
              turnRow(2, "turn-1", "prompt-1", { type: "lifecycle", state: "session_ready", detail: null }),
            ],
            { finalSequence: 1 },
          ),
        ),
    });
    expect(pagedLimit.entries).toMatchObject([
      { kind: "cloud_contact_lost", code: "cloud_client_lost", lostAnswer: "arrived" },
      { kind: "message", role: "assistant", text: "Recovered." },
    ]);
    const pagedText = formatAgentTranscript(pagedLimit);
    expect(pagedText).toContain("    Codex CLI ended:\n    ```boom```");
    expect(pagedText).toContain("Dure got its answer.");

    // Multiple disconnects: first follow-up itself loses contact (missed), second is unfollowed,
    // third is a newer active followed turn; plus follow-up with undefined turnId does not match unrelated rows.
    const firstLost = turnRow(1, "turn-1", "prompt-1", {
      type: "lifecycle",
      state: "session_exited",
      detail: detail(),
    });
    const firstFollowId = `cloud-answer-${firstLost.item.itemId}`;
    const secondLost = turnRow(3, "turn-2", firstFollowId, {
      type: "lifecycle",
      state: "session_exited",
      detail: detail({ followed: false, cause: "   " }),
    });
    const thirdLost = turnRow(5, "turn-3", "prompt-3", {
      type: "lifecycle",
      state: "session_exited",
      detail: detail({ cause: "Timeout." }),
    });
    const thirdFollowId = `cloud-answer-${thirdLost.item.itemId}`;
    const undefTurnStart = turnRow(6, undefined, thirdFollowId, {
      type: "lifecycle",
      state: "turn_started",
      detail: null,
    });
    const unrelatedUndef = turnRow(7, undefined, "other-prompt", {
      type: "lifecycle",
      state: "turn_completed",
      detail: null,
    });
    const multi = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        firstLost,
        turnRow(2, "turn-2", firstFollowId, { type: "lifecycle", state: "turn_started", detail: null }),
        secondLost,
        turnRow(4, "turn-2", firstFollowId, { type: "lifecycle", state: "session_ready", detail: null }),
        thirdLost,
        undefTurnStart,
        unrelatedUndef,
      ]),
    });
    expect(multi.entries).toMatchObject([
      { kind: "cloud_contact_lost", lostAnswer: "missed" },
      { kind: "cloud_contact_lost", followed: false },
      { kind: "cloud_contact_lost", followed: true },
    ]);
    expect(multi.entries[2]).not.toHaveProperty("lostAnswer");

    // Empty/whitespace cause omits the indented block.
    const emptyCauseText = formatAgentTranscript({
      ...multi,
      entries: [multi.entries[1]],
    });
    expect(emptyCauseText).not.toContain("\n\n    ");

    // Superseded follow-up and failed/canceled follow-up transitions.
    for (const after of [
      [turnRow(2, "turn-2", "later-user", { type: "lifecycle", state: "turn_started", detail: null })],
      [
        turnRow(2, "turn-2", firstFollowId, { type: "lifecycle", state: "turn_started", detail: null }),
        turnRow(3, "turn-2", firstFollowId, { type: "lifecycle", state: "turn_failed", detail: "provider_error" }),
      ],
      [
        turnRow(2, "turn-2", firstFollowId, { type: "lifecycle", state: "turn_started", detail: null }),
        turnRow(3, "turn-2", firstFollowId, { type: "lifecycle", state: "turn_canceled", detail: null }),
      ],
    ]) {
      const result = await collectAgentTranscript({
        agentId: "agent-1",
        providerId: "codex",
        interactionSessionId: "interaction-1",
        entryLimit: null,
        readPage: async () => page([firstLost, ...after]),
      });
      expect(result.entries[0]).toMatchObject({ kind: "cloud_contact_lost", lostAnswer: "missed" });
    }

    // --backend formatting for remote vs local vs invalid agentId.
    const activeOnly = { ...multi, entries: [multi.entries[2]] };
    const remoteText = formatAgentTranscript(activeOnly, { backendId: "remote-build" });
    expect(remoteText).toContain("`dure wait agent-1 --backend remote-build`");
    expect(remoteText).toContain("`dure runs show agent-1 --backend remote-build`");
    expect(JSON.parse(formatAgentTranscript(activeOnly, { json: true, backendId: "remote-build" }))).not.toHaveProperty("backendId");

    const localText = formatAgentTranscript(activeOnly, { backendId: "local" });
    expect(localText).toContain("`dure wait agent-1`");
    expect(localText).not.toContain("--backend");

    for (const invalidAgentId of ["", "   ", "--help", "bad`id"]) {
      const fallback = formatAgentTranscript(
        {
          ...activeOnly,
          binding: { ...activeOnly.binding, agentId: invalidAgentId },
        },
        { backendId: "remote-build" },
      );
      const section = fallback.slice(fallback.indexOf("## Cloud contact lost"));
      expect(section).toContain("`dure wait`");
      expect(section).toContain("`dure runs show`");
      expect(section).not.toContain("--backend");
      expect(section).not.toContain("--help");
      expect(section).not.toContain("bad`id");
    }
  });

  it("keeps a process exit status even when the row names a prompt", async () => {
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([
        turnRow(1, "turn-1", "prompt-1", { type: "lifecycle", state: "session_exited", detail: '{"code":143}' }),
        turnRow(2, "turn-2", "prompt-2", { type: "lifecycle", state: "session_exited", detail: '{"reason":"sdk_stream_failed:initialize_cwd_mismatch"}' }),
      ]),
    });
    expect(transcript.entries).toMatchObject([
      { kind: "session_exited", text: "exit 143" },
      { kind: "session_exited", text: "sdk_stream_failed:initialize_cwd_mismatch" },
    ]);
  });

  it("prints a session that did not end cleanly with its reason, as the desktop chat does", async () => {
    const exited = (sequence, detail) =>
      row(sequence, { type: "lifecycle", state: "session_exited", detail });
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () =>
        page([
          row(1, { type: "message", role: "assistant", markdown: "done" }),
          exited(2, '{"code":0,"signal":null}'),
          exited(3, '{"code":null,"signal":"SIGKILL"}'),
          exited(4, '{"code":143,"signal":null}'),
          exited(5, '{"reason":"sdk_stream_failed:result_without_turn"}'),
          exited(6, '{"reason":"future_reason:some_detail"}'),
          row(7, { type: "lifecycle", state: "session_ready", detail: null }),
        ]),
    });

    expect(transcript.entries.map(({ kind, text }) => [kind, text])).toEqual([
      ["message", "done"],
      ["session_exited", "signal SIGKILL"],
      ["session_exited", "exit 143"],
      ["session_exited", "sdk_stream_failed:result_without_turn"],
      ["session_exited", "future_reason:some_detail"],
    ]);
    const json = JSON.parse(formatAgentTranscript(transcript, { json: true }));
    expect(json.entries).toEqual(transcript.entries);
    const text = formatAgentTranscript(transcript);
    expect(text).toContain("## Session ended\n\nDure lost track of Claude.\n\n    sdk_stream_failed:result_without_turn");
    expect(text).toContain("## Session ended\n\nDure couldn't tell why the chat ended.\n\n    future_reason:some_detail");
    expect(text).toContain("## Session ended\n\nsignal SIGKILL");
    expect(text).toContain("## Session ended\n\nexit 143");
    expect(text).not.toContain("exit 0");
    expect(text.match(/## Session ended/g)).toHaveLength(4);
  });

  it.each([
    ["chat_move_failed:agent_runtime_transition_conflict", "Dure tried to restart the chat after a Dure update, but it didn't start."],
    ["chat_move_interrupted", "Restarting the chat after a Dure update was interrupted."],
    ["sdk_stream_failed:initialize_cwd_mismatch", "Dure lost track of Claude."],
    ["process_exit_invalid", "Claude stopped without saying why."],
    ["relay_transport_error", "Dure lost contact with Claude."],
    ["runtime_start_failed", "This session couldn't start several times in a row."],
    ["managed_provider_launch_failed: codex", "Codex couldn't restart the session."],
    ["managed_provider_launch_failed: codex: thread/resume refused", "Codex couldn't restart the session and reported “thread/resume refused”."],
  ])("prints the cause followed by the complete reason for %s", async (reason, sentence) => {
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () => page([row(1, {
        type: "lifecycle", state: "session_exited", detail: JSON.stringify({ reason }),
      })]),
    });
    expect(formatAgentTranscript(transcript)).toContain(`## Session ended\n\n${sentence}\n\n    ${reason}`);
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries).toMatchObject([
      { kind: "session_exited", text: reason },
    ]);
  });

  it("pages backward until it has the requested transcript entries", async () => {
    const readPage = vi
      .fn()
      .mockResolvedValueOnce(
        page(
          [
            row(5, { type: "lifecycle", state: "turn_started", detail: null }),
            row(6, { type: "message", role: "assistant", markdown: "new answer" }),
          ],
          { hasMore: true, finalSequence: 6 },
        ),
      )
      .mockResolvedValueOnce(
        page(
          [
            row(2, { type: "message", role: "user", markdown: "old question" }),
            row(3, { type: "reasoning", text: "checked the repository" }),
            row(4, { type: "message", role: "assistant", markdown: "old answer" }),
          ],
          { finalSequence: 2 },
        ),
      );

    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: 3,
      readPage,
    });

    expect(readPage).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({
        direction: "before",
        cursor: { epoch: "timeline-1", sequence: 5 },
      }),
    );
    expect(transcript.entries.map((entry) => entry.kind)).toEqual([
      "reasoning",
      "message",
      "message",
    ]);
    expect(transcript.entries.at(-1)).toMatchObject({ text: "new answer" });
  });

  it("rejects a timeline bound to a different Agent authority", async () => {
    await expect(
      collectAgentTranscript({
        agentId: "agent-expected",
        providerId: "codex",
        interactionSessionId: "interaction-1",
        entryLimit: 20,
        readPage: async () => page([]),
      }),
    ).rejects.toMatchObject({ code: "agent_transcript_response_invalid" });
  });

  it("includes unfinished assistant text once and excludes provider evidence", async () => {
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () =>
        page(
          [
            row(1, {
              type: "provider_evidence",
              namespace: "private",
              kind: "raw",
              value: { token: "never-export" },
            }),
            row(2, { type: "message", role: "user", markdown: "hello" }),
          ],
          {
            liveText: [
              {
                streamId: "stream-1",
                itemId: "live-item-1",
                kind: "assistant",
                text: "working answer",
                turnId: null,
                clientMessageId: null,
                providerMessageId: "provider-message-1",
                updatedAtMs: 3,
              },
            ],
          },
        ),
    });

    expect(transcript.entries).toHaveLength(2);
    const markdown = formatAgentTranscript(transcript);
    expect(markdown).toContain("## User\n\nhello");
    expect(markdown).toContain("## Assistant\n\nworking answer");
    expect(markdown).not.toContain("never-export");
  });

  it("reads a conversation whose timeline records queued input state", async () => {
    const queued = (sequence, state) =>
      row(sequence, { type: "queued_input", state }, `input-${state}-${sequence}`);
    const readPage = async () =>
      page([
        row(1, { type: "message", role: "user", markdown: "first" }),
        row(2, { type: "message", role: "assistant", markdown: "done" }),
        queued(3, "queued"),
        queued(4, "queued"),
        queued(5, "dispatched"),
        row(6, { type: "message", role: "user", markdown: "second" }),
        queued(7, "canceled"),
      ]);
    const all = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage,
    });
    const last = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: 2,
      readPage,
    });

    expect(all.entries.map(({ kind, text }) => [kind, text])).toEqual([
      ["message", "first"],
      ["message", "done"],
      ["message", "second"],
    ]);
    expect(last.entries.map(({ text }) => text)).toEqual(["done", "second"]);
    expect(formatAgentTranscript(last)).not.toContain("queued");
  });

  it("marks a person's message its agent has not taken up yet", async () => {
    const activeTurn = { turnId: "turn-2", clientMessageId: "prompt-2" };
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () =>
        page(
          [
            turnRow(1, "turn-1", "prompt-1", { type: "message", role: "user", markdown: "first" }),
            turnRow(2, "turn-1", "prompt-1", { type: "message", role: "assistant", markdown: "done" }),
            turnRow(3, "turn-2", "prompt-2", { type: "message", role: "user", markdown: "Fix the build" }),
            promptState(4, "prompt-2", "waiting"),
            turnRow(5, "turn-2", "steer-3", { type: "message", role: "user", markdown: "Also run lint" }),
            promptState(6, "steer-3", "waiting"),
            promptState(7, "steer-3", "started"),
            // The agent's reply can carry the prompt's id; only a person's message is held.
            turnRow(8, "turn-2", "prompt-2", { type: "message", role: "assistant", markdown: "On it" }),
          ],
          { activeTurn },
        ),
    });

    expect(transcript.entries.map(({ text, held }) => [text, held])).toEqual([
      ["first", undefined],
      ["done", undefined],
      ["Fix the build", true],
      ["Also run lint", undefined],
      ["On it", undefined],
    ]);
    const markdown = formatAgentTranscript(transcript);
    expect(markdown).toContain("## User (queued: the agent has not taken it up yet)\n\nFix the build");
    expect(markdown).toContain("## User\n\nAlso run lint");
    expect(markdown).not.toContain("prompt_state");
    expect(JSON.parse(formatAgentTranscript(transcript, { json: true })).entries[2]).toMatchObject({
      text: "Fix the build",
      held: true,
    });
  });

  it("marks a held message read from an older page by the newest page's state", async () => {
    const activeTurn = { turnId: "turn-2", clientMessageId: "prompt-2" };
    const readPage = vi
      .fn()
      .mockResolvedValueOnce(
        page(
          [
            promptState(5, "prompt-2", "waiting"),
            row(6, { type: "reasoning", text: "still on the background report" }),
          ],
          { hasMore: true, activeTurn },
        ),
      )
      .mockResolvedValueOnce(
        page(
          [
            turnRow(3, "turn-2", "prompt-2", { type: "message", role: "user", markdown: "Fix the build" }),
            row(4, { type: "message", role: "assistant", markdown: "earlier report" }),
          ],
          { activeTurn, finalSequence: 3 },
        ),
      );

    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: 3,
      readPage,
    });

    expect(readPage).toHaveBeenCalledTimes(2);
    expect(transcript.entries.map(({ text, held }) => [text, held])).toEqual([
      ["Fix the build", true],
      ["earlier report", undefined],
      ["still on the background report", undefined],
    ]);
  });

  it("prints a Chat agent's compaction as its summary, in place of the /compact it was typed for", async () => {
    const summary = (sequence, clientMessageId, value) =>
      turnRow(sequence, null, clientMessageId, {
        type: "provider_evidence",
        namespace: "provider.claude",
        kind: "conversation_summary",
        value,
      });
    // The summary arrives on a newer page than the prompt it stands for.
    const readPage = vi
      .fn()
      .mockResolvedValueOnce(
        page(
          [
            summary(5, "prompt-2", { markdown: "Summary:\n1. Fix the menu", trigger: "manual", command: "/compact keep the tests" }),
            turnRow(6, "turn-3", "prompt-3", { type: "message", role: "user", markdown: "Open the pull request." }),
            summary(7, "prompt-3", { markdown: "Summary again", trigger: "auto" }),
            summary(8, "prompt-3", { text: "unreadable" }),
          ],
          { hasMore: true },
        ),
      )
      .mockResolvedValueOnce(
        page(
          [
            row(3, { type: "message", role: "assistant", markdown: "Fixed." }),
            turnRow(4, "turn-2", "prompt-2", { type: "message", role: "user", markdown: "/compact keep the tests" }),
          ],
          { finalSequence: 3 },
        ),
      );

    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage,
    });

    expect(transcript.entries.map(({ role, text, origin }) => [role, text, origin])).toEqual([
      ["assistant", "Fixed.", undefined],
      ["assistant", "Summary:\n1. Fix the menu", { kind: "conversation_summary", trigger: "manual", command: "/compact keep the tests" }],
      ["user", "Open the pull request.", undefined],
      ["assistant", "Summary again", { kind: "conversation_summary", trigger: "auto" }],
    ]);
    const printed = formatAgentTranscript(transcript);
    expect(printed).toContain("## Conversation summary (/compact)\n\n/compact keep the tests\n\nSummary:\n1. Fix the menu");
    expect(printed).toContain("## Conversation summary (automatic)\n\nSummary again");
  });

  it("marks nothing once the turn ended or on a timeline without take-up evidence", async () => {
    const rows = [
      turnRow(1, "turn-2", "prompt-2", { type: "message", role: "user", markdown: "Fix the build" }),
      promptState(2, "prompt-2", "waiting"),
    ];
    const read = (pageRows, activeTurn) =>
      collectAgentTranscript({
        agentId: "agent-1",
        providerId: "codex",
        interactionSessionId: "interaction-1",
        entryLimit: null,
        readPage: async () => page(pageRows, { activeTurn }),
      });
    const ended = await read(rows, null);
    const untracked = await read(rows.slice(0, 1), { turnId: "turn-2", clientMessageId: "prompt-2" });

    for (const transcript of [ended, untracked]) {
      expect(transcript.entries).toEqual([expect.not.objectContaining({ held: expect.anything() })]);
      expect(formatAgentTranscript(transcript)).toContain("## User\n\nFix the build");
    }
  });

  it("refuses a page whose running turn is malformed", async () => {
    await expect(
      collectAgentTranscript({
        agentId: "agent-1",
        providerId: "codex",
        interactionSessionId: "interaction-1",
        entryLimit: null,
        readPage: async () => page([], { activeTurn: { turnId: "turn-2" } }),
      }),
    ).rejects.toMatchObject({ code: "agent_transcript_response_invalid" });
  });

  it("normalizes raw backend tool fields at the shared transcript boundary", async () => {
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      readPage: async () =>
        page([
          row(1, {
            type: "tool",
            tool_call_id: "call/1",
            name: "Read",
            state: "completed",
            input: { path: "README.md" },
            output: { ok: true },
          }),
          row(2, { type: "tool_input", json_text: '{"path":"README.md"}' }),
        ]),
    });

    expect(transcript.entries).toMatchObject([
      { kind: "tool", name: "Read", state: "completed" },
      { kind: "tool_input", text: '{"path":"README.md"}' },
    ]);
  });

  it("shows an ended call's input once, on the row that ended it", async () => {
    const call = (state, input, output) => ({
      type: "tool",
      tool_call_id: "call-1",
      name: "Bash",
      state,
      input,
      output,
    });
    const transcript = await collectAgentTranscript({
      agentId: "agent-1",
      providerId: "codex",
      interactionSessionId: "interaction-1",
      entryLimit: null,
      // The page ends between the two rows.
      readPage: vi
        .fn()
        .mockResolvedValueOnce(page([row(2, call("completed", { command: "ls" }, "README.md"))], { hasMore: true }))
        .mockResolvedValueOnce(page([row(1, call("running", null, null))])),
    });
    expect(transcript.entries).toHaveLength(2);

    const text = formatAgentTranscript(transcript);
    expect(text.match(/### Input/g)).toHaveLength(1);
    expect(text).toMatch(/## Tool · Bash \(completed\)\n\n### Input\n\n[^#]*"command": "ls"/);
  });
});

describe("a message Dure gave again after its turn was cut (#3633)", () => {
  // The pages on which the desktop chat and the phone hub show such input once.
  const { cases } = JSON.parse(
    readFileSync(new URL("../crates/dure-app/testdata/input-shown-once-v1.json", import.meta.url), "utf8"),
  );
  const rowsOf = (name) => {
    const found = cases.find((entry) => entry.case === name);
    if (!found) throw new Error(`no case "${name}"`);
    return found.rows;
  };
  const printed = async (readPage, entryLimit = null) => {
    const transcript = await collectAgentTranscript({ agentId: "agent-1", providerId: "codex",
      interactionSessionId: "interaction-1", entryLimit, readPage });
    return transcript.entries.map(({ kind, role, text }) => (kind === "message" ? `${role}: ${text}` : kind));
  };
  const QUESTION = "user: What is the capital of France?";

  it("prints it once, where a turn took it", async () => {
    const rows = rowsOf("a turn took the copy");
    expect(await printed(async () => page(rows))).toEqual(["session_exited", QUESTION, "assistant: Paris."]);
  });

  it("prints each message of the cut turn once", async () => {
    const rows = rowsOf("two messages of one cut turn were queued again");
    expect(await printed(async () => page(rows))).toEqual([
      "session_exited", QUESTION, "user: And of Italy?", "assistant: Paris, and Rome.",
    ]);
  });

  it.each(["the copy waits, as its queue row says", "the copy left the queue unsent"])(
    "keeps it where its person sent it, for a transcript prints no queue: %s", async (name) => {
      expect(await printed(async () => page(rowsOf(name)))).toEqual([QUESTION, "session_exited"]);
    });

  it("prints Dure's notice of the cut, which holds the turn's messages, in their place", async () => {
    const rows = rowsOf("the copy is Dure's notice of the cut, which holds each message of the turn");
    const notice = rows.find(({ item }) => item.clientMessageId === "m1-queued" && item.body.type === "message")
      .item.body.markdown;
    expect(notice).toContain("What is the capital of France?");
    expect(notice).toContain("And of Italy?");
    expect(await printed(async () => page(rows))).toEqual([`user: ${notice}`, "assistant: Paris, and Rome."]);
  });

  it("keeps Dure's notice where it stood while its copy, refused as a steer, waits again", async () => {
    const message = (markdown) => ({ type: "message", role: "user", markdown });
    const life = (sequence, turnId, clientMessageId, state, detail = null) =>
      turnRow(sequence, turnId, clientMessageId, { type: "lifecycle", state, detail });
    const queue = (sequence, clientMessageId, state) =>
      turnRow(sequence, null, clientMessageId, { type: "queued_input", state });
    // A message and a notice of Dure's, which this reader gets as a user
    // message, were in a cut turn and were queued again. A turn took the
    // message. The notice was steered into that turn and refused there, so it
    // waits under a third ID, and the store's read gives the refused steer as
    // evidence, never as a message.
    const refused = [
      life(1, "turn-1", "m1", "turn_started"),
      turnRow(2, "turn-1", "m1", message("What is the capital of France?")),
      turnRow(3, "turn-1", "n1", message("The build is green.")),
      life(4, "turn-1", "m1", "turn_failed", "runtime_replaced"),
      queue(5, "m1-queued", "queued"),
      queue(6, "n1-queued", "queued"),
      queue(7, "m1-queued", "dispatched"),
      life(8, "turn-2", "m1-queued", "turn_started"),
      turnRow(9, "turn-2", "m1-queued", message("What is the capital of France?")),
      queue(10, "n1-queued", "dispatched"),
      turnRow(11, "turn-2", "n1-queued", { type: "provider_evidence", namespace: "dure.delivery",
        kind: "refused_steer", value: { queuedClientMessageId: "n1-queued-queued" } }),
      queue(12, "n1-queued-queued", "queued"),
      turnRow(13, "turn-2", null, { type: "message", role: "assistant", markdown: "Paris." }),
      life(14, "turn-2", "m1-queued", "turn_completed"),
    ];
    // The queue says the notice was dispatched, and no row prints it but the first.
    expect(await printed(async () => page(refused))).toEqual([
      "user: The build is green.", QUESTION, "assistant: Paris.",
    ]);
    const taken = [
      ...refused,
      queue(15, "n1-queued-queued", "dispatched"),
      life(16, "turn-3", "n1-queued-queued", "turn_started"),
      turnRow(17, "turn-3", "n1-queued-queued", message("The build is green.")),
      turnRow(18, "turn-3", null, { type: "message", role: "assistant", markdown: "Noted." }),
    ];
    expect(await printed(async () => page(taken))).toEqual([
      QUESTION, "assistant: Paris.", "user: The build is green.", "assistant: Noted.",
    ]);
  });

  it("prints it once when the turn that took the copy was cut as well", async () => {
    const rows = rowsOf("the turn that ran the copy was cut too, and nothing queued that one again");
    expect(await printed(async () => page(rows))).toEqual(["session_exited", QUESTION, "session_exited"]);
  });

  it("finds the cut turn on an older page than the turn that took the copy", async () => {
    const rows = rowsOf("a turn took the copy");
    const readPage = vi
      .fn()
      .mockResolvedValueOnce(page(rows.slice(7), { hasMore: true }))
      .mockResolvedValueOnce(page(rows.slice(0, 7), { finalSequence: 1 }));
    expect(await printed(readPage)).toEqual(["session_exited", QUESTION, "assistant: Paris."]);
    expect(readPage).toHaveBeenCalledTimes(2);
  });

  it("prints a follow-up its provider refused as a steer once, where a turn took its copy", async () => {
    // The journal keeps the steer's row in the turn that never took it.
    const rows = rowsOf("a turn took the copy of a follow-up whose steer was refused");
    expect(await printed(async () => page(rows))).toEqual([
      "user: Run the tests.", "assistant: All passed.", "user: And the linter.", "assistant: Clean.",
    ]);
    // While its copy waits, it prints where its person sent it.
    const waits = rowsOf("a person's follow-up whose steer was refused waits as its copy");
    expect(await printed(async () => page(waits))).toEqual(["user: Run the tests.", "user: And the linter."]);
  });

  it("prints a cut turn's message once when its copy was refused as a steer and ran under a third ID", async () => {
    const refused = rowsOf("a copy of a cut turn's message that was refused as a steer waits again under a third ID");
    const ITALY = "user: And of Italy?";
    // It waits under the third ID: it prints once, at the refused steer.
    expect(await printed(async () => page(refused))).toEqual(["session_exited", QUESTION, ITALY, "assistant: Paris."]);
    const at = (sequence, turnId, body) => turnRow(sequence, turnId, "m2-queued-queued", body);
    const taken = [
      ...refused,
      at(16, null, { type: "queued_input", state: "dispatched" }),
      at(17, "m2-queued-queued", { type: "lifecycle", state: "turn_started", detail: null }),
      at(18, "m2-queued-queued", { type: "message", role: "user", markdown: "And of Italy?" }),
      turnRow(19, "m2-queued-queued", null, { type: "message", role: "assistant", markdown: "Rome." }),
    ];
    expect(await printed(async () => page(taken))).toEqual([
      "session_exited", QUESTION, "assistant: Paris.", ITALY, "assistant: Rome.",
    ]);
  });

  it("prints input an older backend sent again both times, for its provider may have taken the first", async () => {
    const at = (sequence, turnId, clientMessageId, body) => turnRow(sequence, turnId, clientMessageId, body);
    const said = (markdown, role = "user") => ({ type: "message", role, markdown });
    const start = { type: "lifecycle", state: "turn_started", detail: null };
    // The store's read gives the queue rows of such a second ID as this evidence.
    const unconfirmed = { type: "provider_evidence", namespace: "dure.delivery", kind: "unconfirmed",
      value: { queuedClientMessageId: "d1-queued" } };
    const rows = [
      at(1, "turn-1", "m0", start),
      at(2, "turn-1", "m0", said("Run the tests.")),
      at(3, "turn-1", "d1", said("And the linter.")),
      at(4, null, "d1-queued", unconfirmed),
      at(5, "turn-1", null, said("All passed.", "assistant")),
      at(6, null, "d1-queued", unconfirmed),
      at(7, "d1-queued", "d1-queued", start),
      at(8, "d1-queued", "d1-queued", said("And the linter.")),
      at(9, "d1-queued", null, said("Clean.", "assistant")),
    ];
    expect(await printed(async () => page(rows))).toEqual([
      "user: Run the tests.", "user: And the linter.", "assistant: All passed.", "user: And the linter.", "assistant: Clean.",
    ]);
  });

  it("prints a message whose ID is not a string as it did", async () => {
    const rows = [turnRow(1, "turn-1", 7, { type: "message", role: "user", markdown: "hello" })];
    expect(await printed(async () => page(rows))).toEqual(["user: hello"]);
  });

  it("reads on for the entries asked for when the newest page holds the message twice", async () => {
    const cut = (sequence, state, detail = null) =>
      turnRow(sequence, "turn-1", "m1", { type: "lifecycle", state, detail });
    const again = (sequence, turnId, body) => turnRow(sequence, turnId, "m1-queued", body);
    const message = { type: "message", role: "user", markdown: "What is the capital of France?" };
    const newest = [
      cut(2, "turn_started"),
      turnRow(3, "turn-1", "m1", message),
      cut(4, "turn_failed", "runtime_replaced"),
      again(5, null, { type: "queued_input", state: "queued" }),
      again(6, null, { type: "queued_input", state: "dispatched" }),
      again(7, "turn-2", { type: "lifecycle", state: "turn_started", detail: null }),
      again(8, "turn-2", message),
      turnRow(9, "turn-2", null, { type: "message", role: "assistant", markdown: "Paris." }),
    ];
    const readPage = vi
      .fn()
      .mockResolvedValueOnce(page(newest, { hasMore: true }))
      .mockResolvedValueOnce(page([row(1, { type: "message", role: "assistant", markdown: "Ready." })], { finalSequence: 1 }));
    // Three entries were asked for: the message counts once among them.
    expect(await printed(readPage, 3)).toEqual(["assistant: Ready.", QUESTION, "assistant: Paris."]);
    expect(readPage).toHaveBeenCalledTimes(2);
  });
});

/** `body` as `agent_conversation.read.v7` gives it: a notice is the user
 * message it was before notices were typed (`AgentTimelineItemBodyV1::for_read`
 * in dure-app). */
const inOldForm = (body) =>
  body.type === "notice" ? { type: "message", role: "user", markdown: body.markdown } : body;
const rowsInOldForm = (rows) =>
  rows.map((value) => ({ ...value, item: { ...value.item, body: inOldForm(value.item.body) } }));

describe("a notice of Dure's (#4272)", () => {
  const { cases } = JSON.parse(
    readFileSync(new URL("../crates/dure-app/testdata/input-shown-once-v1.json", import.meta.url), "utf8"),
  );
  // Each kind the wire can carry (`AgentNoticeKindV1` in dure-app), and one
  // that a newer backend may add.
  const notices = [
    { kind: "child_results", revision: "child-result", summary: "builder reported back.",
      parts: [{ agentId: null, name: "builder", outcome: "turn_completed" }] },
    { kind: "remote_message", parts: [], revision: "remote-message", summary: "A message from an agent on build-box.",
      sender: { label: "an agent on build-box" } },
    { kind: "account_move", parts: [], revision: "account-move", stoppedBy: "usage_limit",
      summary: "Moved to another account after a usage limit. The agent continues." },
    { kind: "later_kind", parts: [], revision: "later", summary: "Something happened." },
  ];
  const notice = (value, markdown) => ({ type: "notice", notice: value, markdown });
  const collected = (rows, options) =>
    collectAgentTranscript({ agentId: "agent-1", providerId: "codex", interactionSessionId: "interaction-1",
      entryLimit: null, readPage: async () => page(rows, options) });

  it.each(notices)("is the words its agent was given, as a read without typed notices gives it: $kind", async (value) => {
    const words = `The words given for ${value.kind}.\n\nThey have two lines.`;
    const rows = [
      turnRow(1, "turn-1", "n1", notice(value, words)),
      row(2, { type: "message", role: "assistant", markdown: "Noted." }),
    ];
    const typed = await collected(rows);
    expect(typed).toEqual(await collected(rowsInOldForm(rows)));
    expect(typed.entries).toHaveLength(2);
    const text = formatAgentTranscript(typed);
    expect(text).toContain(`## User\n\n${words}\n\n---\n\n## Assistant\n\nNoted.`);
    expect(text).not.toContain(value.summary);
  });

  it.each(cases)("leaves the transcript the same in both forms of one conversation: $case", async ({ rows }) => {
    expect(await collected(rows)).toEqual(await collected(rowsInOldForm(rows)));
  });

  it("is marked as queued while its agent has not taken it up", async () => {
    const rows = [
      turnRow(1, "turn-1", "n1", notice(notices[1], "The build is green.")),
      promptState(2, "n1", "waiting"),
    ];
    const options = { activeTurn: { turnId: "turn-1", clientMessageId: "n1" } };
    const typed = await collected(rows, options);
    expect(typed).toEqual(await collected(rowsInOldForm(rows), options));
    expect(typed.entries).toMatchObject([{ text: "The build is green.", held: true }]);
  });

  it("fails the read when it holds no words, as a message without them does", async () => {
    const rows = [row(1, notice(notices[0], undefined))];
    await expect(collected(rows)).rejects.toMatchObject({ code: "agent_transcript_response_invalid" });
    await expect(collected(rowsInOldForm(rows))).rejects.toMatchObject({ code: "agent_transcript_response_invalid" });
  });
});
