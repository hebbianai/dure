# CI switches

Four parts of the CI can be switched off at once, without a merge. Use them when
the part misbehaves: a revert would have to pass the same checks, and for the
first one it would wait in the very line it is meant to repair. They need write
access; the decision is the lead's or a maintainer's.

## The line for hosted macOS runners

Runs outside `main`, its merge queue and releases stand in one line for hosted
macOS runners and start one at a time, behind the merge queue
([rule](../../CONTRIBUTING.md#checks-and-review),
[decision](../../scripts/lib/hosted-macos-line.mjs)). While the repository has
the label `ci: macos line off`, the rule before it applies: a run yields to a
release for 5 hours and to `main` and the merge queue for 90 minutes, counted
from when it asked, and to no other run.

```sh
# off
gh label create "ci: macos line off" --repo hebbianai/dure \
  --description "While this label exists, the line for hosted macOS runners is off (docs/maintainers/ci-switches.md)"
# on again
gh label delete "ci: macos line off" --repo hebbianai/dure --yes
```

**While a release runs, this can make the wait longer.** The rule before yields to
a release until that is finished. The line yields only until the release's builds
have their runners.

The run at the front reads it every two minutes, before anything else, so it also
works while GitHub answers only in part. When no release runs, the runs that asked
more than 90 minutes ago then go one after the other, each in about a minute. The others still give `main`
and the merge queue what is left of their 90 minutes. The label only has to exist;
it is not put on anything. A repository variable can't do this: its value is fixed
when a job starts, and a workflow's token may not read it again.

To see why runs wait, look for the job `Hosted macOS turn / Wait for its turn` that
is running, not pending. There is one at the front of each line: the ordinary one,
the one for urgent pull requests, and a second ordinary one while more than 80
runs wait. Its log names the run it waits for at every look.

## The label for urgent pull requests

The public checks of a pull request with the label `ci: urgent` don't wait in that
line ([who sets it](../../CONTRIBUTING.md#checks-and-review)). They read the label
when they join the line. Checks that already stand further back can't read it, so
[urgent-pull-request.yml](../../.github/workflows/urgent-pull-request.yml) starts
them again. It also takes the label off when the pull request closes.

It does neither for a fork, nor for a label that Dependabot sets or a pull request
that it closes, nor while a pull request has conflicts, because GitHub starts no
checks then. Do it by hand in these cases, and while the workflow is switched off.
After a push that resolves conflicts the new checks read the label themselves.

```sh
# the checks that stand in the line
gh run list --repo hebbianai/dure --workflow public-repository.yml --commit <full SHA of the pull request's head>
gh run cancel <run> --repo hebbianai/dure
# once it has stopped: all jobs, because only a new start reads the label
gh run rerun <run> --repo hebbianai/dure
# after the pull request has closed
gh api --method DELETE "repos/hebbianai/dure/issues/<number>/labels/ci%3A%20urgent"
```

```sh
# off
gh workflow disable urgent-pull-request.yml --repo hebbianai/dure
# on again
gh workflow enable urgent-pull-request.yml --repo hebbianai/dure
```

## Leaving macOS checks to the merge queue

Pull requests leave their macOS checks to the merge queue, and the Windows
installer to the nightly build, unless they have the label `ci: macos`; the
installer also builds when they touch what needs it
([rule](../../CONTRIBUTING.md#checks-and-review)). While the repository has the
label `ci: macos on every pull request`, every pull request runs both itself
again.

```sh
# off: every pull request runs its macOS checks itself
gh label create "ci: macos on every pull request" --repo hebbianai/dure \
  --description "While it exists, pull requests run their macOS checks themselves (docs/maintainers/ci-switches.md)"
# on again
gh label delete "ci: macos on every pull request" --repo hebbianai/dure --yes
```

Runs read it when they start, so it counts for the next push, or for a rerun of
all jobs. The merge queue and `main` run every check either way. If GitHub can't
be read, a pull request runs its macOS checks itself.

Go back to the old rule when real macOS failures take more than one in twenty
entries out of the queue within a week.

## Cancelling the runs of replaced merge queue entries

When GitHub rebuilds merge queue entries,
[merge-queue-cleanup.yml](../../.github/workflows/merge-queue-cleanup.yml) cancels
the runs of the old ones. If it ever cancels a run that is still needed, its pull
request leaves the queue with `failed checks`, although nothing failed.

```sh
# off
gh workflow disable merge-queue-cleanup.yml --repo hebbianai/dure
# on again
gh workflow enable merge-queue-cleanup.yml --repo hebbianai/dure
```

Nothing else depends on it. While it is off, old runs keep their runners until
they finish; `gh run cancel <run>` ends one by hand.
