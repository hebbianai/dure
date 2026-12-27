import { expect, it, vi } from "vitest";
import { measureSuggestions } from "./qa/provider-suggestion.mjs";

const capability = "agent_spawn.suggest_provider.v1";
const profile = { transport: { kind: "local" }, expected: { capabilities: [capability] } };
const local = async () => ({ profile });

it("times only read-only suggestions without a prompt, plan key or account in the output", async () => {
  const write = vi.fn();
  const request = vi.fn(async (_, { operation, body }) => {
    if (operation === "provider_catalog.read") {
      return { result: { models: [{ value: body.providerId + "-fixture" }] } };
    }
    return { result: { schemaVersion: 1, providerId: body.model?.split("-")[0] ?? "claude",
      model: body.model, providerNotice: { reason: "room", accountName: "private" } } };
  });
  await measureSuggestions({ local, request, write });
  expect(request).toHaveBeenCalledTimes(35);
  const calls = request.mock.calls.map(([, envelope]) => envelope);
  expect(calls.filter(({ operation }) => operation !== "provider_catalog.read")).toEqual(
    [undefined, "claude-fixture", "codex-fixture"].flatMap((model) => Array(11).fill(model)).map((model) => ({
      operation: "agent_spawn.suggest_provider", requiredCapabilities: [capability],
      body: { schemaVersion: 1, ...(model ? { model } : {}) },
    })));
  expect(write.mock.calls).toEqual(["unnamed", "claude_model", "codex_model"].flatMap((scenario) =>
    Array.from({ length: 11 }, (_, sample) => [{ scenario, sample, status: "ok", elapsedMs: expect.any(Number) }])));
});

it("does not start an absent or old backend and never relays provider errors", async () => {
  const request = vi.fn(async () => { throw new Error("private"); });
  const write = vi.fn();
  await measureSuggestions({ local: async () => null, request, write });
  await measureSuggestions({ local: async () => ({ profile: { transport: { kind: "local" } } }), request, write });
  expect(request).not.toHaveBeenCalled();
  await measureSuggestions({ local, request, write });
  expect(write.mock.calls.map(([row]) => row.status)).toEqual(
    ["unsupported", "unsupported", ...Array(11).fill("failed"), "catalog_unavailable", "catalog_unavailable"]);
  expect(JSON.stringify(write.mock.calls)).not.toContain("private");
});

it("labels refusals, partial choices and mismatched named models without overlapping requests", async () => {
  let outstanding = 0;
  const write = vi.fn();
  const request = async (_, { operation, body }) => {
    expect(++outstanding).toBe(1);
    await Promise.resolve();
    outstanding--;
    if (operation === "provider_catalog.read") {
      return { result: { models: [{ value: "private" }] } };
    }
    if (!body.model && !write.mock.calls.length) {
      throw Object.assign(new Error("private"), { details: { code: "agent_spawn_no_provider_room" } });
    }
    return { result: { schemaVersion: 1, providerId: "claude", model: "other",
      providerNotice: { reason: "room", leftOut: [{ accountName: "private" }] } } };
  };
  await measureSuggestions({ local, request, write });
  expect(write.mock.calls.map(([row]) => row.status)).toEqual(
    ["no_room", ...Array(10).fill("partial"), ...Array(22).fill("failed")]);
  expect(JSON.stringify(write.mock.calls)).not.toContain("private");
});
