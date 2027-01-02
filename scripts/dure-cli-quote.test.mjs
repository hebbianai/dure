import { afterEach, describe, expect, it, vi } from "vitest";
import { backendModuleCommand, runBackendModuleCommand } from "../cli/lib/backend-module-commands.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { handleMcpRequest } from "../cli/lib/orchestration-mcp-server.mjs";
import {
  extractQuotes,
  formatQuoteLines,
  formatResolvedQuote,
  parseQuoteReference,
} from "../cli/lib/quote.mjs";
import { parseQuoteCommand, runQuoteCommand } from "../cli/lib/quote-command.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";

const QUOTE_ID = "quo-0123456789abcdef0123456789abcdef";
const QUOTE_ID_2 = "quo-fedcba9876543210fedcba9876543210";

const LOCAL_BACKEND = {
  profile: {
    id: "local",
    transport: { kind: "local" },
    expected: { capabilities: ["team.v1", "client_outbox.v1"] },
  },
  transportOptions: {},
};

const REMOTE_BACKEND = {
  profile: {
    id: "build-box",
    transport: { kind: "ssh", host: "build-box" },
    expected: { capabilities: ["team.v1"] },
  },
  transportOptions: {},
};

const SAMPLE_PERSON_QUOTE = {
  id: QUOTE_ID,
  author: {
    principal: "prn-owner",
    kind: "person",
  },
  body: "Yes, deploy staging and let worker-2 run it.",
  createdAtMs: Date.UTC(2027, 0, 2, 9, 15, 0),
  quotedAtMs: Date.UTC(2027, 0, 2, 9, 16, 0),
  place: {
    organizationKind: "personal",
    conversationKind: "dm",
    withAgent: "agent-lead",
    withAgentName: "lead-agents",
  },
};

const SAMPLE_PERMISSION_QUOTE = {
  id: QUOTE_ID,
  author: {
    principal: "prn-owner",
    kind: "person",
  },
  body: "Approve",
  createdAtMs: Date.UTC(2027, 0, 2, 9, 15, 0),
  quotedAtMs: Date.UTC(2027, 0, 2, 9, 16, 0),
  place: {
    organizationKind: "personal",
    conversationKind: "dm",
    withAgent: "agent-lead",
    withAgentName: "lead-agents",
  },
  question: {
    body: "May we deploy v2 to staging?",
    permission: true,
    askedBy: "prn-lead",
    askedByAgent: "agent-lead",
    askedByAgentName: "lead-agents",
    askedAtMs: Date.UTC(2027, 0, 2, 9, 14, 0),
    settledAtMs: Date.UTC(2027, 0, 2, 9, 15, 0),
    response: {
      kind: "select",
      options: [
        { id: "1", label: "Approve" },
        { id: "2", label: "Deny" },
      ],
      minSelections: 1,
      maxSelections: 1,
    },
    answer: {
      kind: "select",
      optionIds: ["1"],
    },
  },
};

const SAMPLE_TEAM_QUOTE = {
  id: QUOTE_ID_2,
  author: {
    principal: "prn-mina",
    kind: "person",
    handle: "mina",
    displayName: "Mina Park",
    role: "organization.owner",
    standing: "active",
    signed: true,
    device: "mdev-mina",
    sentAtMs: Date.UTC(2027, 0, 2, 9, 15, 0),
  },
  body: "Approved for production rollout.",
  createdAtMs: Date.UTC(2027, 0, 2, 9, 15, 0),
  editedAtMs: Date.UTC(2027, 0, 2, 9, 17, 0),
  quotedAtMs: Date.UTC(2027, 0, 2, 9, 18, 0),
  place: {
    organizationKind: "team",
    conversationKind: "channel",
    channelName: "releases",
  },
};

afterEach(() => vi.restoreAllMocks());

describe("quote reference parsing and flag extraction", () => {
  it("parses message numbers, conversation:seq (including colons in conversation id), and quote ids", () => {
    expect(parseQuoteReference("12")).toEqual({ kind: "seq", seq: 12 });
    expect(parseQuoteReference("cnv-abc:7")).toEqual({
      kind: "conversation_seq",
      conversation: "cnv-abc",
      seq: 7,
    });
    expect(parseQuoteReference("org:cnv-abc:42")).toEqual({
      kind: "conversation_seq",
      conversation: "org:cnv-abc",
      seq: 42,
    });
    expect(parseQuoteReference(QUOTE_ID)).toEqual({ kind: "quote_id", id: QUOTE_ID });
    for (const bad of ["", "0", "-1", "012", "cnv-abc:0", "not-a-ref", "--help"]) {
      expect(() => parseQuoteReference(bad), bad).toThrow(/quote|message number/u);
    }
  });

  it("extracts repeatable --quote flags only before -- and enforces the bound", () => {
    expect(extractQuotes(["worker", "--quote", "5", "--quote", "12", "--", "--quote", "99"])).toEqual({
      quotes: ["5", "12"],
      remaining: ["worker", "--", "--quote", "99"],
    });
    expect(() => extractQuotes(["worker", "--quote"])).toThrow(/--quote requires/u);
    expect(() => extractQuotes(["worker", "--quote", "--track"])).toThrow(/--quote requires/u);
    expect(() =>
      extractQuotes([
        "worker",
        "--quote", "1", "--quote", "2", "--quote", "3",
        "--quote", "4", "--quote", "5", "--quote", "6",
        "hi",
      ]),
    ).toThrow(/At most 5 --quote/u);
  });
});

describe("dure quote CLI command", () => {
  it("dispatches through backend-module-commands and prints help without contacting a backend", async () => {
    const out = [];
    const resolveBackend = vi.fn();
    vi.spyOn(process.stdout, "write").mockImplementation((chunk) => {
      out.push(String(chunk));
      return true;
    });
    const cmd = backendModuleCommand("help", ["quote"]);
    expect(cmd).toEqual({ name: "quote", args: ["--help"] });
    expect(await runBackendModuleCommand(cmd, { resolveBackend })).toBe(0);
    expect(out.join("")).toContain("dure quote — verify or create a single-message quote");
    expect(resolveBackend).not.toHaveBeenCalled();
  });

  it("resolves personal, answered permission question, and team-space quotes", async () => {
    const calls = [];
    const requestBackend = vi.fn(async (_profile, req) => {
      calls.push(req);
      if (req.body.query.id === QUOTE_ID) {
        return { result: { schemaVersion: 1, answer: { answer: "quote", with: SAMPLE_PERMISSION_QUOTE } } };
      }
      return { result: { schemaVersion: 1, answer: { answer: "quote", with: SAMPLE_TEAM_QUOTE } } };
    });

    const textOut = [];
    const code = await runQuoteCommand([QUOTE_ID], {
      resolveBackend: async () => LOCAL_BACKEND,
      requestBackend,
      output: (text) => textOut.push(text),
      errorOutput: () => {},
      environment: { DURE_AGENT_ID: "agent-worker-2" },
    });
    expect(code).toBe(0);
    expect(calls[0]).toMatchObject({
      operation: "team.personal_query",
      requiredCapabilities: ["team.v1"],
      body: {
        schemaVersion: 1,
        query: { read: "quote", id: QUOTE_ID },
        agent: { agentId: "agent-worker-2" },
      },
    });
    const rendered = textOut.join("");
    expect(rendered.split("\n")[0]).toMatch(new RegExp(`^Verified quote ${QUOTE_ID} \\(record on this computer`, "u"));
    expect(rendered).toContain("Author: person (workspace owner)");
    expect(rendered).toContain("Place: direct conversation with lead-agents");
    expect(rendered).toContain("Answered permission question (asked by lead-agents");
    expect(rendered).toContain("> May we deploy v2 to staging?");
    expect(rendered).toContain("Options: Approve | Deny");
    expect(rendered).toContain("Selected: Approve");
    expect(rendered).toContain("> Approve");
    expect(rendered).toContain(
      "Scope: Answered permission question — counts only for what it asked at that time, also when another agent carries it out; not approval for anything wider.",
    );

    // Non-permission quote explicitly states it is not approval for money, limits, credentials, or wider permissions,
    // and names the server when resolved from a remote backend.
    const remoteText = formatResolvedQuote(
      { ...SAMPLE_PERSON_QUOTE, author: { ...SAMPLE_PERSON_QUOTE.author, origin: "app" } },
      { recordOn: { kind: "remote", profile: "build-box", host: "build.internal" } },
    );
    expect(remoteText.split("\n")[0]).toBe(
      `Verified quote ${QUOTE_ID} (record on server build-box, build.internal)`,
    );
    expect(remoteText).toContain("Author: person (workspace owner, via Dure app)");
    expect(remoteText).toContain(
      "Scope: Shows the person's words, when they said them, and to whom — not approval for money, limits, credentials, or wider permissions.",
    );

    // Paired phone origin shows in Author line.
    const phoneText = formatResolvedQuote({
      ...SAMPLE_PERSON_QUOTE,
      author: { ...SAMPLE_PERSON_QUOTE.author, origin: "phone" },
    });
    expect(phoneText).toContain("Author: person (workspace owner, via paired phone)");

    // Team-space quote identifies WHICH person spoke, role, handle, signed, edit time, and open channel.
    const teamText = formatResolvedQuote(SAMPLE_TEAM_QUOTE);
    expect(teamText).toContain("Author: Mina Park (@mina, owner, person, signed)");
    expect(teamText).toContain("Edited: 2027-01-02T09:17:00.000Z");
    expect(teamText).toContain("Place: team channel #releases");
    expect(teamText).toContain("> Approved for production rollout.");

    // Private team channel hides its name.
    const privateTeam = formatResolvedQuote({
      ...SAMPLE_TEAM_QUOTE,
      place: { organizationKind: "team", conversationKind: "channel" },
    });
    expect(privateTeam).toContain("Place: private team channel");

    // JSON output preserves the structured quote and which computer holds the record.
    const jsonOut = [];
    expect(
      await runQuoteCommand(["show", QUOTE_ID_2, "--json"], {
        resolveBackend: async () => LOCAL_BACKEND,
        requestBackend,
        output: (text) => jsonOut.push(text),
        errorOutput: () => {},
        environment: {},
      }),
    ).toBe(0);
    expect(JSON.parse(jsonOut.join(""))).toMatchObject({
      schemaVersion: 1,
      kind: "dure.quote",
      recordOn: { kind: "local", computer: expect.any(String) },
      quote: SAMPLE_TEAM_QUOTE,
    });
  });

  it("mints a quote from a bare message number by looking up the calling agent's Work DM", async () => {
    const calls = [];
    const requestBackend = vi.fn(async (_profile, req) => {
      calls.push(req);
      if (req.operation === "team.personal_query" && req.body.query.read === "recent") {
        return {
          result: {
            schemaVersion: 1,
            answer: {
              answer: "recent",
              with: {
                items: [{ kind: "dm", conversation: "cnv-lead-dm", with: [{ kind: "person" }] }],
              },
            },
          },
        };
      }
      if (req.operation === "team.personal_command" && req.body.command.do === "quote") {
        return {
          result: { schemaVersion: 1, reply: { reply: "quoted", id: QUOTE_ID } },
        };
      }
      throw new Error(`unexpected op: ${req.operation}`);
    });

    const out = [];
    const code = await runQuoteCommand(["create", "12", "--json"], {
      resolveBackend: async () => LOCAL_BACKEND,
      requestBackend,
      output: (text) => out.push(text),
      errorOutput: () => {},
      environment: { DURE_AGENT_ID: "agent-lead" },
    });
    expect(code).toBe(0);
    expect(JSON.parse(out.join(""))).toEqual({
      schemaVersion: 1,
      kind: "dure.quote.created",
      id: QUOTE_ID,
    });
    expect(calls[1].body.command).toEqual({
      do: "quote",
      conversation: "cnv-lead-dm",
      seq: 12,
    });
  });

  it("reports clear refusals for deleted, unanswered, non-person, secret, and unknown quotes", async () => {
    for (const [refused, expected] of [
      [{ refused: "unknown_quote" }, /No verifiable quote/u],
      [{ refused: "invalid_quote", why: "deleted" }, /deleted by its author/u],
      [{ refused: "invalid_quote", why: "not_a_person" }, /Only a person's message/u],
      [{ refused: "invalid_quote", why: "not_answered" }, /not answered by a person/u],
      [{ refused: "invalid_quote", why: "question_deleted" }, /question that message answered was deleted/u],
      [{ refused: "invalid_quote", why: "secret" }, /Secret prompts/u],
      [{ refused: "feature_missing", why: "messages.quote.v1" }, /does not support verifiable quotes/u],
    ]) {
      const errors = [];
      const code = await runQuoteCommand([QUOTE_ID], {
        resolveBackend: async () => LOCAL_BACKEND,
        requestBackend: async () => ({ result: { schemaVersion: 1, refused } }),
        output: () => {},
        errorOutput: (text) => errors.push(text),
        environment: {},
      });
      expect(code).toBe(1);
      expect(errors[0]).toMatch(expected);
    }

    expect(() => parseQuoteCommand(["not-a-quote-id"])).toThrow(/Invalid quote ID/u);
    expect(() => parseQuoteCommand(["create"])).toThrow(/requires one message reference/u);
  });
});

describe("dure send --quote integration", () => {
  function sendDependencies({ backend = LOCAL_BACKEND, remoteBackend = REMOTE_BACKEND, requestBackend }) {
    const sent = [];
    const tracked = [];
    const toClient = [];
    const stdout = [];
    const failures = [];
    vi.spyOn(process.stdout, "write").mockImplementation((chunk) => {
      stdout.push(String(chunk));
      return true;
    });
    vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const worker = {
      id: "agent-worker-2",
      name: "worker-2",
      project: "dure",
      runtimeBinding: { sessionId: "sess-w2", workspaceId: "ws-w2" },
    };
    return {
      sent,
      tracked,
      toClient,
      stdout,
      failures,
      deps: {
        parseOptions: parseOpts,
        loadRegistry: () => ({ agents: [worker] }),
        send: async (_registry, _agent, text) => {
          sent.push(text);
          return { receipt: { submit: { recordId: "rec-1" } } };
        },
        sendExactSession: async () => ({}),
        targetBackend: async () => backend,
        namedBackend: async () => remoteBackend,
        sendDelivery: async () => "terminal",
        sendTracked: async (_agent, text, opts) => {
          tracked.push({ text, opts });
          return { receipt: { kind: "durable_message", receiptPath: "/tmp/r.json", deliveries: [] } };
        },
        sendToClient: async (payload) => {
          toClient.push(payload);
          return { entryId: "0123456789abcdef0123456789abcdef", clientId: "client-1234567890abcdef", state: "queued" };
        },
        requestBackend,
        environment: { DURE_AGENT_ID: "agent-lead" },
        fail: (message, code = 1) => {
          failures.push({ message, code });
        },
      },
    };
  }

  it("mints and deduplicates quotes before sending, appends verification lines, and includes quotes in --json", async () => {
    const requestBackend = vi.fn(async (_profile, req) => {
      if (req.operation === "team.personal_query" && req.body.query.read === "recent") {
        return {
          result: {
            schemaVersion: 1,
            answer: { answer: "recent", with: { items: [{ kind: "dm", conversation: "cnv-lead", with: [{ kind: "person" }] }] } },
          },
        };
      }
      if (req.operation === "team.personal_command" && req.body.command.do === "quote") {
        // Question seq 5 and answer seq 6 canonicalize to the same quote id.
        return { result: { schemaVersion: 1, reply: { reply: "quoted", id: QUOTE_ID } } };
      }
      return { result: {} };
    });

    const harness = sendDependencies({ requestBackend });
    await runSendCommand(
      ["worker-2", "--quote", "5", "--quote", "6", "--json", "Deploy staging now."],
      harness.deps,
    );
    expect(harness.failures).toEqual([]);
    expect(harness.sent).toHaveLength(1);
    expect(harness.sent[0]).toContain("Deploy staging now.");
    expect(harness.sent[0]).toContain(formatQuoteLines([QUOTE_ID]));
    const json = JSON.parse(harness.stdout.join(""));
    expect(json.ok).toBe(true);
    expect(json.quotes).toEqual([QUOTE_ID]);
  });

  it("refuses to send anything when quoting fails, on /commands, or for a bare local seq sent to a remote --backend", async () => {
    const notPerson = vi.fn(async (_profile, req) => {
      if (req.body.query?.read === "recent") {
        return {
          result: {
            schemaVersion: 1,
            answer: { answer: "recent", with: { items: [{ kind: "dm", conversation: "cnv-lead", with: [{ kind: "person" }] }] } },
          },
        };
      }
      return { result: { schemaVersion: 1, refused: { refused: "invalid_quote", why: "not_a_person" } } };
    });

    const h1 = sendDependencies({ requestBackend: notPerson });
    await runSendCommand(["worker-2", "--quote", "9", "--json", "Owner said yes"], h1.deps);
    expect(h1.sent).toEqual([]);
    expect(h1.failures).toHaveLength(1);
    const err1 = JSON.parse(h1.stdout.join(""));
    expect(err1.ok).toBe(false);
    expect(err1.error.deliveryState).toBe("not_sent");
    expect(err1.error.message).toMatch(/Only a person's message/u);

    const h2 = sendDependencies({ requestBackend: notPerson });
    await runSendCommand(["worker-2", "--quote", "9", "/compact"], h2.deps);
    expect(h2.sent).toEqual([]);
    expect(h2.failures[0].message).toMatch(/--quote cannot be attached to a provider command/u);

    const h3 = sendDependencies({
      requestBackend: vi.fn(async (_profile, req) => {
        if (req.operation === "agent_runtime.list") {
          return {
            result: {
              agents: [{ agentId: "agent-remote", name: "remote-worker", chat: false, runtimeBinding: { sessionId: "s1", workspaceId: "w1" } }],
            },
          };
        }
        return { result: {} };
      }),
    });
    h3.deps.resolveAgent = async () => ({
      id: "agent-remote",
      name: "remote-worker",
      runtimeBinding: { sessionId: "s1", workspaceId: "w1" },
    });
    await runSendCommand(["--backend", "build-box", "remote-worker", "--quote", "12", "Go ahead"], h3.deps);
    expect(h3.tracked).toEqual([]);
    expect(h3.failures[0].message).toMatch(/cannot reach to verify/u);
  });

  it("supports --to-client --quote with cross-backend verification instructions", async () => {
    const requestBackend = vi.fn(async (_profile, req) => {
      if (req.operation === "team.personal_query" && req.body.query.read === "recent") {
        return {
          result: {
            schemaVersion: 1,
            answer: { answer: "recent", with: { items: [{ kind: "dm", conversation: "cnv-srv", with: [{ kind: "person" }] }] } },
          },
        };
      }
      if (req.operation === "team.personal_command" && req.body.command.do === "quote") {
        return { result: { schemaVersion: 1, reply: { reply: "quoted", id: QUOTE_ID } } };
      }
      throw new Error(`unexpected ${req.operation}`);
    });
    const harness = sendDependencies({ requestBackend });
    await runSendCommand(
      ["--to-client", "lead", "--quote", "12", "--json", "Owner approved on server."],
      harness.deps,
    );
    expect(harness.failures).toEqual([]);
    expect(harness.toClient).toHaveLength(1);
    expect(harness.toClient[0].text).toContain("Owner approved on server.");
    expect(harness.toClient[0].text).toContain(`dure quote ${QUOTE_ID} --backend <profile>`);
    expect(JSON.parse(harness.stdout.join("")).quotes).toEqual([QUOTE_ID]);
  });
});

describe("quote_resolve MCP tool", () => {
  it("is advertised read-only in tools/list and resolves quotes via team.personal_query", async () => {
    const listed = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/list" });
    const tool = listed.tools.find((entry) => entry.name === "quote_resolve");
    expect(tool).toBeDefined();
    expect(tool.annotations).toEqual({
      readOnlyHint: true,
      destructiveHint: false,
      openWorldHint: false,
    });

    const quoteRequest = vi.fn(async (_profile, req) => {
      expect(req.operation).toBe("team.personal_query");
      expect(req.body.query).toEqual({ read: "quote", id: QUOTE_ID });
      return { result: { schemaVersion: 1, answer: { answer: "quote", with: SAMPLE_PERSON_QUOTE } } };
    });

    const resolved = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        method: "tools/call",
        params: { name: "quote_resolve", arguments: { id: QUOTE_ID } },
      },
      { DURE_AGENT_ID: "agent-worker-2" },
      { quoteProfile: async () => LOCAL_BACKEND.profile, quoteRequest },
    );
    expect(resolved.isError).toBe(false);
    expect(resolved.structuredContent).toMatchObject({
      schemaVersion: 1,
      kind: "dure.quote",
      recordOn: { kind: "local", computer: expect.any(String) },
      quote: SAMPLE_PERSON_QUOTE,
    });

    const invalid = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        method: "tools/call",
        params: { name: "quote_resolve", arguments: { id: "not-valid" } },
      },
      {},
      { quoteProfile: async () => LOCAL_BACKEND.profile, quoteRequest },
    );
    expect(invalid.isError).toBe(true);
    expect(invalid.structuredContent.error.code).toBe("invalid_request");

    const extraKey = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        method: "tools/call",
        params: { name: "quote_resolve", arguments: { id: QUOTE_ID, extra: 1 } },
      },
      {},
      { quoteProfile: async () => LOCAL_BACKEND.profile, quoteRequest },
    );
    expect(extraKey.isError).toBe(true);
    expect(extraKey.structuredContent.error.code).toBe("invalid_request");

    const remoteProfile = vi.fn(async (backendId) => {
      expect(backendId).toBe("build");
      return REMOTE_BACKEND.profile;
    });
    const remoteQuoteRequest = vi.fn(async (_profile, req, transportOptions) => {
      expect(req.operation).toBe("team.personal_query");
      expect(req.body.query).toEqual({ read: "quote", id: QUOTE_ID });
      // Local agent identity must be omitted when resolving on another backend (#5695).
      expect(req.body.agent).toBeUndefined();
      // SSH profiles require resolveSshReferences on transportOptions.
      expect(typeof transportOptions?.resolveSshReferences).toBe("function");
      return { result: { schemaVersion: 1, answer: { answer: "quote", with: SAMPLE_PERSON_QUOTE } } };
    });
    const remoteResolved = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        method: "tools/call",
        params: { name: "quote_resolve", arguments: { id: QUOTE_ID, backend: " build " } },
      },
      { DURE_AGENT_ID: "agent-worker-2" },
      { quoteProfile: remoteProfile, quoteRequest: remoteQuoteRequest },
    );
    expect(remoteResolved.isError).toBe(false);
    expect(remoteResolved.structuredContent.recordOn).toEqual({
      kind: "remote",
      profile: "build-box",
    });
    expect(remoteProfile).toHaveBeenCalledWith("build");
    expect(remoteQuoteRequest).toHaveBeenCalledTimes(1);
  });
});

describe("dure quote edge cases and formatting hardening", () => {
  it("accepts options before subcommand, honors --, and emits JSON on --json parse errors", async () => {
    expect(parseQuoteCommand(["--json", "create", "12"])).toEqual({
      action: "create",
      target: "12",
      backend: undefined,
      json: true,
    });
    expect(parseQuoteCommand(["--backend", "build-box", "create", "dm-1:12"])).toEqual({
      action: "create",
      target: "dm-1:12",
      backend: "build-box",
      json: false,
    });
    expect(() => parseQuoteCommand(["--backend", "-h", QUOTE_ID])).toThrow(/--backend/);

    const stdout = [];
    const status = await runQuoteCommand(["bad-id", "--json"], {
      resolveBackend: vi.fn(),
      output: (text) => stdout.push(text),
    });
    expect(status).toBe(2);
    expect(JSON.parse(stdout.join(""))).toMatchObject({
      schemaVersion: 1,
      ok: false,
      error: { code: "quote_id_invalid" },
    });
  });

  it("omits local agent claim on remote backends and formats structured refusals and place notes cleanly", async () => {
    const requestBackend = vi.fn(async (_profile, req) => {
      expect(req.body.agent).toBeUndefined();
      return {
        result: {
          schemaVersion: 1,
          refused: { refused: "revoked", why: { proof: { seq: 4 } } },
        },
      };
    });
    const stderr = [];
    const status = await runQuoteCommand([QUOTE_ID, "--backend", "build-box"], {
      resolveBackend: async () => REMOTE_BACKEND,
      requestBackend,
      environment: { DURE_AGENT_ID: "agent-local-only" },
      errorOutput: (text) => stderr.push(text),
    });
    expect(status).toBe(1);
    expect(stderr.join("")).toContain("revoked");
    expect(stderr.join("")).toContain('"seq":4');
    expect(stderr.join("")).not.toContain("[object Object]");

    const formatted = formatResolvedQuote({
      ...SAMPLE_PERSON_QUOTE,
      author: { principal: "prn-mina", kind: "person", handle: "mina" },
      body: "Line one\r\nLine two",
      place: {
        organizationKind: "personal",
        conversationKind: "dm",
        withAgentName: "lead",
        inThread: true,
        isReply: true,
      },
    });
    expect(formatted).toContain("Author: @mina (person)");
    expect(formatted).not.toContain("@mina (@mina");
    expect(formatted).toContain("Place: direct conversation with lead (in a thread, reply to an earlier message)");
    expect(formatted).toContain("> Line one\n> Line two");
    expect(formatted).not.toContain("\r");

    // Plain refusal message when Dure can't prove the person wrote the message.
    const unverifiedErr = [];
    const unverifiedStatus = await runQuoteCommand(["create", "dm-1:5"], {
      resolveBackend: async () => LOCAL_BACKEND,
      requestBackend: async () => ({
        result: {
          schemaVersion: 1,
          refused: { refused: "invalid_quote", why: "unverified_origin" },
        },
      }),
      errorOutput: (text) => unverifiedErr.push(text),
    });
    expect(unverifiedStatus).toBe(1);
    expect(unverifiedErr.join("")).toBe(
      "Dure can't tell that the person wrote this message, so it can't be quoted. Ask them in Work.",
    );
  });
});
