import { validBranch } from "./contracts/agent-spawn-worktree.mjs";
import { DURE_SLUG_RULE, isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { executeGithubCli } from "./github-cli.mjs";
import { githubReadRepository } from "./github-read-policy.mjs";
import { LEAD_APPROVED_LABEL, LEAD_MERGE_POLICIES } from "./lead-run-prompt.mjs";
import { workerBrief } from "./lead-worker-brief.mjs";
import { missingOptionValue } from "./option-value.mjs";
import { runPromptRefusal } from "./run-prompt.mjs";

const LABELS = [
  { name: "lead:claimed", color: "0E8A16", description: "A lead agent has started a worker on this issue" },
  { name: "needs:founder", color: "D93F0B", description: "Needs a product decision from a person" },
  { name: LEAD_APPROVED_LABEL, color: "1D76DB", description: "A person approved this pull request for the lead to merge" },
];

// With no branch argument, GitHub returns the queue of the default branch.
const MERGE_RULES = `query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    defaultBranchRef { name }
    mergeQueue { url }
  }
}`;

function repositoryName(value) {
  // Keep the original case. The share command also accepts a host.
  try {
    githubReadRepository(value);
    if (value.split("/").length === 2) return value;
  } catch {
    // The shared error suggests an optional host that this command cannot take.
  }
  throw new Error("Use --repo OWNER/REPO to select the GitHub repository.");
}

function parseLead([action, ...args]) {
  const options = { "--repo": "OWNER/REPO", "--merge-policy": undefined };
  if (action === "brief") {
    options["--worktree"] = undefined;
    options["--checks"] = "the project check commands";
  }
  const values = new Map();
  let issue;
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === "--json") {
      values.set(arg, true);
    } else if (Object.hasOwn(options, arg)) {
      const value = args[++i];
      if (!value?.trim() || value.startsWith("--")) throw new Error(missingOptionValue(arg, options[arg]));
      if (values.has(arg)) throw new Error(`Give ${arg} only once.`);
      values.set(arg, value);
    } else if (action === "brief" && issue === undefined && !arg.startsWith("--")) {
      issue = arg;
    } else {
      throw new Error(`Remove ${JSON.stringify(arg)} from dure lead ${action} or see dure lead --help.`);
    }
  }
  const mergePolicy = values.get("--merge-policy") ?? "auto";
  if (!LEAD_MERGE_POLICIES.includes(mergePolicy)) {
    throw new Error(`--merge-policy is ${LEAD_MERGE_POLICIES.join(" or ")}.`);
  }
  const repository = values.has("--repo") ? repositoryName(values.get("--repo")) : undefined;
  const common = { action, repository, mergePolicy, json: values.has("--json") };
  if (action === "labels") return common;
  if (!/^[1-9][0-9]*$/.test(issue) || !Number.isSafeInteger(Number(issue))) {
    throw new Error("Give dure lead brief a positive issue number.");
  }
  const worktree = values.get("--worktree") ?? `work-${issue}`;
  if (!isDureSlugV1(worktree)) throw new Error(`--worktree takes a name of ${DURE_SLUG_RULE}.`);
  const checks = values.get("--checks");
  const refusal = runPromptRefusal(checks);
  if (refusal?.details?.character) {
    throw new Error(`--checks contains the control character ${refusal.details.character}, so remove it.`);
  }
  if (refusal) throw new Error("Shorten --checks so the brief fits in a Run prompt.");
  return { ...common, issue: Number(issue), branch: `agent/${worktree}`, checks };
}

async function gh(args) {
  const result = await executeGithubCli(args);
  const { error, stderr } = result;
  if (error?.code === "ENOENT") throw new Error("gh was not found, so install gh and run gh auth login.");
  if (error?.killed) throw new Error("GitHub timed out, so check your connection and try again.");
  const signedOut = /gh auth login|not logged in|not authenticated|signed out|HTTP 401|bad credentials/i;
  if (error && (error.code === 4 || signedOut.test(stderr))) {
    throw new Error("gh is signed out, so run gh auth login and try again.");
  }
  return result;
}

async function readGithub(args, problem) {
  const { error, stdout } = await gh(args);
  if (error) throw new Error(problem);
  try {
    return JSON.parse(stdout);
  } catch {
    throw new Error("GitHub returned unreadable data, so check gh and try again.");
  }
}

async function checkoutRepository() {
  const checkout = await readGithub(
    ["repo", "view", "--json", "nameWithOwner"],
    "gh could not read this checkout, so check repository access or pass --repo OWNER/REPO.",
  );
  return repositoryName(checkout?.nameWithOwner);
}

async function mergeRules(repository) {
  const [owner, name] = repository.split("/");
  const problem = `gh could not read the default branch and merge queue for ${repository}, so check repository access and try again.`;
  const response = await readGithub(
    ["api", "graphql", "-f", `owner=${owner}`, "-f", `name=${name}`, "-f", `query=${MERGE_RULES}`],
    problem,
  );
  const repo = response?.data?.repository;
  const base = repo?.defaultBranchRef?.name;
  // GraphQL can return partial data and a null queue on a field error.
  if (!validBranch(base)) throw new Error(problem);
  if (response.errors !== undefined && (!Array.isArray(response.errors) || response.errors.length > 0)) {
    throw new Error(problem);
  }
  if (repo.mergeQueue === null) return { base, mergeQueue: false };
  const url = repo.mergeQueue?.url;
  if (typeof url !== "string" || !URL.canParse(url)) throw new Error(problem);
  return { base, mergeQueue: true };
}

async function ensureLabel(repository, { name, color, description }) {
  const read = ["api", `repos/${repository}/labels/${name}`, "--silent"];
  const existing = await gh(read);
  if (!existing.error) return "already there";
  if (!/HTTP 404\b/.test(existing.stderr)) return "failed";
  const creation = await gh([
    "label", "create", name, "--repo", repository, "--color", color, "--description", description,
  ]);
  if (!creation.error) return "made";
  // Someone else may have created it since the first read.
  return (await gh(read)).error ? "failed" : "already there";
}

export async function runLeadCommand(args, fail) {
  try {
    const { action, json, repository: requested, mergePolicy, issue, branch, checks } = parseLead(args);
    const repository = requested ?? await checkoutRepository();
    const report = { schemaVersion: 1, apiVersion: "dure.lead/v1", kind: `dure.lead.${action}`, repository };
    if (action === "brief") {
      const details = { ...report, ...await mergeRules(repository), mergePolicy, issue, branch };
      const brief = workerBrief({ ...details, checks });
      if (runPromptRefusal(brief)) throw new Error("Shorten --checks so the brief fits in a Run prompt.");
      process.stdout.write(json ? JSON.stringify({ ...details, brief }) + "\n" : brief);
      return;
    }

    const labels = [];
    for (const label of LABELS) {
      if (label.name === LEAD_APPROVED_LABEL && mergePolicy !== "review") continue;
      labels.push({ name: label.name, status: await ensureLabel(repository, label) });
    }
    const failed = labels.filter(({ status }) => status === "failed").map(({ name }) => name);
    if (failed.length < labels.length || json) {
      const output = json ? JSON.stringify({ ...report, mergePolicy, labels })
        : labels.map(({ name, status }) => `${name} ${status}`).join("\n");
      process.stdout.write(output + "\n");
    }
    if (failed.length) {
      throw new Error(`gh could not set up ${failed.join(", ")} in ${repository}, so check label access and try again.`);
    }
  } catch (error) {
    fail(error.message);
  }
}
