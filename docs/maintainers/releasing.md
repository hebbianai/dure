# Official macOS beta releases

Official builds default to the dispatch's exact `hebbianai/dure:main` commit.
A repository administrator may instead select a reviewed branch, tag or full
commit SHA in this repository. The [Release workflow](../../.github/workflows/release.yml)
creates a version-only commit, signed build and four-asset **draft** in
`hebbianai/dure`. With [Linux packages](#linux-packages) switched on, the same
draft also carries Linux x86_64 and arm64 AppImage and Debian packages. It does
not publish, install or restart a user's app.

## Provision once

The macOS jobs (`host-preflight`, `verification` and `build`) run on the
dedicated `dure-release` runner group unless a dispatch opts into the hosted
runner with `macos_runner=github-hosted`. A dispatch without that input, or
with `macos_runner=self-hosted`, behaves as before. The hosted runner is a
GitHub-hosted `macos-15` VM, a disposable Apple silicon machine for each job
with no other work on it. Releases there do not depend on the load of a shared
Mac and can run beside local work.

### Hosted runner

A hosted VM has no signing identity. Before the first
`macos_runner=github-hosted` dispatch, register two more secrets in the
`macos-release` environment:

- `APPLE_CERTIFICATE`: the Developer ID Application identity named by
  `APPLE_SIGNING_IDENTITY`, exported with its private key as a `.p12` file and
  base64-encoded.
- `APPLE_CERTIFICATE_PASSWORD`: the password chosen for that export.

On the Mac that holds the identity, export it from Keychain Access (My
Certificates, the `Developer ID Application: …` entry, Export, `.p12`) and
pipe it in so that neither value appears in a shell argument:

```sh
base64 -i DeveloperID.p12 | gh secret set APPLE_CERTIFICATE --env macos-release --repo hebbianai/dure
gh secret set APPLE_CERTIFICATE_PASSWORD --env macos-release --repo hebbianai/dure   # prompts
rm -P DeveloperID.p12
```

The build job imports the identity right before `tauri build`, from the
protected workflow checkout, into a keychain it creates under `RUNNER_TEMP`
(`scripts/manage-hosted-signing-keychain.sh prepare`). It deletes that
keychain after the DMG is signed. Only that import step receives the two
secrets. The build step never sees them, and the readiness check still refuses
`APPLE_CERTIFICATE` in its environment, so the bundler never imports a
certificate on its own. Before the tag exists, `host-preflight` or
`verification` evaluates only whether both secrets are set. When either is
missing, the run stops there and the version stays unused. Add the secrets, or
dispatch again without `macos_runner=github-hosted`.

Use the Apple ID notarization route on the hosted runner. The API-key route
needs `APPLE_API_KEY_PATH` to name a key file that is already on the runner,
and a fresh VM has none.

### Self-hosted runner group

Use a dedicated macOS ARM64 signing host with a logged-in Finder session.
Do not register a maintainer's daily-driver host for public pull requests.
Provision an organization runner group named `dure-release`, restricted to this
repository and `hebbianai/dure/.github/workflows/release.yml@refs/heads/main`;
its runners need the
`dure-release`, `macOS` and `ARM64` labels. Public PR/source checks stay on
GitHub-hosted runners and receive no publisher credentials.
The workflow must first exist on `main`: GitHub rejects a selected-workflow
runner-group rule for a workflow that is only present on a topic branch.
An organization runner administrator must verify the selected-workflow policy
is available and enforced before registration. Do not substitute an unrestricted
group when that policy is unavailable; choose separately isolated signing
infrastructure first. Environment approval alone does not protect a persistent
host from other workflows. See GitHub's
[runner-group access policy](https://docs.github.com/en/enterprise-cloud@latest/actions/how-tos/manage-runners/self-hosted-runners/manage-access).

### Signing environment

Create the `macos-release` environment with a main-only deployment policy,
`komojini` as its required reviewer, and administrator bypass disabled.
Register these secrets in that environment, in addition to the hosted
certificate above:

- `APPLE_SIGNING_IDENTITY`: the existing valid Developer ID Application identity.
- One notarization route: `APPLE_ID`, app-specific `APPLE_PASSWORD` and
  `APPLE_TEAM_ID`; or `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_PATH`.
  The API private-key file must already be privately provisioned on the runner.
- Optionally `APPLE_PROVISIONING_PROFILE`: the Developer ID provisioning profile
  that lets the main executable carry the keychain entitlement. See
  [Keychain entitlement](#keychain-entitlement).
- `TAURI_SIGNING_PRIVATE_KEY` and, when required, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
  Preserve the existing updater key: installed clients trust its shipped public
  key. Do not rotate it as a repository migration shortcut.

On the self-hosted runner, the runner's owner provisions the certificate and
its private key in that runner's signing keychain. The import helper refuses to
run on a self-hosted runner, so a persistent host's keychains are never
changed by a release.
Keep credentials out of issues, shell arguments, logs and Git. Existing GitHub
secret values cannot be read back for copying; use the original secure source or
a narrowly scoped organization secret policy.

Set environment variable `DURE_TELEMETRY_KEY` to the existing public telemetry
project token. The build refuses an empty value and checks the compiled binary.
Isolated Cargo/process ownership is unchanged on the self-hosted runner, and
its storage admission follows that host's build storage policy (see
[Build and install a local app](../../CONTRIBUTING.md#build-and-install-a-local-app)).
A release host that other worktrees also build on must opt in as a shared build
host to keep the 60 GiB floor and automatic safe reclaim. On a GitHub-hosted
runner, storage admission keeps no floor and reserves nothing (the `disposable`
host in `scripts/lib/disk-space.mjs`): the VM is discarded after the job and
shares its volume with no other build. A `macos-15` VM has about 46 GiB free.
That is below the 60 GiB floor and the 50 GiB full-build reservation used on a
shared build host, but well above what the release build uses.
On the signing host, after uploading the signed files, the build job removes
the outputs it left in its own release checkout (`git clean -ffdx` in `source/`,
about 8 GiB), even when an earlier step failed. A hosted VM is discarded with
them, after its [compiled dependencies](#compiled-dependencies) are saved. It does not touch the runner-owned Cargo target
generations under `_hebbian-ci-targets-v1` or anything else outside that checkout.
A cleanup failure only warns; it never fails a build that already uploaded its
signed files.
The hosted version job uses its scoped `GITHUB_TOKEN` to create only the release
branch/tag and request exact-tag CI; it does not need a private-repository deploy
key or a main-branch protection bypass.

### Keychain entitlement

Once `APPLE_PROVISIONING_PROFILE` is set, a release signs its main executable,
and nothing else in the bundle, with the entitlements in
[`src-tauri/macos-release.entitlements`](../../src-tauri/macos-release.entitlements):
the App ID `8L5WFHS4F9.io.hebbian.ade` and that App ID as its keychain access
group (#1441). Every one of them is restricted. The system starts the app only
when the Developer ID provisioning profile embedded beside them authorizes them.
An app it refuses is stopped at launch and can't update itself. Without the
secret, a release is signed as before and its build summary says so.

Make the profile once, in the Apple developer account, as the Account Holder or
an Admin:

1. **App ID** (skip it if `io.hebbian.ade` is already listed). Open
   [Identifiers](https://developer.apple.com/account/resources/identifiers/list)
   and click **+**. Choose **App IDs**, then **App**. Enter the description
   `Dure desktop` and the **Explicit** Bundle ID `io.hebbian.ade`, tick no
   capability, then click **Continue** and **Register**.
2. **Profile.** Open [Profiles](https://developer.apple.com/account/resources/profiles/list)
   and click **+**. Under **Distribution**, choose **Developer ID**. Choose the
   type **Mac** and the App ID `Dure desktop (8L5WFHS4F9.io.hebbian.ade)`. If
   asked for a certificate authority, choose **G2 Sub-CA**. Select the Developer
   ID Application certificate that `APPLE_SIGNING_IDENTITY` names, name the
   profile `Dure Developer ID`, then click **Generate** and **Download**.
3. **Secret.** The profile is not secret, since every shipped app carries it, but
   it stays with the other release material:

   ```sh
   base64 -i ~/Downloads/Dure_Developer_ID.provisionprofile | gh secret set APPLE_PROVISIONING_PROFILE --env macos-release --repo hebbianai/dure
   ```
4. **Check.** Before a release uses a new profile, and before
   `DURE_RELEASE_ENTITLEMENTS` goes back on, run the release's check alone on
   hosted Macs:

   ```sh
   gh workflow run macos-provisioning-check.yml --repo hebbianai/dure --ref main
   ```

   Approve its `macos-release` deployment once it asks, which is after its turn
   for hosted Macs. [Its two jobs](../../.github/workflows/macos-provisioning-check.yml),
   on macOS 15 and 26, run `scripts/check-macos-provisioning.mjs` as if the
   variable were on, with the identity in a keychain each job makes and
   removes. Both must pass, and they fail when the secret isn't set. When a
   part of the profile can't be read, the check stops at the first such part
   and names it, quoting what plutil or security said. Otherwise its refusal
   lists every problem it finds. A release on the self-hosted runner still
   runs the same check on that host before it builds.

Make a new profile and replace the secret when the build says the profile has
less than a year left, or when the Developer ID certificate is replaced: a
profile authorizes only the certificates it lists.

A release with the profile does this in its `build` job:

- `scripts/check-macos-provisioning.mjs`, before anything is built, refuses a
  profile that isn't a macOS Developer ID profile of this team for exactly that
  App ID, doesn't authorize every entitlement, doesn't list the signing
  certificate, or has less than 365 days left. It then signs a throwaway bundle
  of `scripts/native/keychain-access-probe.c` with the same profile,
  entitlements and identity. The bundle must start and get its access group, and
  must be refused a group it doesn't hold. The same bundle without the profile
  must be stopped at launch, and an ad-hoc copy must be refused the group. The
  probe only looks up an item that never exists.
- Tauri signs every target with one entitlements file. The Hmux sidecars it
  would reach are copied out of the bundle, where no profile vouches for them,
  and the system would stop them. So Tauri builds and signs without
  entitlements and without notarizing. `scripts/entitle-macos-release.mjs` then
  embeds the profile, signs the outer bundle again with the entitlements,
  notarizes and staples it, and packs and signs the updater archive of that
  final app, binding the version Tauri bound.
- `validate-release-assets.mjs` requires the entitlements on the main
  executable only, beside the checked profile. A release without the profile
  must carry neither. Every release's app also passes codesign, its stapled
  ticket and Gatekeeper twice more: unpacked from the updater archive the way
  the updater does it, and as the DMG holds it.

**Going back.** To release without the entitlement again, for example after a
launch problem shows up once published, set the repository variable
`DURE_RELEASE_ENTITLEMENTS` to `off` (Settings → Secrets and variables →
Actions → Variables) and dispatch a release. Run the check above, then delete
the variable, or set it to `on`, to use the profile again. Any other value
stops the build. An installed app that still starts updates to the unentitled
build as usual. An app that can't start has to be replaced from the DMG by hand.

## Reconcile versions after each release

A release never changes `main`. The version job commits the nine version
inventory files (`package.json`, `cli/package.json`, `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml`, `hmux/Cargo.toml` and the `Cargo.lock` files of
`src-tauri`, `hmux`, `crates/dure-app` and `mobile/src-tauri`) only to
`release/vX.Y.Z` and its tag. Once a version tag exists, reconcile `main` through
it before the next dispatch, whether that release was published, left as a draft
or stopped after tagging. Otherwise the next run selects the same version and
preflight refuses it as already reserved.

From a clean checkout of current `main`:

```sh
corepack pnpm release:bookkeeping v0.2.53           # dry run, writes nothing
corepack pnpm release:bookkeeping v0.2.53 --apply
git diff --stat                                     # the nine files, version lines only
git commit -am "chore(release): reconcile versions through v0.2.53"
```

The command reads the tag's commit from `hebbianai/dure` and fetches the tag by
exact name when it is missing locally; a local tag that differs is refused. The
tag must be a single-parent commit that changes only the nine files' version
fields. Its lockfiles are checked against the Cargo crate inventory that the
tag's own source declares in `scripts/lib/release-cargo-workspaces.json`, so a
crate renamed on `main` after the release does not invalidate the tag. Only
those fields are projected onto current `main`, with `main`'s inventory; the
tag's file snapshot is never copied, so newer product changes in the same files
survive.
A downgrade, a dirty checkout or one that changed after planning is refused.
With `--apply`, Cargo then regenerates each lockfile with
`cargo metadata --offline` and accepts it with `--locked`; the command stops if
Cargo would change any projected byte. Land the commit on `main` like any other
change. When several versions were reserved, reconcile through the highest one;
the skipped versions need no separate commit. Never copy historical product
files over current main or rewrite existing tags/assets.

## Select the source and version

Run Release only on `main`, with `patch` or `minor` as `bump`. Leave `source_ref`
empty or set it to `main` to use GitHub's dispatch commit, without manually
copying a SHA. Alternatively supply a same-repository branch, tag or full
40-character commit SHA. Qualified `refs/heads/...` and `refs/tags/...` remove
name ambiguity. Fork URLs, pull-request refs and revision expressions are not
release sources. The dispatch actor and rerun actor must have repository admin
permission; approval of the protected signing environment remains separate.

The hosted source job resolves the input once and records the immutable source
SHA, protected workflow SHA, requested ref, version and verification profile in
`release-selection`. Its summary shows both SHAs before protected jobs start.
Later branch movement never changes candidate preparation, verification or the
tag parent. The privileged version writer and draft publisher execute helpers
from the protected workflow commit, not from the chosen application branch. The
signed app is built from the version-only tag commit. Source selection is a
trusted administrator operation: approving arbitrary unreviewed code for a
signing host is unsafe, even when the workflow definition is protected.

For example, after the workflow is on main:

```sh
gh workflow run release.yml --repo hebbianai/dure --ref main \
  -f source_ref=main -f bump=patch -f verification=full
```

Add `-f macos_runner=github-hosted` to run the macOS jobs on the hosted runner
instead of the `dure-release` group.

The selected source and protected workflow commits each need public CI evidence:
a successful `public-repository.yml` push or manual dispatch run for that exact
commit (a pull request run checked a merge commit, so it never counts) in which
`Public repository checks` succeeded and the frontend and script suites ran:
at least one `Frontend checks` shard and one `Script checks` job, with every job
of both suites succeeding and none skipped. A run that skipped its code jobs,
such as a documentation-only push, also concludes success but is not evidence.
For a commit that landed through the merge queue, the push run confirms that
everything below it was checked and skips the suites; the queue's successful run
of the same commit then supplies them, unless that commit changed only
documentation. A queue run alone is not evidence, since it checked only its own
change.
Without such a run the source job refuses with `release_exact_ci_required`. Run
the workflow on a ref at that commit, wait for it to succeed, then dispatch
Release again:

```sh
gh workflow run public-repository.yml --repo hebbianai/dure --ref main
```

`verification=full` is the default and requires remote `pnpm verify:release`.
An explicitly authorized `emergency-0.2` selection is confined to beta versions
`0.2.x`; its public notes disclose that full regression is deferred. It does not
waive source CI, normal admission, Apple signing/notarization, updater signature,
artifact integrity, packaged acceptance or cleanup, and cannot admit `0.3.x`.
Each emergency run needs fresh maintainer authorization for its selected version;
the option does not reuse a historical exception for a later release.

No version ref is created before the signing host has been approved and has
admitted the build. In full mode the verification job does this on the selected
macOS runner. In emergency mode a `host-preflight` job runs there instead: it waits for
the `macos-release` approval, checks the arm64 host and its Finder session,
and, on the hosted runner, that the certificate secrets are set. On the
self-hosted runner it also waits for, or refuses, an overloaded host and runs
the full build's storage admission without building
(`run-with-build-storage.mjs --wait-minutes 25 full -- true`). That admission
re-checks a refusal every minute, with the same budget and floor (and, on a
shared build host, the same safe reclaim), for up to 25 minutes before it
refuses. It receives no publisher credentials or
signing secrets. A rejected or
cancelled approval, a missing hosted certificate, a load refusal or a storage
refusal stops the run before `release/vX.Y.Z` and `vX.Y.Z` exist, so the
version stays unused; fix the cause, then re-run the failed jobs or start a new
dispatch. The build job uses the same environment after the tag exists, so every
run asks for `macos-release` approval twice. The preflight does not reserve
anything for later: the build admits its storage again, and a volume that fills
up in between still stops the build after tagging.

On the self-hosted runner, both pre-tag jobs run
`check-release-host.mjs --max-load-per-core 16 --wait-minutes 25`. It waits up
to 25 minutes for the one-minute load average to drop under 16 per logical core
(256 on the 16-core signing host) and for memory pressure to leave critical.
After that it refuses with `release_host_overloaded` or
`release_host_memory_critical`. v0.2.73's preflight was refused twice within 19
minutes, and v0.2.71's single refusal took 2 h 49 min to rerun (#836). A hosted VM skips the check. Nothing else runs
on it, and its boot alone measured a load of 48 on 3 cores. The threshold comes from release run
41195693547 (#308): the DMG step succeeded at a load of about 155 and failed at
400–935 while the host swapped. The check refuses only before the version is
reserved; the build job never refuses after tagging.

On the self-hosted runner the release also leases its signing host (#836). The
pre-tag job takes the lease before it waits for the host. `build` and
`linux-sign` refresh it, and a final `release-host` job releases it however the
run ended. Each job sets the expiry to cover its own deadline and the gap to the
next job, so a run whose runner was lost frees the host within hours. The lease
is one file per account,
`~/.dure/release-host-lease-v1/lease.json` (`node scripts/release-host-lease.mjs
path` prints it). Every build admitted through `run-with-build-storage.mjs`
waits while another release holds it, which includes QA builds, push gates and
`pnpm build:app`. The release's own builds carry the lease through
`DURE_RELEASE_HOST_LEASE_V1` and never wait for it. An expired or unreadable
lease never blocks anyone.

Other self-hosted runners on the signing host honour the lease through a
job-started hook that waits before each job starts. Save it as an executable
`~/actions-runner-<name>/wait-for-release.sh`:

```sh
#!/bin/sh
exec node /path/to/dure/scripts/release-host-lease.mjs wait
```

Set `ACTIONS_RUNNER_HOOK_JOB_STARTED` to that script's path in the runner's
`.env`, then restart the runner service. The script must point at a checkout
that stays on `main`.

The build job runs `tauri build --bundles app`, which compiles, signs and
notarizes the app and writes the signed updater archive, and then packages the
DMG itself with `bundle-release-dmg.mjs` from that unchanged app, because the
bundler can only rebuild a DMG together with the app. Up to two Finder layout
attempts run, each after waiting up to three minutes for the load to drop under
the same limit and each under a four-minute deadline that kills the attempt's
process group. If both fail, the step produces a plain disk image (no background
or icon positions), prints a warning in the job summary and lets the release
continue. Every command's output is logged and uploaded as the
`release-dmg-logs-vX.Y.Z` artifact, so a failure is diagnosable from the run.
Accept a fallback DMG deliberately: it is signed and contains the same notarized
app, but its Finder window is unstyled.

Other work on a shared host can demote a running process tree to background
QoS, and every process the tree starts afterwards inherits the demotion. That
made the release build's later Cargo, `tsc` and `vite` runs 15–40 times slower
(#836). The build therefore runs under `run-with-foreground-priority.mjs` from
the protected checkout. Right away and every 30 seconds it lifts the background
state from every process of the build (`taskpolicy -B -p`). It prints a warning
when a demotion or a raised nice first appears, and it appends a nice/QoS
timeline to the job summary. It cannot lower a raised nice, because that needs
root, and it cannot lift a process that put itself into the background. Off
macOS it only runs the build.

The independent hosted version writer treats the candidate patch as data. It
reconstructs every allowed manifest/lock byte from the frozen source, commits
only that version inventory, and atomically publishes `release/vX.Y.Z` and
`vX.Y.Z`. Source `main` is not changed by a release.

Hosted macOS jobs of releases and public CI share one account-wide runner pool.
A final `queue-wait` job adds a runner queue wait table to the run summary, for
this release and for the public CI runs on its source commit: per runner class
(the labels a job asked for), the number of jobs and the longest and total time
from a job being queued to a runner starting it, plus each run's start delay.
The wait includes any environment approval. A report error never changes the
release's outcome, but the job's own wait for a Linux runner can delay the
run's completion. It runs only in `hebbianai/dure`.

## Accept and publish

After the Release workflow and the exact-tag Public repository run it requests
succeed (the CI evidence rule above also applies to the tag commit):

```sh
node scripts/release-public.mjs verify v0.2.29
```

Run these operator commands from the reviewed release-tool checkout, not an
arbitrary application branch. They match the successful run's protected workflow
SHA and frozen selection artifact to the draft provenance, then compare the
draft's exact four files with the successful workflow artifact, check the
single-parent version commit, verify the updater archive
against the exact-tag public key, and check beta/version/immutable URLs.
It is integrity evidence, **not native acceptance**.
Each download (workflow artifacts, release assets and the anonymous files)
gets up to three attempts with backoff when the failure is a transport error
such as a timeout, reset or HTTP 5xx. A retry starts from an empty destination,
and any other error, or a third transport failure, still stops the command.
Each command prints its `Release evidence:` directory. After every comparison
passes it writes `receipt.json`, which records each asset's size and SHA-256,
and then deletes its copies of the release files (`original/`,
`original-linux/`, `assembled/`, `downloaded/` and `anonymous/`). The selection
record and receipt stay. A command that fails keeps every downloaded copy for
reconciliation.

The [release launch check](../../.github/workflows/release-launch-check.yml)
starts the final app on macOS 15 and 26, the versions hosted runners offer for
Apple silicon. Each job first requires its Mac to stop an ad-hoc app that claims
the keychain entitlement without a profile, and logs System Integrity Protection.
A Mac that starts such an app proves nothing about a profile. Then it starts the
app once from a fresh DMG install, and once as an update from the release the
beta feed offers: that release starts first, then its bundle is swapped for this
one the way the updater does it. Each start must reach a window, install the CLI
build the bundle carries, run its backend from that build, and stay up.
- For a release signed with the keychain entitlement, the run's `launch` jobs
  hold the draft until they pass.
- Without the entitlement, `launch-report` starts the check as a separate run of
  the workflow. Nothing waits for that run, so it neither holds the draft nor an
  urgent release back to an unentitled build.
- To rehearse it, dispatch the workflow with `-f tag=vX.Y.Z`. Add
  `-f previous_tag=vA.B.C` to update from an older release.

The [account switch acceptance](../../.github/workflows/account-switch-acceptance.yml)
(#2675) starts by itself when a Release run on main succeeds, and it only
reports: nothing in the release waits for it. It takes that run's
`linux-packages-<tag>-x86_64` artifact and runs
`scripts/qa/account-switch-acceptance-container.sh` on it, with the newest
Claude Code and Codex from npm and no network while the cases run. It comments
the table on #2675 when a line changed since the last release's run, when the
run left no table, and on its first run. To rehearse it, dispatch the workflow
with `-f release_run=<Release run ID>`. A rehearsal comments the same way but
doesn't become the next release's baseline.

No runner offers macOS 11 to 14 or versions newer than 26. Start the app on a Mac
with those versions as part of the acceptance below. Before the first release
signed with the keychain entitlement is published, its signed build must have
started by hand on at least one macOS from 11 to 14.

Before publishing, inspect the unchanged signed DMG and mode-preserved archive:
download them into a separate disposable directory, check them against the
receipt's digests and compare full file/type/mode/symlink manifests. Observe
Finder first-open/reopen, fresh stable-channel packaged CLI bootstrap and a
healthy same-terminal pair of commands in an empty disposable home. Use unique
discovery/install/runtime roots, the existing run-observed ownership supervisor
and exact exit proof.
Protect installed/development apps, their data, existing mounts and other work.
Retain the source/run/file hashes and actual UI/process/cleanup receipts.

After that explicit operator acceptance, with a GitHub CLI identity authorized
to publish `hebbianai/dure` and update the compatibility feed:

```sh
node scripts/release-public.mjs publish v0.2.29 "$EVIDENCE/receipt.json"
```

`$EVIDENCE` is the `Release evidence:` directory that `verify` printed. With
that receipt, `publish` makes every other check again but doesn't download the
run artifacts or the draft a second time.
- It reads only a `receipt.json` that `verify` could have written: a regular
  file of this user with mode 0600, in a `dure-public-release-*` folder with
  mode 0700 directly in the temporary folder. Anything else stops it at once.
- The receipt must name the same tag, build run, draft and tooling commit, and
  `verify` and `publish` must both run from a clean checkout. The draft must
  still hold exactly the receipt's assets, by name, size and SHA-256 digest.
  When anything differs, `publish` says what and downloads and compares both,
  as it does without a receipt.
- Right before it makes the draft public, `publish` reads the draft again and
  stops unless it is the same draft holding exactly the checked assets.
- The publish receipt keeps the verify receipt, its path and its SHA-256.

The command publishes a prerelease/nonlatest release, downloads every file
anonymously, rechecks hashes/signatures, then conditionally updates the existing
`hebbianai/hebbian-releases:main/beta/latest.json` from those anonymous copies.
Its URL stays unchanged for installed clients; the new manifest points to the
immutable archive in `dure`.
`raw.githubusercontent.com` caches that URL for up to five minutes, so the
anonymous readback checks it every 20 seconds for up to six minutes before
failing with `beta_metadata_anonymous_readback_mismatch`.
An optional `DURE_BETA_FEED_TOKEN` is used only for that compatibility repository;
the new repository's `GITHUB_TOKEN` alone cannot write a different repository.

Finish with an actual homepage `/download/mac/` browser download and a clean
quarantined launch in another isolated home, followed by owned cleanup and
protected-baseline comparison. Website routing is a separate integration:
confirm its resolver accepts the new canonical `dure` release URLs before the
first cutover; do not claim the website changed because the manifest changed.

## Linux packages

The Release workflow adds Linux x86_64 and arm64 AppImage and Debian packages
to the same draft as the macOS app while the repository variable
`DURE_RELEASE_LINUX` is `true`, as it has been since v0.2.63. They are a public
beta. With the variable off, the `linux-packages` and `linux-sign` jobs are
skipped and the draft holds the four macOS files only. The macOS jobs never
depend on the Linux jobs either way.

How the packages are made:

1. `linux-packages` calls [linux-desktop-build.yml](../../.github/workflows/linux-desktop-build.yml)
   with the version-only tag commit. On a GitHub-hosted `macos-15` runner,
   `scripts/linux-desktop-supply.mjs supply` cross-builds the Hmux sidecars,
   the Linux SSH host runtimes and the remote checkout helper for both
   architectures: they compile C code with the pinned Ghostty Zig toolchain,
   which only runs on macOS ARM64. Hosted `ubuntu-22.04` and `ubuntu-22.04-arm`
   runners stage that supply, build the packages with the beta updater
   configuration and start each AppImage under a virtual display. The build
   also stages the Dure CLI payload (CLI, its Node runtime, the control-plane
   backend, the Claude process relay and Hmux), and
   `linux-release-packages.mjs finish` adds it to both packages at
   `usr/lib/Dure/resources/dure-cli`. It also writes that payload alone as
   the backend payload `Dure_backend_X.Y.Z_linux_<arch>.tar.gz`, which
   `dure backend install` and `dure backend update` send to a Linux host in
   place of the whole Debian package (about 90 MiB instead of 170). The smoke
   requires the app to install
   that CLI and start its backend, run a command and `dure ls` in a terminal
   pane, and start a managed agent there with the repository's QA fake
   provider as `claude`. Ubuntu 22.04 sets the glibc 2.35 floor.
   None of these jobs receive credentials.
2. `linux-sign` runs in the `macos-release` environment. On the self-hosted
   group it runs on the `dure-release` signing host, like `build`, so the
   updater key reaches no other machine. With `macos_runner=github-hosted` it
   runs on a hosted `ubuntu-24.04` VM: signing needs no macOS, and that VM is as
   disposable as the hosted macOS VM that already receives the key for the
   build, without queueing for another hosted macOS runner (#836). It builds
   nothing. It downloads both
   architectures' packages in parallel within 10 minutes, retrying once (a
   stalled download once used the job's whole two hours, #836). The download
   action checks each archive's digest, and signing refuses anything but this
   version's four packages and two backend payloads as regular nonempty files
   (a source from before the payloads builds the four packages alone).
   It signs them with the existing
   `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`)
   through the pinned Tauri CLI, checks every signature against the tag's
   updater public key and keeps the twelve files as `release-linux-assets-vX.Y.Z`
   for 90 days. No new secret is needed.
3. `draft` waits for both platforms and stages sixteen files: the four macOS
   files with a `latest.json` that gains `linux-x86_64-appimage`,
   `linux-x86_64-deb`, `linux-aarch64-appimage` and `linux-aarch64-deb`
   entries, plus the four packages, the two backend payloads and their
   signatures. `latest.json` lists only the packages. The macOS entry,
   version and date keep the macOS build's bytes. Releases made before
   the backend payloads existed (#2246) carry none; `release-public.mjs` still
   verifies and publishes them, since a release carries both payloads or
   neither.

Linux needs two repository variables, both set since v0.2.63:

1. Add a repository variable `DURE_TELEMETRY_KEY` with the same public
   telemetry token as the `macos-release` environment variable. The hosted
   Linux jobs cannot read environment variables, and an official Linux build
   refuses an empty value as the macOS build does.
2. Set the repository variable `DURE_RELEASE_LINUX` to `true`.

A run with Linux on asks for `macos-release` approval once more, for
`linux-sign`. If a Linux job fails after the tag exists, the draft does not
run; fix the cause and use **Re-run failed jobs**, which repeats only the failed
Linux jobs and the draft. The four macOS files stay in their own
`release-assets-vX.Y.Z` artifact meanwhile; nothing is rebuilt or re-signed for
macOS.

`verify`, `publish`, `metadata-only` and `recover-draft` detect Linux from the
run itself: when `linux-sign` succeeded they also download
`release-linux-assets-vX.Y.Z`, rebuild the same `latest.json` from both
artifacts and require all twelve files; otherwise they require exactly the four
macOS files. A `publish` that reuses a verify receipt downloads neither
artifact and uses the detection only to require the receipt's file names.
Publication writes the beta feed from the `latest.json` it downloads
anonymously once the release is public, after every anonymous file matched the
verified digests and signatures. Installed clients read that feed: a Linux
client takes the entry for its architecture and package, such as
`linux-x86_64-appimage` or `linux-aarch64-deb`, and its updater replaces an
AppImage in place or installs a `.deb` with `dpkg -i` through `pkexec`, falling
back to a `sudo` password prompt when `pkexec` does not succeed.

The package jobs' smoke does not install the `.deb` or update from an earlier
release. For a change to packaging or the updater, accept the packages natively
in a disposable home before publishing: install the `.deb` and run
`scripts/qa/linux-package-smoke.sh` with `DURE_LINUX_SMOKE_TERMINAL=1` and
`DURE_LINUX_SMOKE_AGENT=1` against `/usr/bin/dure-desktop`, then install the
previous release of each package and let its update notice install this one.
The last record of that check (x86_64, v0.2.123 to v0.2.124) is on #428.

To get test packages for any commit without a release, run the workflow
directly; it uploads unsigned packages as run artifacts for 14 days:

```sh
gh workflow run linux-desktop.yml --repo hebbianai/dure --ref main
```

## Compiled dependencies

On a hosted runner the signed macOS build is most of a release, and most of
that build is compiling Rust (#836, #2866). The macOS build, the Linux supply
and each Linux package therefore start from the third-party crates the last
release compiled with the same dependencies, through the pinned
`Swatinem/rust-cache` action under keys that begin with `v0-release`. The key
leaves version numbers out, so a release compiles only Dure's own crates again;
a change to a lockfile, a manifest's dependencies or a toolchain compiles what
changed and keeps a new copy.

Only a release whose source is `main` itself saves a copy, and only when it
built without one under its exact key. Pull requests, the merge queue, other
branches and a release of another source only read it. The signing host keeps
no copy. To start from nothing, delete the copies and dispatch again:

```sh
gh cache list --repo hebbianai/dure --key v0-release
gh cache delete --repo hebbianai/dure <key>
```

## Homebrew cask

[homebrew-cask.yml](../../.github/workflows/homebrew-cask.yml) runs when a release
is published, prereleases included. It writes `Casks/dure.rb` from that release's
DMG digest and pushes it to `hebbianai/homebrew-tap`, so users can run
`brew install --cask hebbianai/tap/dure`. Current Homebrew loads casks from a
third-party tap only after `brew trust hebbianai/tap`, so the install pages show
both commands. An older release never replaces a newer cask.

The job stays skipped until a maintainer switches it on:

1. Add an SSH deploy key with write access to `hebbianai/homebrew-tap` only,
   and store its private key as the repository secret `HOMEBREW_TAP_DEPLOY_KEY`.
   A deploy key reaches that one repository and nothing else.
2. Set the repository variable `HOMEBREW_TAP_ENABLED` to `true`.
3. Create the cask for the current release:

   ```sh
   gh workflow run homebrew-cask.yml --repo hebbianai/dure --ref main -f tag=v0.2.61
   ```

4. Run `brew trust hebbianai/tap` and `brew info --cask hebbianai/tap/dure`.
   The cask should load without a Homebrew warning and show the release version.
   The four install pages under `docs/public/` document the install.

A published release runs the workflow file from its tagged commit, so automatic
updates begin with the first release tagged after this workflow merged. A release
published with `GITHUB_TOKEN` starts no workflows; use the command above to update
the cask in that case.

## Resume without replacing assets

The workflow keeps the `release-selection` and `release-assets-vX.Y.Z`
artifacts for 90 days. `verify`, `publish`, `metadata-only` and `recover-draft`
all download them (a `publish` that reuses a verify receipt downloads only
`release-selection`), so finish or recover a release within that window.

Draft staging uploads only absent names. Existing names must already match the
original size/digest; a partial upload or mismatch stops the operation. A lost
response is reobserved before another write. Never delete or overwrite a
versioned asset to make a retry pass. A failed draft-upload job can be rerun on
the same workflow artifact; do not rebuild or dispatch another version to mask
an upload failure.
Use **Re-run failed jobs**, not **Re-run all jobs**: the source job deliberately
refuses a second selection within the same run. If source admission itself
failed before producing any candidate/version, start a new dispatch only after
reconciling that the intended version is still unused.

If the frozen publisher itself is defective, rerunning that job repeats its
defect. After merging and checking the repair, a repository administrator may
resume the existing draft from a clean checkout of reviewed tooling on `main`:

```sh
node scripts/release-public.mjs recover-draft v0.2.29
node scripts/release-public.mjs verify v0.2.29
```

Recovery requires exact tooling CI, the original successful source, candidate,
version and signed build jobs, the declared verification result, and a failed
draft job. It checks the original selection and build artifacts, uploads only
missing matching assets, downloads them for comparison, and records the operator,
tooling commit, original run, release identity and asset hashes in the draft.
It does not publish or update the compatibility feed. The original workflow
remains failed and the notes disclose recovery; subsequent verification and
publication accept this recorded case while retaining every artifact and CI
check. Packaged native acceptance remains required before publication.

If publication succeeded but metadata writing or anonymous cache readback is
uncertain, resume only:

```sh
node scripts/release-public.mjs metadata-only v0.2.29
```

This rechecks the same source/run/public files without changing release assets.
The compatibility writer uses the previous Git blob SHA, rejects downgrades and
same-version divergence, and requires exact anonymous raw-byte readback within
the same bounded wait. A response/cache failure remains a failure until those
bytes can be observed.
Retain failed receipts and evidence directories; successful integrity checks do
not resolve unrelated historical runtime or verification incidents.
