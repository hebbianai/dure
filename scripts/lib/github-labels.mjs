// Labels as switches of the CI. They are read through `api(route)` at the moment
// they matter: the labels in an event's payload are as old as the event, and a
// rerun still carries them.

/** The names of an open pull request's labels, read now; none once it is closed. */
export function openPullRequestLabels({ api, repository, pullRequest }) {
  const { state, labels } = api(`repos/${repository}/issues/${pullRequest}`);
  return state === "open" ? labels.map((label) => label.name) : [];
}

/** Whether the repository has a label of this name now, in any letter case. */
export function repositoryHasLabel({ api, repository, name }) {
  try {
    api(`repos/${repository}/labels/${encodeURIComponent(name)}`);
    return true;
  } catch (error) {
    // gh reports a missing label like this. Anything else is not an answer.
    if (/HTTP 404/.test(`${error?.stderr ?? ""}${error instanceof Error ? error.message : error}`)) return false;
    throw error;
  }
}
