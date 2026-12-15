---
description: Print a paste-ready prompt that lets a fresh session continue this work, and save it to .claude/handoffs/
allowed-tools: Bash(git branch:*), Bash(git status:*), Bash(git diff:*), Bash(git log:*), Bash(date:*), Write
---

## Live state

- Branch: !`git branch --show-current`
- Status: !`git status --short`
- Diff: !`git diff --stat`
- Recent commits: !`git log -n 5 --oneline`
- Timestamp: !`date +%Y%m%d-%H%M%S`

## Task

Write a handoff prompt for a new Claude Code session that has none of this conversation. Use the live state above and this conversation. Extra focus from the user, if any: $ARGUMENTS

Output exactly ONE fenced code block (```text) and nothing else around it except one closing line naming the saved file. The block:

1. Opens with this line, verbatim: `Read CLAUDE.md and AGENTS.md, then run /ponytail full.`
2. Then these sections, in this order, each short:
   - **Objective**: the goal in one or two sentences.
   - **Done**: finished items, each with the repo-relative file paths it touched.
   - **In progress**: what is half-done and its exact state.
   - **Decisions and constraints**: choices made and why; limits the user set.
   - **Failed attempts**: what was tried and did not work, with the error.
   - **Next steps**: numbered, in order.
   - **Verify**: the exact commands to check the work (only ones run in this session, or marked "not verified").
   - **Open questions**: what the user still has to decide.

Rules:
- Under 500 words in the block. Cut detail before cutting a section.
- Write `unknown` for anything this conversation does not establish. Never guess.
- Repo-relative paths only. No absolute paths, usernames, emails, hostnames, tokens or other secrets.
- Do not run any command besides the ones above.

Then save the same block (without the fences) with the Write tool to `.claude/handoffs/<Timestamp>.md`, using the timestamp above.
