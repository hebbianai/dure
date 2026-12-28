import { execFileSync } from "node:child_process";
import fs from "node:fs";

function ghJson(route, environment) {
  return JSON.parse(execFileSync("gh", ["api", route], {
    encoding: "utf8", env: environment, stdio: ["ignore", "pipe", "inherit"], timeout: 60_000,
  }));
}

function ghDownload({ repository, run, name, directory, environment }) {
  execFileSync("gh", ["run", "download", run, "--repo", repository, "--name", name, "--dir", directory], {
    env: environment, stdio: "inherit", timeout: 15 * 60_000,
  });
}

const FAILED_ASKS = 5;

// Wait for a producer in this workflow run. Supplies arrive on success,
// staged programs while the producer is still building the desktop.
export async function takeRunArtifact({
  jobName,
  duringBuild = false,
  name,
  directory,
  environment = process.env,
  api = (route) => ghJson(route, environment),
  download = ghDownload,
  wait = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)),
  now = Date.now,
  // The supply job's own 150 minutes, and a wait for its runner.
  timeoutMs = 180 * 60_000,
  // A job that passed may list its artifact a moment later, but not much later.
  listedWithinMs = 5 * 60_000,
  pollMs = 60_000,
  log = console.log,
}) {
  const repository = environment.GITHUB_REPOSITORY;
  const runId = environment.GITHUB_RUN_ID;
  if (!/^[\w.-]+\/[\w.-]+$/u.test(repository ?? "") || !/^\d+$/u.test(runId ?? "")) {
    throw new Error("taking a release artifact needs this run's GITHUB_REPOSITORY and GITHUB_RUN_ID");
  }
  const jobsRoute = "jobs?filter=latest&per_page=100";
  const artifactsRoute = `artifacts?name=${encodeURIComponent(name)}`;
  // Each question counts its own failures, so one that keeps failing surfaces.
  const failures = new Map();
  const ask = (route) => {
    try {
      const answer = api(`repos/${repository}/actions/runs/${runId}/${route}`);
      failures.delete(route);
      return answer;
    } catch (error) {
      const failed = (failures.get(route) ?? 0) + 1;
      failures.set(route, failed);
      if (failed >= FAILED_ASKS) throw new Error(`GitHub did not answer about ${name} ${failed} times in a row: ${error.message}`);
      log(`GitHub did not answer about ${name}; asking again: ${error.message}`);
      return null;
    }
  };
  const started = now();
  let passed = null;
  for (;;) {
    if (passed && now() - passed.at > listedWithinMs) throw new Error(`${passed.job} passed but this run keeps no ${name}`);
    const jobs = ask(jobsRoute);
    const job = jobs?.jobs?.find((entry) => jobName.test(entry.name));
    if (job?.status === "completed" && job.conclusion !== "success") {
      throw new Error(`${job.name} ended ${job.conclusion} without keeping ${name}`);
    }
    if (jobs && (duringBuild || !job || job.status === "completed")) {
      const answer = ask(artifactsRoute);
      const listed = answer?.artifacts?.filter((artifact) => artifact.name === name);
      if (listed?.some((artifact) => !artifact.expired)) break;
      if (listed?.length) {
        throw new Error(`${name} has expired; re-run ${job?.name ?? name}, then Re-run failed jobs`);
      }
      if (job?.status === "completed" && answer) passed ??= { at: now(), job: job.name };
    }
    if (!passed && now() - started > timeoutMs) {
      throw new Error(`${name} did not appear in this run within ${Math.round(timeoutMs / 60_000)} min`);
    }
    await wait(pollMs);
  }
  log(`Taking ${name} after ${Math.round((now() - started) / 1000)} s`);
  // One more try for a failed download, into a folder of its own.
  let archive = `${directory}-archive`;
  for (const last of [false, true]) {
    fs.mkdirSync(archive);
    try {
      download({ repository, run: runId, name, directory: archive, environment });
      return archive;
    } catch (error) {
      if (last) throw error;
      log(`Downloading ${name} failed; trying once more: ${error.message}`);
      archive = `${directory}-archive-again`;
    }
  }
}
