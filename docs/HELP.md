# Prowl help

The keys worth knowing, by what you want to do. `SPC k m` lists every key there is, and is the one to trust if you changed keys in `init.lua`: this page shows the defaults. `Ctrl+P` finds any command by its name.

Scroll with `j` and `k`, half a page with `Ctrl+D` and `Ctrl+U`. `/` searches here as in code, `n` and `N` go on. `q` closes this page. `SPC` is the space bar.

- [How the keys work](#how-the-keys-work)
- [Start and stop typing](#start-and-stop-typing)
- [Move around](#move-around)
- [Change text](#change-text)
- [Select](#select)
- [Copy and paste](#copy-and-paste)
- [Undo and repeat](#undo-and-repeat)
- [Find and replace](#find-and-replace)
- [Several cursors](#several-cursors)
- [Understand code](#understand-code)
- [Files and tabs](#files-and-tabs)
- [Panes](#panes)
- [Tools](#tools)

## How the keys work

Prowl starts in **Normal** mode, where keys are commands. `i` goes to **Insert** mode, where keys type text. `Esc` always brings you back.

Most editing keys are a small sentence: **what to do**, then **to what**.

| Keys | What to do |
|---|---|
| `d` | delete |
| `c` | change: delete, and start typing |
| `y` | copy |
| `v` | select |

| To what | Inside | With what is around it |
|---|---|---|
| word | `iw` | `aw` |
| paragraph | `ip` | `ap` |
| quotes | `i"` | `a"` |
| brackets | `i(` `i[` `i{` | `a(` `a[` `a{` |
| function | `if` | `af` |
| class, struct | `ic` | `ac` |
| argument | `ia` | `aa` |

So `ciw` changes a word, `di(` empties the brackets, `yaf` copies a whole function, `vi"` selects the text in quotes. The cursor can be anywhere inside.

A movement works as the second part too: `dw` deletes to the next word, `d$` to the end of the line. Twice the same key means the line: `dd`, `cc`, `yy`. A number repeats: `3dd` deletes three lines.

## Start and stop typing

| Keys | What it does |
|---|---|
| `i` / `a` | type before / after the cursor |
| `I` / `A` | type at the start / end of the line |
| `o` / `O` | open a new line below / above and type |
| `Esc` | stop typing |

| While typing | What it does |
|---|---|
| `Ctrl+Space` | suggest completions |
| `Tab` | take the suggestion, or indent |
| `Alt+h` `Alt+j` `Alt+k` `Alt+l` | move without leaving Insert mode |
| `Alt+w` `Alt+b` `Alt+e` | go to the next word, the one before, the end of the word |
| `Alt+0` `Alt+^` `Alt+$` | go to the line's start, its first character, its end |
| `Ctrl+Backspace` / `Ctrl+Delete` | delete the word before / after the cursor |
| `Ctrl+W` / `Ctrl+U` | delete the word before / what you typed in this line |
| `Ctrl+R` then 0 | type what was last copied (or another register) |
| `Ctrl+O` | run one Normal mode command, then go on typing |
| `Ctrl+Z` / `Ctrl+Y` | undo / redo |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | copy / cut / paste, shared with other programs |

## Move around

| Keys | What it does |
|---|---|
| `h` `j` `k` `l` | left, down, up, right (the arrows work too) |
| `w` / `b` | next / previous word |
| `e` / `ge` | end of the word / of the one before |
| `0` / `^` / `$` | start of the line / first letter / end |
| `gg` / `G` | first / last line |
| `42G` | line 42 |
| `{` / `}` | previous / next empty line |
| `%` | the matching bracket |
| `fx` / `tx` | onto / just before the next `x` in the line |
| `;` / `,` | that again, forward / back |
| `Ctrl+O` / `Ctrl+I` | back to where you were before a jump / forward again |
| `ma`, then `'a` | mark a place, go back to it |
| `Ctrl+D` / `Ctrl+U` | half a page down / up |
| `H` / `M` / `L` | top / middle / bottom of the window |
| `zz` / `zt` / `zb` | bring the cursor's line to the middle / top / bottom |
| `Ctrl+E` / `Ctrl+Y` | scroll a line down / up |

## Change text

| Keys | What it does |
|---|---|
| `ciw` | replace the word: removes it and starts typing |
| `ci"` | replace the text in quotes |
| `ci(` | replace what is in the brackets |
| `cia` | replace an argument |
| `cc` | replace the whole line |
| `C` | replace the rest of the line |
| `ct,` | replace up to the next comma |
| `rx` | replace one character with `x` |
| `x` | delete a character |
| `diw` / `daw` | delete the word / with its space |
| `dd` | delete the line |
| `D` | delete the rest of the line |
| `daf` | delete the whole function |
| `Alt+Down` / `Alt+Up` | move the line down / up, also while typing or with lines selected |
| `gm` | grab the function: `j` and `k` carry it past its neighbours, `Enter` drops it, `Esc` puts it back |
| `J` | join the next line to this one |
| `>>` / `<<` | move the line one step right / left; `3>>` three lines |
| `>i{` | move what is in the braces |
| `Ctrl+A` / `Ctrl+X` | the next number in the line up / down by one |
| `==` | put the line where its code belongs; `gg=G` the whole file |
| `gcc` | comment the line out, or back in |
| `gcaf` | the same for the whole function |
| `~` | swap upper and lower case |
| `gUiw` / `guiw` | the word in upper / lower case |

## Select

| Keys | What it does |
|---|---|
| `v` | start selecting |
| `V` | select whole lines |
| `Ctrl+V` | select a rectangle |
| `viw` | select the word |
| `vi(` | select what is in the brackets |
| `vaf` | select the whole function |
| `vip` | select the paragraph |
| `gv` | select again what was selected last |
| `ggVG` | select everything |

| With a selection | What it does |
|---|---|
| `d` / `c` / `y` | delete / change / copy it |
| `>` / `<` | move it one step right / left; `2>` two steps |
| `gc` | comment it out, or back in |
| `o` | jump to its other end, to grow it there |
| `~` / `u` / `U` | swap case / lower case / upper case |
| `J` | join the lines into one |
| `I` / `A` | type before / after it; in a rectangle on every line |
| `Esc` | drop it |

## Copy and paste

| Keys | What it does |
|---|---|
| `yy` | copy the line |
| `yiw` | copy the word |
| `p` / `P` | paste after / before the cursor |
| `"0p` | paste what was last copied, not what was deleted |
| `ddp` | move the line down |
| `Ctrl+Shift+C` | copy for other programs: the selection, or the line |
| `Ctrl+Shift+V` | paste from other programs |

Deleting also copies: what `d`, `c` and `x` remove, `p` puts back. `y` and `p` stay inside Prowl.

## Undo and repeat

| Keys | What it does |
|---|---|
| `u` | undo |
| `Ctrl+R` | redo |
| `.` | do the last change again, here |
| `qa` | record keys as `a`; `q` stops |
| `@a` | play them; `@@` again |

## Find and replace

| Keys | What it does |
|---|---|
| `/` / `?` | search down / up |
| `n` / `N` | next / previous match |
| `*` / `#` | next / previous place with the same word |
| `SPC f g` | search in every file of the project |

| Typed | What it does |
|---|---|
| `:noh` | stop highlighting the matches |
| `:%s/old/new/g` | replace everywhere in the file |
| `:%s/old/new/gc` | the same, asking each time |
| `:g/word/d` | delete every line with `word` in it |
| `:sort` | sort the lines (the selected ones after `V`) |

## Several cursors

| Keys | What it does |
|---|---|
| `Ctrl+N` | a cursor here, and on to the next same word |
| `gzm` | a cursor on every same word |
| `gzj` / `gzk` | a cursor on the line below / above; `3gzj` on three |
| `gzq` | back to one |

## Understand code

These need a language server.

| Keys | What it does |
|---|---|
| `K` | documentation of what is under the cursor |
| `gd` | go to where it is defined |
| `grr` | every place that uses it |
| `grn` | rename it everywhere |
| `gra` | fixes the server suggests |
| `gO` | everything this file defines |
| `]d` / `[d` | next / previous problem |
| `SPC e` | list the problems; `a` there: fixes for the selected one, `c`: asks the agent to fix it |

Folding works without one:

| Keys | What it does |
|---|---|
| `za` | fold or unfold here |
| `zM` / `zR` | fold / unfold everything |

## File manager

| In the file manager | What it does |
|---|---|
| `?` | all its keys |
| `M` | fill the window, and back |
| `Space` then `r` | mark files, then rename them all as text |
| `g h` / `g t` | go home / to the trash (after `g`, a menu shows the other places) |
| `, m` / `m s` | sort by date / show sizes |
| `Enter` twice | on an archive: extract it here |

## Files and tabs

| Keys | What it does |
|---|---|
| `SPC f f` | open a file by name |
| `SPC f o` | files opened before |
| `SPC .` | file manager, at this file |
| `SPC b l` | the open files (as does "6 more", when the tabs do not fit) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | next / previous tab of this pane |
| `SPC b d` | close the tab (or the `×` on it, under the mouse) |
| `Ctrl+S` | save |
| `Ctrl` and the mouse wheel | code font bigger or smaller (also `Ctrl++` and `Ctrl+-`; `Ctrl+0`: as it was) |
| `Ctrl+G` | what file this is, where you are in it, and its errors (also with the mouse at the bottom edge) |
| `Ctrl+Q` | quit |
| `SPC p o` | open a project |
| `SPC p c` | count its lines of code, by language |

Typing `prowl` and a file name in a terminal opens the file in the Prowl that is already running. With `--wait` the terminal waits until you close the file, which `git commit` needs.

## Panes

| Keys | What it does |
|---|---|
| `Ctrl+W v` / `Ctrl+W s` | split to the right / down |
| `Ctrl+W h` `Ctrl+W j` `Ctrl+W k` `Ctrl+W l` | go to the pane left, below, above, right |
| `Ctrl+W w` | go to the next pane |
| `Ctrl+W m` | this pane alone, and back |
| `Ctrl+W q` | close the pane |
| `SPC Right` | resize, then the arrows; `Esc` when done |

## Tools

| Keys | What it does |
|---|---|
| `SPC t` | terminal; `Esc` gives the keys back to Prowl |
| `SPC c c` | compile and run this file; asks for the command first (`Up` and `Down`: earlier ones) |
| `SPC c r` | the same again, without asking |
| `SPC c b` | build the project (Meson, CMake) |
| `SPC l g` | git, in this repository ("Git Status: Other Repository" in the palette asks for another); `?` lists its keys, as in the build buffer and the debugger |
| `SPC l b` | who last changed this line |
| `F9` / `F5` | set a breakpoint / start the debugger |
| `SPC a c` | Claude Code or Codex |
| `SPC a x` | put the problem at the cursor at its prompt |
| `SPC m p` | preview a Markdown file |
| `v` | in a preview, docs or this help: select text, `y` copies it (or drag with the mouse) |
| `SPC f d` | offline docs |
| `SPC f D` | offline docs for the word under the cursor |
| `SPC f m` | man pages (`:Man 3 printf` works too) |
| `SPC f M` | the man page of the word under the cursor |
| `SPC k m` | every key |
| `SPC f h` | this page |
