# 0018: Submodules in the git buffer (M9)

2026-12-20, owner's request, with magit as the model for the keys.

- A panel of their own, only in repositories that have some, and an `m` menu with magit's letters
  (`a u s k`). Magit has the menu on `o`, which opens the remote here.
- State comes from `.gitmodules`, `git ls-files -s` and `git status --porcelain=v2`, not from
  `git submodule status`, which starts several processes per submodule on every refresh.
- **Remove** is `git rm -f` after Prowl's own check that nothing in it is uncommitted or
  untracked: plain `git rm` also refuses one added but not committed yet, or on another commit.
  There is no key to force it. Its history stays in `.git/modules`, so commits never pushed can
  be got back; adding to that folder again reuses it when the URL is the same, else says why not.
- Not done: updating submodules after a pull (the panel says "other commit"), submodules of
  submodules in the panel (open the submodule's git buffer).
