# Official macOS beta releases

Official builds default to the dispatch's exact `hebbianai/dure:main` commit.
A repository administrator may instead select a reviewed branch, tag or full
commit SHA in this repository. The [Release workflow](../../.github/workflows/release.yml)
creates a version-only commit, signed build and four-asset **draft** in
`hebbianai/dure`. With [Linux packages](#linux-packages) switched on, the same
draft also carries Linux x86_64 and arm64 AppImage and Debian packages. It does
not publish, install or restart a user's app.

## Provision once

The macOS jobs (`host-preflight`, `verification` and `build`) run on
GitHub-hosted `macos-15` runners: a disposable Apple silicon VM for each job,
with no other work on it. Releases do not depend on the load of a shared Mac and
can run beside local work. The self-hosted release host was removed after it
went unused (last used 2026-11-28).

### Hosted runner

A hosted VM has no signing identity. Register two more secrets in the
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
missing, the run stops there and the version stays unused. Add the secrets,
then dispatch again.

Use the Apple ID notarization route on the hosted runner. The API-key route
needs `APPLE_API_KEY_PATH` to name a key file that is already on the runner,
and a fresh VM has none.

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

Keep credentials out of issues, shell arguments, logs and Git. Existing GitHub
secret values cannot be read back for copying; use the original secure source or
a narrowly scoped organization secret policy.

Set environment variable `DURE_TELEMETRY_KEY` to the existing public telemetry
project token. The build refuses an empty value and checks the compiled binary.
On the GitHub-hosted runner, storage admission keeps no floor and reserves
nothing (the `disposable` host in `scripts/lib/disk-space.mjs`): the VM is
discarded after the job and shares its volume with no other build. A
`macos-15` VM has about 46 GiB free. That is below the 60 GiB floor and the
50 GiB full-build reservation used on a shared build host (see
[Build and install a local app](../../CONTRIBUTING.md#build-and-install-a-local-app)),
but well above what the release build uses.
The build job leaves its outputs in place: the VM is discarded with them, after
its [compiled dependencies](#compiled-dependencies) are packed from its Cargo
targets.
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
   lists every problem it finds. Every release still runs the same check on
   its own runner before it builds.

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
  launch checks look up an item that never exists. On disposable hosted
  runners a separate probe (`scripts/native/keychain-access-probe.m`)
  must add, read and delete a device-only item without prompts. It must
  find no such item in the login keychain. Both an ad-hoc copy and a
  signed copy without entitlements must be refused read, delete and add.
  Any failure stops the entitled release. The log and summary show the
  results without printing the item. Other runners skip the item check.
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

**Cost of going back.** A signed build without the access group uses the login
keychain and its original team records. It cannot use protected team keys,
seals or records until an entitled build returns. Neither build imports,
moves or deletes the other store. App sign-ins, the app's signing key,
project secrets and the mail index keep their existing storage throughout.

On the first switch to protected hosting the backend closes the trial link,
including current member connections. It keeps trial workspaces on disk and
lists their names once in Settings → Workspaces so the owner can create new
workspaces and invite the members again. The new hosting directory keeps the
backend from serving old workspaces after a restart. An enabled link uses a
version of the saved choice that earlier backends read as off.
Turning off the entitlement doesn't undo this
switch. An unentitled app cannot found a workspace on a host that has
switched. If a rollback leaves owners unable to manage membership, turn off
team chat on that computer until the entitlement is restored.

### Dictation helper

macOS counts every program in Dure's terminals as Dure, so the app itself never
holds the microphone. "Dure Dictation" does, a small app in
`Contents/Resources/resources/dictation`. `scripts/stage-dictation-helper.mjs`
builds it before the app is bundled and signs it with
`APPLE_SIGNING_IDENTITY`, the hardened runtime and one entitlement, the
microphone. It serves only a running app that the system says is
`io.hebbian.ade`, signed with this team's Developer ID.

`validate-release-assets.mjs` refuses a release when the helper is missing, was
built for a checkout's unsigned app, or claims anything but the microphone, and
when any other program in the bundle claims the microphone, the main executable
included. Changing the app's identifier or team means changing the rule in
[`code-signature`](../../crates/dure-app/code-signature/src/lib.rs) too. The
person's permission belongs to the helper's identifier and team, so an update
keeps it.

### Session starter

macOS ties local network permission to the build UUID of the responsible
program, so rebuilding the session starter on every release would prompt people
again after every update (#4060). Instead, the pre-signed starter archive
(`session-starter.tar`) and its receipt (`session-starter.json`) are committed
under `src-tauri/resources/session-starter/` and copied unchanged into
`Contents/Resources/resources/session-starter` by
[`src-tauri/tauri.macos.conf.json`](../../src-tauri/tauri.macos.conf.json). No
release builds or re-signs it.

The shared executable (`hmux/crates/hmux-session-starter`) is built for the
app's oldest supported macOS (`minimumSystemVersion` in
`src-tauri/tauri.macos.conf.json`) and every released architecture so `Dure.app`
and its session starter share one main executable and macOS lists Dure once.
Keep this executable minimal: **every change to it requires a new signing run
and triggers a new macOS Local Network prompt for every user.** macOS also
decides parts of an app's appearance and runtime behavior from the linked SDK of
its main executable, which in the shared-executable layout is the signed file's
SDK (printed by the signing run alongside `minos`) rather than the release
build's SDK. In releases, `Dure.app` extracts this pre-signed shared executable
from `session-starter.tar` as `Contents/MacOS/dure`, builds the app's own code
(`agent_ide_lib`) into `Contents/Frameworks/libdure_app.dylib` (zero
entitlements) on every release without changing the main executable's build
UUID, and finalizes, notarizes, and repacks the app via
`scripts/assemble-macos-shared-app.mjs finalize`.

When the shared executable must change, a maintainer reads its code on `main`,
dispatches [`.github/workflows/session-starter.yml`](../../.github/workflows/session-starter.yml)
for that exact `main` commit (which builds for `minimumSystemVersion`, Developer
ID signs with the hardened runtime and no entitlements, notarizes, and staples
it via `scripts/sign-session-starter.mjs`), and commits the resulting archive
and receipt in a pull request. `validate-release-assets.mjs` refuses a release
when the bundled archive or receipt is missing, differs from the committed
bytes, fails Developer ID / hardened-runtime / notarization checks, lacks both
`runtime` and `library-validation` flags on `Dure.app`, claims any
entitlement, disables library validation, omits `Contents/Frameworks/libdure_app.dylib`,
mismatches the app's minimum macOS version or architectures, or has a build UUID
that differs from `session-starter.json` or from `Dure.app`'s main executable.

## Reconcile versions after each release

A release never changes `main`. The version job commits the seven version
inventory files (`package.json`, `cli/package.json`, `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml`, `hmux/Cargo.toml` and the `Cargo.lock` files of
`src-tauri` and `hmux`) only to `release/vX.Y.Z` and its tag. Once a version
tag exists, reconcile `main` through it, whether that release was published, left
as a draft or stopped after tagging.

The next release doesn't wait for that. Its version follows the newest tag that a
verified release run reserved, whatever source that run built, so a draft built
from a branch takes a version for good (`scripts/lib/release-version-floor.mjs`).
The tag's commit names its run in a `Release-Run:` line. When that run doesn't
check out, or GitHub can't be read, the version comes from `main`'s files, and
preflight refuses one that is already reserved.

Of Dure's own crates only the programs take the release version: the app
(`dure`), `hmux-cli` and `hmux-runtime`. The libraries keep version 0.1.0, so a
release recompiles none of them unless their code changed (#2866). A new Hmux
library takes `version = "0.1.0"`, not `version.workspace = true`; a test of the
release candidate refuses any other local package at the release version.

From a clean checkout of current `main`:

```sh
corepack pnpm release:bookkeeping v0.2.53           # dry run, writes nothing
corepack pnpm release:bookkeeping v0.2.53 --apply
git diff --stat                                     # the seven files, version lines only
git commit -am "chore(release): reconcile versions through v0.2.53"
```

The command reads the tag's commit from `hebbianai/dure` and fetches the tag by
exact name when it is missing locally; a local tag that differs is refused. The
tag must be a single-parent commit that changes only those files' version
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
copying a SHA; a Beta then builds main's newest checked commit instead (below). Alternatively supply a same-repository branch, tag or full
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

A Beta doesn't wait for a run of every suite on its commit (#2866). It needs
main's checks to have reached its source, as main's push
runs plan from them (`mainChecksReach` in `scripts/public-ci.mjs`): a successful
push or dispatch run of main on the commit, or, above main's newest such run
below it, the merge queue's successful check of every commit on top of its
parent. Each of those runs planned the checks of what its change touched, the
long tests of sensitive ground among them, so a red job elsewhere on main
doesn't hold a Beta, and a commit put on main outside the queue holds it until
main's run on that commit or a later one succeeds. A change to the checks
themselves since the version the Beta follows, the files `decidesChecks` in
`scripts/lib/push-gate-scope.mjs` names, judged its own queue run, so then the
Beta's commit needs the evidence a `full` version needs. That evidence also lets
a Beta through from a commit main's checks don't reach, such as one on another
branch. Otherwise the source job refuses with `release_beta_ci_required` and
names where main's checks reach. A Beta dispatched on `main` builds the newest of
main's last 30 first-parent commits that passes this, so neither a head that
isn't checked yet nor one whose check failed holds it, and no merge waits for a
release. The walk stops at the first commit that main's newest reserved version
already has: the newest version a release run reserved from main's history,
published or still a draft (a draft of another branch doesn't count). Its
source and every commit below it are in that version, so the source job then
refuses with `release_beta_source_required` and reserves no number, and a run
started once a newer commit is checked builds that one (v0.3.127 rebuilt
v0.3.126's source). A `source_ref` naming a branch, tag or full SHA doesn't
walk: it still builds that source, a released one too. Main's head at dispatch, the workflow commit, runs the release tooling
(`isReleaseTooling` in `scripts/lib/release-gate.mjs`: the release workflows
`release.yml` calls, the scripts, helpers and modules they run or import,
Cargo's configuration, and the toolchain and package pins — enforced by
`scripts/release-gate.test.mjs`); while none of those files differs from the
source's, the source's check covers it, and
otherwise it needs the same check itself (`release_beta_workflow_ci_required`).
Publication relies on that source job, which it
requires to have succeeded, and doesn't read main's runs again. A Beta's tag
commit differs from its source only in the version files, which the release
proves byte for byte, so its publication doesn't wait for the tag's own run.
Main's runs and the tag's run still decide whether a version reaches Stable.

`verification` names what a version passes before publication (#2865):

- `beta` is the short check, the rule for every Beta version, whatever its
  number. It needs no authorization of its own. It skips the full regression and
  takes its source CI from the merge queue, as above, and the public notes say
  that the full regression comes before a version reaches Stable. Source CI,
  normal admission, Apple signing and notarization, the updater signature,
  artifact integrity, packaged acceptance and cleanup all still apply.
- `full`, the default, adds the full regression, remote `pnpm verify:release`.
  A version needs it before it reaches Stable.

A Beta version, a 0.3.x patch included, skips these parts of the full
regression. Each runs on `main` every night instead, in the
[full verification of main](../../.github/workflows/full-verification-of-main.yml):

| Skipped | Why | What each change still passes |
| --- | --- | --- |
| App core and script tests on a Mac, and every suite in the release's isolated environment | hosted Macs are the scarcest runners, and the whole regression takes over an hour on six machines | the same suites on Linux, where tests that need macOS are skipped |
| The bounded process crate, the feedback service, the terminal-state protocol's own checks, Hmux's client as the phone links it, the syntax of the QA and media tools | no public check runs them | the suites of the programs that use them |
| Hmux, desktop, sampler, shared protocol and phone Rust checks on a Mac | a change that affects them already ran them there | the same checks, in the merge queue |

The nightly run takes the commands of `full` on the newest commit of `main`, in
parts that run at the same time
([`scripts/full-verification.mjs`](../../scripts/full-verification.mjs)): two
on hosted Macs once its [hosted macOS turn](ci.md#the-line-for-hosted-macos-runners)
comes, and five on Linux. Every gate runs in one part, so a command added to a
gate runs there without a change. A part can also run a package script that the
release does not, after the release's commands, in a row marked night only: the
Mac part with the app core serves a phone from real Hmux with no app
(`pnpm test:hmux-phone-hub-native`), and a Linux part of its own runs, on the
product Hmux, every test marked `#[ignore]` of the backend's libraries, Claude's
driver and the SSH route, then the tests of Claude's driver that need the built
relay, and OpenCode's and Pi's with the provider's own program and a stand-in
model (`pnpm test:hmux-on-demand`). What it
leaves out is named with its reason in
[`on-demand-backend-tests.mjs`](../../scripts/qa/lib/on-demand-backend-tests.mjs).
The script tests start processes and use the
file system, so they run on the Macs as in the release; the interface tests and
the static checks run on Linux. The Mac parts start from the builds of the Cargo
dependencies that a night of the same week kept as an artifact of its run
([`scripts/full-verification-cache.mjs`](../../scripts/full-verification-cache.mjs)),
except on the Sunday night run, which builds clean; each part's summary says
whether a copy was used and whether its own was saved, or why not. The copies
are artifacts rather than Actions cache entries, so they take none of the room
other workflows' caches share, and they expire after a week. A release never
reads them. It publishes nothing, and no merge and no Beta
version waits for it. A night with a failed check opens an issue, and later
nights comment on it; a night that ended before its checks did says so in an
issue of its own. Fix a failure on `main` soon: the next version for Stable
needs every one of these checks but the night-only ones. To run it at another
time:

```sh
gh workflow run full-verification-of-main.yml --repo hebbianai/dure --ref main
```

Releases of 0.2.x made before this rule recorded the short check as
`emergency-0.2`. The release tooling still reads those records and notes, and
a new dispatch can no longer select it.

No version ref is created before the `macos-release` environment has been
approved. In full mode the verification job waits for that approval on a
`macos-15` runner. With `beta` a `host-preflight` job runs there instead:
it waits for the approval and checks that the runner is arm64 with a Finder
session. It receives no publisher credentials or signing secrets. Both jobs
first check that the certificate secrets are set. A rejected or cancelled
approval or a missing certificate stops the run before `release/vX.Y.Z` and
`vX.Y.Z` exist, so the version stays unused; fix the cause, then re-run the
failed jobs or start a new dispatch. The build job uses the same environment
after the tag exists, so every run asks for `macos-release` approval twice.

On macOS the package takes `tauri.macos-package.conf.json` too: `hmux` and
`hmux-runtime` in `Contents/MacOS` are links to the one copy in the CLI
payload, not a second copy.

A release takes `tauri.host-tools.conf.json` as well: the app and the Linux
packages carry no programs for SSH Hosts, only the size and SHA-256 of each
(`download.json`). The macOS build publishes the programs, after it signed its
own, as `Dure_host-tools_X.Y.Z_<platform>.tar.gz`, one for each of three
platforms, and the app downloads the one of the version its list names when a
Host first needs it. The build, the draft, `verify` and `publish` each stop when an archive
is missing or holds other programs than the app lists. The draft, `verify` and
`publish` compare the lists in both Debian packages too, and `linux-sign`
compares each AppImage's list with its Debian package's before it signs them.
The Mac programs are no longer inside the notarized app, so the build, and
`verify` on a Mac, check them for Developer ID, the hardened runtime, a
timestamp and no entitlements. Never remove these files
from a published release: apps of that version still ask for them. A build
without the release workflow carries the programs it staged.

The build job runs `tauri build --bundles app`, which compiles, signs and
notarizes the app and writes the signed updater archive, and then packages the
DMG itself with `bundle-release-dmg.mjs` from that unchanged app, because the
bundler can only rebuild a DMG together with the app. Up to two Finder layout
attempts run, each after waiting up to three minutes for the one-minute load
average to drop under 16 per logical core, and each under a four-minute
deadline that kills the attempt's process group. The limit comes from release
run 41195693547 (#308): the DMG step succeeded at a load of about 155 on 16
cores and failed at 400–935 while the machine swapped. If both attempts fail,
the step produces a plain disk image (no background or icon positions), prints
a warning in the job summary and lets the release continue. Every command's
output is logged and uploaded as the `release-dmg-logs-vX.Y.Z` artifact, so a
failure is diagnosable from the run.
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

`verify` and `publish` also refuse, before any download, a draft that people must
not get:
- `release_source_outside_main`: its source isn't in `main`'s history. A draft
  built from a branch proves a build and is never published. `metadata-only` and
  `stable` refuse one too, so no feed offers it if somebody made it public by hand.
- `release_source_lacks_published`: its source doesn't contain the source of the
  newest published release, so it would take away what people already have.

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
After a feed write, the command checks the GitHub Contents API every two
seconds for up to a minute because it can briefly return the previous version.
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

## Beta and Stable

The app has two update feeds in `hebbianai/hebbian-releases` (#2865):

- **Beta**, `beta/latest.json`, gets every published release at once, as
  described above.
- **Stable**, `stable/latest.json` beside it, offers the same signed files of a
  version that has proved itself on Beta. Promoting a version moves this feed
  and nothing else.

The app reads one of the two by **Get Beta versions** under Settings ›
Storage & updates › App updates. Both feeds serve the same signed files, so a build
can't know which one it came from and the app shows no channel beside its
version. macOS, the AppImage and the `.deb` all update this way
(`src-tauri/src/app_update.rs`). Until the first Stable version exists the
switch is on for everyone. An app with the switch off reads the Stable feed,
takes a feed that isn't there yet as "nothing newer", and keeps its version.
The updater only offers a version newer than the installed one, so turning the
switch off never installs an older version.

A feed also says what changed, in `whats_new`: one sentence per change, newest
first, up to 64 KiB of them (`scripts/lib/whats-new.mjs`). The app shows those
that came after the installed version. A release whose list can't be collected
is published without it.

To promote a published release, from the reviewed release-tool checkout:

```sh
node scripts/release-public.mjs stable v0.3.4
```

It makes every check of `metadata-only` on the public release: provenance,
exact CI of the source, workflow and tag commits, and anonymous downloads
against the digests and updater signatures. It refuses, writing nothing, when
one of these shows the version hasn't proved itself:

| Refusal | What it has seen |
| --- | --- |
| `stable_requires_full_regression` | The release was built without the full regression: `verification=beta`, or `emergency-0.2` before that name changed. |
| `stable_needs_a_day_on_beta` | It was published, and so reached Beta, less than 24 hours ago. |
| `stable_not_on_beta` | The Beta feed offers an older version, as when publishing stopped before the feed moved: run `metadata-only` first. |
| `stable_blocked_by_open_reports` | An open issue is labelled `blocks:stable`. Label a serious report so to hold every version back, and remove the label once it is fixed. |
| `stable_metadata_downgrade_refused` | The Stable feed already offers a newer version. |

Then it writes the release's own `latest.json`, with `"channel": "stable"`, as
`stable/latest.json`, and checks the anonymous copy of it as publication checks
the Beta feed. After an interrupted promotion, run the same command again: a
feed that already holds the version is left as it is.

## Linux packages

The Release workflow adds Linux x86_64 and arm64 AppImage and Debian packages
to the same draft as the macOS app while the repository variable
`DURE_RELEASE_LINUX` is `true`, as it has been since v0.2.63. They are a public
beta. With the variable off, the Linux build and signing jobs are
skipped and the draft holds the four macOS files only, and the macOS build
builds its Linux SSH host programs itself. With it on, the macOS build takes
them from this run's Linux supply (step 1), so both apps ship one build of
them under one id. No macOS job lists a Linux job in `needs`, but a supply
that fails, or does not match its receipt, fails the macOS build too: it never
builds them itself under that id.

How the packages are made:

1. `linux-packages` calls [linux-desktop-build.yml](../../.github/workflows/linux-desktop-build.yml)
   with the version-only tag commit. On a GitHub-hosted `ubuntu-24.04`
   runner, `scripts/linux-desktop-supply.mjs supply` cross-builds the Hmux
   sidecars, the Linux SSH host runtimes and the remote checkout helper for
   both architectures: they compile C code with the pinned Ghostty Zig
   toolchain, whose Linux x86_64 build gives both Linux musl proofs the bytes a
   Mac gives them, which the proof script pins. Meanwhile the macOS build's SSH lane
   builds the macOS SSH host programs, then waits for this supply's artifact
   and stages its Linux SSH host runtimes and checkout helper. The built
   macOS app, and each finished AppImage and Debian package, are checked to
   hold exactly the files and digests the supply's receipt lists for those
   trees. Hosted `ubuntu-22.04` and `ubuntu-22.04-arm`
   runners stage that supply, build the packages with the beta updater
   configuration and start each AppImage under a virtual display. The build
   also stages the Dure CLI payload (CLI, its Node runtime, the control-plane
   backend, the Claude process relay and Hmux).

   For a source whose launcher accepts `install.json.sig`, the builders send
   the staged `install.json` and backend program to `linux-manifests` before
   compiling the desktop. Each architecture has an independent protected job
   that checks the version, architecture and program digest and signs the
   manifest once. Only the signature goes back. Each builder places its signature beside the manifest
   in the staged CLI before `linux-release-packages.mjs finish` adds it to both packages at
   `usr/lib/Dure/resources/dure-cli`. It also writes that payload alone as
   the backend payload `Dure_backend_X.Y.Z_linux_<arch>.tar.gz`, which
   `dure backend install` and `dure backend update` install on a Linux host in
   place of the whole Debian package (about 90 MiB instead of 170). The smoke
   requires the app to install
   that CLI and start its backend, run a command and `dure ls` in a terminal
   pane, and start a managed agent there with the repository's QA fake
   provider as `claude`. Ubuntu 22.04 sets the glibc 2.35 floor.
   None of these jobs receive credentials.
2. `linux-sign` runs in the `macos-release` environment on a hosted
   `ubuntu-24.04` VM: signing needs no macOS, and that VM is as disposable as
   the hosted macOS VM that already receives the key for the build, without
   queueing for another hosted macOS runner (#836). It builds nothing. It
   downloads both architectures' packages in parallel within 10 minutes,
   retrying once (a stalled download once used the job's whole two hours,
   #836). The download
   action checks each archive's digest, and signing refuses anything but this
   version's four packages and two backend payloads as regular nonempty files
   (a source from before the payloads builds the four packages alone).
   Before the key is available, a separate step reads the selected backend
   program, manifest and signature from each finished package. It verifies
   the program digest, the manifest signature against the tag’s updater public
   key and the same signature across all three formats per architecture.
   Sources predating launcher support through v0.3.88 keep unsigned manifests.
   Backend handover is unchanged.

   The two Linux signing steps use the existing `TAURI_SIGNING_PRIVATE_KEY`
   and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` through the pinned Tauri CLI.
   The package signer checks each outer signature and keeps the twelve files
   as `release-linux-assets-vX.Y.Z`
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

Approve `linux-manifests` in `macos-release` alongside the macOS build so
signatures are ready when the desktop builds finish. The builders wait up to
20 minutes for their own signature, independently of the other builder. The final `linux-sign` job still needs its own approval.
If a Linux job fails after the tag exists, the draft does not
run; fix the cause and use **Re-run failed jobs**, which repeats only the failed
Linux jobs and the draft. The four macOS files stay in their own
`release-assets-vX.Y.Z` artifact meanwhile; nothing is rebuilt or re-signed for
macOS. The exception is a failed supply, which fails the macOS build too: that
re-run builds, signs and notarizes the macOS app again, after its approval,
from the new supply.

`verify`, `publish`, `metadata-only` and `recover-draft` detect Linux from the
run itself: when `linux-sign` succeeded they also download
`release-linux-assets-vX.Y.Z`, rebuild the same `latest.json` from both
artifacts and require every file of both; otherwise they require exactly the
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
that build is compiling Rust (#836, #2866). A release of `main` therefore hands
the crates it compiled to the next release of `main`
(`scripts/release-dependencies.mjs`). The macOS build, the Linux supply and each
Linux package keep the Cargo outputs their builds used as a
`release-dependencies-…` artifact of their run, for 14 days, with the commit
they were built from and the versions of the C compiler, the linker (on Linux)
and the SDK (on macOS) they were built with. Cargo's fingerprints say which
outputs those are, so a version that an update replaced, or everything an
earlier Rust toolchain compiled, is left behind, and so are the programs that
take the release version, which every release compiles. The same job of the
next release starts from the newest one, unless the artifact names other
versions of those tools, or none: Cargo does not compare them, so it then
compiles every crate.

A fresh checkout gives every file a new time, which Cargo takes for a change.
So before the build, every tracked file that is the same as at that commit gets
an old time: one not changed between that commit and the release's, not changed
in the checkout, and not among the files that differed from the commit when the
outputs were built. The others get the time of that moment, and Cargo compiles the
crates that read them and what is built on them, as on a developer's machine;
so does a file that a tracked link leads to, as Cargo reads it through the link.
An output whose files changed during its build is not kept, nor a build
script's run whose watched files changed after it ran. When the checkout can't
be compared with the archive's commit, or a link or `.gitattributes` changed
since, every file keeps its time and Cargo compiles all of Dure's own crates. Only the programs take the release
version (see [Reconcile versions after each release](#reconcile-versions-after-each-release)),
so a release that changes no Rust compiles only them.

The artifact never passes through a cache: any job that runs on `main` can
write the repository's caches, and only the jobs of a release run write its
artifacts. A release uses only an artifact of a `release.yml` dispatch on
`main` whose workflow commit is in protected `main`'s history, and whose
release-selection record says it built that commit or one in its history, as a
Beta of main's newest checked commit does. A release of another source neither
uses nor keeps one. Without one, or when any of these
steps fails, Cargo compiles every crate, as before.

To start from nothing, delete every `release-dependencies-…` artifact (a
release takes the newest one any earlier run still has), then dispatch again:

```sh
gh api --paginate 'repos/hebbianai/dure/actions/artifacts?per_page=100' \
  --jq '.artifacts[] | select(.name | startswith("release-dependencies-")) | .id' |
  while read -r id; do gh api -X DELETE "repos/hebbianai/dure/actions/artifacts/$id"; done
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
