# Verstak

An IDE for web development with Django: Rust, egui, tree-sitter. MIT.

- Python, HTML, CSS, JavaScript, TypeScript, JSX/TSX and JSON in colour, scripts and styles inside HTML (and .vue, .svelte) too
- many carets, Emmet on Tab, brackets and tags closing themselves
- CSS colours underlined with themselves
- files of the project, quick open (Ctrl+P), commands (Ctrl+Shift+P), find and replace, search through the project
- tabs come back on the next start; files changed on the disk are noticed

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

Needs [uv](https://docs.astral.sh/uv/).

## Tests

`cargo test`; with the network `cargo test real_ -- --ignored` (VERSTAK_TEST_PG=port:user:password for PostgreSQL). VERSTAK_SHOT_DIR: where pictures of the window go.

## Plans

1. ORM: models as a diagram and a form, queries with their SQL and results
2. A release: nginx or Apache, gunicorn, asks for the host
3. Language servers: completion, errors, go to definition
4. The look
