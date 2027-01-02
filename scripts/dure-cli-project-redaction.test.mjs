import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Readable } from "node:stream";
import { describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { privateFinding } from "../cli/lib/contracts/start-place.mjs";
import {
  extractProjectsRedactArgs,
  runProjectRedactionCommand,
} from "../cli/lib/project-redaction-client.mjs";
import {
  applyRedaction,
  assertLocalRedactionBackend,
  chunkTextForRedaction,
  findKeyBlockHeader,
  LOCAL_REDACTION_ONLY_MESSAGE,
  PROJECT_REDACTION_CAPABILITY,
  redactCliOutput,
} from "../cli/lib/redaction-apply.mjs";
import { PROJECTS_COMMANDS } from "../cli/lib/projects-commands-help.mjs";
import { runRedactCommand } from "../cli/lib/redact-command.mjs";
import { parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { runsUsage } from "../cli/lib/runs-usage.mjs";

const CLI_PATH = resolve("cli/dure.mjs");

const BACKEND_PROFILE = {
  id: "local",
  transport: { kind: "local" },
  expected: {
    capabilities: [PROJECT_REDACTION_CAPABILITY, "projects.list", "projects.resolve"],
  },
};

const SSH_PROFILE = {
  id: "remote-box",
  transport: { kind: "ssh" },
  expected: {
    capabilities: [PROJECT_REDACTION_CAPABILITY, "projects.list", "projects.resolve"],
  },
};

const BACKEND_INFO = {
  backendId: "backend-1",
  generation: "gen-1",
  protocol: { major: 1, minor: 0 },
  capabilities: [PROJECT_REDACTION_CAPABILITY, "projects.list", "projects.resolve"],
};

const PROJECTS_LIST_RESULT = {
  schemaVersion: 1,
  complete: true,
  projects: [
    {
      id: "proj-a",
      displayName: "Alpha",
      rootId: `root_${"a".repeat(32)}`,
      repositoryId: `repo_${"b".repeat(32)}`,
    },
  ],
};

const ZERO_COUNTS = {
  homePath: 0,
  email: 0,
  login: 0,
  privateHost: 0,
  secret: 0,
  projectPattern: 0,
};

const capture = () => {
  let out = "";
  let err = "";
  return {
    stdout: { write: (chunk) => { out += String(chunk); } },
    stderr: { write: (chunk) => { err += String(chunk); } },
    get out() { return out; },
    get err() { return err; },
  };
};

const streamOf = (text, isTTY = false) => {
  const stream = Readable.from([Buffer.from(text, "utf8")]);
  stream.isTTY = isTTY;
  return stream;
};

describe("dure projects redact", () => {
  it("is registered in PROJECTS_COMMANDS help table", () => {
    expect(PROJECTS_COMMANDS.rows.some((row) => row.name === "redact")).toBe(true);
  });

  it("allows an agent to add a pattern with a caller claim and refuses remove/clear", async () => {
    const sent = [];
    const requestBackend = async (_profile, request) => {
      if (request.operation === "projects.list") {
        return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
      }
      sent.push(request);
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          configured: true,
          builtins: ["home_path", "email", "login", "private_host", "secret"],
          profile: {
            schemaVersion: 1,
            projectId: "proj-a",
            updatedAtMs: 1_700_000_000_000,
            patterns: [
              {
                name: "corp",
                kind: "wildcard",
                pattern: "*.corp.internal",
                caseSensitive: false,
                addedBy: "agent",
              },
            ],
          },
        },
      };
    };

    const agentEnv = { DURE_AGENT_ID: "agent-0123456789abcdef0123456789abcdef" };
    const ioAdd = capture();
    const addCode = await runProjectRedactionCommand(
      ["add-pattern", "proj-a", "corp", "--wildcard", "*.corp.internal"],
      {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        environment: agentEnv,
        stdout: ioAdd.stdout,
        stderr: ioAdd.stderr,
      },
    );
    expect(addCode).toBe(0);
    expect(sent).toHaveLength(1);
    expect(sent[0].operation).toBe("project_redaction.update");
    expect(sent[0].body.caller).toEqual({ agentId: "agent-0123456789abcdef0123456789abcdef" });
    expect(ioAdd.out).toContain("added by agent");

    for (const args of [["remove", "proj-a", "corp"], ["clear", "proj-a"]]) {
      const io = capture();
      const code = await runProjectRedactionCommand(args, {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        environment: agentEnv,
        stdout: io.stdout,
        stderr: io.stderr,
      });
      expect(code).toBe(2);
      expect(io.err).toContain("project_redaction_person_only");
      expect(io.out).toBe("");
    }
  });

  it("allows a person in a plain Dure terminal pane to remove and clear rules", async () => {
    const sent = [];
    const requestBackend = async (_profile, request) => {
      if (request.operation === "projects.list") {
        return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
      }
      sent.push(request);
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          configured: false,
          removed: true,
          cleared: true,
          builtins: ["home_path", "email", "login", "private_host", "secret"],
          profile: null,
        },
      };
    };

    const plainTerminalEnv = { HMUX_SESSION_ID: "sess-plain-shell" };
    const identifyPlainTerminal = async () => ({ source: "session", agents: [] });

    const ioRemove = capture();
    expect(
      await runProjectRedactionCommand(["remove", "proj-a", "corp"], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        identifyCaller: identifyPlainTerminal,
        environment: plainTerminalEnv,
        stdout: ioRemove.stdout,
        stderr: ioRemove.stderr,
      }),
    ).toBe(0);
    expect(sent[0].body.caller).toBeUndefined();

    const ioClear = capture();
    expect(
      await runProjectRedactionCommand(["clear", "proj-a"], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        identifyCaller: identifyPlainTerminal,
        environment: plainTerminalEnv,
        stdout: ioClear.stdout,
        stderr: ioClear.stderr,
      }),
    ).toBe(0);
    expect(sent[1].body.caller).toBeUndefined();
  });

  it("shows addedBy for person, agent, and older profiles without addedBy", async () => {
    const io = capture();
    const requestBackend = async (_profile, request) => {
      if (request.operation === "projects.list") {
        return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
      }
      expect(request.operation).toBe("project_redaction.get");
      expect(request.body).toEqual({ schemaVersion: 1, projectId: "proj-a" });
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          configured: true,
          builtins: ["home_path", "email", "login", "private_host", "secret"],
          profile: {
            schemaVersion: 1,
            projectId: "proj-a",
            updatedAtMs: 1_700_000_000_000,
            patterns: [
              {
                name: "corp-host",
                kind: "wildcard",
                pattern: "*.corp.internal",
                caseSensitive: false,
                addedBy: "person",
              },
              {
                name: "client-code",
                kind: "literal",
                pattern: "Project Falcon",
                caseSensitive: true,
                addedBy: "agent",
              },
              {
                name: "legacy-rule",
                kind: "literal",
                pattern: "Legacy Token",
                caseSensitive: true,
              },
            ],
          },
        },
      };
    };

    const code = await runProjectRedactionCommand(["show", "Alpha"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend,
      environment: { DURE_AGENT_ID: "agent-0123456789abcdef0123456789abcdef" },
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    expect(io.out).toContain("corp-host\twildcard\tignore-case\tadded by person\t*.corp.internal");
    expect(io.out).toContain("client-code\tliteral\tcase-sensitive\tadded by agent\tProject Falcon");
    expect(io.out).toContain("legacy-rule\tliteral\tcase-sensitive\tadded by unknown\tLegacy Token");
  });

  it("reports a clear message on older backends lacking project_redaction.v1", async () => {
    const io = capture();
    const olderProfile = {
      id: "older",
      transport: { kind: "ssh" },
      expected: { capabilities: ["projects.list"] },
    };
    let rpcCalled = false;
    const code = await runProjectRedactionCommand(["show", "proj-a"], {
      resolveBackend: async () => ({ profile: olderProfile }),
      requestBackend: async () => {
        rpcCalled = true;
        return { backend: { ...BACKEND_INFO, capabilities: ["projects.list"] }, result: {} };
      },
      environment: {},
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(2);
    expect(rpcCalled).toBe(false);
    expect(io.err).toContain("backend_capability_unsupported");
    expect(io.err).toContain("manage a project redaction profile");
  });

  it("extracts leading flags before redact and does not treat --literal=-h as help", async () => {
    expect(extractProjectsRedactArgs(["--backend", "prod", "--json", "redact", "show", "proj-a"]))
      .toEqual(["--backend", "prod", "--json", "show", "proj-a"]);
    expect(extractProjectsRedactArgs(["list"])).toBeNull();

    const sent = [];
    const io = capture();
    const code = await runProjectRedactionCommand(
      ["add-pattern", "proj-a", "dash-flag", "--literal=-h"],
      {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend: async (_profile, request) => {
          if (request.operation === "projects.list") {
            return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
          }
          sent.push(request.body);
          return {
            backend: BACKEND_INFO,
            result: {
              schemaVersion: 1,
              projectId: "proj-a",
              configured: true,
              builtins: ["home_path", "email", "login", "private_host", "secret"],
              profile: {
                schemaVersion: 1,
                projectId: "proj-a",
                updatedAtMs: 1_700_000_000_000,
                patterns: [],
              },
            },
          };
        },
        environment: {},
        stdout: io.stdout,
        stderr: io.stderr,
      },
    );
    expect(code).toBe(0);
    expect(sent[0].action.pattern).toBe("-h");
  });

  it("refuses stray pattern flags on show, remove, and clear", async () => {
    const requestBackend = async () => ({
      backend: BACKEND_INFO,
      result: PROJECTS_LIST_RESULT,
    });
    for (const args of [
      ["show", "proj-a", "--literal", "abc"],
      ["remove", "proj-a", "corp", "--wildcard", "*.corp"],
      ["clear", "proj-a", "--replacement", "x"],
    ]) {
      const io = capture();
      const code = await runProjectRedactionCommand(args, {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        environment: {},
        stdout: io.stdout,
        stderr: io.stderr,
      });
      expect(code).toBe(2);
      expect(io.err).toContain("takes no pattern options");
    }
  });
});

describe("dure redact and chunking", () => {
  it("resolves project from cwd and redacts piped stdin as a clean filter", async () => {
    const io = capture();
    const calls = [];
    const requestBackend = async (_profile, request) => {
      calls.push(request);
      if (request.operation === "projects.resolve") {
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            project: PROJECTS_LIST_RESULT.projects[0],
            root: "/tmp/proj-a",
          },
        };
      }
      expect(request.operation).toBe("project_redaction.apply");
      expect(request.body.projectId).toBe("proj-a");
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          text: request.body.text.replace("db.corp.internal", "[redacted:corp-host]"),
          redactedCount: 1,
          counts: { ...ZERO_COUNTS, projectPattern: 1 },
          rules: ["corp-host"],
        },
      };
    };

    const code = await runRedactCommand([], {
      resolveBackend: async (opts) => {
        expect(opts).toEqual({ backendSpecified: true, backend: "local" });
        return { profile: BACKEND_PROFILE };
      },
      requestBackend,
      cwd: "/tmp/proj-a/sub",
      stdin: streamOf("connect db.corp.internal\n"),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    expect(io.out).toBe("connect [redacted:corp-host]\n");
    expect(io.err).toBe("");
    expect(calls.map((c) => c.operation)).toEqual(["projects.resolve", "project_redaction.apply"]);
  });

  it("warns on stderr when cwd is unregistered, silences with --no-project, and refuses unknown --project", async () => {
    const requestBackend = async (_profile, request) => {
      if (request.operation === "projects.resolve") {
        return { backend: BACKEND_INFO, result: { schemaVersion: 1, project: null } };
      }
      if (request.operation === "projects.list") {
        return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
      }
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          text: request.body.text,
          redactedCount: 0,
          counts: ZERO_COUNTS,
          rules: [],
        },
      };
    };

    const ioWarn = capture();
    expect(
      await runRedactCommand(["--", "hello"], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        cwd: "/tmp/unregistered-worktree",
        stdin: streamOf("", true),
        stdout: ioWarn.stdout,
        stderr: ioWarn.stderr,
      }),
    ).toBe(0);
    expect(ioWarn.out).toBe("hello");
    expect(ioWarn.err).toContain("no registered project matches this directory");

    const ioSilent = capture();
    expect(
      await runRedactCommand(["--no-project", "--", "hello"], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        cwd: "/tmp/unregistered-worktree",
        stdin: streamOf("", true),
        stdout: ioSilent.stdout,
        stderr: ioSilent.stderr,
      }),
    ).toBe(0);
    expect(ioSilent.out).toBe("hello");
    expect(ioSilent.err).toBe("");

    const ioBadProj = capture();
    expect(
      await runRedactCommand(["--project", "unknown-slug", "--", "hello"], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        requestBackend,
        stdin: streamOf("", true),
        stdout: ioBadProj.stdout,
        stderr: ioBadProj.stderr,
      }),
    ).toBe(2);
    expect(ioBadProj.out).toBe("");
    expect(ioBadProj.err).toContain("backend_project_not_found");
  });

  it("refuses to send text to an SSH backend on dure redact, applyRedaction, and redactCliOutput", async () => {
    let rpcCalled = false;
    const requestBackend = async () => {
      rpcCalled = true;
      return { backend: BACKEND_INFO, result: {} };
    };

    const io = capture();
    const code = await runRedactCommand(["--backend", "remote-box", "--", "secret"], {
      resolveBackend: async () => ({ profile: SSH_PROFILE }),
      requestBackend,
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(2);
    expect(io.out).toBe("");
    expect(io.err).toContain(LOCAL_REDACTION_ONLY_MESSAGE);
    expect(rpcCalled).toBe(false);

    const applied = await applyRedaction({
      text: "secret",
      backend: { profile: SSH_PROFILE },
      requestBackend,
    });
    expect(applied.ok).toBe(false);
    expect(applied.error.message).toContain(LOCAL_REDACTION_ONLY_MESSAGE);
    expect(rpcCalled).toBe(false);

    expect(() =>
      assertLocalRedactionBackend({ profile: SSH_PROFILE }, (msg) => { throw new Error(msg); }),
    ).toThrow(LOCAL_REDACTION_ONLY_MESSAGE);

    await expect(
      redactCliOutput("secret", {
        projectId: "proj-a",
        backend: { profile: SSH_PROFILE },
        requestBackend,
        fail: (msg) => { throw new Error(msg); },
      }),
    ).rejects.toThrow(LOCAL_REDACTION_ONLY_MESSAGE);
    expect(rpcCalled).toBe(false);
  });

  it("supports --no-project and --json structured output", async () => {
    const io = capture();
    const requestBackend = async (_profile, request) => {
      expect(request.operation).toBe("project_redaction.apply");
      expect(request.body.projectId).toBeUndefined();
      return {
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          text: "path [redacted:home-path]",
          redactedCount: 1,
          counts: { ...ZERO_COUNTS, homePath: 1 },
          rules: [],
        },
      };
    };

    const code = await runRedactCommand(["--no-project", "--json", "--", "path", "/Users/lunar/x"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend,
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    const parsed = JSON.parse(io.out);
    expect(parsed.kind).toBe("dure.redact");
    expect(parsed.ok).toBe(true);
    expect(parsed.text).toBe("path [redacted:home-path]");
    expect(parsed.counts.homePath).toBe(1);
  });

  it("chunks large inputs on line boundaries under 48 KiB and aggregates counts and rules", async () => {
    const line = `${"a".repeat(2000)} corp-secret\n`;
    const big = line.repeat(40); // ~80 KiB > 48 KiB chunk threshold
    const chunks = chunkTextForRedaction(big);
    expect(chunks.length).toBeGreaterThan(1);
    expect(chunks.join("")).toBe(big);
    for (const chunk of chunks) {
      expect(chunk.endsWith("\n")).toBe(true);
      expect(Buffer.byteLength(JSON.stringify(chunk), "utf8")).toBeLessThanOrEqual(48 * 1024);
    }

    const applied = await applyRedaction({
      text: big,
      projectId: "proj-a",
      backend: { profile: BACKEND_PROFILE },
      requestBackend: async (_profile, request) => {
        const matches = request.body.text.match(/corp-secret/g) ?? [];
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-a",
            text: request.body.text.replaceAll("corp-secret", "[redacted:corp]"),
            redactedCount: matches.length,
            counts: { ...ZERO_COUNTS, projectPattern: matches.length },
            rules: matches.length ? ["corp"] : [],
          },
        };
      },
    });
    expect(applied.ok).toBe(true);
    expect(applied.redactedCount).toBe(40);
    expect(applied.counts.projectPattern).toBe(40);
    expect(applied.rules).toEqual(["corp"]);
    expect(applied.text).not.toContain("corp-secret");
  });

  it("raw-text border check catches a cross-border secret even when an earlier rule altered the left chunk", async () => {
    // Left chunk ends with an email + PASSWORD= prefix that gets altered if
    // redacted alone; the full secret spans the chunk boundary into chunk 2.
    const input = "intro\nPASSWORD=dev@corp.example\nSECOND_HALF_SECRET\ntail\n";
    const mockRedact = (chunk) => {
      // Simulate backend: full cross-border value wins over partial left match.
      if (chunk.includes("PASSWORD=dev@corp.example\nSECOND_HALF_SECRET")) {
        return {
          text: chunk.replace("PASSWORD=dev@corp.example\nSECOND_HALF_SECRET", "PASSWORD=[redacted]"),
          counts: { ...ZERO_COUNTS, secret: 1 },
          redactedCount: 1,
          rules: [],
        };
      }
      if (chunk.includes("PASSWORD=dev@corp.example")) {
        return {
          text: chunk.replace("PASSWORD=dev@corp.example", "PASSWORD=[redacted:email]"),
          counts: { ...ZERO_COUNTS, email: 1 },
          redactedCount: 1,
          rules: [],
        };
      }
      return { text: chunk, counts: ZERO_COUNTS, redactedCount: 0, rules: [] };
    };

    const chunks = chunkTextForRedaction(input, 42);
    expect(chunks.length).toBeGreaterThan(1);
    expect(chunks[0]).toContain("PASSWORD=dev@corp.example");
    expect(chunks[1]).toContain("SECOND_HALF_SECRET");

    const applied = await applyRedaction({
      text: input,
      projectId: "proj-a",
      backend: { profile: BACKEND_PROFILE },
      maxChunkJsonBytes: 42,
      borderSideBytes: 64,
      requestBackend: async (_profile, request) => ({
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          ...mockRedact(request.body.text),
        },
      }),
    });
    expect(applied.ok).toBe(true);
    expect(applied.text).toBe("intro\nPASSWORD=[redacted]\ntail\n");
    expect(applied.text).not.toContain("SECOND_HALF_SECRET");
    expect(applied.text).not.toContain("dev@corp.example");
  });

  it("handles PGP PRIVATE KEY BLOCK intact and splits oversized key blocks without leaking their tail", async () => {
    expect(findKeyBlockHeader("-----BEGIN PGP PRIVATE KEY BLOCK-----\n")?.header).toBe(
      "-----BEGIN PGP PRIVATE KEY BLOCK-----",
    );
    expect(findKeyBlockHeader("-----BEGIN CERTIFICATE-----\n")).toBeNull();

    // PGP block that fits inside maxChunkJsonBytes stays in one chunk.
    const smallPgp = "pad\n".repeat(10)
      + "-----BEGIN PGP PRIVATE KEY BLOCK-----\nLINE1\nLINE2\n-----END PGP PRIVATE KEY BLOCK-----\n";
    const smallChunks = chunkTextForRedaction(smallPgp, 120);
    expect(
      smallChunks.some(
        (c) =>
          c.includes("-----BEGIN PGP PRIVATE KEY BLOCK-----") &&
          c.includes("-----END PGP PRIVATE KEY BLOCK-----"),
      ),
    ).toBe(true);

    // Oversized PGP block (> maxChunkJsonBytes) is split across multiple
    // chunks with continuation headers so the backend redacts every part and
    // emits one `[redacted]` marker, while preserving surrounding text and
    // redacting secrets after `-----END ...-----`.
    const bigBody = `${"K".repeat(30)}\n`.repeat(6);
    const bigPgp =
      `before\n-----BEGIN PGP PRIVATE KEY BLOCK-----\n${bigBody}-----END PGP PRIVATE KEY BLOCK-----\nafter db.corp.internal\n`;

    const backendKeyBlockRedact = (chunk) => {
      let text = chunk;
      let secret = 0;
      let projectPattern = 0;
      const rules = [];
      for (;;) {
        const hdr = findKeyBlockHeader(text);
        if (!hdr) break;
        const endIdx = text.indexOf("-----END ", hdr.end);
        const closeIdx = endIdx === -1 ? -1 : text.indexOf("-----", endIdx + 9);
        const stop = closeIdx === -1 ? text.length : closeIdx + 5;
        text = `${text.slice(0, hdr.start)}[redacted]${text.slice(stop)}`;
        secret += 1;
      }
      if (text.includes("db.corp.internal")) {
        text = text.replaceAll("db.corp.internal", "[redacted:corp]");
        projectPattern += 1;
        rules.push("corp");
      }
      return {
        text,
        redactedCount: secret + projectPattern,
        counts: { ...ZERO_COUNTS, secret, projectPattern },
        rules,
      };
    };

    const applied = await applyRedaction({
      text: bigPgp,
      projectId: "proj-a",
      backend: { profile: BACKEND_PROFILE },
      maxChunkJsonBytes: 110,
      requestBackend: async (_profile, request) => ({
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          projectId: "proj-a",
          ...backendKeyBlockRedact(request.body.text),
        },
      }),
    });
    expect(applied.ok).toBe(true);
    expect(applied.text).toBe("before\n[redacted]\nafter [redacted:corp]\n");
    expect(applied.text).not.toContain("KKKKK");
    expect(applied.text).not.toContain("END PGP");
  });

  it("fails closed on projects.resolve backend errors and invalid UTF-8 files", async () => {
    const io = capture();
    const code = await runRedactCommand(["--", "secret-text"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend: async () => {
        throw new Error("socket timeout");
      },
      cwd: "/tmp/proj-a",
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(2);
    expect(io.out).toBe("");
    expect(io.err).toContain("socket timeout");

    const dir = mkdtempSync(join(tmpdir(), "dure-redact-bin-"));
    try {
      const binFile = join(dir, "bad.bin");
      writeFileSync(binFile, Buffer.from([0xff, 0xfe, 0x00, 0x01]));
      const ioBin = capture();
      const binCode = await runRedactCommand(["--no-project", "--file", binFile], {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        stdin: streamOf("", true),
        stdout: ioBin.stdout,
        stderr: ioBin.stderr,
      });
      expect(binCode).toBe(2);
      expect(ioBin.err).toContain("not valid UTF-8");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("redactCliOutput resolves projectPath, refuses unknown/unregistered targets without cwd fallback, and defaults to local backend", async () => {
    const sent = [];
    const resolveCalls = [];
    const out = await redactCliOutput("db.corp.internal", {
      projectPath: "/srv/proj-a",
      projectName: "OldName",
      resolveBackend: async (o) => {
        resolveCalls.push(o);
        return { profile: BACKEND_PROFILE };
      },
      requestBackend: async (_profile, request) => {
        sent.push(request);
        if (request.operation === "projects.resolve") {
          return {
            backend: BACKEND_INFO,
            result: { schemaVersion: 1, project: { id: "proj-a" }, root: "/srv/proj-a" },
          };
        }
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-a",
            text: "[redacted:corp]",
            redactedCount: 1,
            counts: { ...ZERO_COUNTS, projectPattern: 1 },
            rules: ["corp"],
          },
        };
      },
      fail: (msg) => { throw new Error(msg); },
    });
    expect(out).toBe("[redacted:corp]");
    expect(resolveCalls).toEqual([{ backendSpecified: true, backend: "local" }]);
    expect(sent.map((r) => r.operation)).toEqual(["projects.resolve", "project_redaction.apply"]);
    expect(sent[1].body.projectId).toBe("proj-a");

    // Unknown target project: NEVER falls back to caller's cwd; refuses and names --project.
    const unknownCalls = [];
    await expect(
      redactCliOutput("db.corp.internal", {
        backend: { profile: BACKEND_PROFILE },
        requestBackend: async (_profile, request) => {
          unknownCalls.push(request);
          return { backend: BACKEND_INFO, result: {} };
        },
        fail: (msg) => { throw new Error(msg); },
      }),
    ).rejects.toThrow("--project <id>");
    expect(unknownCalls).toHaveLength(0);

    // Unregistered worktree path outside registered project: refuses and names --project.
    await expect(
      redactCliOutput("db.corp.internal", {
        projectPath: "/tmp/external-worktree",
        backend: { profile: BACKEND_PROFILE },
        requestBackend: async (_profile, request) => {
          if (request.operation === "projects.resolve") {
            return { backend: BACKEND_INFO, result: { schemaVersion: 1, project: null } };
          }
          throw new Error("should not call project_redaction.apply");
        },
        fail: (msg) => { throw new Error(msg); },
      }),
    ).rejects.toThrow("--project <id>");

    // Explicit --project ID overrides unknown target and succeeds.
    const explicitOut = await redactCliOutput("db.corp.internal", {
      opts: { project: "Alpha" },
      backend: { profile: BACKEND_PROFILE },
      requestBackend: async (_profile, request) => {
        if (request.operation === "projects.list") {
          return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
        }
        expect(request.body.projectId).toBe("proj-a");
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-a",
            text: "[redacted:corp]",
            redactedCount: 1,
            counts: { ...ZERO_COUNTS, projectPattern: 1 },
            rules: ["corp"],
          },
        };
      },
      fail: (msg) => { throw new Error(msg); },
    });
    expect(explicitOut).toBe("[redacted:corp]");
  });

  it("surfaces fail-closed project_redaction_unreadable errors", async () => {
    const io = capture();
    const code = await runRedactCommand(["--project", "proj-a", "--", "hello"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend: async (_profile, request) => {
        if (request.operation === "projects.list") {
          return { backend: BACKEND_INFO, result: PROJECTS_LIST_RESULT };
        }
        throw new BackendTransportError("backend_transport_remote_error", {
          details: {
            code: "project_redaction_unreadable",
            remoteMessage: "Could not read the redaction profile for project 'proj-a'.",
          },
        });
      },
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(2);
    expect(io.err).toContain("project_redaction_unreadable");
  });

  it("redacts multi-word 'help ...' text instead of treating it as help", async () => {
    const io = capture();
    const code = await runRedactCommand(["--no-project", "help", "me"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend: async (_profile, request) => ({
        backend: BACKEND_INFO,
        result: {
          schemaVersion: 1,
          text: request.body.text,
          redactedCount: 0,
          counts: ZERO_COUNTS,
          rules: [],
        },
      }),
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    expect(io.out).toBe("help me");
  });
});

describe("cloud finding labels and --redact CLI flags", () => {
  it("formats project_rule cloud findings cleanly", () => {
    expect(privateFinding({ kind: "project_rule", line: 4 }, 0)).toBe(
      "Line 4 has a project redaction match",
    );
    expect(privateFinding({ kind: "project_rule", line: 9 }, 1)).toBe(
      "line 9 a project redaction match",
    );
  });

  it("parses --redact on dure runs show and refuses it elsewhere or with --json", () => {
    expect(parseRunsOptions(["show", "worker", "--redact"]).redact).toBe(true);
    expect(runsUsage({ redact: true }, ["list"])).toContain("--redact goes with dure runs show.");
    expect(runsUsage({ redact: true, json: true }, ["show", "worker"])).toContain(
      "--redact produces redacted text and cannot be combined with --json.",
    );
  });

  it("serves CLI help with readable-patterns and protection-scope notes, and refuses --redact --json", () => {
    const redactHelp = execFileSync(process.execPath, [CLI_PATH, "redact", "--help"], {
      encoding: "utf8",
    });
    expect(redactHelp).toContain("dure redact — redact private details and project patterns");
    expect(redactHelp).toContain("text is never sent to another");

    const projRedactHelp = execFileSync(
      process.execPath,
      [CLI_PATH, "projects", "--backend", "prod", "redact", "--help"],
      { encoding: "utf8" },
    );
    const projRedactHelpNormalized = projRedactHelp.replace(/\s+/g, " ");
    expect(projRedactHelp).toContain("Usage:");
    expect(projRedactHelpNormalized).toContain(
      "Patterns are stored readable and are not for passwords or secrets",
    );
    expect(projRedactHelpNormalized).toContain(
      "This keeps an agent from removing a rule by mistake. It doesn't protect against a program that runs under your own account.",
    );

    for (const args of [
      ["read", "worker", "--redact", "--json"],
      ["transcript", "worker", "--redact", "--json"],
    ]) {
      let failed;
      try {
        execFileSync(process.execPath, [CLI_PATH, ...args], {
          encoding: "utf8",
          stdio: ["ignore", "pipe", "pipe"],
        });
      } catch (error) {
        failed = error;
      }
      expect(failed?.status).toBe(1);
      expect(failed?.stderr).toContain("--redact produces redacted text and cannot be combined with --json");
    }

    // Unsupported commands (such as `dure logs --redact`) must fail closed.
    let logsFailed;
    try {
      execFileSync(process.execPath, [CLI_PATH, "logs", "worker", "--redact"], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      });
    } catch (error) {
      logsFailed = error;
    }
    expect(logsFailed?.status).toBe(2);
    expect(logsFailed?.stderr).toContain("--redact is only supported on");
  });
});
