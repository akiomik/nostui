# Design

Decisions that later changes to nostui are judged by. A pull request that makes
such a decision, or changes one, updates this file.

## Releases

- **0.x is the time to break things.** Large changes are made before 1.0.0
  rather than put off until after it.
- **A breaking change still costs the people who upgrade,** in any version. So
  breaking changes are collected into one release, and the old way keeps working
  for a while where it can.
- **That while ends.** Once the change is made, the old way is only a burden. A
  deprecation names the release that removes it.
- **Bug fixes come out early,** and not mixed with breaking changes.

## What the screen says

- **What goes on being wrong is on the screen for as long as it is,** whatever
  somebody does meanwhile. Only what happened once is a message that the next one may
  replace.
- **A failure stays until somebody dismisses it or tries again.** Looking around does not
  take it away, and neither does anything that arrives by itself.
- **What says that something is under way has an end.** Nothing stays at "loading".

## Publishing

- **A note gets one reaction and one repost from nostui,** and another only if the
  first failed: what is published cannot be recalled. What decides is what has been
  sent, not a guess from timing at whether a key is held.

## Checks

- **Checks that guard what reaches a user come first.** They are kept, and a gap in
  them is worth closing.
- **What only looks after the repository itself is kept small.** Code that nothing
  uses goes, and its tests with it.

## Not supported

- Using the crate as a library. Its `pub` items serve the binary and its tests,
  and change in any release.
