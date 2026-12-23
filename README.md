# Verstak

A code editor for web development: Rust, egui, tree-sitter. MIT.

- HTML, CSS, JavaScript, TypeScript, JSX/TSX and JSON in colour, scripts and styles inside HTML (and .vue, .svelte) too
- many carets, Emmet on Tab, brackets and tags closing themselves
- CSS colours underlined with themselves
- files of the project, quick open (Ctrl+P), commands (Ctrl+Shift+P), find and replace, search through the project
- tabs come back on the next start; files changed on the disk are noticed

```
cargo run --release -- path/to/project
```

## Plans

1. Done: the editor itself
2. Language servers (completion, errors, go to definition), Prettier
3. Terminal, dev server, the page in a browser with its console here
4. Extras: HTTP requests with environments, OpenAPI, databases from zapros
