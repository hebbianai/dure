import { describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { secretFilter } from "../cli/lib/secret-filter.mjs";
import { ASKED_EXIT, commandLine, runSecretCommand } from "../cli/lib/secret-run-command.mjs";

const VALUE = Buffer.from("tok-3141-marker");
const SHOWN = Buffer.from("[NPM_TOKEN]");

/** What a filter lets out of `writes`, written one after another. */
function through(writes, value = VALUE) {
  const filter = secretFilter(value, SHOWN);
  const out = writes.map((write) => filter.write(Buffer.from(write)));
  return Buffer.concat([...out, filter.end()]).toString();
}

describe("dure secret run takes the value out of what the command prints (#2843)", () => {
  it("at every split between two writes", () => {
    const printed = `token is ${VALUE} ok`;
    for (let at = 0; at <= printed.length; at += 1) {
      expect(through([printed.slice(0, at), printed.slice(at)])).toBe("token is [NPM_TOKEN] ok");
    }
  });

  it("twice in a row, at the very end and as the whole output", () => {
    expect(through([`${VALUE}${VALUE}`])).toBe("[NPM_TOKEN][NPM_TOKEN]");
    expect(through(["done: ", `${VALUE}`])).toBe("done: [NPM_TOKEN]");
    expect(through([`${VALUE}`])).toBe("[NPM_TOKEN]");
  });

  it("one byte at a time", () => {
    const printed = `a${VALUE}b${VALUE}`;
    expect(through([...printed])).toBe("a[NPM_TOKEN]b[NPM_TOKEN]");
  });

  it("holds back only an ending that could begin the value", () => {
    const filter = secretFilter(VALUE, SHOWN);
    expect(filter.write(Buffer.from("Password: ")).toString()).toBe("Password: ");
    expect(filter.write(Buffer.from("ready tok-3")).toString()).toBe("ready ");
    expect(filter.write(Buffer.from("x")).toString()).toBe("tok-3x");
    expect(filter.write(Buffer.from("tok-3141-marke")).toString()).toBe("");
    expect(filter.end().toString()).toBe("tok-3141-marke");
  });

  it("finds a value that begins again inside itself", () => {
    const value = Buffer.from("aab");
    expect(through(["aa", "aab"], value)).toBe("aa[NPM_TOKEN]");
    expect(through(["a", "a", "a", "b"], value)).toBe("a[NPM_TOKEN]");
  });

  it("leaves what is not the value alone, bytes included", () => {
    const bytes = [0xff, 0x00, 0xe2, 0x82];
    const filter = secretFilter(VALUE, SHOWN);
    expect(Buffer.concat([filter.write(Buffer.from(bytes)), filter.end()])).toEqual(Buffer.from(bytes));
    expect(through(["tok-3141-markex"])).toBe("tok-3141-markex");
  });

  it("zeroes each chunk once it has read it", () => {
    const chunk = Buffer.from(`say ${VALUE}`);
    expect(secretFilter(VALUE, SHOWN).write(chunk).toString()).toBe("say [NPM_TOKEN]");
    expect(chunk.every((byte) => byte === 0)).toBe(true);
  });
});

/** `dure secret run` with this host's backend: `answer` is the backend's
 * to each request, and `run` stands in for the command unless it is given
 * as null, when the command really runs, in this test's own folder. */
function secretRun({ answer, capabilities = ["team.personal_secret.v1"], run, platform } = {}) {
  const requests = [];
  const runs = [];
  const output = { stdout: "", stderr: "" };
  const call = (args, environment = { DURE_AGENT_ID: "agent-1" }) => runSecretCommand(args, {
    environment,
    platform,
    cwd: run === null ? process.cwd() : "/work/site",
    loadBackend: async () => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} }),
    requestBackend: async (_profile, request, options) => {
      requests.push(request);
      return answer(request, options);
    },
    ...(run === null ? {} : {
      run: async (command, options) => {
        runs.push({ command, name: options.name, value: options.value.toString(), cwd: options.cwd });
        return run ? run(options) : 0;
      },
    }),
    stdout: (text) => { output.stdout += text; },
    stderr: (text) => { output.stderr += text; },
    pause: async () => {},
  });
  return { call, requests, runs, output };
}

const refusal = (code, reasonCode) => () => {
  throw new BackendTransportError("backend_transport_remote_error", { details: { code, ...(reasonCode ? { reasonCode } : {}) } });
};

const CARD = { conversation: "dm-1", seq: 7 };

describe("dure secret run (#2843)", () => {
  it("prints its help for --help, also after run, and asks nobody", async () => {
    for (const args of [["--help"], ["run", "--help"], ["run", "-h"]]) {
      const { call, requests, runs, output } = secretRun({ answer: () => ({ result: { asked: CARD } }) });
      expect(await call(args)).toBe(0);
      expect(output.stdout).toContain("dure secret run NAME=LABEL");
      expect(output.stderr).toBe("");
      expect(requests).toEqual([]);
      expect(runs).toEqual([]);
    }
  });

  it("asks for the value and ends at once, naming the command as a shell reads it", async () => {
    const { call, requests, output } = secretRun({ answer: () => ({ result: { asked: CARD } }) });
    const exit = await call(["run", "PGPASSWORD=staging password", "--", "psql", "-c", "select 'a'"]);
    expect(exit).toBe(ASKED_EXIT);
    expect(requests).toHaveLength(1);
    expect(requests[0].operation).toBe("team.personal_secret");
    expect(requests[0].requiredCapabilities).toEqual(["team.personal_secret.v1"]);
    expect(requests[0].body).toEqual({ schemaVersion: 1, run: {
      agent: { agentId: "agent-1" }, name: "PGPASSWORD", label: "staging password",
      command: "psql -c 'select '\\''a'\\'''", folder: "/work/site",
    } });
    expect(output.stderr).toContain("Run the same command in this folder again");
  });

  it("runs the command with the value once it is given, and says it was used when it succeeds", async () => {
    const answers = [{ result: { value: "tok-3141-marker", card: CARD } }, { result: { used: true } }];
    const { call, requests, runs, output } = secretRun({ answer: () => answers.shift() });
    expect(await call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(0);
    expect(runs).toEqual([{ command: ["npm", "publish"], name: "NPM_TOKEN", value: "tok-3141-marker", cwd: "/work/site" }]);
    expect(requests[1].body).toEqual({ schemaVersion: 1, used: { agent: { agentId: "agent-1" }, ...CARD } });
    expect(output.stderr).not.toContain("tok-3141-marker");
  });

  it("requests receive cleanup only for the operation that can return a value", async () => {
    const clear = [];
    const { call } = secretRun({ answer: (request, options) => {
      clear.push(options.clearResponse);
      return { result: request.body.run ? { value: VALUE.toString(), card: CARD } : { used: true } };
    } });
    expect(await call(["run", "KEY=publish", "./publish"])).toBe(0);
    expect(clear).toEqual([true, false]);
  });

  it("uses a value sent first only with the negotiated capability and exact label", async () => {
    const capabilities = ["team.personal_secret.v1", "agent_secret.release_once.v1", "agent_secret.send_first.v1"];
    const { call, requests } = secretRun({ capabilities, answer: () => ({ result: { value: VALUE.toString(), card: CARD } }) });
    expect(await call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(0);
    expect(requests).toHaveLength(1);
    expect(requests[0].requiredCapabilities).toEqual(capabilities);
    expect(requests[0].body.run.label).toBe("deploy key");
  });

  it("distinguishes repeated use from Once on the same backend", async () => {
    const capabilities = ["team.personal_secret.v1", "agent_secret.release_once.v1", "agent_secret.send_first.v1", "agent_secret.send_first_until.v1"];
    const untilMs = Date.UTC(2027, 0, 1);
    for (const timed of [true, false]) {
      const card = timed ? { ...CARD, untilMs } : CARD;
      const { call, requests, output } = secretRun({ capabilities, answer: () => ({ result: { value: VALUE.toString(), card } }) });
      expect(await call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(0);
      expect(requests).toHaveLength(1);
      expect(requests[0].requiredCapabilities).toEqual(capabilities);
      expect(output.stderr.includes("new approval")).toBe(!timed);
      expect(output.stderr.includes(`until ${new Date(untilMs).toISOString()}, and it can end sooner`)).toBe(timed);
    }
    const older = secretRun({ answer: refusal("team_refused", "dure_cli_too_old_update_dure") });
    expect(await older.call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(1);
    expect(older.output.stderr).toContain("Update Dure");
    expect(older.runs).toHaveLength(0);
  });

  it.each([0, 3, 127])("uses one release without a success receipt on exit %i", async (exit) => {
    const capabilities = ["team.personal_secret.v1", "agent_secret.release_once.v1"];
    let bytes;
    const { call, requests, output } = secretRun({
      capabilities,
      answer: () => ({ result: { value: "tok-3141-marker", card: CARD } }),
      run: ({ value }) => { bytes = value; return exit; },
    });
    expect(await call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(exit);
    expect(bytes.every((byte) => byte === 0)).toBe(true);
    expect(requests).toHaveLength(1);
    expect(requests[0].requiredCapabilities).toEqual(capabilities);
    expect(output.stderr).toContain("released once");
    expect(output.stderr).toContain("new approval");
    expect(output.stderr.includes("tok-3141-marker")).toBe(false);
  });

  it("keeps the value for another try on an older backend when the command fails", async () => {
    const { call, requests } = secretRun({
      answer: () => ({ result: { value: "tok-3141-marker", card: CARD } }),
      run: () => 3,
    });
    expect(await call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(3);
    expect(requests).toHaveLength(1);
  });

  it("the command's words stay its own, options included", async () => {
    const { call, runs } = secretRun({ answer: () => ({ result: { value: "tok-3141-marker", card: CARD } }), run: () => 1 });
    await call(["run", "KEY=deploy key", "./deploy.sh", "--help", "--", "-x"]);
    expect(runs[0].command).toEqual(["./deploy.sh", "--help", "--", "-x"]);
  });

  it("says a question for the same name waits, and for another command how to withdraw it", async () => {
    const same = secretRun({ answer: () => ({ result: { waiting: { ...CARD, same: true } } }) });
    expect(await same.call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(ASKED_EXIT);
    expect(same.output.stderr).toContain("Message 7 waits for the person's answer");
    const other = secretRun({ answer: () => ({ result: { waiting: { ...CARD, same: false } } }) });
    expect(await other.call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(1);
    expect(other.output.stderr).toContain("dure notify --withdraw 7");
  });

  it("names why the person was not asked", async () => {
    const refused = { notKept: "refused", refusal: { refused: "invalid_ask", why: "key_in_command" } };
    const key = secretRun({ answer: () => ({ result: { notAsked: refused } }) });
    expect(await key.call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(1);
    expect(key.output.stderr).toContain("looks like a key: take it out");
    const long = secretRun({ answer: () => ({ result: { notAsked: { ...refused, refusal: { refused: "invalid_ask", why: "command_too_long" } } } }) });
    await long.call(["run", "KEY=deploy key", "./deploy.sh"]);
    expect(long.output.stderr).toContain("put it in a script");
    const limited = secretRun({ answer: () => ({ result: { notAsked: { notKept: "rate_limited" } } }) });
    expect(await limited.call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(ASKED_EXIT);
    expect(limited.output.stderr).toContain("run the command again in a few seconds");
  });

  it("a process outside the agent's session is told so", async () => {
    const { call, output, runs } = secretRun({ answer: refusal("team_refused", "not_the_agent") });
    expect(await call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(1);
    expect(output.stderr).toContain("Only the agent's own shell");
    expect(output.stderr).toContain("A detached process that left the tree cannot use it.");
    expect(runs).toEqual([]);
  });

  it.each([
    ["darwin", "This computer's Dure is older than this command. Update it to use the command from a Chat agent."],
    ["linux", "This computer's Dure is older than this command. Update it to use the command from a Chat agent."],
  ])("explains a terminal-only backend on %s", async (platform, words) => {
    const { call, output, runs } = secretRun({ platform, answer: refusal("team_refused", "not_in_a_terminal") });
    expect(await call(["run", "KEY=deploy key", "./deploy.sh"])).toBe(1);
    expect(output.stderr.trim()).toBe(words);
    expect(runs).toEqual([]);
  });

  it("asks nobody on Windows, where no command can be given a value yet", async () => {
    const { call, output, requests, runs } = secretRun({ platform: "win32", answer: () => { throw new Error("never asked"); } });
    // The person's own shell reads the same: an agent's pane wouldn't help.
    expect(await call(["run", "KEY=deploy key", "./deploy.sh"], {})).toBe(1);
    expect(output.stderr.trim()).toBe("On Windows Dure can't give an agent's command a password yet. Nothing was asked.");
    expect([requests, runs]).toEqual([[], []]);
  });

  it("an agent without a verified session is told how to restart it", async () => {
    const { call, output, runs } = secretRun({ answer: refusal("team_refused", "started_before") });
    expect(await call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(1);
    expect(output.stderr).toContain("Dure couldn't confirm this agent's session. Restart the agent (Resume in Dure, or restart its terminal), then try again.");
    expect(runs).toEqual([]);
  });

  it("an older backend reads as not available here, asked once", async () => {
    const before = secretRun({ capabilities: ["team.v1"], answer: () => { throw new Error("never asked"); } });
    expect(await before.call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(1);
    expect(before.requests).toEqual([]);
    expect(before.output.stderr).toContain("update Dure on this host");
    const unknown = secretRun({ answer: refusal("backend_operation_unsupported") });
    expect(await unknown.call(["run", "NPM_TOKEN=npm token", "npm", "publish"])).toBe(1);
    expect(unknown.requests).toHaveLength(1);
    expect(unknown.output.stderr).toContain("update Dure on this host");
  });

  it("refuses what it can't ask for before asking", async () => {
    const { call, requests, output } = secretRun({ answer: () => { throw new Error("never asked"); } });
    expect(await call(["run", "npm", "publish"])).toBe(2);
    expect(await call(["run", "1KEY=key", "x"])).toBe(2);
    expect(await call(["run", "KEY=", "x"])).toBe(2);
    expect(await call(["run", "KEY=key"])).toBe(2);
    expect(await call(["run", "KEY=key", "x"], {})).toBe(1);
    expect(output.stderr).toContain("run it from an agent's pane");
    expect(requests).toEqual([]);
  });

  it("the command gets the value, and what it prints comes back without it", async () => {
    const { call, output } = secretRun({
      answer: (request) => ({ result: request.body.run ? { value: "tok-3141-marker", card: CARD } : { used: true } }),
      run: null,
    });
    const script = "process.stdout.write(`out ${process.env.NPM_TOKEN} done`);"
      + "process.stderr.write(`err ${process.env.NPM_TOKEN}`);";
    const exit = await call(["run", "NPM_TOKEN=npm token", process.execPath, "-e", script], { DURE_AGENT_ID: "agent-1" });
    expect(exit).toBe(0);
    expect(output.stdout).toBe("out [NPM_TOKEN] done");
    expect(output.stderr).toContain("err [NPM_TOKEN]");
    expect(`${output.stdout}${output.stderr}`).not.toContain("tok-3141-marker");
  });

  it("says a command that can't start couldn't, and ends 127", async () => {
    for (const program of ["no-such-program-2843", "./no-such-program-2843"]) {
      const { call, output, requests } = secretRun({
        answer: () => ({ result: { value: "tok-3141-marker", card: CARD } }),
        run: null,
      });
      expect(await call(["run", "NPM_TOKEN=npm token", program])).toBe(127);
      expect(output.stderr).toContain(`could not start ${program} (ENOENT)`);
      expect(requests.filter((request) => request.body.used)).toEqual([]);
    }
  });

  it("ends soon after the command, whatever it left running", async () => {
    const { call } = secretRun({ answer: () => ({ result: { value: "tok-3141-marker", card: CARD } }), run: null });
    const left = "require('node:child_process').spawn(process.execPath, ['-e', 'setTimeout(() => {}, 3000)'],"
      + " { stdio: 'inherit', detached: true }).unref(); process.exit(4);";
    const started = Date.now();
    expect(await call(["run", "NPM_TOKEN=npm token", process.execPath, "-e", left])).toBe(4);
    expect(Date.now() - started).toBeLessThan(2500);
  });
});

describe("the command's text, as a shell reads it back", () => {
  it.each([
    [["npm", "publish"], "npm publish"],
    [["psql", "-c", "select 1"], "psql -c 'select 1'"],
    [["echo", "it's"], "echo 'it'\\''s'"],
    [["echo", "a$b"], "echo 'a$b'"],
    [["printf", ""], "printf ''"],
  ])("%j", (words, line) => {
    expect(commandLine(words)).toBe(line);
  });
});
