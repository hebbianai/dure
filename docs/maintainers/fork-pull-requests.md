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

A pull request leaves its macOS checks to the merge queue unless it changes what
only a Mac can check ([rule](../../CONTRIBUTING.md#checks-and-review)). A change
in `src-tauri` or `hmux` should pass them before it is queued, because a failure
in the queue takes it out and starts everything behind it again. When the author
can't run the local gate on a Mac, set the label `ci: macos`, then rerun all jobs
of the pull request's `Public repository` run and of its `Windows desktop
installer` run. Runs read the label when they start: setting it starts nothing,
and a rerun of the failed jobs keeps the run's plan.

```sh
gh pr edit <number> --repo hebbianai/dure --add-label "ci: macos"
gh run list --repo hebbianai/dure --workflow public-repository.yml --commit <full SHA of the pull request's head>
gh run list --repo hebbianai/dure --workflow windows-desktop.yml --commit <full SHA of the pull request's head>
# all jobs
gh run rerun <run> --repo hebbianai/dure
```

## 3. Rerun failed jobs on request

When the author names a job that failed for a reason outside their change, such
as a known flaky test or a download error, rerun it:

```sh
gh run rerun <run> --repo hebbianai/dure --failed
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
author merges `main` into their branch. A maintainer can update the branch
(`gh pr update-branch <number> --repo hebbianai/dure`) only when the author
allows edits by maintainers, which GitHub doesn't offer for a fork that an
organization owns. A branch that is only behind `main` needs no update: the
merge queue checks it on top of the latest `main`.

## 6. Queue it, and say why it came back

Once the checks pass, queue it:

```sh
node scripts/enqueue-pull-request.mjs <number>
```

It waits until the pull request is merged or comes back, and prints the reason.
The author can't queue it again and sees no reason on the pull request, so when
it comes back, comment with the failed jobs and a link to the run. Queue it again
once they have fixed it.

## A red Dependency advisories check on every pull request

A new advisory against a shipped dependency fails `Dependency advisories` on
every code pull request, including those that don't touch the dependency. On
those, its summary says that the failure is not from the pull request. The
[nightly audit of main](../../.github/workflows/dependency-advisories-of-main.yml)
opens one issue while it fails. Fix it on `main`: update the dependency, or
record an exception with its reason in
[dependency-advisories.yml](../../.github/workflows/dependency-advisories.yml).
Then the authors push again.
