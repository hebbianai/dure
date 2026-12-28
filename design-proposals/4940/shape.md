# Wait for a second agent

1. In **Settings → Agents → Before merging**, find `aurora/ledger`. Check the scope (`db/` here). Change **Off** to **Finch**.
2. Orbit marks PR #42 ready. Orbit sees “PR #42 waits for Finch. Don’t merge 7ac412e yet.”
3. Dure wakes Finch or waits for its next turn. Finch’s Chat asks “Can Orbit merge PR #42 at 7ac412e? Check db/payments.sql.” The commit opens the diff. Finch alone answers **Yes** or **Not yet**. For **Not yet**, “Say what needs to change.”
4. After an hour without an answer, **Work → Team → Waits for you** says “PR #42 still waits for Finch. Open Finch’s Chat or choose another reader.” The merge still waits.
5. Orbit sees “PR #42 · Not yet from Finch because the migration drops old payments.” Orbit fixes it and pushes. Dure asks Finch again.
6. Orbit sees “PR #42 · Yes from Finch on 91be260.” Team and `dure runs show Orbit` show the same line. Once the usual checks and permissions allow, Orbit merges. Team shows “PR #42 merged”.

## One rule
A non-draft pull request touching any of the files shown waits for your chosen reader’s yes.

Use files with owners in the base branch’s CODEOWNERS. Check both names on renames. Show **All files** for a blanket match or missing CODEOWNERS. If unreadable, wait.

## One commit
A yes covers one PR and one full commit ID. Ask once per ready commit, even across restarts. Withdraw stale questions on push, close or merge.
Carry a yes only if the new head has exactly two parents in order — approved commit A, then a verified tip B of the same base branch.
`git merge-tree --write-tree A B` must exit 0 and print the new head’s exact tree ID. Git can prove the result matches a clean merge. It can’t prove how it was made.
Record that proof against the new ID. Edits, conflicts, rebases, missing proof or a change of reader or target require a fresh answer.
Recheck the rule and current commit before accepting an answer or merging. Reject stale replies. If unsure, wait. Pass GitHub the expected head.

## Who can answer
Exclude the author and agents it started, even indirectly. Exclude its ancestors too, so leads can’t approve work they delegated. Moving an agent to another manager doesn’t change who started it. If Finch is ineligible or gone, show “Choose another reader.”

## What Settings says
“An agent using your GitHub login can merge outside Dure. Requiring Dure’s commit status in a branch rule helps prevent mistakes. The same login can set that status too.”

## Where it lives
- `repository_grants.rs` stores one reader ID per repository like `cloud_use.rs`. Only Settings writes it.
- Reuse the opener from `pull_requests/derive.rs`. Extend `head_pull_requests.rs` with base, draft and head even without checks.
- `sqlite/src/pull_request_events.rs` adds a wait per PR, rule and commit with time, reader, answer, reason and proof.
- Reuse `pull_requests/follow.rs` and `agent_inbox.rs` for delivery independently of “Follow its pull request”.
- Check `agent_spawn_parents.rs`. Require a reply key issued only to the reader’s session for this request. A `message_sender.rs` label proves nothing.
- `run-pull-requests.mjs`, `WorkSideTeam.tsx` and `PendingQuestionSummary.tsx` display that record.

## Left out
No votes, chains, automatic merges or second path list.
GitHub can require a code owner’s review, but agents sharing the author’s login can’t approve there. Gerrit can carry labels across revisions and GitLab counts approvals.

## Small releases
1. Backend and CLI for one PR. `dure runs review Orbit 42 --reader Finch` asks once. Finch uses `dure runs answer ID yes` or `not-yet REASON`. Run `review` again before merging. It prints the approved commit ID or exits nonzero.
2. Add Settings and automatic requests. The project’s reader takes precedence, including when queuing a merge.
3. Show the line, question and overdue wait in Work.
4. Offer a GitHub status per commit, pending while waiting, failed for **Not yet**, successful for **Yes** or outside scope.

## One question
Add a folder picker? Start without one to avoid maintaining paths twice. Here `.github/CODEOWNERS` names two people for `*`, so every change would need a reader.
