import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { parse } from "yaml";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const script = resolve(repositoryRoot, "scripts/fetch-pinned-node.sh");
const version = "24.99.1";
const archive = `node-v${version}-linux-x64.tar.gz`;
const root = mkdtempSync(join(tmpdir(), "dure-pinned-node-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
const servers = [];
afterEach(() => {
  for (const server of servers.splice(0)) {
    server.closeAllConnections();
    server.close();
  }
});

const packed = (() => {
  const folder = join(root, "release", `node-v${version}-linux-x64`, "bin");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "node"), "the pinned node\n", { mode: 0o755 });
  execFileSync("tar", ["-czf", join(root, archive), "-C", join(root, "release"), `node-v${version}-linux-x64`]);
  return readFileSync(join(root, archive));
})();
const checksums = `${createHash("sha256").update(packed).digest("hex")}  ${archive}\n`;

let runs = 0;
/** Runs the script against a server that answers each request with `answer`. */
async function fetchNode(answer, { cached = false, blocked = false, seconds = 30 } = {}) {
  const folder = join(root, `run-${(runs += 1)}`);
  const tools = join(folder, "tools");
  const temporary = join(folder, "temporary");
  for (const path of [tools, temporary]) mkdirSync(path, { recursive: true });
  writeFileSync(join(folder, ".node-version"), `${version}\n`);
  const installed = join(tools, "node", version, "x64");
  if (cached) {
    mkdirSync(installed, { recursive: true });
    writeFileSync(`${installed}.complete`, "");
  }
  // A file where the version's folder would go.
  if (blocked) writeFileSync(join(tools, "node"), "");
  const requests = [];
  const server = createServer((request, response) => {
    const file = request.url.split("/").at(-1);
    requests.push(file);
    answer({ file, response, attempt: requests.filter((name) => name === file).length });
  });
  servers.push(server);
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const child = spawn("bash", [script], {
    cwd: folder,
    env: {
      PATH: process.env.PATH,
      RUNNER_OS: "Linux",
      RUNNER_ARCH: "X64",
      RUNNER_TOOL_CACHE: tools,
      RUNNER_TEMP: temporary,
      NODE_DIST_URL: `http://127.0.0.1:${server.address().port}`,
      NODE_FETCH_SECONDS: String(seconds),
    },
  });
  let output = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (text) => (output += text));
  const status = await new Promise((done) => child.on("close", done));
  return {
    status,
    output,
    requests,
    ready: existsSync(`${installed}.complete`) && existsSync(join(installed, "bin/node")),
    marked: existsSync(`${installed}.complete`),
    left: readdirSync(temporary),
  };
}
const serve = ({ file, response }) => response.end(file === archive ? packed : checksums);

describe("fetching the pinned Node ahead of setup-node", { timeout: 60_000 }, () => {
  it("puts Node where setup-node looks for it", async () => {
    const run = await fetchNode(serve);
    expect(run, run.output).toMatchObject({ status: 0, ready: true, left: [], requests: ["SHASUMS256.txt", archive] });
  });

  it("downloads nothing when the runner already has the version", async () => {
    expect(await fetchNode(serve, { cached: true })).toMatchObject({ status: 0, requests: [] });
  });

  it("tries a stalled download once more", async () => {
    const run = await fetchNode((request) => {
      if (request.file !== archive || request.attempt > 1) return serve(request);
      // The start of the file, and then nothing more.
      request.response.writeHead(200, { "content-length": packed.length });
      request.response.write(packed.subarray(0, 10));
    }, { seconds: 4 });
    expect(run, run.output).toMatchObject({ status: 0, ready: true, left: [], requests: ["SHASUMS256.txt", archive, archive] });
  });

  it.each([
    ["never answers", () => {}, "the checksums could not be downloaded", { seconds: 1 }],
    ["sends the checksums but not the file", (request) => request.file !== archive && serve(request), `${archive} could not be downloaded`, { seconds: 2 }],
    ["has another file under the name", ({ file, response }) => response.end(file === archive ? "something else" : checksums), "does not match its checksum"],
    ["lists no checksum for it", ({ file, response }) => response.end(file === archive ? packed : "\n"), "does not match its checksum"],
  ])("leaves the download to setup-node when the server %s", async (_, answer, reason, options) => {
    const run = await fetchNode(answer, options);
    expect(run, run.output).toMatchObject({ status: 0, ready: false, marked: false, left: [] });
    expect(run.output).toContain("::warning::");
    expect(run.output).toContain(reason);
  });

  it("leaves it to setup-node when the runner names no folder for it", () => {
    const { status, stdout } = spawnSync("bash", [script], { cwd: root, env: { PATH: process.env.PATH }, encoding: "utf8" });
    expect({ status, stdout }).toEqual({ status: 0, stdout: "::warning::Node was not fetched ahead of setup-node: RUNNER_OS is not set\n" });
  });

  it("leaves it to setup-node when the copy can't be installed", async () => {
    const run = await fetchNode(serve, { blocked: true });
    expect(run, run.output).toMatchObject({ status: 0, ready: false, marked: false, left: [] });
    expect(run.output).toContain("::warning::");
  });
});

describe("the public checks", () => {
  it.each(["public-repository.yml", "dependency-advisories.yml"])("%s fetches Node right before every setup-node", (file) => {
    const { jobs } = parse(readFileSync(resolve(repositoryRoot, ".github/workflows", file), "utf8"));
    const before = Object.entries(jobs).flatMap(([name, { steps = [] }]) =>
      steps.flatMap((step, index) => (step.uses?.startsWith("actions/setup-node@") ? [[name, steps[index - 1]]] : [])),
    );
    expect(before.length).toBeGreaterThan(0);
    for (const [name, step] of before) {
      expect(step, name).toEqual({ name: "Fetch the pinned Node", shell: "bash", run: "bash scripts/fetch-pinned-node.sh" });
    }
  });
});
