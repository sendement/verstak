# Verstak

An IDE for web development with Django: Rust, egui, tree-sitter. MIT; icons from [Lucide](https://lucide.dev) (ISC). In English and Russian, by the system's language.

![Hints for a model's fields](docs/screenshot.png)

## Install

From [Releases](https://github.com/sendement/verstak/releases):

- Arch Linux and its kin: `sudo pacman -U verstak-*-x86_64.pkg.tar.zst`
- Windows: unpack the .zip, start `verstak.exe`
- macOS: the .dmg, for Apple silicon and Intel. It isn't notarized: after copying it to Applications, `xattr -dr com.apple.quarantine /Applications/verstak.app`

Python itself needn't be there. New projects are made with [uv](https://docs.astral.sh/uv/); where the system has none, Verstak offers to download it (about 20 MB) into a folder of its own. The Windows build has been tried a little, the macOS one only passes the tests without a window: reports are welcome.

## What it does

- Python, HTML, CSS, JavaScript, TypeScript, JSX/TSX and JSON in colour, scripts and styles inside HTML (and .vue, .svelte) too
- many carets, Emmet on Tab, brackets and tags closing themselves
- CSS colours underlined with themselves
- files of the project, quick open (Ctrl+P), commands (Ctrl+Shift+P), find and replace, search through the project
- workspaces: coloured tabs over the sheet, each with files of its own in the row below; drag them, double-click for a name and a colour (Ctrl+Alt+PgUp / PgDn); all comes back on the next start
- the first lines of the class, function or tag you're in stay on top while scrolling; the wheel works while selecting; Alt and the mouse select columns, line numbers select lines, selected text can be dragged
- a menu on the right click; the word at the caret lit wherever it is, with marks by the scroll bar
- files changed on the disk are noticed
- hints while typing (Ctrl+Space by hand), problems underlined (F8: the next one), what a thing is under the pointer
- go to the definition (F12, Ctrl+click) and back (Ctrl+Alt+←), uses (Shift+F12), rename everywhere (F2), fixes (Alt+Enter), format (Alt+Shift+F, or on every save)

These come from language servers: [ty](https://github.com/astral-sh/ty) and [ruff](https://github.com/astral-sh/ruff) with [django-stubs](https://github.com/typeddjango/django-stubs) for Python, TypeScript's own, VS Code's for HTML, CSS and JSON. Verstak offers to install them (about 55 MB, 60 more when there's no Node.js) into a folder of its own; nothing is added to the project. Models, page names, templates, static files and template tags it reads from the project itself: lookups in `filter(…)`, `related_name`s, `{% url %}`, `{% include %}`, `{{ article. }}`.

From the source:

```
cargo run --release -- path/to/project
```

## Git

Ctrl+Shift+G, through the system's own `git`:

- what's changed, with ticks for what goes into the commit (with none: everything); Ctrl+Enter commits, open files are saved first; amend, undo the last commit, put changes aside (stash)
- a file next to the last commit's, side by side; the same for any commit of the history
- strips by the line numbers for what's changed (Alt+F5: the next one); a click shows what was there and brings it back
- branches (also from the status line): new, switch, merge, delete; a merge's conflicts settled over the text by a button
- a repository cloned by its address (a page of GitHub's will do); a project made by Verstak is then set up by one button
- fetch, pull, push. Passwords aren't asked for or kept here: that's for git's own helpers, an SSH agent, or the terminal
- a file restored goes to the system's trash as it was; nothing is ever pushed by force

## Django

- new project (Ctrl+Shift+N): Python of a chosen version, .venv, Django, extras, SQLite / PostgreSQL / MySQL, an administrator, a ready site or an empty project
- Docker for work on the project, if wanted: `Dockerfile`, `compose.yaml`, PostgreSQL or MySQL in a container; the wizard says whether the system has Docker (or Podman) with Compose and what's missing; F5 runs the site in containers or in .venv
- `requirements.txt` with exact versions; another user sets everything up with `python bootstrap.py`
- the site run on this machine (F5) and shown in a window of its own (F6)
- migrations, any manage.py command; a place in a traceback opens on a click
- tests (Ctrl+Shift+T) by files and classes, by `manage.py test` or by pytest where the project is set up for it: all, those that failed, one by the sign at its line (Ctrl+F5: the one at the caret, Ctrl+Shift+F5: the last ones again), or the last ones on every save. What went wrong is said at the line where it did, in the test and in the project's own code; the traceback and what the test printed are below
- a debugger ([debugpy](https://github.com/microsoft/debugpy), put into Verstak's own folder at the first start; the project isn't changed): F7 runs the site with it, Ctrl+F7 the test at the caret. A click to the left of a line's number (F9) puts a place to stop at, in Python and in templates; the right button gives it a condition, or has it write to the log instead of stopping. Errors that the project's code doesn't catch stop it too. Then F10, F11, Shift+F11 go by lines, F5 goes on, Ctrl+F10 runs to the caret; the values are by the lines, under the pointer and in the panel, where they can be changed, watched and played with in Python. It works on this machine, not in containers
- packages: install, upgrade, remove
- a terminal with the venv switched on (F4)

- models (Ctrl+Shift+M): a diagram, forms that write models.py, rows changed by a double click, queries by hand or from lists with their SQL; a query that changes data is a trial until told otherwise; migrations with their questions and SQL
- notebooks (Ctrl+Alt+N, any .ipynb): cells of Python and Markdown in the project's own Python with its models at hand; querysets and pandas tables as tables, matplotlib pictures, the SQL of every cell. Ctrl+Enter runs a cell, Shift+Enter goes on to the next. Changes to the database are real, as in `manage.py shell`. Not there: Jupyter's widgets, `%` commands, input()
- a release (Ctrl+Shift+R): asks for the host, makes one archive for nginx or Apache that installs itself on a Linux server (`install.sh`: gunicorn, systemd, the database, Let's Encrypt, updates with a way back) or starts in containers (`docker.sh`)

## Windows and macOS

`.github/workflows/desktop.yml` builds a .zip for Windows and a .dmg for macOS on every `v*` tag. From Linux: `cargo build --target x86_64-pc-windows-gnu`. Releases are made for Linux servers from any system.

## Tests

`./test.sh` (every window test in a process of its own; `--real`: with the network too) or `cargo test`; with the network `cargo test real_ -- --ignored` (VERSTAK_TEST_PG=port:user:password for PostgreSQL). VERSTAK_SHOT_DIR: where pictures of the window go.

## Plans

1. Settings in a window (now `~/.config/verstak/settings.json`)
