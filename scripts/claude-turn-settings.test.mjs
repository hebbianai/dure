import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { claudeTurnSettingsProblems, matchesModel } from "./qa/claude-turn-settings.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function resolveAlias(model) {
  if (model === "opus") return "claude-opus-5-6";
  if (model === "sonnet") return "claude-sonnet-5-6";
  return model;
}

function postJson(baseUrl, pathname, body) {
  const url = new URL(pathname, baseUrl);
  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        hostname: url.hostname,
        port: url.port,
        path: url.pathname,
        method: "POST",
        headers: { "content-type": "application/json" },
      },
      (res) => {
        const chunks = [];
        res.on("data", (chunk) => { chunks.push(chunk); });
        res.on("error", reject);
        res.on("end", () => {
          const raw = Buffer.concat(chunks).toString("utf8");
          if (res.statusCode !== 200) {
            reject(new Error(`HTTP ${res.statusCode}: ${raw}`));
            return;
          }
          try {
            if (res.headers["content-type"]?.includes("text/event-stream")) {
              const events = raw.split("\n\n").flatMap((chunk) => {
                const dataLine = chunk.split("\n").find((line) => line.startsWith("data: "));
                return dataLine ? [JSON.parse(dataLine.slice(6))] : [];
              });
              resolve({ contentType: "sse", events });
            } else {
              resolve({ contentType: "json", body: JSON.parse(raw) });
            }
          } catch (error) {
            reject(error);
          }
        });
      },
    );
    req.on("error", reject);
    req.end(JSON.stringify(body));
  });
}

/** A stand-in for the pinned Agent SDK `startup()` used to verify every pass
 * and failure path of `claudeTurnSettingsProblems` without launching Claude. */
function fakeSdkStartup({
  obeysLaunchModel = true,
  obeysLaunchEffort = true,
  obeysBetweenTurns = true,
  obeysMidTurn = true,
  recordsTranscript = true,
  writesSettings = false,
  writesSettingsOnClose = false,
  hasApplyFlagSettings = true,
  sendAuxiliaryTraffic = false,
  transcriptNoise = false,
  observedCalls = null,
} = {}) {
  return async ({ options }) => {
    if (observedCalls) observedCalls.options = options;
    const current = {
      model: obeysLaunchModel ? options.model : "claude-haiku-4-5-20251001",
      effort: obeysLaunchEffort ? options.effort : "medium",
    };
    const configDir = options.env.CLAUDE_CONFIG_DIR;
    const baseUrl = options.env.ANTHROPIC_BASE_URL;
    const transcript = join(configDir, "projects", "demo", "session-1.jsonl");
    let flagCalls = 0;
    let releaseToolStep = null;
    const toolStepReleased = new Promise((resolve) => { releaseToolStep = resolve; });

    const mutateSettings = () => {
      writeFileSync(join(configDir, "settings.json"), JSON.stringify({ model: current.model }));
    };

    return {
      close() {
        releaseToolStep?.();
      },
      query(input) {
        const queryObj = {
          close() {
            releaseToolStep?.();
            if (writesSettingsOnClose) mutateSettings();
          },
          async [Symbol.asyncDispose]() {
            releaseToolStep?.();
            if (writesSettingsOnClose) mutateSettings();
          },
          async *[Symbol.asyncIterator]() {
            for await (const _prompt of input) {
              while (true) {
                if (sendAuxiliaryTraffic) {
                  const countRes = await postJson(baseUrl, "/v1/messages/count_tokens", {
                    model: "claude-haiku-4-5-20251001",
                    messages: [{ role: "user", content: "count" }],
                  });
                  expect(countRes).toEqual({ contentType: "json", body: { input_tokens: 1 } });
                  const auxRes = await postJson(baseUrl, "/v1/messages", {
                    model: "claude-haiku-4-5-20251001",
                    stream: false,
                    messages: [{ role: "user", content: "title" }],
                  });
                  expect(auxRes.contentType).toBe("json");
                }
                const resolvedModel = resolveAlias(current.model);
                const { events } = await postJson(baseUrl, "/v1/messages", {
                  model: resolvedModel,
                  stream: true,
                  tools: [{ name: "Bash", input_schema: { type: "object" } }],
                  output_config: { effort: current.effort },
                });
                const start = events.find((event) => event.type === "message_start");
                const stop = events.find((event) => event.type === "message_delta");
                const blocks = events
                  .filter((event) => event.type === "content_block_start")
                  .map((event) => event.content_block);
                const messageId = start.message.id;
                if (recordsTranscript) {
                  mkdirSync(join(configDir, "projects", "demo"), { recursive: true });
                  appendFileSync(
                    transcript,
                    `${JSON.stringify({
                      type: "assistant",
                      isSidechain: false,
                      requestedModel: resolvedModel,
                      effort: current.effort,
                      message: { id: messageId, model: resolvedModel },
                    })}\n`,
                  );
                  if (transcriptNoise) {
                    // Appended after the valid record so the reverse scan hits
                    // and skips sidechain, API-error, and synthetic rows first.
                    for (const noise of [
                      {
                        type: "assistant",
                        isSidechain: true,
                        requestedModel: "claude-haiku-4-5-20251001",
                        effort: "low",
                        message: { id: messageId, model: "claude-haiku-4-5-20251001" },
                      },
                      {
                        type: "assistant",
                        isApiErrorMessage: true,
                        requestedModel: "claude-haiku-4-5-20251001",
                        effort: "low",
                        message: { id: messageId, model: "claude-haiku-4-5-20251001" },
                      },
                      {
                        type: "assistant",
                        isSidechain: false,
                        requestedModel: "claude-haiku-4-5-20251001",
                        effort: "low",
                        message: { id: messageId, model: "<synthetic>" },
                      },
                    ]) {
                      appendFileSync(transcript, `${JSON.stringify(noise)}\n`);
                    }
                  }
                }
                yield {
                  type: "assistant",
                  session_id: "session-1",
                  parent_tool_use_id: null,
                  message: { id: messageId, model: resolvedModel, content: blocks },
                };
                if (stop?.delta?.stop_reason !== "tool_use") break;
                // Deterministic barrier mirroring the real sentinel-gated Bash tool:
                // step 2 runs only after the mid-turn applyFlagSettings call settles.
                await toolStepReleased;
              }
              yield { type: "result", subtype: "success", session_id: "session-1", is_error: false };
            }
          },
        };
        if (hasApplyFlagSettings) {
          queryObj.applyFlagSettings = async (settings) => {
            flagCalls += 1;
            if (observedCalls) observedCalls.flagSettings.push(settings);
            const allow = flagCalls === 1 ? obeysBetweenTurns : obeysMidTurn;
            if (allow) {
              if (settings.model) current.model = settings.model;
              if (settings.effortLevel) current.effort = settings.effortLevel;
            }
            if (writesSettings) mutateSettings();
            if (flagCalls === 2) releaseToolStep?.();
          };
        }
        return queryObj;
      },
    };
  };
}

function makeRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-claude-turn-settings-"));
  roots.push(root);
  return root;
}

describe("the check of a real Claude Code's in-place turn settings (#2718)", () => {
  it("passes when Claude runs launch, between-turns, and mid-turn picks, records them, and leaves settings.json alone", async () => {
    const root = makeRoot();
    const observedCalls = { options: null, flagSettings: [] };
    expect(
      await claudeTurnSettingsProblems("claude", root, {
        transcriptPollMs: 50,
        startup: fakeSdkStartup({
          sendAuxiliaryTraffic: true,
          transcriptNoise: true,
          observedCalls,
        }),
      }),
    ).toEqual([]);
    expect(observedCalls.options).toMatchObject({
      model: "claude-sonnet-4-6",
      effort: "low",
      settingSources: ["user", "project", "local"],
      env: {
        HOME: join(root, "home"),
        TMPDIR: join(root, "tmp"),
        CLAUDE_CONFIG_DIR: join(root, "claude-config"),
      },
    });
    expect(observedCalls.flagSettings).toEqual([
      { model: "opus", effortLevel: "xhigh", ultracode: true },
      { model: "claude-sonnet-4-6", effortLevel: "high", ultracode: false },
    ]);
  });

  it("fails when the first turn falls back to the account model instead of launch settings", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ obeysLaunchModel: false }),
    });
    expect(problems).toEqual([
      "The Chat's first turn asked the model for claude-haiku-4-5-20251001 at low, not claude-sonnet-4-6 at low",
      "The Chat's first turn is recorded in Claude's transcript as claude-haiku-4-5-20251001 at low, not claude-sonnet-4-6 at low",
    ]);
  });

  it("fails when the first turn falls back to the account effort while keeping the launch model", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ obeysLaunchEffort: false }),
    });
    expect(problems).toEqual([
      "The Chat's first turn asked the model for claude-sonnet-4-6 at medium, not claude-sonnet-4-6 at low",
      "The Chat's first turn is recorded in Claude's transcript as claude-sonnet-4-6 at medium, not claude-sonnet-4-6 at low",
    ]);
  });

  it("fails when the SDK Query no longer exposes applyFlagSettings", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ hasApplyFlagSettings: false }),
    });
    expect(problems).toEqual([
      "The pinned Claude SDK Query no longer exposes applyFlagSettings",
    ]);
  });

  it("fails when a between-turns applyFlagSettings pick does not take effect", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ obeysBetweenTurns: false }),
    });
    expect(problems).toEqual([
      "A turn after a between-turns pick asked the model for claude-sonnet-4-6 at low, not opus at xhigh",
      "A turn after a between-turns pick is recorded in Claude's transcript as claude-sonnet-4-6 at low, not opus at xhigh",
    ]);
  });

  it("fails when a mid-turn applyFlagSettings pick does not take effect on the next step", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ obeysMidTurn: false }),
    });
    expect(problems).toEqual([
      "The next step after a mid-turn pick asked the model for claude-opus-5-6 at xhigh, not claude-sonnet-4-6 at high",
      "The next step after a mid-turn pick is recorded in Claude's transcript as claude-opus-5-6 at xhigh, not claude-sonnet-4-6 at high",
    ]);
  });

  it("fails when Claude writes no requestedModel/effort in its transcript", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ recordsTranscript: false }),
    });
    expect(problems).toEqual([
      "The Chat's first turn left no requestedModel/effort in Claude's transcript for msg_turn_settings_1, by which Dure confirms a pick",
      "A turn after a between-turns pick left no requestedModel/effort in Claude's transcript for msg_turn_settings_2, by which Dure confirms a pick",
      "The next step after a mid-turn pick left no requestedModel/effort in Claude's transcript for msg_turn_settings_3, by which Dure confirms a pick",
    ]);
  });

  it("fails when applyFlagSettings modifies the account's settings.json", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ writesSettings: true }),
    });
    expect(problems).toEqual([
      "applyFlagSettings changed the account's settings.json, which a pick for one Chat must leave alone",
    ]);
  });

  it("fails when closing the SDK writes to the account's settings.json on exit", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      transcriptPollMs: 50,
      startup: fakeSdkStartup({ writesSettingsOnClose: true }),
    });
    expect(problems).toEqual([
      "applyFlagSettings changed the account's settings.json, which a pick for one Chat must leave alone",
    ]);
  });

  it("matches Claude aliases, dated releases, and explicit context-window suffixes accurately", () => {
    expect(matchesModel("opus", "claude-opus-5-6")).toBe(true);
    expect(matchesModel("opus", "claude-opus-5-6[1m]")).toBe(true);
    expect(matchesModel("opus", "opus[1m]")).toBe(true);
    expect(matchesModel("opus", "opus[bad")).toBe(false);
    expect(matchesModel("claude-sonnet-4-6", "claude-sonnet-4-6-20260501")).toBe(true);
    expect(matchesModel("claude-sonnet-4-6[1m]", "claude-sonnet-4-6-20260501[1m]")).toBe(true);
    expect(matchesModel("claude-sonnet-4-6", "claude-sonnet-4-6[1m]")).toBe(false);
    expect(matchesModel("claude-sonnet-4-6[1m]", "claude-sonnet-4-6")).toBe(false);
    expect(matchesModel("claude-sonnet-4-6", null)).toBe(false);
  });
});
