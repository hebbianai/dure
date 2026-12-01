// How long GitHub Actions jobs waited for a runner, per runner class: the
// runs-on labels a job asked for. A job's wait runs from being queued to a
// runner starting it; it includes any environment approval, which the jobs API
// does not report separately. A run's start delay is the time it waited
// before any job, such as behind its concurrency group. A rerun moves the run's
// start to its latest attempt and keeps jobs that earlier attempts finished,
// whose start then precedes their listed queue time; neither is measured.

const NOT_STARTED = new Set(["queued", "waiting", "pending", "requested"]);
// A release lists about a dozen jobs and public CI about fifty.
const JOB_PAGE_LIMIT = 5;

/** Whether a job is still waiting for a runner, or for an approval before one. */
export function jobIsWaiting(job) {
  return NOT_STARTED.has(job?.status);
}

/** Every job of a run's latest attempt, read through `api(route)` page by page. */
export function latestRunJobs(api, repository, runId) {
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

const elapsedMs = (from, to) => {
  const start = Date.parse(from ?? "");
  const end = typeof to === "number" ? to : Date.parse(to ?? "");
  return Number.isFinite(start) && Number.isFinite(end) && end >= start ? end - start : null;
};

export function formatDuration(milliseconds) {
  const seconds = Math.round(milliseconds / 1000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const pad = (value) => String(value).padStart(2, "0");
  if (minutes < 60) return `${minutes}m ${pad(seconds % 60)}s`;
  return `${Math.floor(minutes / 60)}h ${pad(minutes % 60)}m`;
}

export function runnerClass(job) {
  return Array.isArray(job?.labels) && job.labels.length > 0 ? job.labels.join(", ") : "unlabelled";
}

/** Per runner class, longest wait first: job count, longest and total wait, jobs still waiting. */
export function queueWaitByRunnerClass(jobs, nowMs) {
  const classes = new Map();
  for (const job of jobs) {
    if (job?.conclusion === "skipped") continue;
    const waiting = jobIsWaiting(job);
    const wait = elapsedMs(job?.created_at, waiting ? nowMs : job?.started_at);
    if (wait === null) continue;
    const name = runnerClass(job);
    const entry = classes.get(name) ?? { runnerClass: name, jobs: 0, longestMs: 0, totalMs: 0, waiting: 0 };
    entry.jobs += 1;
    entry.longestMs = Math.max(entry.longestMs, wait);
    entry.totalMs += wait;
    entry.waiting += waiting ? 1 : 0;
    classes.set(name, entry);
  }
  return [...classes.values()].sort(
    (left, right) => right.longestMs - left.longestMs || left.runnerClass.localeCompare(right.runnerClass),
  );
}

/** One Markdown section for a run: its start delay and a table of runner classes. */
export function queueWaitSection({ title, run, jobs, nowMs }) {
  const lines = [`#### ${title}`, ""];
  const attempt = run?.run_attempt ?? 1;
  const startDelay = attempt === 1 ? elapsedMs(run?.created_at, run?.run_started_at) : null;
  if (startDelay !== null) lines.push(`Run start delay: ${formatDuration(startDelay)}.`, "");
  if (attempt > 1) lines.push(`Attempt ${attempt}: only jobs queued by this attempt are measured.`, "");
  const classes = queueWaitByRunnerClass(jobs, nowMs);
  if (classes.length === 0) return [...lines, "No job reached a runner queue.", ""].join("\n");
  lines.push("| Runner class | Jobs | Longest wait | Total wait |", "| --- | ---: | ---: | ---: |");
  for (const entry of classes) {
    const still = entry.waiting > 0 ? ` (${entry.waiting} still waiting)` : "";
    lines.push(
      `| ${entry.runnerClass} | ${entry.jobs} | ${formatDuration(entry.longestMs)}${still} | ${formatDuration(entry.totalMs)} |`,
    );
  }
  return [...lines, ""].join("\n");
}
