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

## Not supported

- Using the crate as a library. Its `pub` items serve the binary and its tests,
  and change in any release.
