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
  chunkTextForRedaction,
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

const BACKEND_INFO = {
  backendId: "backend-1",
  generation: "gen-1",
  protocol: { major: 1, minor: 0 },
  capabilities: [PROJECT_REDACTION_CAPABILITY, "projects.list", "projects.resolve"],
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

  it("refuses mutating commands when invoked from an agent session", async () => {
    const io = capture();
    const code = await runProjectRedactionCommand(
      ["add-pattern", "proj-a", "corp", "--wildcard", "*.corp.internal"],
      {
        resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
        environment: { DURE_AGENT_ID: "agent-0123456789abcdef0123456789abcdef" },
        stdout: io.stdout,
        stderr: io.stderr,
      },
    );
    expect(code).toBe(2);
    expect(io.err).toContain("project_redaction_person_only");
    expect(io.out).toBe("");
  });

  it("allows show from an agent session and never reveals secret values", async () => {
    const io = capture();
    const requestBackend = async (_profile, request) => {
      if (request.operation === "projects.list") {
        return {
          backend: BACKEND_INFO,
          result: {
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
          },
        };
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
              },
            ],
            secrets: [
              {
                name: "deploy-key",
                valueLength: 24,
                updatedAtMs: 1_700_000_000_000,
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
    expect(io.out).toContain("corp-host");
    expect(io.out).toContain("*.corp.internal");
    expect(io.out).toContain("deploy-key\t24 bytes");
    expect(io.out).toContain("values hidden");
  });

  it("reads named secrets via --stdin, --env, and --file without accepting argv values", async () => {
    const dir = mkdtempSync(join(tmpdir(), "dure-redact-test-"));
    try {
      const secretFile = join(dir, "token.txt");
      writeFileSync(secretFile, "file-secret-value-42\n", "utf8");
      const sent = [];
      const requestBackend = async (_profile, request) => {
        if (request.operation === "projects.list") {
          return {
            backend: BACKEND_INFO,
            result: {
              schemaVersion: 1,
              complete: true,
              projects: [
                {
                  id: "proj-a",
                  displayName: "proj-a",
                  rootId: `root_${"a".repeat(32)}`,
                  repositoryId: `repo_${"b".repeat(32)}`,
                },
              ],
            },
          };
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
              secrets: [
                {
                  name: request.body.action.name,
                  valueLength: request.body.action.value.length,
                  updatedAtMs: 1_700_000_000_000,
                },
              ],
            },
          },
        };
      };

      const io1 = capture();
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "from-stdin", "--stdin"], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: {},
          stdin: streamOf("stdin-secret-999\n"),
          stdout: io1.stdout,
          stderr: io1.stderr,
        }),
      ).toBe(0);
      expect(io1.out).not.toContain("stdin-secret-999");

      const io2 = capture();
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "from-env", "--env", "MY_TOKEN"], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: { MY_TOKEN: "env-secret-777" },
          stdout: io2.stdout,
          stderr: io2.stderr,
        }),
      ).toBe(0);
      expect(io2.out).not.toContain("env-secret-777");

      const io3 = capture();
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "from-file", "--file", secretFile], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: {},
          stdout: io3.stdout,
          stderr: io3.stderr,
        }),
      ).toBe(0);
      expect(io3.out).not.toContain("file-secret-value-42");

      expect(sent.map((b) => b.action)).toEqual([
        { kind: "add_secret", name: "from-stdin", value: "stdin-secret-999" },
        { kind: "add_secret", name: "from-env", value: "env-secret-777" },
        { kind: "add_secret", name: "from-file", value: "file-secret-value-42" },
      ]);

      // Rejects missing source (no argv secret value).
      const ioBad = capture();
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "bad"], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: {},
          stdout: ioBad.stdout,
          stderr: ioBad.stderr,
        }),
      ).toBe(2);
      expect(ioBad.err).toContain("--stdin, --env VAR, or --file PATH");

      // Accepts a 4096-byte secret with trailing CRLF (4098 bytes raw), and
      // rejects an oversized --env secret before sending RPC.
      const ioMax = capture();
      const maxVal = "x".repeat(4096);
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "max-ok", "--stdin"], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: {},
          stdin: streamOf(`${maxVal}\r\n`),
          stdout: ioMax.stdout,
          stderr: ioMax.stderr,
        }),
      ).toBe(0);
      expect(sent.at(-1).action.value.length).toBe(4096);

      const ioTooBig = capture();
      expect(
        await runProjectRedactionCommand(["add-secret", "proj-a", "too-big", "--env", "BIG"], {
          resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
          requestBackend,
          environment: { BIG: "y".repeat(4097) },
          stdout: ioTooBig.stdout,
          stderr: ioTooBig.stderr,
        }),
      ).toBe(2);
      expect(ioTooBig.err).toContain("4096-byte limit");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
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
            return {
              backend: BACKEND_INFO,
              result: {
                schemaVersion: 1,
                complete: true,
                projects: [
                  {
                    id: "proj-a",
                    displayName: "proj-a",
                    rootId: `root_${"a".repeat(32)}`,
                    repositoryId: `repo_${"b".repeat(32)}`,
                  },
                ],
              },
            };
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
                secrets: [],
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

  it("refuses stray pattern or secret flags on show, remove, and clear", async () => {
    const requestBackend = async () => ({
      backend: BACKEND_INFO,
      result: {
        schemaVersion: 1,
        complete: true,
        projects: [
          {
            id: "proj-a",
            displayName: "proj-a",
            rootId: `root_${"a".repeat(32)}`,
            repositoryId: `repo_${"b".repeat(32)}`,
          },
        ],
      },
    });
    for (const args of [
      ["show", "proj-a", "--literal", "abc"],
      ["remove", "proj-a", "corp", "--wildcard", "*.corp"],
      ["clear", "proj-a", "--stdin"],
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
      expect(io.err).toContain("takes no pattern or secret options");
    }
  });
});

describe("dure redact", () => {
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
            project: {
              id: "proj-a",
              displayName: "Alpha",
              rootId: `root_${"a".repeat(32)}`,
              repositoryId: `repo_${"b".repeat(32)}`,
            },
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
          counts: {
            homePath: 0,
            email: 0,
            login: 0,
            privateHost: 0,
            secret: 0,
            projectPattern: 1,
            projectSecret: 0,
          },
          rules: ["corp-host"],
        },
      };
    };

    const code = await runRedactCommand([], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend,
      cwd: "/tmp/proj-a/sub",
      stdin: streamOf("connect db.corp.internal\n"),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    expect(io.out).toBe("connect [redacted:corp-host]\n");
    expect(calls.map((c) => c.operation)).toEqual(["projects.resolve", "project_redaction.apply"]);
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
          counts: {
            homePath: 1,
            email: 0,
            login: 0,
            privateHost: 0,
            secret: 0,
            projectPattern: 0,
            projectSecret: 0,
          },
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

  it("chunks large inputs on line boundaries and aggregates counts and rules", async () => {
    const line = `${"a".repeat(2000)} secret\n`;
    const big = line.repeat(80); // ~160 KiB > 128 KiB chunk threshold
    const chunks = chunkTextForRedaction(big);
    expect(chunks.length).toBeGreaterThan(1);
    expect(chunks.join("")).toBe(big);
    for (const chunk of chunks) {
      expect(chunk.endsWith("\n")).toBe(true);
      expect(Buffer.byteLength(JSON.stringify(chunk), "utf8")).toBeLessThanOrEqual(128 * 1024);
    }

    let calls = 0;
    const applied = await applyRedaction({
      text: big,
      projectId: "proj-a",
      backend: { profile: BACKEND_PROFILE },
      requestBackend: async (_profile, request) => {
        calls += 1;
        const hits = request.body.text.includes("secret") ? 1 : 0;
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-a",
            text: request.body.text.replaceAll("secret", "[redacted:tok]"),
            redactedCount: hits,
            counts: {
              homePath: 0,
              email: 0,
              login: 0,
              privateHost: 0,
              secret: 0,
              projectPattern: 0,
              projectSecret: hits,
            },
            rules: hits ? ["tok"] : [],
          },
        };
      },
    });
    expect(applied.ok).toBe(true);
    expect(calls).toBe(chunks.length * 2 - 1);
    expect(applied.redactedCount).toBe(chunks.length);
    expect(applied.counts.projectSecret).toBe(chunks.length);
    expect(applied.rules).toEqual(["tok"]);
    expect(applied.text).not.toContain("secret");
  });

  it("catches multi-line secrets and PEM blocks across chunk boundaries via seam pass", async () => {
    const input = "line-a\nPART_ONE\nPART_TWO\nline-b\n";
    // Force a split between PART_ONE and PART_TWO.
    const chunks = chunkTextForRedaction(input, 24);
    expect(chunks.length).toBeGreaterThan(1);

    const applied = await applyRedaction({
      text: input,
      projectId: "proj-a",
      backend: { profile: BACKEND_PROFILE },
      maxChunkJsonBytes: 24,
      seamSideBytes: 32,
      requestBackend: async (_profile, request) => {
        const hit = request.body.text.includes("PART_ONE\nPART_TWO");
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            projectId: "proj-a",
            text: hit
              ? request.body.text.replaceAll("PART_ONE\nPART_TWO", "[redacted:multi]")
              : request.body.text,
            redactedCount: hit ? 1 : 0,
            counts: {
              homePath: 0,
              email: 0,
              login: 0,
              privateHost: 0,
              secret: 0,
              projectPattern: 0,
              projectSecret: hit ? 1 : 0,
            },
            rules: hit ? ["multi"] : [],
          },
        };
      },
    });
    expect(applied.ok).toBe(true);
    expect(applied.text).toBe("line-a\n[redacted:multi]\nline-b\n");
    expect(applied.counts.projectSecret).toBe(1);
    expect(applied.rules).toEqual(["multi"]);

    // PEM block stays together in one chunk when it fits maxChunkJsonBytes.
    const pem = "pad\n".repeat(10)
      + "-----BEGIN PRIVATE KEY-----\nBODY1\nBODY2\n-----END PRIVATE KEY-----\n";
    const pemChunks = chunkTextForRedaction(pem, 100);
    expect(pemChunks.some((c) => c.includes("BEGIN PRIVATE KEY") && c.includes("END PRIVATE KEY"))).toBe(true);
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

    // Invalid UTF-8 file fails closed instead of substituting U+FFFD.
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

  it("redactCliOutput resolves projectPath before projectName and fails closed on errors", async () => {
    const sent = [];
    const out = await redactCliOutput("db.corp.internal", {
      projectPath: "/srv/proj-a",
      projectName: "OldName",
      backend: { profile: BACKEND_PROFILE },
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
            counts: {
              homePath: 0,
              email: 0,
              login: 0,
              privateHost: 0,
              secret: 0,
              projectPattern: 1,
              projectSecret: 0,
            },
            rules: ["corp"],
          },
        };
      },
      fail: (msg) => { throw new Error(msg); },
    });
    expect(out).toBe("[redacted:corp]");
    expect(sent.map((r) => r.operation)).toEqual(["projects.resolve", "project_redaction.apply"]);
    expect(sent[1].body.projectId).toBe("proj-a");
  });

  it("surfaces fail-closed project_redaction_unreadable errors", async () => {
    const io = capture();
    const code = await runRedactCommand(["--project", "proj-a", "--", "hello"], {
      resolveBackend: async () => ({ profile: BACKEND_PROFILE }),
      requestBackend: async (_profile, request) => {
        if (request.operation === "projects.list") {
          return {
            backend: BACKEND_INFO,
            result: {
              schemaVersion: 1,
              complete: true,
              projects: [
                {
                  id: "proj-a",
                  displayName: "proj-a",
                  rootId: `root_${"a".repeat(32)}`,
                  repositoryId: `repo_${"b".repeat(32)}`,
                },
              ],
            },
          };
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

  it("skips local cwd project lookup on SSH backends and redacts multi-word 'help ...' text", async () => {
    const io = capture();
    const calls = [];
    const sshProfile = {
      id: "remote-box",
      transport: { kind: "ssh" },
      expected: {
        capabilities: [PROJECT_REDACTION_CAPABILITY, "projects.list", "projects.resolve"],
      },
    };
    const code = await runRedactCommand(["help", "me"], {
      resolveBackend: async () => ({ profile: sshProfile }),
      requestBackend: async (_profile, request) => {
        calls.push(request);
        return {
          backend: BACKEND_INFO,
          result: {
            schemaVersion: 1,
            text: request.body.text,
            redactedCount: 0,
            counts: {
              homePath: 0,
              email: 0,
              login: 0,
              privateHost: 0,
              secret: 0,
              projectPattern: 0,
              projectSecret: 0,
            },
            rules: [],
          },
        };
      },
      cwd: "/Users/local/only",
      stdin: streamOf("", true),
      stdout: io.stdout,
      stderr: io.stderr,
    });
    expect(code).toBe(0);
    expect(io.out).toBe("help me");
    expect(calls.map((c) => c.operation)).toEqual(["project_redaction.apply"]);
    expect(calls[0].body.projectId).toBeUndefined();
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

  it("serves CLI help and refuses --redact --json on read and transcript", () => {
    const redactHelp = execFileSync(process.execPath, [CLI_PATH, "redact", "--help"], {
      encoding: "utf8",
    });
    expect(redactHelp).toContain("dure redact — redact private details and project secrets");

    const projRedactHelp = execFileSync(
      process.execPath,
      [CLI_PATH, "projects", "--backend", "prod", "redact", "--help"],
      { encoding: "utf8" },
    );
    expect(projRedactHelp).toContain("dure projects redact — manage a project's redaction profile");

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
