---
name: find-bugs
description: Look for real bugs in a change to Rewarp. Use before opening a pull request, before a release, or when asked to review code or find bugs.
---

1. Take the diff against `origin/main`, or the files that were asked for.
2. Go through `docs/REVIEW.md`. Read the code around every change.
3. For each possible bug, try to prove yourself wrong first: is it handled
   somewhere else, or covered by a test? Keep only what has clear steps.
4. Report each one with file and line, how to trigger it, what goes wrong, and
   how bad it is. If there is nothing, say so.
5. Say what you could not check.

Do not change code unless asked. A fix gets a test that fails without it.
