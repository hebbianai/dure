import { describe, expect, it } from "vitest";
import {
  beginsWith, idBeginning, nameOrShortId, shortForm, shortId, shortIds,
} from "../cli/lib/short-id.mjs";

const part = "970661a0b1c2d3e4f5a6b7c8d9e0f1a2";
const agent = `agent-${part}`;

describe("IDs as text shows them (#2924)", () => {
  it("shows the first 8 characters of a generated ID's random part, whatever its kind", () => {
    for (const id of [agent, `session-${part}`, `workspace-${part}`, `spawn-${part}`, `runtime-native-${part}`,
      `managed_shell_${part}`, `local-v1-${part}`, part]) {
      expect(shortId(id)).toBe("970661a0");
    }
  });

  it("shows any other ID whole", () => {
    for (const id of ["proj-AQQ6h5bq", "acc-HPHS16RP", "dure-local-shells-v1", "session-1", "agent-live",
      "agent-0123456789abcde", undefined]) {
      expect(shortId(id)).toBe(id);
    }
  });

  it("shows more than 8 characters only where 8 fit two random parts", () => {
    const near = "970661a0ffffffffffffffffffffffff";
    const far = "12345678aaaaaaaaaaaaaaaaaaaaaaaa";
    const show = shortIds([agent, `session-${near}`, far, `session-${part}`]);
    expect(show(agent)).toBe("970661a0b");
    expect(show(`session-${part}`)).toBe("970661a0b");
    expect(show(`session-${near}`)).toBe("970661a0f");
    expect(show(far)).toBe("12345678");
  });

  it("shows no ID as a word typed beside them, so a refused word is never offered back", () => {
    const show = shortIds([agent, `agent-${"12345678".repeat(4)}`], ["970661a0", "agent-1234", "worker"]);
    expect(show(agent)).toBe("970661a0b");
    expect(show(`agent-${"12345678".repeat(4)}`)).toBe("12345678");
  });

  it("tells a beginning as text shows it from a whole ID", () => {
    expect([part.slice(0, 6), part, `agent-${part.slice(0, 7)}`].map(shortForm)).toEqual([true, true, true]);
    expect([agent, "agent-live", "worker", "12345", undefined].map(shortForm)).toEqual([false, false, false, false, false]);
  });

  it("shows a name short only when it is the ID itself", () => {
    expect(nameOrShortId(agent, agent)).toBe("970661a0");
    expect(nameOrShortId("reviewer", agent)).toBe("reviewer");
    expect(nameOrShortId(undefined, undefined)).toBeUndefined();
  });
});

describe("a typed ID beginning (#2924)", () => {
  it("takes 6 or more characters of a random part, with or without its kind", () => {
    expect(idBeginning("970661")).toEqual({ text: "970661", kind: "", part: "970661" });
    expect(idBeginning("agent-970661a0")).toEqual({ text: "agent-970661a0", kind: "agent-", part: "970661a0" });
    expect(idBeginning("runtime-native-970661")?.kind).toBe("runtime-native-");
    for (const text of ["97066", "agent-9706", "roadmap-2924", "lead-remote", "970661/x", "", undefined]) {
      expect(idBeginning(text)).toBeNull();
    }
  });

  it("fits the IDs whose random part, or with a kind the whole ID, starts with it", () => {
    expect(beginsWith(agent, idBeginning("970661"))).toBe(true);
    expect(beginsWith(`session-${part}`, idBeginning("970661a0b1"))).toBe(true);
    expect(beginsWith(agent, idBeginning("agent-970661"))).toBe(true);
    expect(beginsWith(`session-${part}`, idBeginning("agent-970661"))).toBe(false);
    expect(beginsWith(agent, idBeginning("970662"))).toBe(false);
    expect(beginsWith("agent-live", idBeginning("abcdef"))).toBe(false);
    expect(beginsWith(undefined, idBeginning("970661"))).toBe(false);
  });
});
