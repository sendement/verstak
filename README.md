# Verstak

An IDE for web development with Django: Rust, egui, tree-sitter. MIT; icons from [Lucide](https://lucide.dev) (ISC).

- Python, HTML, CSS, JavaScript, TypeScript, JSX/TSX and JSON in colour, scripts and styles inside HTML (and .vue, .svelte) too
- many carets, Emmet on Tab, brackets and tags closing themselves
- CSS colours underlined with themselves
- files of the project, quick open (Ctrl+P), commands (Ctrl+Shift+P), find and replace, search through the project
- workspaces: coloured tabs over the sheet, each with files of its own in the row below; drag them, double-click for a name and a colour (Ctrl+Alt+PgUp / PgDn); all comes back on the next start
- files changed on the disk are noticed

```
cargo run --release -- path/to/project
```

## Django

- new project (Ctrl+Shift+N): Python of a chosen version, .venv, Django, extras, SQLite / PostgreSQL / MySQL, an administrator, a ready site or an empty project
- `requirements.txt` with exact versions; another user sets everything up with `python bootstrap.py`
- the site run on this machine (F5) and shown in a window of its own (F6)
- migrations, tests, any manage.py command; a place in a traceback opens on a click
- packages: install, upgrade, remove
- a terminal with the venv switched on (F4)

- models (Ctrl+Shift+M): a diagram, forms that write models.py, rows changed by a double click, queries by hand or from lists with their SQL; a query that changes data is a trial until told otherwise; migrations with their questions and SQL
- notebooks (Ctrl+Alt+N, any .ipynb): cells of Python and Markdown in the project's own Python with its models at hand; querysets and pandas tables as tables, matplotlib pictures, the SQL of every cell. Ctrl+Enter runs a cell, Shift+Enter goes on to the next. Changes to the database are real, as in `manage.py shell`. Not there: Jupyter's widgets, `%` commands, input()
- a release (Ctrl+Shift+R): asks for the host, makes one archive for nginx or Apache that installs itself on a Linux server (`install.sh`: gunicorn, systemd, the database, Let's Encrypt, updates with a way back) or starts in containers (`docker.sh`)

Needs [uv](https://docs.astral.sh/uv/).

## Tests

`cargo test`; with the network `cargo test real_ -- --ignored` (VERSTAK_TEST_PG=port:user:password for PostgreSQL). VERSTAK_SHOT_DIR: where pictures of the window go.

## Plans

1. Language servers: completion, errors, go to definition
2. Settings in a window (now `~/.config/verstak/settings.json`)
