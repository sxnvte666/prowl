# 0023: File manager after yazi

2026-12-22, owner's request: the parts of yazi the owner uses, in Prowl's own file manager.

- **Ported, not embedded or run in a terminal:** Prowl's look, motion, `git mv`/`git rm` and commands stay. yazi's
  crates are tied to tokio, a terminal and Lua 5.5 (Prowl has 5.4). Not wanted: VFS, tabs, yazi's plugins and config.
- **yazi's default keys** in layer `files`. Kept from before: `X` is `git rm` (yazi: unyank, here only `Y`), `?` lists the keys (owner; yazi: find backwards,
  here without a key), `l`
  opens files too, `q` and Esc clear marks, find and filter before they close.
- **Legacy (owner):** one file manager in the code. Option `files.legacy` picks the layer `files.legacy` (the old keys)
  and the old look, so fixes reach both.
- **File operations run on a thread** (`fileops.rs`), one at a time so two never fight over a name. A file being
  replaced (`P`) is written beside the old one and renamed over it; a move to another file system removes the
  originals only once all is copied. Quitting meanwhile asks.
- **Git signs** as yazi's git plugin has them, as letters: they read without color and in any font. The status is
  read on a thread; until it is there the names show what was last known of the repository. yazi has no staging,
  so none here either: that stays in the git buffer.
- **Bulk rename and create** edit names as text in a Prowl buffer (`names.rs`), yazi's way. The steps are found by
  looking for a name that is free rather than by yazi's dependency plan: shorter, and an entry in the way is seen
  too. Unlike yazi it is all or nothing: a failed step undoes the ones before it.
- **No yazi code was copied so far,** so there is no license file; the first piece copied brings
  `LICENSES/yazi-MIT.txt` with it (owner: copying is fine).
- **fd, fzf, rg and zoxide answer in Prowl's picker,** run again as the pattern changes, like grep. fzf only filters
  (`fzf --filter`): the picker keeps 10 000 rows, so its own matcher would miss files in a big folder. Not taken:
  fzf's marking of several files. zoxide is only read, visits in Prowl are not added (owner, for now).
- **Sorting and details** are kept until Prowl quits, not on disk. Times are said as an age ("3 hours ago"), as in the
  git marks: no date crate. Folder sizes (owner, later)
  are summed on a thread only while they show or sort, stopped on leaving the folder, remembered while the file
  manager is open; sorted by size, rows move once, when all are known. The starting look is set by options. Left out: random and "date
  added" order, the owner column.
- **Archives go through `7z`,** as in yazi: listed on a thread that is stopped when the selection moves on, extracted
  as a file operation. Unlike yazi, Enter asks first (it writes files), and a password is not asked for: 7z only takes
  it as an argument, which every program on the machine can read. It unpacks into a hidden folder beside the target
  and moves the result to a free name, so nothing is overwritten and stopping leaves nothing.
