#!/usr/bin/env node
// Rehearses the release build on the hosted macOS runner the release uses,
// without signing or any secret, so a compile cache can be measured before it
// enters the release path (#836).
//
//   build --label <name> --ref <commit> --compile-cache <none|sccache> --out <result.json>
//     Checks out <commit> in ./source from clean, installs its dependencies and
//     runs the release build's own command with --no-bundle instead of
//     --bundles app (no signing, notarization or updater key). Each build gets
//     an empty Ghostty VT proof cache, so only the compile cache differs. The
//     result holds the duration, each Cargo build's reported time, the sccache
//     statistics and the SHA-256 of every staged output and Ghostty VT proof.
//   report <result.json>...
//     Prints a Markdown comparison and fails when two builds of the same commit
//     produced different outputs: a compile cache may only cost or save time.
import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

// The release build step's command after its priority guard, which the
// rehearsal keeps; the release adds --bundles app, the rehearsal --no-bundle.
export const RELEASE_BUILD_COMMAND = Object.freeze([
  "node",
  "scripts/run-with-build-storage.mjs",
  "full",
  "--",
  "corepack",
  "pnpm",
  "tauri",
  "build",
  "--config",
  "src-tauri/tauri.beta.conf.json",
]);
// Everything the build stages into the app, relative to the source checkout.
export const STAGED_OUTPUTS = Object.freeze([
  "src-tauri/binaries",
  "src-tauri/resources/hmux-remote",
  "src-tauri/resources/remote-git-checkout-helper",
  "src-tauri/resources/dure-cli",
  "src-tauri/resources/mobile-runtime",
  "src-tauri/target/release/dure",
]);
const COMPILE_CACHES = new Set(["none", "sccache"]);
// Runs the sccache server in the foreground inside this process tree, so the
// priority guard also keeps it out of background QoS (a daemonized server left
// the tree and was demoted, #836). The build starts once the server listens:
// a compile before that would start a separate daemon. The server's statistics
// go to $1 before it stops.
const SCCACHE_AROUND_BUILD = `
stats=$1; shift
SCCACHE_START_SERVER=1 SCCACHE_IDLE_TIMEOUT=0 sccache &
server=$!
tries=0
until nc -z 127.0.0.1 "\${SCCACHE_SERVER_PORT:-4226}" 2>/dev/null; do
  kill -0 "$server" 2>/dev/null || { echo "the sccache server exited before it listened" >&2; exit 1; }
  tries=$((tries + 1)); [ "$tries" -le 300 ] || { echo "the sccache server did not listen within 30 s" >&2; kill "$server"; exit 1; }
  sleep 0.1
done
"$@"
status=$?
sccache --show-stats --stats-format json > "$stats" || true
sccache --stop-server > /dev/null 2>&1 || true
wait "$server" || true
exit "$status"
`;
const CARGO_FINISHED = /Finished\S* `release` profile \[optimized\] target\(s\) in (?:(\d+)m )?([\d.]+)s/;

/** Milliseconds of every release Cargo build a build log reports, in order. */
export function cargoBuildTimes(log) {
  return log
    .split("\n")
    .map((line) => line.match(CARGO_FINISHED))
    .filter(Boolean)
    .map(([, minutes = "0", seconds]) => Math.round((Number(minutes) * 60 + Number(seconds)) * 1000));
}

/** Per relative path under `root`: the file's SHA-256, or `-> target` for a link. */
export function digestTree(root, entries) {
  const digests = {};
  const visit = (relative) => {
    const absolute = path.join(root, relative);
    const stat = fs.lstatSync(absolute, { throwIfNoEntry: false });
    if (!stat) return;
    if (stat.isSymbolicLink()) digests[relative] = `-> ${fs.readlinkSync(absolute)}`;
    else if (stat.isDirectory()) for (const name of fs.readdirSync(absolute).sort()) visit(path.join(relative, name));
    else if (stat.isFile()) digests[relative] = createHash("sha256").update(fs.readFileSync(absolute)).digest("hex");
  };
  for (const entry of entries) visit(entry);
  return digests;
}

/** The command the priority guard runs: the release build, around its own sccache server if any. */
export function guardedBuildCommand(compileCache, statsFile) {
  const build = [...RELEASE_BUILD_COMMAND, "--no-bundle"];
  return compileCache === "sccache" ? ["sh", "-c", SCCACHE_AROUND_BUILD, "sh", statsFile, ...build] : build;
}

/** sccache's request counts from `--show-stats --stats-format json`, or null. */
export function sccacheCounts(stats) {
  const total = (group) => Object.values(group?.counts ?? {}).reduce((sum, count) => sum + count, 0);
  const s = stats?.stats;
  if (!s) return null;
  return {
    hits: total(s.cache_hits),
    misses: total(s.cache_misses),
    errors: total(s.cache_errors),
    notCacheable: s.non_cacheable_compilations ?? 0,
  };
}

function runLogged(command, args, { cwd, env, logFile }) {
  return new Promise((resolve) => {
    const log = fs.createWriteStream(logFile);
    const child = spawn(command, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    for (const stream of [child.stdout, child.stderr]) {
      stream.on("data", (chunk) => {
        process.stdout.write(chunk);
        log.write(chunk);
      });
    }
    child.on("close", (code, signal) => log.end(() => resolve(code ?? (signal ? 128 : 1))));
  });
}

async function build({ label, ref, compileCache, out, workspace = process.cwd() }) {
  if (!COMPILE_CACHES.has(compileCache)) throw new Error(`--compile-cache must be none or sccache`);
  const source = path.join(workspace, "source");
  const temp = process.env.RUNNER_TEMP;
  if (!temp) throw new Error("RUNNER_TEMP is required");
  const git = (...args) => execFileSync("git", ["-C", source, ...args], { encoding: "utf8" }).trim();
  git("checkout", "--quiet", "--detach", "--force", ref);
  git("clean", "-ffdxq");
  execFileSync("corepack", ["pnpm", "install", "--frozen-lockfile"], { cwd: source, stdio: "inherit" });
  const proofRoot = path.join(temp, "rehearsal", `ghostty-vt-${label}`);
  if (fs.existsSync(proofRoot)) throw new Error(`${proofRoot} already exists`);
  const env = { ...process.env, CARGO_INCREMENTAL: "0", DURE_GHOSTTY_VT_CACHE_ROOT: proofRoot };
  delete env.RUSTC_WRAPPER;
  if (compileCache === "sccache") env.RUSTC_WRAPPER = "sccache";
  const logFile = out.replace(/\.json$/, ".log");
  const statsFile = out.replace(/\.json$/, ".sccache.json");
  const started = Date.now();
  const exitCode = await runLogged(
    "node",
    [
      "../scripts/run-with-foreground-priority.mjs",
      "--label",
      `release build rehearsal (${label})`,
      "--",
      ...guardedBuildCommand(compileCache, statsFile),
    ],
    { cwd: source, env, logFile },
  );
  const durationMs = Date.now() - started;
  const stats = compileCache === "sccache" && fs.existsSync(statsFile)
    ? sccacheCounts(JSON.parse(fs.readFileSync(statsFile, "utf8") || "null"))
    : null;
  const free = fs.statfsSync(temp);
  const result = {
    label,
    ref,
    commit: git("rev-parse", "HEAD"),
    compileCache,
    exitCode,
    durationMs,
    cargoBuildMs: cargoBuildTimes(fs.readFileSync(logFile, "utf8")),
    sccache: stats,
    freeBytesAfter: free.bavail * free.bsize,
    outputs: digestTree(source, STAGED_OUTPUTS),
    proofs: digestTree(proofRoot, ["artifacts"]),
  };
  fs.writeFileSync(out, `${JSON.stringify(result, null, 2)}\n`);
  if (exitCode !== 0) throw new Error(`the ${label} build exited with ${exitCode}`);
}

const minutes = (milliseconds) => `${(milliseconds / 60_000).toFixed(1)} min`;

function differences(left, right) {
  const paths = [...new Set([...Object.keys(left), ...Object.keys(right)])].sort();
  return paths.filter((file) => left[file] !== right[file]);
}

/** The Markdown report and whether any two builds of one commit differ. */
export function rehearsalReport(results) {
  const lines = [
    "### Release build rehearsal",
    "",
    "| Build | Commit | Compile cache | Build | Cargo builds | sccache hits / misses / errors | Free disk after |",
    "| --- | --- | --- | ---: | ---: | --- | ---: |",
  ];
  for (const result of results) {
    const cargo = result.cargoBuildMs.reduce((sum, value) => sum + value, 0);
    const cache = result.sccache ? `${result.sccache.hits} / ${result.sccache.misses} / ${result.sccache.errors}` : "–";
    lines.push(
      `| ${result.label} | \`${result.commit.slice(0, 12)}\` | ${result.compileCache} | ${minutes(result.durationMs)} | ` +
        `${minutes(cargo)} (${result.cargoBuildMs.length}) | ${cache} | ${(result.freeBytesAfter / 2 ** 30).toFixed(1)} GiB |`,
    );
  }
  lines.push("");
  let differ = false;
  for (const [index, left] of results.entries()) {
    for (const right of results.slice(index + 1)) {
      if (left.commit !== right.commit) continue;
      const changed = differences(left.outputs, right.outputs);
      differ ||= changed.length > 0;
      lines.push(
        changed.length === 0
          ? `- ${left.label} and ${right.label} built \`${left.commit.slice(0, 12)}\` into identical outputs (${Object.keys(left.outputs).length} files).`
          : `- **${left.label} and ${right.label} built \`${left.commit.slice(0, 12)}\` into different outputs:** ${changed.slice(0, 20).map((file) => `\`${file}\``).join(", ")}${changed.length > 20 ? ", …" : ""}`,
      );
    }
  }
  const proofSets = new Set(results.map((result) => JSON.stringify(result.proofs)));
  lines.push(
    proofSets.size === 1
      ? "- Every build produced identical Ghostty VT proofs from the pinned inputs."
      : `- The Ghostty VT proofs differ between builds (${proofSets.size} distinct sets).`,
  );
  return { markdown: `${lines.join("\n")}\n`, differ };
}

function options(args) {
  const parsed = {};
  for (let index = 0; index < args.length; index += 2) {
    const [flag, value] = [args[index], args[index + 1]];
    if (!flag?.startsWith("--") || value === undefined) throw new Error(`unexpected argument ${flag}`);
    parsed[flag.slice(2).replace(/-(\w)/g, (_, letter) => letter.toUpperCase())] = value;
  }
  return parsed;
}

if (import.meta.main) {
  const [command, ...args] = process.argv.slice(2);
  try {
    if (command === "build") {
      const { label, ref, compileCache, out } = options(args);
      if (!label || !ref || !compileCache || !out) throw new Error("build needs --label, --ref, --compile-cache and --out");
      await build({ label, ref, compileCache, out });
    } else if (command === "report" && args.length > 0) {
      const { markdown, differ } = rehearsalReport(args.map((file) => JSON.parse(fs.readFileSync(file, "utf8"))));
      console.log(markdown);
      if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, markdown);
      if (differ) process.exitCode = 1;
    } else {
      throw new Error("usage: release-build-rehearsal.mjs build --label … --ref … --compile-cache none|sccache --out … | report <result.json>…");
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
