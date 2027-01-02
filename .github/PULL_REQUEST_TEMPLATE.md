## What changes and why?

Describe the problem and the resulting behavior or documentation improvement.
Link a related issue when one exists (`Closes #123` or `Refs #123`).

<!-- Optional. The app's What's new may show the title of this pull request. To say it better, write one sentence after the colon; `none` leaves the change out. -->
What's new:

## Verification

List the checks you ran and their results; `pnpm gate:scope` lists the checks
your change selects and `pnpm verify:changed` runs the quick ones. For
documentation, mention Markdown preview, links and affected translations.
Describe anything you could not verify.

- Platforms checked:
- Platforms not checked:
- Changes in `src-tauri` or `hmux`: `pnpm verify:push:desktop` / `pnpm verify:push:hmux-core` passed at commit …, or "No Mac: please run the macOS checks".
- Workflow runs on your fork, if any (links):

## Screens

For a visible change, add before and after images or a short video, with private
data removed. Delete this section otherwise.

## Maintainer help needed

For example translations, the macOS checks or captures. Write "None" if you need
no help.

## Contributor checklist

- [ ] I read [CONTRIBUTING.md](https://github.com/hebbianai/dure/blob/main/CONTRIBUTING.md).
- [ ] The change contains no credentials, private conversations or personal data.
- [ ] I preserved relevant copyright and third-party license notices.
- [ ] New or changed app text has an English entry, and IDs still waiting for other languages are listed in `pending-translations.json` ([Changing UI text](https://github.com/hebbianai/dure/blob/main/CONTRIBUTING.md#changing-ui-text)). I named any language that needs a native speaker's check.
- [ ] I updated affected documentation translations or named the ones that need help.
- [ ] **Allow edits by maintainers** is checked.
