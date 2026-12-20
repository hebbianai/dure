import { describe, expect, test } from "vitest";
import { replyClaudeLimit } from "./claude-messages-reply.mjs";

describe("replyClaudeLimit", () => {
  test("answers as a weekly limit that resets when asked", () => {
    const sent = {};
    const response = {
      writeHead: (status, headers) => Object.assign(sent, { status, headers }),
      end: (body) => Object.assign(sent, { body: JSON.parse(body) }),
    };
    const now = Math.floor(Date.now() / 1000);
    replyClaudeLimit(response, 60);
    expect(sent.status).toBe(429);
    expect(sent.headers).toMatchObject({ "anthropic-ratelimit-unified-status": "rejected",
      "anthropic-ratelimit-unified-representative-claim": "seven_day" });
    expect(Number(sent.headers["anthropic-ratelimit-unified-reset"]) - now).toBeGreaterThanOrEqual(60);
    expect(Number(sent.headers["anthropic-ratelimit-unified-reset"]) - now).toBeLessThanOrEqual(61);
    expect(sent.body.error.type).toBe("rate_limit_error");
  });
});
