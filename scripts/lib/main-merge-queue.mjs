// GitHub checks each entry of main's merge queue on a branch it makes for that
// entry, named after the pull request and the commit the entry was put on top
// of. When the checks pass, it puts exactly the checked commit on main (#1598).
export const MERGE_QUEUE_BRANCH_PREFIX = "gh-readonly-queue/main/";
const ENTRY_BRANCH = new RegExp(`^${MERGE_QUEUE_BRANCH_PREFIX}pr-(\\d+)-([0-9a-f]{40})$`);

/** The commit an entry's branch says it was put on top of, or null for any other branch. */
export function mergeQueueEntryBase(branch) {
  return ENTRY_BRANCH.exec(branch ?? "")?.[2] ?? null;
}

/** The commits that have a merge queue branch now, through `api(route)`. GitHub makes
 * an entry's branch before it starts the entry's runs, and deletes it once the entry
 * is replaced, removed or merged. */
export function queueBranchCommits({ api, repository }) {
  const branches = api(`repos/${repository}/git/matching-refs/heads/${MERGE_QUEUE_BRANCH_PREFIX}?per_page=100`);
  if (!Array.isArray(branches)) throw new Error("the merge queue branch listing is incomplete");
  return new Set(branches.map((branch) => branch.object.sha));
}

/** Whether GitHub replaced or removed the merge queue entry on commit `entry`: it has
 * no branch among `branches` (queueBranchCommits), and it is not on main. An entry
 * that landed has no branch either; main moves before GitHub deletes it. Throws when
 * GitHub's comparison says neither. */
export function entryReplaced({ api, repository, entry, branches }) {
  if (branches.has(entry)) return false;
  const { status } = api(`repos/${repository}/compare/${entry}...main`) ?? {};
  if (status === "ahead" || status === "identical") return false;
  if (status === "behind" || status === "diverged") return true;
  throw new Error(`GitHub compared ${entry} with main as ${JSON.stringify(status)}`);
}

/** The plan job's step that stops a merge queue run whose entry GitHub replaced or
 * removed (public-repository.yml). A run it stopped says nothing about the change. */
export const REPLACED_ENTRY_STEP = "Stop if GitHub replaced this merge queue entry";

/** The number of the pull request an entry's branch is for, or null for any other branch. */
export function mergeQueueEntryPullRequest(branch) {
  const number = ENTRY_BRANCH.exec(branch ?? "")?.[1];
  return number ? Number(number) : null;
}

// A pull request's place in the queue, and the last time the queue gave it back.
// The removal's beforeCommit is the commit of the entry it took out: the head of
// that entry's merge_group runs.
const QUEUE_STATE = `query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      id state headRefOid isMergeQueueEnabled mergeable
      mergeCommit { oid }
      mergeQueueEntry { state position headCommit { oid } }
      timelineItems(last: 1, itemTypes: [REMOVED_FROM_MERGE_QUEUE_EVENT]) {
        nodes { ... on RemovedFromMergeQueueEvent { id reason createdAt beforeCommit { oid } } }
      }
    }
  }
}`;

/** A pull request's merge queue state through `graphql(query, variables)`. */
export function readQueueState({ graphql, repository, number }) {
  const [owner, name] = repository.split("/");
  const pull = graphql(QUEUE_STATE, { owner, name, number: Number(number) }).repository?.pullRequest;
  if (!pull) throw new Error(`pull request #${number} is unreadable`);
  return pull;
}

/** The last removal from the queue in a state from readQueueState, or null. */
export const lastQueueRemoval = (pull) => pull.timelineItems.nodes.at(-1) ?? null;

/** The state of an entry that no run checks yet. Every other state is further on. */
export const WAITING_ENTRY = "QUEUED";

/** The state of an entry that conflicts with main or with an entry ahead of it.
 * Only the pull request's own `mergeable` tells which: CONFLICTING is main. */
export const UNMERGEABLE_ENTRY = "UNMERGEABLE";

const QUEUE_ENTRIES = `query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    mergeQueue(branch: "main") {
      entries(first: 100) { nodes { state pullRequest { id number headRefOid } } }
    }
  }
}`;

/** The entries of main's merge queue in their order: `{ state, id, number, headRefOid }`. */
export function readQueueEntries({ graphql, repository }) {
  const [owner, name] = repository.split("/");
  const queue = graphql(QUEUE_ENTRIES, { owner, name }).repository?.mergeQueue;
  if (!queue) throw new Error("the merge queue is unreadable");
  return queue.entries.nodes.map(({ state, pullRequest }) => ({ state, ...pullRequest }));
}
