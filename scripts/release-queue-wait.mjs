#!/usr/bin/env node
// Appends to the step summary how long this release's jobs, and the public CI
// runs on its source commit, waited for runners. Both draw on the same hosted
// macOS pool, so a saturated pool shows here.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { queueWaitSection } from "./lib/ci-queue-wait.mjs";

const FULL_SHA = /^[0-9a-f]{40}$/i;
const RUN_ID = /^[1-9]\d*$/;
const PUBLIC_CI_WORKFLOW = "public-repository.yml";
const PUBLIC_CI_RUN_LIMIT = 5;
// A release lists about a dozen jobs and public CI about fifty.
const JOB_PAGE_LIMIT = 5;

function latestJobs(api, repository, runId) {
  const jobs = [];
  for (let page = 1; page <= JOB_PAGE_LIMIT; page += 1) {
    const listing = api(
      `repos/${repository}/actions/runs/${runId}/jobs?filter=latest&per_page=100&page=${page}`,
    );
    if (!Array.isArray(listing?.jobs)) throw new Error(`job listing of run ${runId} is incomplete`);
    jobs.push(...listing.jobs);
    if (listing.jobs.length === 0 || jobs.length >= listing.total_count) return jobs;
  }
  throw new Error(`run ${runId} lists more than ${JOB_PAGE_LIMIT} pages of jobs`);
}

function runSection(api, repository, run, title, nowMs) {
  return queueWaitSection({
    title: `${title} [${run.id}](${run.html_url})`,
    run,
    jobs: latestJobs(api, repository, run.id),
    nowMs,
  });
}

export function releaseQueueWaitSummary({ api, repository, releaseRunId, sourceSha, nowMs = Date.now() }) {
  if (!RUN_ID.test(String(releaseRunId))) throw new Error("a release run id is required");
  const sections = [
    "### Runner queue wait",
    "",
    "Time each job waited from being queued to a runner starting it, including any environment approval.",
    "",
    runSection(api, repository, api(`repos/${repository}/actions/runs/${releaseRunId}`), "Release run", nowMs),
  ];
  if (!FULL_SHA.test(sourceSha ?? "")) {
    sections.push("No source commit was admitted, so no public CI run is reported.", "");
    return sections.join("\n");
  }
  const runs = api(
    `repos/${repository}/actions/workflows/${PUBLIC_CI_WORKFLOW}/runs?head_sha=${sourceSha}&per_page=${PUBLIC_CI_RUN_LIMIT}`,
  ).workflow_runs;
  if (!Array.isArray(runs)) throw new Error("public CI run listing is incomplete");
  if (runs.length === 0) sections.push(`No public CI run exists for \`${sourceSha.slice(0, 12)}\`.`, "");
  for (const run of runs) {
    const outcome = run.conclusion ?? run.status;
    sections.push(runSection(api, repository, run, `Public CI (${run.event}, ${outcome}) run`, nowMs));
  }
  return sections.join("\n");
}

function gitHubApi(route) {
  return JSON.parse(
    execFileSync("gh", ["api", route], {
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    }),
  );
}

if (import.meta.main) {
  try {
    const [releaseRunId, sourceSha, ...extra] = process.argv.slice(2);
    if (extra.length > 0) throw new Error("Usage: node scripts/release-queue-wait.mjs <release-run-id> [<source-sha>]");
    const summary = releaseQueueWaitSummary({
      api: gitHubApi,
      repository: process.env.GITHUB_REPOSITORY,
      releaseRunId,
      sourceSha,
    });
    console.log(summary);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
