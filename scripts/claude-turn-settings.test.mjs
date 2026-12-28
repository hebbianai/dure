import { mkdirSync, mkdtempSync, appendFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { claudeTurnSettingsProblems } from "./qa/claude-turn-settings.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function resolveAlias(model) {
  if (model === "opus") return "claude-opus-5-6";
  if (model === "sonnet") return "claude-sonnet-5-6";
  return model;
}

function postMessages(baseUrl, body) {
  const url = new URL("/v1/messages", baseUrl);
  return new Promise((resolve, reject) => {
    const req = http.request(
      { hostname: url.hostname, port: url.port, path: url.pathname, method: "POST", headers: { "content-type": "application/json" } },
      (res) => {
        let raw = "";
        res.on("data", (chunk) => { raw += chunk; });
        res.on("end", () => {
          const events = raw.split("\n\n").flatMap((chunk) => {
            const dataLine = chunk.split("\n").find((line) => line.startsWith("data: "));
            return dataLine ? [JSON.parse(dataLine.slice(6))] : [];
          });
          resolve(events);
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
  obeysBetweenTurns = true,
  obeysMidTurn = true,
  recordsTranscript = true,
  writesSettings = false,
} = {}) {
  return async ({ options }) => {
    const current = { model: options.model, effort: options.effort };
    const configDir = options.env.CLAUDE_CONFIG_DIR;
    const baseUrl = options.env.ANTHROPIC_BASE_URL;
    const transcript = join(configDir, "projects", "demo", "session-1.jsonl");
    let flagCalls = 0;

    return {
      query(input) {
        const queryObj = {
          async applyFlagSettings(settings) {
            flagCalls += 1;
            const allow = flagCalls === 1 ? obeysBetweenTurns : obeysMidTurn;
            if (allow) {
              if (settings.model) current.model = settings.model;
              if (settings.effortLevel) current.effort = settings.effortLevel;
            }
            if (writesSettings) {
              writeFileSync(join(configDir, "settings.json"), JSON.stringify({ model: current.model }));
            }
          },
          close() {},
          async *[Symbol.asyncIterator]() {
            for await (const _prompt of input) {
              while (true) {
                const resolvedModel = resolveAlias(current.model);
                const events = await postMessages(baseUrl, {
                  model: resolvedModel,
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
                }
                yield {
                  type: "assistant",
                  session_id: "session-1",
                  parent_tool_use_id: null,
                  message: { id: messageId, model: resolvedModel, content: blocks },
                };
                if (stop?.delta?.stop_reason !== "tool_use") break;
                // Yield one tick so the mid-turn applyFlagSettings runs before step 2.
                await new Promise((resolve) => setTimeout(resolve, 10));
              }
              yield { type: "result", subtype: "success", session_id: "session-1", is_error: false };
            }
          },
        };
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
    expect(
      await claudeTurnSettingsProblems("claude", makeRoot(), { startup: fakeSdkStartup() }),
    ).toEqual([]);
  });

  it("fails when a between-turns applyFlagSettings pick does not take effect", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      startup: fakeSdkStartup({ obeysBetweenTurns: false }),
    });
    expect(problems).toEqual([
      "A turn after a between-turns pick asked the model for claude-sonnet-4-6 at low, not opus at xhigh",
      "A turn after a between-turns pick is recorded in Claude's transcript as claude-sonnet-4-6 at low, not opus at xhigh",
    ]);
  });

  it("fails when a mid-turn applyFlagSettings pick does not take effect on the next step", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      startup: fakeSdkStartup({ obeysMidTurn: false }),
    });
    expect(problems).toEqual([
      "The next step after a mid-turn pick asked the model for claude-opus-5-6 at xhigh, not claude-sonnet-4-6 at high",
      "The next step after a mid-turn pick is recorded in Claude's transcript as claude-opus-5-6 at xhigh, not claude-sonnet-4-6 at high",
    ]);
  });

  it("fails when Claude writes no requestedModel/effort in its transcript", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      startup: fakeSdkStartup({ recordsTranscript: false }),
    });
    expect(problems).toHaveLength(3);
    expect(problems.every((line) => line.includes("left no requestedModel/effort in Claude's transcript"))).toBe(true);
  });

  it("fails when applyFlagSettings modifies the account's settings.json", async () => {
    const problems = await claudeTurnSettingsProblems("claude", makeRoot(), {
      startup: fakeSdkStartup({ writesSettings: true }),
    });
    expect(problems).toEqual([
      "applyFlagSettings changed the account's settings.json, which a pick for one Chat must leave alone",
    ]);
  });
});
