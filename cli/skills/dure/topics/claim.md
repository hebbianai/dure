# Dure: claim

## Claim what you are working on

Before editing shared files, declare your scope so other agents and bots can
see overlaps before they start. Claims are advisory and lock nothing.

```sh
# Inside a Dure session: the holder is this Session, and the branch and
# worktree default to the current checkout. Quote patterns.
dure claim --issue 245 --paths 'cli/lib/claim*' 'crates/dure-app/**'
dure claim --check --paths 'src/lib/**'      # report overlaps, record nothing
dure claims                                  # this repository's claims
dure claims --all --json                     # every repository on the backend
dure claim --release --issue 245             # when this issue has merged
dure claim --release                         # all your claims in this repository
```

A claim belongs to one Git repository, shared by all of its worktrees.
You can hold several issues there. Repeating `--issue N` updates that issue
and keeps its first claim time; it takes the place of a claim you made without
an issue. Claiming without `--issue` replaces all your
claims there. Older backends keep only one claim per holder.
A claim you make under another name stands beside your own. Outside a Session
or Chat, name the holder with a command like
`dure claim engine-2 --issue 2 --paths 'Sources/Engine/**'`. Only what you pass
is recorded. Paths are relative to the current directory inside the repository.
A folder covers everything below it, and `*`, `?` and `**` are wildcards.
`dure claim` lists other holders' claims with the same issue, branch or
worktree, or with paths that can name the same file, and exits 3 when there is
any overlap (0 none, 2 not claimed). The overlap check errs toward reporting:
a character class or `**` counts as a possible match. A claim stays until its
holder or anyone else runs `dure claim --release HOLDER`; it does not expire
with its Session. Add `--issue N` to release just that issue. Without HOLDER
or an issue, `dure claim --release` releases this Session's claims or, when
it holds none, the one claim recorded for this checkout, such as one you
made in an earlier Session. When there are several, it lists each with the
command that releases it.
