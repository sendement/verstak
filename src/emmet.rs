//! Emmet abbreviations for HTML: `ul>li.item$*3>a[href=#]{Text}`.
//! Children `>`, siblings `+`, up `^`, groups `()`, `*n`, `#id`, `.class`,
//! `[attr=value]`, `{text}`, `$` numbering.

#[derive(Clone, Debug, Default)]
struct Node {
    tag: String,
    id: String,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
    text: String,
    times: Option<usize>,
    kids: Vec<Node>,
    group: bool,
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
const TAGS: &[&str] = &[
    "a", "abbr", "address", "article", "aside", "audio", "b", "blockquote", "body", "br", "button", "canvas", "caption", "cite", "code", "col", "colgroup", "datalist", "dd", "del", "details", "dialog", "div", "dl", "dt", "em", "embed", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "i", "iframe", "img", "input", "ins", "kbd", "label", "legend", "li", "link", "main", "mark", "meta", "nav", "noscript", "ol", "optgroup", "option", "p", "picture", "pre", "script", "section", "select", "slot", "small", "source", "span", "strong", "style", "sub", "summary", "sup", "svg", "table", "tbody", "td", "template", "textarea", "tfoot", "th", "thead", "time", "title", "tr", "u", "ul", "video",
];
const MAX_NODES: usize = 2000;

pub fn is_void(tag: &str) -> bool {
    VOID.contains(&tag.to_ascii_lowercase().as_str())
}

struct P<'a> {
    s: &'a [char],
    i: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        let y = self.peek() == Some(c);
        self.i += y as usize;
        y
    }
    fn name(&mut self) -> String {
        let a = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '$' | ':' | '@')) {
            self.i += 1;
        }
        self.s[a..self.i].iter().collect()
    }
    fn until(&mut self, end: char) -> Option<String> {
        let a = self.i;
        while self.peek()? != end {
            self.i += 1;
        }
        self.i += 1;
        Some(self.s[a..self.i - 1].iter().collect())
    }

    fn node(&mut self) -> Option<Node> {
        let mut n = Node::default();
        if self.eat('(') {
            n.group = true;
            n.kids = self.full()?;
            if !self.eat(')') {
                return None;
            }
        } else {
            let a = self.i;
            n.tag = self.name();
            loop {
                if self.eat('.') {
                    n.classes.push(Some(self.name()).filter(|s| !s.is_empty())?);
                } else if self.eat('#') {
                    n.id = Some(self.name()).filter(|s| !s.is_empty())?;
                } else if self.eat('[') {
                    self.attrs(&mut n)?;
                } else if self.eat('{') {
                    n.text = self.until('}')?;
                } else {
                    break;
                }
            }
            if self.i == a {
                return None;
            }
        }
        if self.eat('*') {
            let a = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            n.times = Some(self.s[a..self.i].iter().collect::<String>().parse().ok()?);
        }
        Some(n)
    }

    fn attrs(&mut self, n: &mut Node) -> Option<()> {
        loop {
            while self.eat(' ') {}
            if self.eat(']') {
                return Some(());
            }
            let k = Some(self.name()).filter(|s| !s.is_empty())?;
            let v = if self.eat('=') {
                Some(if self.eat('"') {
                    self.until('"')?
                } else if self.eat('\'') {
                    self.until('\'')?
                } else {
                    let a = self.i;
                    while self.peek().is_some_and(|c| c != ' ' && c != ']') {
                        self.i += 1;
                    }
                    self.s[a..self.i].iter().collect()
                })
            } else {
                None
            };
            n.attrs.push((k, v));
        }
    }

    /// A whole list with its climbs resolved.
    fn full(&mut self) -> Option<Vec<Node>> {
        // A flat run of (depth, node), then made a tree.
        let mut flat: Vec<(usize, Node)> = Vec::new();
        let mut depth = 0usize;
        loop {
            let n = self.node()?;
            let group = n.group;
            flat.push((depth, n));
            if self.eat('>') {
                if group {
                    return None;
                }
                depth += 1;
            } else if self.peek() == Some('^') {
                while self.eat('^') {
                    depth = depth.saturating_sub(1);
                }
            } else if !self.eat('+') {
                break;
            }
        }
        fn tree(it: &mut std::iter::Peekable<std::vec::IntoIter<(usize, Node)>>, d: usize) -> Vec<Node> {
            let mut v = Vec::new();
            while it.peek().is_some_and(|x| x.0 == d) {
                let mut n = it.next().unwrap().1;
                if it.peek().is_some_and(|x| x.0 == d + 1) {
                    n.kids = tree(it, d + 1);
                }
                v.push(n);
            }
            v
        }
        Some(tree(&mut flat.into_iter().peekable(), 0))
    }
}

fn number(s: &str, k: usize) -> String {
    let mut out = String::new();
    let mut run = 0;
    for c in s.chars().chain(['\0']) {
        if c == '$' {
            run += 1;
            continue;
        }
        if run > 0 {
            out += &format!("{k:0run$}");
            run = 0;
        }
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

struct Out<'a> {
    s: String,
    unit: &'a str,
    /// Places left to fill (byte offsets in `s`), by order.
    stops: Vec<usize>,
    count: usize,
    jsx: bool,
}

fn implied(parent: &str) -> &'static str {
    match parent {
        "ul" | "ol" => "li",
        "table" | "tbody" | "thead" | "tfoot" => "tr",
        "tr" => "td",
        "select" | "optgroup" | "datalist" => "option",
        "p" | "span" | "a" | "em" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "label" | "button" => "span",
        _ => "div",
    }
}

fn block(tag: &str) -> bool {
    !matches!(tag, "a" | "abbr" | "b" | "br" | "button" | "cite" | "code" | "em" | "i" | "img" | "input" | "kbd" | "label" | "mark" | "small" | "span" | "strong" | "sub" | "sup" | "time" | "u")
}

impl Out<'_> {
    fn list(&mut self, nodes: &[Node], parent: &str, depth: usize, k: usize, first: &mut bool) -> Option<()> {
        for n in nodes {
            for i in 1..=n.times.unwrap_or(1) {
                self.count += 1;
                if self.count > MAX_NODES {
                    return None;
                }
                let k = if n.times.is_some() { i } else { k };
                if n.group {
                    self.list(&n.kids, parent, depth, k, first)?;
                    continue;
                }
                if !*first {
                    self.s.push('\n');
                    self.s += &self.unit.repeat(depth);
                }
                *first = false;
                self.node(n, parent, depth, k)?;
            }
        }
        Some(())
    }

    fn attr(&mut self, k: &str, v: &str) {
        self.s += &format!(" {k}=\"");
        if v.is_empty() {
            self.stops.push(self.s.len());
        }
        self.s += &v.replace('"', "&quot;");
        self.s.push('"');
    }

    fn node(&mut self, n: &Node, parent: &str, depth: usize, k: usize) -> Option<()> {
        if n.tag.is_empty() && n.id.is_empty() && n.classes.is_empty() && n.attrs.is_empty() {
            // Text alone.
            self.s += &number(&n.text, k);
            return Some(());
        }
        let tag = if n.tag.is_empty() { implied(parent).to_string() } else { number(&n.tag, k) };
        self.s += &format!("<{tag}");
        if !n.id.is_empty() {
            self.attr("id", &number(&n.id, k));
        }
        if !n.classes.is_empty() {
            let c = n.classes.iter().map(|c| number(c, k)).collect::<Vec<_>>().join(" ");
            self.attr(if self.jsx { "className" } else { "class" }, &c);
        }
        let usual: &[(&str, &str)] = match tag.as_str() {
            "a" => &[("href", "")],
            "img" => &[("src", ""), ("alt", "")],
            "link" => &[("rel", "stylesheet"), ("href", "")],
            "input" => &[("type", "text")],
            "form" => &[("action", "")],
            "iframe" => &[("src", "")],
            "label" => &[(if self.jsx { "htmlFor" } else { "for" }, "")],
            _ => &[],
        };
        for (a, v) in usual {
            if !n.attrs.iter().any(|(k, _)| k == a) {
                self.attr(a, v);
            }
        }
        for (a, v) in &n.attrs {
            match v {
                Some(v) => self.attr(&number(a, k), &number(v, k)),
                None => self.s += &format!(" {a}"),
            }
        }
        if is_void(&tag) {
            self.s += if self.jsx { " />" } else { ">" };
            return Some(());
        }
        self.s.push('>');
        self.s += &number(&n.text, k);
        if n.kids.is_empty() {
            if n.text.is_empty() {
                self.stops.push(self.s.len());
            }
        } else {
            let one_line = n.kids.iter().all(|c| !c.group && c.times.unwrap_or(1) == 1 && c.kids.is_empty() && !block(&c.tag) && !c.tag.is_empty() || (c.tag.is_empty() && c.classes.is_empty() && c.id.is_empty() && !c.group)) && n.kids.len() == 1;
            let mut first = one_line;
            self.list(&n.kids, &tag, depth + 1, k, &mut first)?;
            if !one_line {
                self.s.push('\n');
                self.s += &self.unit.repeat(depth);
            }
        }
        self.s += &format!("</{tag}>");
        Some(())
    }
}

/// The abbreviation's text and where the caret goes (in characters).
pub fn expand(abbr: &str, unit: &str, jsx: bool) -> Option<(String, usize)> {
    if abbr == "!" && !jsx {
        let s = format!("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n{unit}<meta charset=\"UTF-8\">\n{unit}<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n{unit}<title>Document</title>\n</head>\n<body>\n{unit}");
        let at = s.chars().count();
        return Some((s + "\n</body>\n</html>", at));
    }
    let chars: Vec<char> = abbr.chars().collect();
    let mut p = P { s: &chars, i: 0 };
    let nodes = p.full()?;
    if p.i != chars.len() {
        return None;
    }
    let mut o = Out { s: String::new(), unit, stops: Vec::new(), count: 0, jsx };
    o.list(&nodes, "", 0, 1, &mut true)?;
    let at = o.stops.first().copied().unwrap_or(o.s.len());
    let at = o.s[..at].chars().count();
    Some((o.s, at))
}

/// The abbreviation that ends the line's text before the caret: only what
/// surely is one (a known tag, or signs of an abbreviation).
pub fn before(line: &str) -> Option<&str> {
    let mut start = line.len();
    let (mut sq, mut cu, mut par) = (0i32, 0i32, 0i32);
    for (i, c) in line.char_indices().rev() {
        match c {
            ']' if cu == 0 => sq += 1,
            '[' if cu == 0 => sq -= 1,
            '}' if sq == 0 => cu += 1,
            '{' if sq == 0 => cu -= 1,
            ')' if sq == 0 && cu == 0 => par += 1,
            '(' if sq == 0 && cu == 0 => par -= 1,
            _ if sq > 0 || cu > 0 => {}
            // (A tag's end: `<b>` before the abbreviation.)
            '>' if line[..i].rfind('<').is_some_and(|o| !line[o..i].contains('>') && line[o + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')) => break,
            c if c.is_ascii_alphanumeric() || "-_$:@.#>+^*!".contains(c) => {}
            _ => break,
        }
        if sq < 0 || cu < 0 || par < 0 {
            break;
        }
        start = i;
    }
    let a = &line[start..];
    if a.is_empty() || line[..start].ends_with(char::is_alphanumeric) || line[..start].ends_with(['<', '/', '&', '=', '"', '\'']) || a.ends_with(['>', '+', '^', '*', '.', '#']) {
        return None;
    }
    if a == "!" {
        return Some(a);
    }
    let tag: String = a.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let known = |t: &str| TAGS.contains(&t) || (t.contains('-') && !t.starts_with('-') && !t.ends_with('-') && a.len() > t.len());
    let sure = if tag.is_empty() { a.starts_with(['.', '#', '(', '[']) && a[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '(' || c == '.' || c == '#') } else { known(&tag) };
    sure.then_some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(a: &str) -> String {
        expand(a, "  ", false).unwrap().0
    }

    #[test]
    fn expands() {
        assert_eq!(ex("ul>li.item$*2"), "<ul>\n  <li class=\"item1\"></li>\n  <li class=\"item2\"></li>\n</ul>");
        assert_eq!(ex(".a>p{Hi}+span"), "<div class=\"a\">\n  <p>Hi</p>\n  <span></span>\n</div>");
        assert_eq!(ex("div>p>b^^a{x}"), "<div>\n  <p><b></b></p>\n</div>\n<a href=\"\">x</a>");
        assert_eq!(ex("(p+p)*2"), "<p></p>\n<p></p>\n<p></p>\n<p></p>");
        assert_eq!(ex("ul>.x"), "<ul>\n  <li class=\"x\"></li>\n</ul>");
        assert_eq!(ex("input[type=email name=\"a b\" required]"), "<input type=\"email\" name=\"a b\" required>");
        assert_eq!(expand("a", "  ", false).unwrap().1, 9);
        assert_eq!(expand("img.x", "  ", true).unwrap().0, "<img className=\"x\" src=\"\" alt=\"\" />");
        assert!(expand("p*999999", "  ", false).is_none());
        assert!(expand("p>", "  ", false).is_none());
    }

    #[test]
    fn finds_the_abbreviation() {
        assert_eq!(before("  ul>li*3"), Some("ul>li*3"));
        assert_eq!(before("<b>p.x"), Some("p.x"));
        assert_eq!(before("some text a[title=\"x y\"]"), Some("a[title=\"x y\"]"));
        assert_eq!(before("p{two words}"), Some("p{two words}"));
        assert_eq!(before("hello"), None);
        assert_eq!(before("<div"), None);
        assert_eq!(before("end."), None);
        assert_eq!(before("привет.p"), None);
    }
}
