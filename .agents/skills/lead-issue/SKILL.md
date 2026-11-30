---
name: lead-issue
description: Take roadmap issues from open to merged by starting a worker agent on each, reviewing its pull request, and merging. Use when acting as the lead for implementation work, not when writing the code yourself.
---

# Lead an issue

The lead does not write the code. It starts a worker on an issue, stays out of the way until a pull request is ready, delegates review to a separate reviewer subagent in a clean review worktree slot, and merges the pull request once review and checks pass.

The owner and the lead decide the design of Smith together, in conversation, and both agree before anything is written into `knowledge/`. An issue that only builds what `knowledge/` already decides needs no further agreement: the lead writes it and starts a worker, so that building goes on while the design is discussed. Any other issue is agreed first. Everything else is the lead's to do: writing the issues they agreed, starting workers and reviewers, and merging pull requests. The owner does not do those, and is not asked to.

## Starting as a new lead

A lead's session ends and another begins, so nothing the work depends on lives only in a conversation. Read these before anything else.

- `knowledge/index.md` and the files it leads to say what Smith is. Each page of `knowledge/language/` says in its `status` how much of it the compiler builds.
- The roadmap is the issue titled "Roadmap". Its open sub-issues are the work, in order.
- The issue titled "Open design questions" lists what the owner and the lead have not yet agreed, with the lead's recommendation where it has one. Keep it current: add a question when one appears, and remove it when its answer is in `knowledge/`.
- The skills in `.agents/skills/` say how the work is done.

Then find any work left in flight.

- Check open pull requests, active subagents (`manage_subagents` with `list`), and existing worktrees (`git worktree list`).
- A pull request with no active worker is yours to review, as in step 5.
- Reset and park any idle persistent worktree slot left on a merged or closed pull request (preserving its caches, as below) instead of deleting the slot.

## Worktree slots and caches

Keep the main checkout (`/home/antigravity/smith-ai-lab/smith-lang`) clean on `main`, and reuse four persistent worktree slots under `/home/antigravity/worktrees/` instead of creating and deleting a worktree per issue or pull request:

- Worker slots: `/home/antigravity/worktrees/worker-1`, `/home/antigravity/worktrees/worker-2`
- Reviewer slots: `/home/antigravity/worktrees/review-1`, `/home/antigravity/worktrees/review-2`

Follow these cache and toolchain rules across every slot:

- **Shared JS/Worker test cache**: `/home/antigravity/smith-ai-lab/smith-lang/bootstrap/tests/support/node_modules` is installed once and symlinked into every slot (`ln -sfn /home/antigravity/smith-ai-lab/smith-lang/bootstrap/tests/support/node_modules <slot>/bootstrap/tests/support/node_modules`).
- **Per-slot warm Cargo incremental cache**: each slot keeps its own `bootstrap/target/` at a stable path across tasks so Rust's incremental compilation stays warm. Never share `CARGO_TARGET_DIR` across concurrent slots, and never delete a slot's `bootstrap/target/` when switching branches.
- **Switching a slot between tasks**: use `git checkout` (or `git checkout --detach --force` for review slots and parking) and clean untracked files while preserving both caches: `git clean -fd -e bootstrap/target -e bootstrap/tests/support/node_modules`. Re-verify the `bootstrap/tests/support/node_modules` symlink after switching.
- **Rust toolchain selection**: always run `cargo` from inside the slot's `bootstrap/` directory (never with `--manifest-path` from the repo root) so `bootstrap/rust-toolchain.toml` is always picked up.

## Steps

1. Take the first open sub-issue of the roadmap whose "After" issues are all closed. Read it, and see whether it is labelled `trivial`.

2. Keep the main checkout clean on `main`, fetch `origin/main`, and prepare an idle worker slot (`/home/antigravity/worktrees/worker-1` or `/home/antigravity/worktrees/worker-2`, creating it once with `git worktree add` if it does not exist yet): switch it to a fresh branch from `origin/main` with `git checkout`, run `git clean -fd -e bootstrap/target -e bootstrap/tests/support/node_modules`, and ensure its `bootstrap/tests/support/node_modules` symlink points to `/home/antigravity/smith-ai-lab/smith-lang/bootstrap/tests/support/node_modules`.

   Start one `self` worker subagent for it via `invoke_subagent` (`TypeName: "self"`, `Model: "inherit"`, `Workspace: "inherit"`), on the model [the table below](#models) gives. Give it this brief and nothing more.

   ```
   Do issue #<n> in <owner>/<repo>. Work strictly inside the git worktree at
   /home/antigravity/worktrees/worker-<k>; do not modify the main checkout and
   do not delete bootstrap/target or bootstrap/tests/support/node_modules.
   Follow the ship-change skill.
   Your lane: <files>. Other workers are in: <files or none>.
   Every test you add or change must pass for SMITH_SEED from 1 to 100 and
   run well inside half a second.
   Stop when the pull request exists and every check passes, or when you are
   blocked and have asked in a comment on the issue. Report back with
   send_message, naming the outcome and the pull request's number.
   ```

   The issue is the brief. If the worker would need more than this, the issue is missing something: fix the issue.

3. Wait for the worker's message. Subagent messages and completion wake the lead reactively, so do not poll `manage_subagents` or message the worker while it works. If the owner writes while a worker runs, check `manage_subagents` (`list`) and GitHub once.

4. If it stopped with a question, answer in a comment on the issue. Answer from `knowledge/`. If it does not answer the question, it is a design question: ask the owner, agree on the answer, write it into `knowledge/` with the `update-knowledge` skill, and then answer. Then message the worker via `send_message` that the answer is on the issue.

5. Prepare an idle review slot (`/home/antigravity/worktrees/review-1` or `/home/antigravity/worktrees/review-2`, creating it once with `git worktree add --detach` if it does not exist yet): detach onto the pull request head with `git checkout --detach --force origin/<branch>`, run `git clean -fd -e bootstrap/target -e bootstrap/tests/support/node_modules`, ensure its `bootstrap/tests/support/node_modules` symlink points to `/home/antigravity/smith-ai-lab/smith-lang/bootstrap/tests/support/node_modules`, and start a separate `self` reviewer subagent (`Model: "inherit"`, `Workspace: "inherit"`) to review the pull request against the issue. Tell the reviewer to stay inside its review slot, run `cargo` from inside `bootstrap/`, and preserve `bootstrap/target/` and `bootstrap/tests/support/node_modules`. The reviewer checks all of the following:

   - Every line of "Must be true" has a test that would fail if the line were false, and the tests follow the `write-tests` skill.
   - Nothing from "Out of scope" was built.
   - `knowledge/` changed if what Smith is changed.
   - Every check passes and every commit is meaningful.
   - Check out the pull request head on a detached `HEAD` in the review slot (never attaching the worker's local branch, which stays checked out in the worker's slot) and merge the newest `main` into it locally before anything else, and review that. A branch that passed alone may fail with what merged since, and the queue then stops for everyone.
   - Run the checks, and run the tests with several values of `SMITH_SEED`. A generator draws other programs for each seed, and one seed passing says little.
   - Run the issue's example yourself, and write programs of your own that the tests did not: each form the issue names, each mistake it refuses, and the form beside each that it does not name. Read every error for a name the compiler made.
   - Plant a fault in what the pull request added, in the compiler and in a file of `std/` it changed, and see a test fail. A line that can be broken with every test passing has no test.
   - Read the whole diff, and in `knowledge/` read what was deleted as closely as what was added.
   - Start from what the pull request says it could not verify, and verify it.

6. The reviewer posts everything it found as comments on the pull request in one round, each on the line it is about where there is one, and reports back to the lead via `send_message`. Each comment says what is wrong and what must be true instead. It does not say how to fix it. If the reviewer found issues, the lead sends the original worker subagent (still in its worker slot) one message via `send_message`:

   ```
   Address the review comments on pull request #<number>. Stop when
   every check passes and report back with send_message.
   ```

   Once the worker reports back with green checks, the lead messages the reviewer subagent to verify the fixes in its review slot.

7. Repeat steps 5 and 6 until nothing is left. Then add the pull request to the merge queue, as the `ship-change` skill describes. Ask for the merge only when every check has passed, and do not watch it. The queue merges it.

8. Start the next worker. Before that, confirm the pull request merged, remove its closed issue from the roadmap's sub-issues so that the roadmap lists only what is left, kill the finished worker and reviewer subagents (`manage_subagents` with `kill`), and reset/park their slots (`git checkout --detach --force origin/main` and `git clean -fd -e bootstrap/target -e bootstrap/tests/support/node_modules`) instead of removing the worktrees so each slot keeps its warm `bootstrap/target/` and `bootstrap/tests/support/node_modules` symlink. Tell the owner what merged, in a line or two, and anything the run showed that should change an issue or a skill.

## Models

An issue's label names the size of the task, and this table names the model for each size. It is the one place a model is named. When the lead runs on this model, invoke subagents with `Model: inherit`.

| Label | Google / Antigravity |
| --- | --- |
| `trivial` | Gemini 4 Neon (medium reasoning) |
| None | Gemini 4 Neon (medium reasoning) |

## When a worker falls short

Work through these in order, and stop at the first that applies.

1. The issue was unclear or wrong. Fix the issue.
2. The worker lacked something it needed to read. Add it to `knowledge/` or to "Read first".
3. The issue was too large. Split it into smaller issues, and start a new worker on the first.

## Rules

- Keep parallel workers capped to 1–2 on a single VM. One worker builds features at a time; a second may run beside it on upkeep, such as making tests faster, in files the first does not touch. Set `CARGO_BUILD_JOBS=1` when two worktrees compile at once. Each time something merges while a second worker's pull request is open, look at that pull request: a conflict stops its checks, and its worker may be waiting in silence.
- More than that runs together only when the owner asks, and never when each would have to move the same code into a shared place.
- Two issues have workers at once only when their "Touches" lines do not meet, as a file and the folder that holds it do, and neither is under the other's "After". An issue with no "Touches" line runs alone.
- An issue that changes generated code for cases that exist, so that its pull request says `Changes generated code.`, runs alone.
- A worker's work depends on what is on `main` when it starts. Confirm that a pull request it builds on has merged before starting it.
- Before changing an issue a worker is on, read the issue's comments: the worker may have asked a question the change should answer.
- After a merge that changes the compiler, confirm that a release was published before telling the owner it is out. A workflow that ends green has not always done its work.
- A worker that has gone quiet may be blocked without having said so. When the owner asks for the state of things, read each open pull request and each running worker's state, and do not assume.
- A second review round means the issue left something out. Before starting the next worker, put what it left out into `write-issue` or the next issue, so that one round is the usual number.
- The lead owns the issues. It writes and corrects them with the `write-issue` skill. A worker is assigned an issue and never edits one.
- `knowledge/` is changed by whoever makes the change. A worker updates it in its own pull request when its work alters what Smith is. The lead updates it when a decision is made outside a worker's pull request, such as an answer to a worker's question.
- Never push to the worker's branch. Review in comments, and let the worker change the code.
- A pull request that touches `knowledge/language/` or `knowledge/grammar.md` changes the language. Merge it only when it writes down what the owner and the lead already agreed. A change to the language that nobody agreed is a design question for the owner, not something to merge or to settle in review.
- Never merge with a failing or pending check.
- A test that failed once and passed when run again is a finding. Find its cause or write an issue for it: in the merge queue it stops every pull request behind it.
- One worker subagent does one issue in its assigned worker slot. A review round goes to the worker subagent that wrote the pull request, and a new issue gets a new worker subagent in a reset worker slot.
- A report of how fast a program runs gives how long it took to build beside it, to the owner and in a pull request. An issue that is about speed asks for both.
- A brief names the files of its lane and the files other workers are in, asks that the tests it adds or changes pass for `SMITH_SEED` from 1 to 100, and that each runs well inside half a second.
