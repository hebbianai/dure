import { describe, expect, it } from "vitest";
import { AGENT_PERSON_INPUT_CAPABILITY, createBackendTransportRequest } from "../cli/lib/backend-transport.mjs";
import { nobodyAtTerminal, personAtTerminal } from "../cli/lib/contracts/caller-agent-environment.mjs";
import { sendThroughBackend } from "../cli/lib/send-unlisted-target.mjs";
import { sendBackend } from "./fixtures/send-backend.mjs";

const agent = { id: "agent-chat", name: "worker", chat: true };

async function withTerminal(input, output, run) {
  const streams = [process.stdin, process.stdout];
  const previous = streams.map((stream) => Object.getOwnPropertyDescriptor(stream, "isTTY"));
  streams.forEach((stream, index) => Object.defineProperty(stream, "isTTY", {
    configurable: true, value: [input, output][index],
  }));
  try { return await run(); }
  finally {
    streams.forEach((stream, index) => {
      if (previous[index]) Object.defineProperty(stream, "isTTY", previous[index]);
      else delete stream.isTTY;
    });
  }
}

it("takes a command for unattended only where none of its streams is a terminal", () => {
  expect(nobodyAtTerminal([{}, {}, {}])).toBe(true);
  // A pipe or a redirection leaves the person's other streams.
  for (const at of [0, 1, 2]) expect(nobodyAtTerminal([0, 1, 2].map((index) => ({ isTTY: index === at })))).toBe(false);
});

describe("person origin on a terminal send", () => {
  it.each([
    ["person at a terminal", {}, true, true, true],
    ["piped input", {}, undefined, true, false],
    ["redirected output", {}, true, undefined, false],
    ["background job", {}, undefined, undefined, false],
    ["Chat agent", { DURE_AGENT_ID: "agent-caller" }, true, true, false],
    ["terminal agent", { HMUX_SESSION_ID: "session-caller", HMUX_WORKSPACE_ID: "workspace-caller" }, true, true, false],
  ])("marks only the %s when the backend offers it", async (_name, environment, input, output, person) => {
    expect(personAtTerminal(environment, { isTTY: input }, { isTTY: output })).toBe(person);
    for (const delivers of [false, true]) {
      const f = sendBackend({ delivers });
      f.backend.profile.expected.capabilities.push(AGENT_PERSON_INPUT_CAPABILITY);
      const result = await withTerminal(input, output, () => sendThroughBackend(agent, "hello", { enter: true }, {
        backend: f.backend, requestBackend: f.requestBackend, environment,
      }));
      expect(result.refusal).toBeUndefined();
      expect(f.writes()).toHaveLength(1);
      for (const request of f.requests) {
        const marked = person && f.writes().includes(request);
        expect(request.inputOrigin).toBe(marked ? "person" : undefined);
        expect(request.requiredCapabilities.includes(AGENT_PERSON_INPUT_CAPABILITY)).toBe(marked);
      }
    }
  });

  it("keeps a terminal send compatible with a backend without the capability", async () => {
    const f = sendBackend({ delivers: true });
    const result = await withTerminal(true, true, () => sendThroughBackend(agent, "hello", { enter: true }, {
      backend: f.backend, requestBackend: f.requestBackend, environment: {},
    }));
    expect(result.refusal).toBeUndefined();
    expect(f.writes()).toHaveLength(1);
    expect(f.writes()[0]).not.toHaveProperty("inputOrigin");
    expect(f.writes()[0].requiredCapabilities).not.toContain(AGENT_PERSON_INPUT_CAPABILITY);
  });

  it("writes the existing person origin in the negotiated transport envelope", () => {
    const operation = "agent_conversation.deliver_input";
    const profile = { id: "local", transport: { kind: "local" }, deadlineMs: 1000,
      expected: { backendId: "backend-1", generation: "local-v1-generation",
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
        capabilities: [operation, AGENT_PERSON_INPUT_CAPABILITY] } };
    const { bytes } = createBackendTransportRequest(profile, { operation, body: {}, inputOrigin: "person",
      requiredCapabilities: [operation, AGENT_PERSON_INPUT_CAPABILITY] });
    expect(JSON.parse(bytes)).toMatchObject({ inputOrigin: "person",
      expected: { requiredCapabilities: [operation, AGENT_PERSON_INPUT_CAPABILITY] } });
  });
});
