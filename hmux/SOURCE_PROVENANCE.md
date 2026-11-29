# Hmux Source Provenance

`hebbianai/HebbianIDE` is the canonical writable source for Hmux. Future Hmux
feature changes start under this repository's `hmux/` directory.

## Imported Baseline

- Source repository: `git@github.com:hebbianai/hebbian-agents.git`
- Source commit: `af2a04a39429516b7f4f68cbec4134062d4b2aaf`
- Source `hmux` tree: `d1007c3346bd48a00cdc10c9de2d0b461761b883`
- Imported tracked files: 46
- Import commit: `f5540edf04d67fdea032f75c5ef9194b67d4debe`
- Import date: 2026-07-26

The import commit contains the source subtree without modification. Its
`hmux` tree object exactly matches the source tree object above. The following
commits change repository ownership documentation, links, licensing, local
build-output ignores, target-local verification entry points, and one focused
retirement-fence repair exposed by the imported test suite. The repair keeps
exact archived-generation lookup while refusing a stale retry when another
archived generation exists. No HebbianIDE runtime integration is added or
enabled.

The source repository's root MIT license at the same commit is carried as
[`LICENSE`](./LICENSE). It was not part of the 46-file source subtree and is
therefore an intentional target-only addition.

## Audit

Fetch the pinned source commit into a HebbianIDE checkout, then compare the
source tree with the pure import commit:

```sh
git fetch --no-tags git@github.com:hebbianai/hebbian-agents.git \
  af2a04a39429516b7f4f68cbec4134062d4b2aaf
test "$(git rev-parse FETCH_HEAD:hmux)" = \
  d1007c3346bd48a00cdc10c9de2d0b461761b883
test "$(git rev-parse f5540edf04d67fdea032f75c5ef9194b67d4debe:hmux)" = \
  d1007c3346bd48a00cdc10c9de2d0b461761b883
git diff --exit-code FETCH_HEAD:hmux \
  f5540edf04d67fdea032f75c5ef9194b67d4debe:hmux
```

## Temporary Consumer Mirror

`hebbian-agents/hmux` remains a temporary downstream consumer mirror because
`hebbian-agent` still has a relative path dependency on `hmux-host`. It is not a
second writable source. A separate reviewed change must replace or synchronize
that mirror from an exact HebbianIDE commit before the source relation can be
closed. This target-repository checkpoint does not edit the old checkout or
enable HebbianIDE runtime integration.

## 2026-09-18 GPL-3.0-only transition

Hmux is first-party code owned by Hebbian AI. At the copyright holder's direction,
the licensing transition tracked in
[hebbianai/dure#27](https://github.com/hebbianai/dure/issues/27) changes the current
Hmux source and workspace metadata to GNU GPL version 3 only (`GPL-3.0-only`).
[`LICENSE`](./LICENSE) now contains that grant and the complete GPLv3 text, with
`Copyright (C) 2026 Hebbian AI` replacing the previous `Lovecast Inc.` attribution.

The imported-baseline entry above records the license as it was at import time;
it does not describe the current license file. The earlier MIT text and
attribution remain in Git history. Copies previously released under MIT retain
those terms. Third-party licenses, attribution and fixture provenance are
unchanged by this first-party licensing transition.

## 2026-10-10 Apache-2.0 transition

At the copyright holder's direction, the licensing transition tracked in
[hebbianai/dure#199](https://github.com/hebbianai/dure/issues/199) changes the
current Hmux source and workspace metadata from `GPL-3.0-only` to the Apache
License, Version 2.0 (`Apache-2.0`). [`LICENSE`](./LICENSE) now contains the
`Copyright 2026 Hebbian AI` notice and the complete Apache-2.0 text.

The 2026-09-18 entry above records the license as it stood then. Copies
previously released under MIT or `GPL-3.0-only` retain those terms. Third-party
licenses, attribution and fixture provenance are unchanged by this first-party
licensing transition.
