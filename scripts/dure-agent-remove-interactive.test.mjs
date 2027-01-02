import { afterEach, expect, it, vi } from "vitest";
import { runAgentEndCommand } from "../cli/lib/agent-end-cli.mjs";

const { question, request } = vi.hoisted(() => ({ question: vi.fn(), request: vi.fn() }));
vi.mock("node:readline/promises", () => ({
  createInterface: () => ({ question, on() {}, close() {} }),
}));
vi.mock("../cli/lib/loopback-fetch.mjs", () => ({ loopbackFetch: request }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

it.each(["n", "y"])("asks once, names only Chats with unsent work and binds the answer (%s) to each preview", async (answer) => {
  vi.stubGlobal("process", Object.create(process, {
    stdin: { value: { isTTY: true } },
    stdout: { value: { isTTY: true, write: vi.fn() } },
  }));
  const requests = [];
  const preview = (agentId) => ({ source: "app", agentId, queued: agentId === "worker" ? 2 : 0, draft: false });
  request.mockImplementation(async (url, init) => {
    const body = JSON.parse(init.body);
    requests.push([new URL(url).pathname, body]);
    const { agentId } = body;
    const result = body.confirm ? { removed: { agentIds: [agentId] } } : { preview: preview(agentId) };
    return Response.json({ ok: true, ...result, agent: { id: agentId }, unsent: { queued: preview(agentId).queued, draft: false } });
  });
  question.mockResolvedValue(answer);
  const run = runAgentEndCommand("remove", ["worker", "other"], {
    loadServer: () => ({ port: 1, token: "test", capabilities: ["hmux.stop.preview_v1"] }),
    fail(message) { throw new Error(message); },
  });
  if (answer === "n") await expect(run).rejects.toThrow("Nothing was stopped or removed");
  else await run;
  expect(question).toHaveBeenCalledOnce();
  expect(question.mock.calls[0][0]).toContain("worker: You’ll lose 2 unsent messages. Copy anything you need first.");
  expect(question.mock.calls[0][0]).not.toContain("other:");
  const ids = ["worker", "other"];
  expect(requests).toEqual([
    ...ids.map((agentId) => ["/hmux/stop/preview", { agentId }]),
    ...(answer === "n" ? [] : ids.map((agentId) => ["/hmux/stop", { agentId, confirm: true, expected: preview(agentId) }])),
  ]);
});
