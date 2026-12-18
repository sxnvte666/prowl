# 0011: Projects

Date: 2026-12-18. Status: done (M7), to be judged in use (owner).

- **A project is a folder with a git repository** (owner): the innermost folder with a `.git`. No
  project file, no settings. A folder without one is no project; Prowl works in it as before.
- **The open project is the working directory.** `set_current_dir` once, and the finder, grep, the
  file manager, new terminals and shown paths follow, with no path handed around. Before it,
  buffers' and breakpoints' relative paths are made absolute, so they stay the same files.
  Git, build, compile and the language servers go on following the file; the agent starts in the
  project. A shell that runs already stays where it is.
- **At start** the repository Prowl is started in is the project (its root, also from a folder
  inside it: the finder then covers the whole repository). A file given from another repository
  is asked about first (owner). Nothing else switches projects: not opening a file elsewhere.
- **Opening ends in the file manager,** creating too (owner). `project.open` lists the projects
  opened before, the last one first, then "Find another folder…", which asks for a path as the git
  buffer does, beside the open project; with none opened before, "No projects opened yet" stands above
  that row (owner, 2026-12-19: it always asked). `project.list` is the same. `project.new`: question, name, path; nothing is written
  before Enter on the path. There Enter takes the path as typed and Tab completes, since a folder
  that looks like it must not be picked instead. A folder that is a project already is opened.
- **Questions** are a palette kind without typing (layer `question`: `y`, `n`; Enter and Esc too).
- **Clearing the history** (owner; `history.clear`): asks twice, then removes the lists in the state
  directory (commands, `:` lines, recent files, projects). Only `y` is a yes there: the Enter that
  ran it from the palette must not answer. Plugins' data and the project that is open stay.
- Recent ones are in `<state>/projects`. The start page got two cards, `p` and `P`; recent
  projects there are for the redesign.
