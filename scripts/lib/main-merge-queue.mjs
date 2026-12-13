// GitHub checks each entry of main's merge queue on a branch it makes for that
// entry, named after the pull request and the commit the entry was put on top
// of. When the checks pass, it puts exactly the checked commit on main (#1598).
export const MERGE_QUEUE_BRANCH_PREFIX = "gh-readonly-queue/main/";
const ENTRY_BRANCH = new RegExp(`^${MERGE_QUEUE_BRANCH_PREFIX}pr-\\d+-([0-9a-f]{40})$`);

/** The commit an entry's branch says it was put on top of, or null for any other branch. */
export function mergeQueueEntryBase(branch) {
  return ENTRY_BRANCH.exec(branch ?? "")?.[1] ?? null;
}
