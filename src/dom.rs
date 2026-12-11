//! DOM arena + forgiving HTML parser + CSS selector engine.
//! Written from scratch for Dixie-Rust: no html5ever/lol-html (zero crates).

use std::collections::HashMap;

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Document,
    Element,
    Text,
    Comment,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub tag: String, // lowercase for elements
    pub attrs: Vec<(String, String)>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
    pub data: String, // text / comment payload
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn set_attr(&mut self, name: &str, val: &str) {
        if let Some(slot) = self.attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            slot.1 = val.to_string();
        } else {
            self.attrs.push((name.to_lowercase(), val.to_string()));
        }
    }
    pub fn class_list(&self) -> Vec<&str> {
        self.attrs.iter().find(|(k, _)| k == "class").map(|(_, v)| v.split_whitespace().collect()).unwrap_or_default()
    }
}

pub struct Doc {
    pub nodes: Vec<Node>,
    pub root: usize,
}

const VOID: &[&str] = &["area","base","br","col","embed","hr","img","input","link","meta","param","source","track","wbr"];
const RAW_TEXT: &[&str] = &["script", "style"];

impl Doc {
    pub fn new() -> Self {
        Doc { nodes: vec![Node { kind: Kind::Document, tag: String::new(), attrs: vec![], children: vec![], parent: None, data: String::new() }], root: 0 }
    }
    fn push(&mut self, mut n: Node, parent: usize) -> usize {
        n.parent = Some(parent);
        let id = self.nodes.len();
        self.nodes.push(n);
        self.nodes[parent].children.push(id);
        id
    }
    pub fn push_pub(&mut self, n: Node, parent: usize) -> usize { self.push(n, parent) }
    pub fn create_element(&mut self, tag: &str, parent: usize) -> usize {
        self.push(Node { kind: Kind::Element, tag: tag.to_lowercase(), attrs: vec![], children: vec![], parent: None, data: String::new() }, parent)
    }
    pub fn create_text_node(&mut self, text: &str, parent: usize) -> usize {
        self.push(Node { kind: Kind::Text, tag: String::new(), attrs: vec![], children: vec![], parent: None, data: text.to_string() }, parent)
    }
    pub fn detach(&mut self, id: usize) {
        if let Some(p) = self.nodes[id].parent {
            self.nodes[p].children.retain(|c| *c != id);
            self.nodes[id].parent = None;
        }
    }
    pub fn append_child(&mut self, child: usize, parent: usize) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
    }
    pub fn set_text(&mut self, id: usize, text: &str) {
        let old: Vec<usize> = self.nodes[id].children.clone();
        for c in old { self.detach(c); }
        self.create_text_node(text, id);
    }
    pub fn title(&self) -> String {
        self.find_first("title").map(|id| self.text_content(id)).unwrap_or_default()
    }
    pub fn set_title(&mut self, t: &str) {
        if let Some(id) = self.find_first("title") { self.set_text(id, t); }
    }
    pub fn body(&self) -> Option<usize> { self.find_first("body").or_else(|| self.find_first("html")) }
    pub fn find_first(&self, tag: &str) -> Option<usize> {
        self.walk(self.root).into_iter().find(|&id| self.nodes[id].kind == Kind::Element && self.nodes[id].tag == tag)
    }
    pub fn find_by_id(&self, idv: &str) -> Option<usize> {
        self.walk(self.root).into_iter().find(|&id| self.nodes[id].attr("id") == Some(idv))
    }
    pub fn walk(&self, from: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![from];
        while let Some(id) = stack.pop() {
            out.push(id);
            for c in self.nodes[id].children.iter().rev() { stack.push(*c); }
        }
        out
    }
    pub fn text_content(&self, id: usize) -> String {
        let mut s = String::new();
        for n in self.walk(id) {
            if self.nodes[n].kind == Kind::Text && !matches!(self.nodes[n].parent.map(|p| self.nodes[p].tag.as_str()), Some("script") | Some("style")) {
                s.push_str(&self.nodes[n].data);
            }
        }
        s
    }
    pub fn raw_text(&self, id: usize) -> String {
        let n = &self.nodes[id];
        n.children.iter().filter(|&&c| self.nodes[c].kind == Kind::Text).map(|&c| self.nodes[c].data.clone()).collect::<String>()
    }
    pub fn query_all(&self, selector: &str, scope: usize) -> Vec<usize> {
        let groups: Vec<Vec<Compound>> = selector.split(',').map(|g| parse_selector(g.trim())).filter(|g| !g.is_empty()).collect();
        if groups.is_empty() { return vec![]; }
        self.walk(scope).into_iter().filter(|&id| {
            self.nodes[id].kind == Kind::Element && groups.iter().any(|g| self.matches_chain(id, g))
        }).collect()
    }
    fn matches_chain(&self, id: usize, chain: &[Compound]) -> bool {
        if chain.is_empty() || !self.matches_compound(id, chain.last().unwrap()) { return false; }
        if chain.len() == 1 { return true; }
        let mut anc = self.nodes[id].parent;
        while let Some(a) = anc {
            if self.nodes[a].kind == Kind::Element && self.matches_chain(a, &chain[..chain.len() - 1]) { return true; }
            anc = self.nodes[a].parent;
        }
        false
    }
    fn matches_compound(&self, id: usize, c: &Compound) -> bool {
        let n = &self.nodes[id];
        if n.kind != Kind::Element { return false; }
        if let Some(t) = &c.tag { if *t != "*" && n.tag != *t { return false; } }
        if let Some(i) = &c.id { if n.attr("id") != Some(i.as_str()) { return false; } }
        for cl in &c.classes { if !n.class_list().contains(&cl.as_str()) { return false; } }
        for (k, v) in &c.attrs {
            match (n.attr(k), v) {
                (Some(_), None) => {}
                (Some(actual), Some(want)) if actual == want.as_str() => {}
                _ => return false,
            }
        }
        true
    }
    pub fn serialize(&self, id: usize) -> String {
        let mut s = String::new();
        self.write_serialized(id, &mut s);
        s
    }
    fn write_serialized(&self, id: usize, out: &mut String) {
        let n = &self.nodes[id];
        match n.kind {
            Kind::Document => for c in n.children.clone() { self.write_serialized(c, out); },
            Kind::Text => out.push_str(&escape_text(&n.data)),
            Kind::Comment => { out.push_str("<!--"); out.push_str(&n.data); out.push_str("-->"); }
            Kind::Element => {
                out.push('<'); out.push_str(&n.tag);
                for (k, v) in &n.attrs { out.push(' '); out.push_str(k); out.push_str("=\""); out.push_str(&escape_attr(v)); out.push('"'); }
                out.push('>');
                if !VOID.contains(&n.tag.as_str()) {
                    if RAW_TEXT.contains(&n.tag.as_str()) {
                        for c in n.children.clone() {
                            if self.nodes[c].kind == Kind::Text { out.push_str(&self.nodes[c].data); } else { out.push_str(&self.raw_text(c)); }
                        }
                    } else {
                        for c in n.children.clone() { self.write_serialized(c, out); }
                    }
                    out.push_str("</"); out.push_str(&n.tag); out.push('>');
                }
            }
        }
    }
    pub fn visible_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        fn rec(doc: &Doc, id: usize, out: &mut Vec<String>) {
            let n = &doc.nodes[id];
            if n.kind == Kind::Element && matches!(n.tag.as_str(), "script" | "style" | "noscript" | "template") { return; }
            if n.kind == Kind::Text {
                let t = n.data.split_whitespace().collect::<Vec<_>>().join(" ");
                if !t.is_empty() { out.push(t); }
                return;
            }
            let block = n.kind == Kind::Element && matches!(n.tag.as_str(), "p"|"div"|"section"|"article"|"header"|"footer"|"main"|"nav"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"li"|"tr"|"blockquote"|"pre"|"form"|"figure");
            for c in n.children.clone() { rec(doc, c, out); }
            if block { out.push("\n".to_string()); }
        }
        rec(self, self.root, &mut parts);
        let joined = parts.join(" ").replace(" \n ", "\n").replace("\n\n", "\n");
        joined.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Compound {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, Option<String>)>,
}

pub fn parse_selector(s: &str) -> Vec<Compound> {
    // descendant combinator only (whitespace outside brackets)
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        match quote {
            Some(q) => { cur.push(ch); if ch == q { quote = None; } }
            None => match ch {
                '"' | '\'' => { quote = Some(ch); cur.push(ch); }
                '[' => { depth += 1; cur.push(ch); }
                ']' => { depth -= 1; cur.push(ch); }
                c if c.is_whitespace() && depth == 0 => { if !cur.is_empty() { parts.push(std::mem::take(&mut cur)); } }
                _ => cur.push(ch),
            },
        }
    }
    if !cur.is_empty() { parts.push(cur); }
    parts.iter().map(|p| parse_compound(p)).collect()
}

fn parse_compound(s: &str) -> Compound {
    let mut c = Compound::default();
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let read_ident = |b: &Vec<char>, i: &mut usize| -> String {
        let mut t = String::new();
        while *i < b.len() && (b[*i].is_alphanumeric() || b[*i] == '-' || b[*i] == '_' || b[*i] == '*') { t.push(b[*i]); *i += 1; }
        t
    };
    if i < b.len() && (b[i].is_alphabetic() || b[i] == '*') {
        let t = read_ident(&b, &mut i);
        if !t.is_empty() { c.tag = Some(t.to_lowercase()); }
    }
    while i < b.len() {
        match b[i] {
            '.' => { i += 1; c.classes.push(read_ident(&b, &mut i)); }
            '#' => { i += 1; c.id = Some(read_ident(&b, &mut i)); }
            '[' => {
                let start = i + 1;
                let mut j = start;
                while j < b.len() && b[j] != ']' { j += 1; }
                let inner: String = b[start..j].iter().collect();
                if let Some(eq) = inner.find('=') {
                    let k = inner[..eq].trim().to_string();
                    let v = inner[eq + 1..].trim().trim_matches(|q| q == '"' || q == '\'').to_string();
                    c.attrs.push((k, Some(v)));
                } else {
                    c.attrs.push((inner.trim().to_string(), None));
                }
                i = j + 1;
            }
            ':' => { // pseudo: consume name (and parens) — first-child etc. unsupported, treated as no-op filter
                i += 1;
                let _ = read_ident(&b, &mut i);
                if i < b.len() && b[i] == '(' { while i < b.len() && b[i] != ')' { i += 1; } i += 1; }
            }
            _ => { i += 1; }
        }
    }
    c
}

pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
pub fn escape_attr(s: &str) -> String {
    escape_text(s).replace('"', "&quot;")
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') { return s.to_string(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let semi = rest[pos..].find(';');
        match semi {
            Some(rel) if rel <= 12 => {
                let ent = &rest[pos + 1..pos + rel];
                let decoded: Option<String> = match ent {
                    "amp" => Some("&".into()), "lt" => Some("<".into()), "gt" => Some(">".into()),
                    "quot" => Some("\"".into()), "apos" => Some("'".into()), "nbsp" => Some("\u{00a0}".into()),
                    "copy" => Some("©".into()), "reg" => Some("®".into()), "trade" => Some("™".into()),
                    "hellip" => Some("…".into()), "mdash" => Some("—".into()), "ndash" => Some("–".into()),
                    "lsquo" => Some("‘".into()), "rsquo" => Some("’".into()), "ldquo" => Some("“".into()), "rdquo" => Some("”".into()),
                    "laquo" => Some("«".into()), "raquo" => Some("»".into()),
                    _ => {
                        if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(|c| c.to_string())
                        } else if let Some(dec) = ent.strip_prefix('#') {
                            dec.parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string())
                        } else { None }
                    }
                };
                match decoded {
                    Some(d) => { out.push_str(&d); rest = &rest[pos + rel + 1..]; }
                    None => { out.push('&'); rest = &rest[pos + 1..]; }
                }
            }
            _ => { out.push_str(&rest[pos..]); break; }
        }
    }
    out.push_str(rest);
    out
}

fn auto_close(doc: &Doc, open: &[usize], new_tag: &str) -> Option<usize> {
    // returns ancestor index to pop above, for common implied-end-tag cases
    let closes: &[&str] = match new_tag {
        "p" | "div" | "section" | "article" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "table" | "blockquote" => &["p"],
        "li" => &["li"],
        "tr" => &["tr"],
        "td" | "th" => &["td", "th"],
        "dt" | "dd" => &["dt", "dd"],
        "option" => &["option"],
        _ => &[],
    };
    if closes.is_empty() { return None; }
    for &id in open.iter().rev() {
        if closes.contains(&doc.nodes[id].tag.as_str()) { return Some(id); }
        if matches!(doc.nodes[id].tag.as_str(), "html" | "body" | "ul" | "ol" | "table") { break; }
    }
    None
}

pub fn parse_html(input: &str) -> Doc {
    let mut doc = Doc::new();
    let mut open: Vec<usize> = vec![doc.root];
    let bytes: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let n = bytes.len();
    let top = |open: &Vec<usize>| *open.last().unwrap();
    while i < n {
        if bytes[i] == '<' {
            // comment
            if input_at(&bytes, i).starts_with("<!--") {
                let end = find_sub(&bytes, i + 4, "-->");
                let stop = end.unwrap_or(n);
                let text: String = bytes[i + 4..stop.min(n)].iter().collect();
                let p = top(&open);
                doc.push(Node { kind: Kind::Comment, tag: String::new(), attrs: vec![], children: vec![], parent: None, data: text }, p);
                i = if let Some(e) = end { e + 3 } else { n };
                continue;
            }
            if input_at(&bytes, i).starts_with("<!") || input_at(&bytes, i).starts_with("<?") {
                while i < n && bytes[i] != '>' { i += 1; }
                i += 1;
                continue;
            }
            if i + 1 < n && bytes[i + 1] == '/' {
                // end tag
                i += 2;
                let mut name = String::new();
                while i < n && (bytes[i].is_alphanumeric() || bytes[i] == '-') { name.push(bytes[i]); i += 1; }
                while i < n && bytes[i] != '>' { i += 1; }
                i += 1;
                let name = name.to_lowercase();
                if let Some(pos) = open.iter().rposition(|&id| doc.nodes[id].tag == name) {
                    open.truncate(pos);
                }
                continue;
            }
            if i + 1 < n && bytes[i + 1].is_alphabetic() {
                i += 1;
                let mut name = String::new();
                while i < n && (bytes[i].is_alphanumeric() || bytes[i] == '-') { name.push(bytes[i]); i += 1; }
                let name = name.to_lowercase();
                let mut attrs: Vec<(String, String)> = Vec::new();
                let mut self_close = false;
                while i < n && bytes[i] != '>' {
                    if bytes[i] == '/' && i + 1 < n && bytes[i + 1] == '>' { self_close = true; break; }
                    if bytes[i].is_whitespace() { i += 1; continue; }
                    let mut aname = String::new();
                    while i < n && !bytes[i].is_whitespace() && bytes[i] != '=' && bytes[i] != '>' && bytes[i] != '/' { aname.push(bytes[i]); i += 1; }
                    while i < n && bytes[i].is_whitespace() { i += 1; }
                    let mut aval = String::new();
                    if i < n && bytes[i] == '=' {
                        i += 1;
                        while i < n && bytes[i].is_whitespace() { i += 1; }
                        if i < n && (bytes[i] == '"' || bytes[i] == '\'') {
                            let q = bytes[i]; i += 1;
                            while i < n && bytes[i] != q { aval.push(bytes[i]); i += 1; }
                            i += 1;
                        } else {
                            while i < n && !bytes[i].is_whitespace() && bytes[i] != '>' { aval.push(bytes[i]); i += 1; }
                        }
                    }
                    if !aname.is_empty() && !attrs.iter().any(|(k, _)| k.eq_ignore_ascii_case(&aname)) {
                        attrs.push((aname.to_lowercase(), decode_entities(&aval)));
                    }
                }
                if i < n && bytes[i] == '>' { i += 1; }
                if let Some(close_id) = auto_close(&doc, &open, &name) {
                    if let Some(pos) = open.iter().rposition(|&x| x == close_id) { open.truncate(pos); }
                }
                let p = top(&open);
                let id = doc.push(Node { kind: Kind::Element, tag: name.clone(), attrs, children: vec![], parent: None, data: String::new() }, p);
                if VOID.contains(&name.as_str()) || self_close { continue; }
                open.push(id);
                if RAW_TEXT.contains(&name.as_str()) || name == "title" || name == "textarea" {
                    let needle = format!("</{}", name);
                    let found = find_sub_ci(&bytes, i, &needle);
                    let stop = found.unwrap_or(n);
                    let raw: String = bytes[i..stop].iter().collect();
                    let text = if name == "title" || name == "textarea" { decode_entities(&raw) } else { raw };
                    doc.create_text_node(&text, id);
                    i = stop;
                }
                continue;
            }
        }
        // text run until '<'
        let start = i;
        while i < n && bytes[i] != '<' { i += 1; }
        if i == start { i += 1; continue; }
        let raw: String = bytes[start..i].iter().collect();
        let p = top(&open);
        doc.create_text_node(&decode_entities(&raw), p);
    }
    let _ = HashMap::<String, String>::new();
    doc
}

fn input_at(chars: &[char], i: usize) -> String {
    chars[i..(i + 8).min(chars.len())].iter().collect()
}
fn find_sub(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let nd: Vec<char> = needle.chars().collect();
    if nd.is_empty() || chars.len() < nd.len() { return None; }
    (from..=chars.len() - nd.len()).find(|&s| chars[s..s + nd.len()] == nd[..])
}
fn find_sub_ci(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let nd: Vec<char> = needle.chars().collect();
    if nd.is_empty() || chars.len() < nd.len() { return None; }
    (from..=chars.len() - nd.len()).find(|&s| chars[s..s + nd.len()].iter().zip(&nd).all(|(a, b)| a.eq_ignore_ascii_case(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_queries() {
        let doc = parse_html("<html><head><title>T</title></head><body><p class=\"a\">Hi <b>there</b></p><p id=\"x\">Two</p></body></html>");
        assert_eq!(doc.title(), "T");
        assert_eq!(doc.query_all("p.a", doc.root).len(), 1);
        assert_eq!(doc.query_all("#x", doc.root).len(), 1);
        assert!(doc.visible_text().contains("Hi there"));
    }
    #[test]
    fn entities_and_void() {
        let doc = parse_html("<p>a &amp; b<br>c</p><img src=\"x.png\" alt=\"A\">");
        assert!(doc.text_content(doc.root).contains("a & b"));
        assert_eq!(doc.find_first("img").map(|id| doc.nodes[id].attr("src").unwrap().to_string()), Some("x.png".into()));
    }
}
