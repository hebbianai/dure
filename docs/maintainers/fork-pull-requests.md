# Pull requests from forks

A pull request from a fork runs the same required checks as one from a branch of
this repository, and none is skipped. Its author has no write access here, so
they can't approve its runs, set a label, start a workflow or rerun a job. A
maintainer does those, in this order. What the author sees is in
[Pending or red checks](../../CONTRIBUTING.md#pending-or-red-checks).

## 1. Approve its runs

The repository holds the workflow runs of a pull request whose author is new to
GitHub and has nothing merged here yet (Settings → Actions → General, "Approval
for running fork pull request workflows from contributors"). Until a maintainer
approves them, `Public repository checks` shows as *Expected*.

Before you approve, read what the pull request changes under `.github/` and
`scripts/`. A `pull_request` run uses the workflows and scripts of the pull
request itself. A fork's run gets a read-only token and no secrets, but it runs
on the account's runners.

Approve on the pull request's page with **Approve workflows to run**, or:

```sh
# the runs that wait for approval
gh api 'repos/hebbianai/dure/actions/runs?status=action_required' \
  --jq '.workflow_runs[] | [.id, .name, .head_repository.full_name, .head_branch] | @tsv'
gh api --method POST repos/hebbianai/dure/actions/runs/<run>/approve
```

When a later push waits again, approve that one as well. This ends once the
author has a merged pull request.

## 2. Run its macOS checks when it needs them

A pull request leaves its macOS checks to the merge queue unless it has the label
`ci: macos` ([rule](../../CONTRIBUTING.md#checks-and-review)). Its queue entry
runs them, and a failure there takes it out and starts everything behind it
again. When a change is particular to macOS and the author can't run the local
gate on a Mac, set the label `ci: macos`, then rerun all jobs of the pull
request's `Public repository` run and of its `Windows desktop installer` run.
Runs read the label when they start: setting it starts nothing, and a rerun of
the failed jobs keeps the run's plan. From a checkout of `main`, with your own
`gh` login:

```sh
node scripts/fork-pr.mjs <number> --macos
```

It sets the label, then starts both runs of the pull request's head again from
the beginning, after cancelling one that is still going.

## 3. Rerun failed jobs on request

When the author names a job that failed for a reason outside their change, such
as a known flaky test or a download error, rerun the failed jobs of the pull
request's finished runs:

```sh
node scripts/fork-pr.mjs <number> --rerun-failed
```

A rerun of failed jobs asks for no new [hosted macOS
turn](../../CONTRIBUTING.md#checks-and-review), so rerun a hosted macOS job only
while no release, `main` or merge queue job waits for such a runner.

## 4. Urgent fixes

[urgent-pull-request.yml](../../.github/workflows/urgent-pull-request.yml) does
nothing for a fork. After you set the label `ci: urgent`, start its waiting
checks again with your own `gh` login, from a checkout of `main`:

```sh
GITHUB_REPOSITORY=hebbianai/dure PULL_REQUEST=<number> node scripts/restart-urgent-checks.mjs
```

Remove the label when the pull request closes, as [the urgent
label](ci-switches.md#the-label-for-urgent-pull-requests) describes.

## 5. Conflicts

GitHub starts no `pull_request` run while a pull request has conflicts. The
author merges `main` into their branch and resolves them. A maintainer can push
that merge to the fork's branch only when the author allows edits by
maintainers, which GitHub doesn't offer for a fork that an organization owns.
A branch that is only behind `main` needs no update: the merge queue checks it
on top of the latest `main`.

## 6. Queue it, and say why it came back

Once the checks pass, queue it:

```sh
node scripts/enqueue-pull-request.mjs <number>
```

It waits until the pull request is merged or comes back, and prints the reason.
When the queue's checks fail,
[merge-queue-failure-comment.yml](../../.github/workflows/merge-queue-failure-comment.yml)
comments on the pull request with the failed jobs and a link to the run. The
author can't queue it again, so queue it again once they have fixed it. For a
job that failed for a reason outside the change, queue it again without a fix.

## A red Dependency advisories check on every pull request

A new advisory against a shipped dependency fails `Dependency advisories` on
every code pull request, including those that don't touch the dependency. On
those, its summary says that the failure is not from the pull request. The
[nightly audit of main](../../.github/workflows/dependency-advisories-of-main.yml)
opens one issue while it fails. Fix it on `main`: update the dependency, or
record an exception with its reason in
[dependency-advisories.yml](../../.github/workflows/dependency-advisories.yml).
Then the authors push again.
