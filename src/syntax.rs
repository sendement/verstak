//! Syntax trees (tree-sitter), kept up with the text edit by edit; scripts
//! and styles inside HTML (and .vue, .svelte) have trees of their own.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Language, Node, Parser, Query, QueryCursor, TextProvider, Tree};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Plain,
    Html,
    Css,
    Js,
    Ts,
    Tsx,
    Json,
    Python,
}

/// What a piece of code is, for its colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Text,
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Tag,
    Attr,
    Operator,
}

/// Bigger files are shown without colours.
pub const MAX_BYTES: usize = 3_000_000;

impl Lang {
    pub fn of(path: &Path) -> Lang {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        match name.rsplit('.').next().unwrap_or("") {
            "html" | "htm" | "xhtml" | "vue" | "svelte" | "astro" | "svg" | "xml" => Lang::Html,
            "css" | "scss" | "less" | "pcss" => Lang::Css,
            "js" | "mjs" | "cjs" | "jsx" => Lang::Js,
            "ts" | "mts" | "cts" => Lang::Ts,
            "tsx" => Lang::Tsx,
            "json" | "jsonc" | "webmanifest" | "map" => Lang::Json,
            "py" | "pyi" | "pyw" => Lang::Python,
            _ => Lang::Plain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "Text",
            Lang::Html => "HTML",
            Lang::Css => "CSS",
            Lang::Js => "JavaScript",
            Lang::Ts => "TypeScript",
            Lang::Tsx => "TSX",
            Lang::Json => "JSON",
            Lang::Python => "Python",
        }
    }

    /// (before, after); an empty "after" is a line comment.
    pub fn comment(self) -> (&'static str, &'static str) {
        match self {
            Lang::Html => ("<!--", "-->"),
            Lang::Css => ("/*", "*/"),
            Lang::Js | Lang::Ts | Lang::Tsx | Lang::Json => ("//", ""),
            Lang::Plain | Lang::Python => ("#", ""),
        }
    }

    fn grammar(self) -> Option<Language> {
        Some(match self {
            Lang::Plain => return None,
            Lang::Html => tree_sitter_html::LANGUAGE.into(),
            Lang::Css => tree_sitter_css::LANGUAGE.into(),
            Lang::Js => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Ts => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::Json => tree_sitter_json::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
        })
    }

    fn query(self) -> Option<&'static (Query, Vec<Option<Tok>>)> {
        static Q: [OnceLock<Option<(Query, Vec<Option<Tok>>)>>; 8] = [const { OnceLock::new() }; 8];
        Q[self as usize]
            .get_or_init(|| {
                use tree_sitter_javascript as js;
                let src = match self {
                    Lang::Plain => return None,
                    Lang::Html => tree_sitter_html::HIGHLIGHTS_QUERY.to_string(),
                    Lang::Css => tree_sitter_css::HIGHLIGHTS_QUERY.to_string(),
                    Lang::Js => [js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY].join("\n"),
                    Lang::Ts => [js::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY].join("\n"),
                    Lang::Tsx => [js::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY, js::JSX_HIGHLIGHT_QUERY].join("\n"),
                    Lang::Json => "(string) @string (pair key: (string) @property) (number) @number [(true) (false) (null)] @constant (comment) @comment".into(),
                    Lang::Python => tree_sitter_python::HIGHLIGHTS_QUERY.to_string(),
                };
                // (The grammar's own has a method's name as a property, last.)
                const PROP: &str = "(attribute attribute: (identifier) @property)";
                let src = if self == Lang::Python { format!("{PROP}\n{}", src.replace(PROP, "")) } else { src };
                let q = Query::new(&self.grammar()?, &src).expect("the grammar's own query");
                let toks = q.capture_names().iter().map(|n| tok(n)).collect();
                Some((q, toks))
            })
            .as_ref()
    }
}

fn tok(name: &str) -> Option<Tok> {
    Some(match name.split('.').next().unwrap_or("") {
        "keyword" => Tok::Keyword,
        "function" => Tok::Function,
        "type" | "constructor" => Tok::Type,
        "string" => Tok::String,
        "number" | "constant" => Tok::Number,
        "comment" => Tok::Comment,
        "tag" => Tok::Tag,
        "attribute" | "property" => Tok::Attr,
        "operator" => Tok::Operator,
        "variable" | "embedded" | "punctuation" => Tok::Text,
        _ => return None,
    })
}

struct Text<'a>(&'a Rope);

impl<'a> TextProvider<&'a [u8]> for Text<'a> {
    type I = std::iter::Map<ropey::iter::Chunks<'a>, fn(&'a str) -> &'a [u8]>;
    fn text(&mut self, node: Node) -> Self::I {
        self.0.byte_slice(node.byte_range()).chunks().map(str::as_bytes)
    }
}

/// One language's tree, over the whole text or parts of it.
struct Layer {
    lang: Lang,
    tree: Tree,
    /// Empty: everything.
    parts: Vec<tree_sitter::Range>,
}

fn parse(lang: Lang, rope: &Rope, old: Option<&Tree>, parts: &[tree_sitter::Range]) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&lang.grammar()?).ok()?;
    p.set_included_ranges(parts).ok()?;
    let mut read = |byte: usize, _| -> &[u8] {
        if byte >= rope.len_bytes() {
            return &[];
        }
        let (chunk, start, ..) = rope.chunk_at_byte(byte);
        &chunk.as_bytes()[byte - start..]
    };
    p.parse_with_options(&mut read, old, None)
}

pub struct Syntax {
    pub lang: Lang,
    layers: Vec<Layer>,
}

impl Syntax {
    pub fn new(lang: Lang, rope: &Rope) -> Self {
        let mut s = Syntax { lang, layers: Vec::new() };
        s.update(rope, Vec::new());
        s
    }

    pub fn update(&mut self, rope: &Rope, edits: Vec<InputEdit>) {
        if rope.len_bytes() > MAX_BYTES || self.lang == Lang::Plain {
            self.layers.clear();
            return;
        }
        if edits.is_empty() && !self.layers.is_empty() {
            return;
        }
        for l in &mut self.layers {
            for e in &edits {
                l.tree.edit(e);
            }
        }
        let old = std::mem::take(&mut self.layers);
        let tree_of = |lang: Lang| old.iter().find(|l| l.lang == lang).map(|l| &l.tree);
        let Some(tree) = parse(self.lang, rope, tree_of(self.lang), &[]) else { return };
        let mut inner: Vec<(Lang, Vec<tree_sitter::Range>)> = Vec::new();
        if self.lang == Lang::Html {
            inner = embedded(&tree, rope);
        }
        let main = Layer { lang: self.lang, tree, parts: Vec::new() };
        let more: Vec<Layer> = inner.into_iter().filter_map(|(lang, parts)| Some(Layer { lang, tree: parse(lang, rope, tree_of(lang), &parts)?, parts })).collect();
        self.layers.push(main);
        self.layers.extend(more);
    }

    fn layer_at(&self, byte: usize) -> Option<&Layer> {
        self.layers.iter().skip(1).find(|l| l.parts.iter().any(|p| p.start_byte <= byte && byte <= p.end_byte)).or(self.layers.first())
    }

    /// The language at the place (a script in HTML is JavaScript).
    pub fn lang_at(&self, byte: usize) -> Lang {
        self.layer_at(byte).map_or(self.lang, |l| l.lang)
    }

    /// The whole text, parsed.
    pub fn root(&self) -> Option<Node<'_>> {
        self.layers.first().map(|l| l.tree.root_node())
    }

    /// Whether the place is inside a string or a comment.
    pub fn in_text(&self, byte: usize) -> bool {
        let Some(l) = self.layer_at(byte) else { return false };
        let mut n = l.tree.root_node().descendant_for_byte_range(byte, byte);
        while let Some(x) = n {
            let r = x.byte_range();
            if r.start < byte && byte < r.end && matches!(x.kind(), "string" | "string_value" | "comment" | "template_string" | "attribute_value" | "quoted_attribute_value") {
                return true;
            }
            n = x.parent();
        }
        false
    }

    /// Colours of a range: each byte's.
    pub fn colours(&self, rope: &Rope, range: Range<usize>) -> Vec<Tok> {
        let mut out = vec![Tok::Text; range.len()];
        for l in &self.layers {
            let Some((q, toks)) = l.lang.query() else { continue };
            let mut cur = QueryCursor::new();
            cur.set_byte_range(range.clone());
            let mut found: Vec<(usize, usize, usize, Tok)> = Vec::new();
            let mut it = cur.captures(q, l.tree.root_node(), Text(rope));
            while let Some((m, i)) = it.next() {
                let c = m.captures()[*i];
                if let Some(t) = toks[c.index as usize] {
                    let r = c.node.byte_range();
                    found.push((r.start, r.end, m.pattern_index, t));
                }
            }
            // Outer first; of the same place's, the later pattern wins.
            found.sort_by_key(|f| (f.0, usize::MAX - f.1, f.2));
            for (s, e, _, t) in found {
                let (s, e) = (s.max(range.start), e.min(range.end));
                if s < e {
                    out[s - range.start..e - range.start].fill(t);
                }
            }
        }
        out
    }

    /// The smallest piece of code around the range that's bigger than it.
    pub fn around(&self, r: Range<usize>) -> Option<Range<usize>> {
        let l = self.layer_at(r.start)?;
        let mut n = l.tree.root_node().descendant_for_byte_range(r.start, r.end)?;
        loop {
            let x = n.byte_range();
            if x.start <= r.start && x.end >= r.end && x != r {
                return Some(x);
            }
            n = n.parent()?;
        }
    }

    /// What the place is in, over more than a line: (first line, last line),
    /// the outermost first, one for a first line.
    pub fn scopes(&self, byte: usize) -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        let Some(first) = self.layers.first() else { return v };
        let inner = self.layer_at(byte).filter(|l| !std::ptr::eq(*l, first));
        for l in [Some(first), inner].into_iter().flatten() {
            let mut n = l.tree.root_node().descendant_for_byte_range(byte, byte);
            while let Some(x) = n {
                let (a, z) = (x.start_position().row, x.end_position());
                // (Up to a line's start: that line isn't its.)
                let z = if z.column == 0 { z.row.saturating_sub(1) } else { z.row };
                if z > a && scope(x) {
                    v.push((a, z));
                }
                n = x.parent();
            }
        }
        v.sort_by_key(|s| (s.0, std::cmp::Reverse(s.1)));
        v.dedup_by_key(|s| s.0);
        v
    }

    /// The bracket that pairs with the one at the byte.
    pub fn pair(&self, byte: usize) -> Option<usize> {
        let l = self.layer_at(byte)?;
        let n = l.tree.root_node().descendant_for_byte_range(byte, byte + 1)?;
        if n.start_byte() != byte {
            return None;
        }
        let (other, open) = match n.kind() {
            "(" => (")", true),
            "[" => ("]", true),
            "{" => ("}", true),
            ")" => ("(", false),
            "]" => ("[", false),
            "}" => ("{", false),
            _ => return None,
        };
        let p = n.parent()?;
        let mut c = p.walk();
        let mut kids = p.children(&mut c).filter(|k| k.kind() == other && !k.is_missing());
        let k = if open { kids.find(|k| k.start_byte() > byte) } else { kids.take_while(|k| k.start_byte() < byte).last() };
        k.map(|k| k.start_byte())
    }
}

/// Worth keeping its first line in sight.
fn scope(n: Node) -> bool {
    match n.kind() {
        "class_definition" | "function_definition" | "function_declaration" | "generator_function_declaration" | "class_declaration" | "abstract_class_declaration" | "interface_declaration" | "enum_declaration" | "method_definition" | "arrow_function" | "function_expression" | "rule_set" | "pair" | "switch_case" | "case_clause" | "script_element" | "style_element" => true,
        // (The page itself says nothing.)
        "element" => n.parent().and_then(|p| p.parent()).is_some_and(|p| p.parent().is_some()),
        "else_clause" | "except_clause" | "finally_clause" | "elif_clause" => false,
        k => ["if_", "for_", "while_", "with_", "try_", "match_", "switch_", "do_", "media_", "supports_", "keyframes_"].iter().any(|s| k.starts_with(s)) && k.ends_with("_statement"),
    }
}

/// Scripts and styles inside HTML.
fn embedded(tree: &Tree, rope: &Rope) -> Vec<(Lang, Vec<tree_sitter::Range>)> {
    let (mut js, mut css) = (Vec::new(), Vec::new());
    let mut ts = false;
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let kind = n.kind();
        if kind == "script_element" || kind == "style_element" {
            let mut c = n.walk();
            let kids: Vec<Node> = n.children(&mut c).collect();
            let head = kids.first().map(|t| rope.byte_slice(t.byte_range()).to_string()).unwrap_or_default();
            for k in kids.iter().filter(|k| k.kind() == "raw_text") {
                if kind == "style_element" {
                    css.push(k.range());
                } else if !head.contains("json") && !head.contains("template") {
                    ts |= head.contains("lang=\"ts") || head.contains("lang='ts");
                    js.push(k.range());
                }
            }
        } else if n.child_count() > 0 {
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
    }
    let mut v = Vec::new();
    for (lang, mut parts) in [(if ts { Lang::Ts } else { Lang::Js }, js), (Lang::Css, css)] {
        if !parts.is_empty() {
            parts.sort_by_key(|p| p.start_byte);
            v.push((lang, parts));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{Buffer, Kind};

    fn at(lang: Lang, src: &str, what: &str) -> Tok {
        let rope = Rope::from_str(src);
        Syntax::new(lang, &rope).colours(&rope, 0..src.len())[src.find(what).unwrap()]
    }

    #[test]
    fn scopes_by_language() {
        let at = |lang: Lang, text: &str, what: &str| {
            let r = Rope::from_str(text);
            Syntax::new(lang, &r).scopes(text.find(what).unwrap())
        };
        assert_eq!(at(Lang::Python, "class A:\n    @x\n    def f(self):\n        if a:\n            pass\n\n    b = 1\n", "pass"), [(0, 6), (2, 4), (3, 4)]);
        assert_eq!(at(Lang::Js, "function f() {\n  g(() => {\n    x;\n  });\n}\n", "x"), [(0, 4), (1, 3)]);
        assert_eq!(at(Lang::Css, "@media print {\n  a {\n    b: c;\n  }\n}\n", "b:"), [(0, 4), (1, 3)]);
        let page = "<html>\n<body>\n<div>\n<script>\nfunction f() {\n  x;\n}\n</script>\n</div>\n</body>\n</html>\n";
        assert_eq!(at(Lang::Html, page, "x;"), [(2, 8), (3, 7), (4, 6)]);
    }

    #[test]
    fn colours() {
        let h = "<p class=\"a\">текст</p><style>.x { color: red }</style><script>const я = foo(1); // hi\n</script>";
        assert_eq!(at(Lang::Html, h, "p class"), Tok::Tag);
        assert_eq!(at(Lang::Html, h, "class"), Tok::Attr);
        assert_eq!(at(Lang::Html, h, "color"), Tok::Attr);
        assert_eq!(at(Lang::Html, h, "const"), Tok::Keyword);
        assert_eq!(at(Lang::Html, h, "foo"), Tok::Function);
        assert_eq!(at(Lang::Html, h, "// hi"), Tok::Comment);
        assert_eq!(at(Lang::Ts, "interface A { b: string }", "interface"), Tok::Keyword);
        assert_eq!(at(Lang::Tsx, "const a = <div id='x'/>", "div"), Tok::Tag);
        assert_eq!(at(Lang::Js, "class Foo {}", "class"), Tok::Keyword);
        assert_eq!(at(Lang::Python, "x = Post.objects.filter(a=1)", "filter"), Tok::Function);
        assert_eq!(at(Lang::Python, "class Post(models.Model):\n    pass", "class"), Tok::Keyword);
        assert_eq!(at(Lang::Json, "{\"a\": \"b\"}", "\"a"), Tok::Attr);
        assert_eq!(at(Lang::Json, "{\"a\": \"b\"}", "\"b"), Tok::String);
    }

    #[test]
    fn pairs_and_places() {
        let src = "<script>f({a: '('})</script>";
        let s = Syntax::new(Lang::Html, &Rope::from_str(src));
        assert_eq!(s.pair(9), src.rfind(')'));
        assert_eq!(s.pair(src.rfind(')').unwrap()), Some(9));
        assert_eq!(s.pair(src.find("'(").unwrap() + 1), None);
        assert_eq!(s.lang_at(10), Lang::Js);
        assert_eq!(s.lang_at(2), Lang::Html);
        assert!(s.in_text(src.find("'(").unwrap() + 1));
    }

    /// Edited step by step, the colours are as if parsed anew.
    #[test]
    fn edits_keep_the_tree_right() {
        let src = "<div><style>a { color: red }</style>\n<script>let a = 1;\nfunction b() { return 'я' }</script></div>\n";
        let bits = ["<script>", "}", "'", "x", "\n", "</style>", "ю", ""];
        let mut x = 88172645463325252u64;
        let mut r = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 9) as usize % n
        };
        for _ in 0..25 {
            let mut b = Buffer::new(src);
            let mut s = Syntax::new(Lang::Html, &b.rope);
            for _ in 0..25 {
                let a = r(b.len() + 1);
                b.apply(vec![(a..a + r(4), bits[r(bits.len())].into())], Kind::Other);
                let edits = std::mem::take(&mut b.edits);
                s.update(&b.rope, edits);
                let n = b.rope.len_bytes();
                s.colours(&b.rope, 0..n);
                s.around(n / 2..n / 2);
            }
            // (Broken code may be recovered from differently: undone back
            // to the good text it must be the same.)
            while b.undo() {}
            let edits = std::mem::take(&mut b.edits);
            s.update(&b.rope, edits);
            let n = b.rope.len_bytes();
            assert_eq!(s.colours(&b.rope, 0..n), Syntax::new(Lang::Html, &b.rope).colours(&b.rope, 0..n));
        }
    }
}
