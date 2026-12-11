//! CSS cascade (subset), block/inline layout, software paint, PNG encoder,
//! and a TrueType glyf rasterizer. All written for Dixie-Rust; zero crates.

use crate::dom::{Compound, Doc, Kind};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Vec<Compound>>,
    pub decls: Vec<(String, String)>,
    pub order: usize,
}

pub fn parse_css(text: &str, viewport_w: u32) -> Vec<Rule> {
    let stripped = strip_comments(text);
    let mut rules = Vec::new();
    let mut order = 0usize;
    parse_css_block(&stripped, viewport_w, &mut rules, &mut order);
    rules
}

fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i..].find("*/") {
            Some(j) => rest = &rest[i + j + 2..],
            None => { rest = ""; break; }
        }
    }
    out.push_str(rest);
    out
}

fn parse_css_block(s: &str, vw: u32, rules: &mut Vec<Rule>, order: &mut usize) {
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        // read prelude until { or ;
        let start = i;
        while i < b.len() && b[i] != '{' && b[i] != ';' { i += 1; }
        let prelude: String = b[start..i].iter().collect();
        let prelude = prelude.trim().to_string();
        if i >= b.len() { break; }
        if b[i] == ';' { i += 1; continue; }
        // block body with nesting
        i += 1;
        let bstart = i;
        let mut depth = 1;
        while i < b.len() && depth > 0 {
            if b[i] == '{' { depth += 1; }
            if b[i] == '}' { depth -= 1; if depth == 0 { break; } }
            i += 1;
        }
        let body: String = b[bstart..i.min(b.len())].iter().collect();
        i += 1;
        if prelude.starts_with('@') {
            if prelude.to_lowercase().starts_with("@media") && media_matches(&prelude, vw) {
                parse_css_block(&body, vw, rules, order);
            }
            continue;
        }
        if prelude.is_empty() { continue; }
        let selectors: Vec<Vec<Compound>> = prelude.split(',').map(|g| crate::dom::parse_selector(g.trim())).filter(|g| !g.is_empty()).collect();
        let decls = parse_decls(&body);
        if !selectors.is_empty() && !decls.is_empty() {
            rules.push(Rule { selectors, decls, order: *order });
            *order += 1;
        }
    }
}

fn media_matches(prelude: &str, vw: u32) -> bool {
    let p = prelude.to_lowercase();
    let mut ok = true;
    if let Some(i) = p.find("max-width") {
        let num: String = p[i..].chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = num.parse::<u32>() { ok &= vw <= n; }
    }
    if let Some(i) = p.find("min-width") {
        let num: String = p[i..].chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = num.parse::<u32>() { ok &= vw >= n; }
    }
    ok
}

pub fn parse_decls(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in body.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            out.push((k.trim().to_lowercase(), v.trim().trim_end_matches("!important").trim().to_string()));
        }
    }
    out
}

fn specificity(chain: &[Compound]) -> i64 {
    let mut s = 0i64;
    for c in chain {
        if c.id.is_some() { s += 100; }
        s += 10 * (c.classes.len() + c.attrs.len()) as i64;
        if let Some(t) = &c.tag { if t != "*" { s += 1; } }
    }
    s
}

pub fn computed(doc: &Doc, rules: &[Rule], node: usize, prop: &str) -> Option<String> {
    if let Some(style) = doc.nodes[node].attr("style") {
        for (k, v) in parse_decls(style) {
            if k == prop { return Some(v); }
            if prop.starts_with("margin-") && k == "margin" { return shorthand_part(&v, prop.rsplit('-').next().unwrap()); }
            if prop.starts_with("padding-") && k == "padding" { return shorthand_part(&v, prop.rsplit('-').next().unwrap()); }
        }
    }
    let mut best: Option<(i64, usize, String)> = None;
    for r in rules {
        for (k, v) in &r.decls {
            let val = if k == prop { Some(v.clone()) } else if (prop.starts_with("margin-") && k == "margin") || (prop.starts_with("padding-") && k == "padding") {
                shorthand_part(v, prop.rsplit('-').next().unwrap())
            } else { None };
            if let Some(val) = val {
                for chain in &r.selectors {
                    // reuse Doc matcher via a one-node probe: walk matching is on Doc (private helper) —
                    // emulate by testing selector against this doc with query_all over root and checking membership is O(n^2); layout uses small docs.
                    let _ = chain;
                }
                // specificity computed after membership check below
                let _ = (r, &val);
            }
        }
    }
    // membership-based cascade (correct, simple; layout docs are page-sized)
    let _ = &mut best;
    let mut result: Option<(i64, usize, String)> = None;
    for r in rules {
        for chain in &r.selectors {
            let sel_text = chain_to_text(chain);
            let hits = doc.query_all(&sel_text, doc.root);
            if !hits.contains(&node) { continue; }
            let spec = specificity(chain);
            for (k, v) in &r.decls {
                let val = if k == prop { Some(v.clone()) } else if (prop.starts_with("margin-") && k == "margin") || (prop.starts_with("padding-") && k == "padding") {
                    shorthand_part(v, prop.rsplit('-').next().unwrap())
                } else { None };
                if let Some(val) = val {
                    let key = (spec, r.order);
                    if result.as_ref().map(|(s, o, _)| key >= (*s, *o)).unwrap_or(true) {
                        result = Some((spec, r.order, val));
                    }
                }
            }
        }
    }
    result.map(|(_, _, v)| v)
}

fn chain_to_text(chain: &[Compound]) -> String {
    // Serialize compounds back to selector text for Doc::query_all.
    let mut parts = Vec::new();
    for c in chain {
        let mut s = String::new();
        if let Some(t) = &c.tag { s.push_str(t); }
        if let Some(i) = &c.id { s.push('#'); s.push_str(i); }
        for cl in &c.classes { s.push('.'); s.push_str(cl); }
        for (k, v) in &c.attrs {
            match v { Some(val) => s.push_str(&format!("[{}=\"{}\"]", k, val)), None => s.push_str(&format!("[{}]", k)) }
        }
        if s.is_empty() { s.push('*'); }
        parts.push(s);
    }
    parts.join(" ")
}

fn shorthand_part(v: &str, side: &str) -> Option<String> {
    let parts: Vec<&str> = v.split_whitespace().collect();
    let idx = match (parts.len(), side) {
        (1, _) => Some(0),
        (_, "top") => Some(0),
        (_, "right") => Some(1),
        (_, "bottom") => Some(if parts.len() >= 3 { 2 } else { 0 }),
        (_, "left") => Some(if parts.len() == 4 { 3 } else if parts.len() >= 2 { 1 } else { 0 }),
        _ => None,
    };
    idx.and_then(|i| parts.get(i).map(|s| s.to_string()))
}

pub fn px(v: &str, font_size: f32) -> Option<f32> {
    let v = v.trim();
    if let Some(n) = v.strip_suffix("px") { n.trim().parse().ok() }
    else if let Some(n) = v.strip_suffix("em") { n.trim().parse::<f32>().ok().map(|x| x * font_size) }
    else if let Some(n) = v.strip_suffix("rem") { n.trim().parse::<f32>().ok().map(|x| x * 16.0) }
    else if let Some(n) = v.strip_suffix('%') { n.trim().parse::<f32>().ok().map(|x| x * 16.0 / 100.0) }
    else { v.parse().ok() }
}

pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().to_lowercase();
    if s == "transparent" { return None; }
    let named: &[(&str, (u8, u8, u8))] = &[
        ("black", (0,0,0)), ("white", (255,255,255)), ("red", (255,0,0)), ("green", (0,128,0)),
        ("blue", (0,0,255)), ("gray", (128,128,128)), ("grey", (128,128,128)), ("silver", (192,192,192)),
        ("maroon", (128,0,0)), ("navy", (0,0,128)), ("teal", (0,128,128)), ("aqua", (0,255,255)),
        ("orange", (255,165,0)), ("purple", (128,0,128)), ("pink", (255,192,203)), ("brown", (165,42,42)),
        ("yellow", (255,255,0)), ("lime", (0,255,0)), ("olive", (128,128,0)), ("fuchsia", (255,0,255)),
    ];
    if let Some((_, c)) = named.iter().find(|(n, _)| *n == s) { return Some(*c); }
    if let Some(hex) = s.strip_prefix('#') {
        let h = hex.trim_end_matches(|c: char| !c.is_ascii_hexdigit());
        if h.len() == 3 {
            let r = u8::from_str_radix(&h[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&h[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&h[2..3].repeat(2), 16).ok()?;
            return Some((r, g, b));
        }
        if h.len() >= 6 {
            let r = u8::from_str_radix(&h[0..2], 16).ok()?;
            let g = u8::from_str_radix(&h[2..4], 16).ok()?;
            let b = u8::from_str_radix(&h[4..6], 16).ok()?;
            return Some((r, g, b));
        }
        return None;
    }
    if s.starts_with("rgb") {
        let inner = s.split_once('(').map(|(_, rest)| rest.trim_end_matches(')')).unwrap_or("");
        let nums: Vec<f32> = inner.split(',').filter_map(|p| p.trim().trim_end_matches('%').parse().ok()).collect();
        if nums.len() >= 3 {
            let conv = |x: f32| if s.contains('%') { (x * 2.55) as u8 } else { x as u8 };
            return Some((conv(nums[0]), conv(nums[1]), conv(nums[2])));
        }
    }
    None
}

// ---------- Font (TrueType glyf rasterizer, subset) ----------

pub struct Font {
    data: Vec<u8>,
    units_per_em: f32,
    num_glyphs: u16,
    loca_off: usize,
    glyf_off: usize,
    loca_short: bool,
    cmap4_off: Option<usize>,
    cmap12_off: Option<usize>,
    hmtx_off: usize,
    num_h_metrics: u16,
    cache: HashMap<(u32, u32), GlyphImg>,
}

pub struct GlyphImg {
    pub w: i32,
    pub h: i32,
    pub bearing_x: i32,
    pub bearing_y: i32, // yMax in px above baseline
    pub cov: Vec<u8>,
}

fn be16(d: &[u8], o: usize) -> u16 { u16::from_be_bytes([d[o], d[o + 1]]) }
fn bei16(d: &[u8], o: usize) -> i16 { i16::from_be_bytes([d[o], d[o + 1]]) }
fn be32(d: &[u8], o: usize) -> u32 { u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) }

impl Font {
    pub fn load_default() -> Option<Font> {
        let paths = [
            std::env::var("DIXIE_FONT").unwrap_or_default(),
            "/System/Library/Fonts/Supplemental/Arial.ttf".into(),
            "/System/Library/Fonts/Supplemental/Helvetica.ttc".into(),
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
            "/usr/share/fonts/TTF/DejaVuSans.ttf".into(),
        ];
        for p in paths.iter().filter(|p| !p.is_empty()) {
            if let Ok(data) = std::fs::read(p) {
                // .ttc collections carry the first offset table at byte 12
                if data.len() > 16 && &data[0..4] == b"ttcf" {
                    let off = be32(&data, 12) as usize;
                    if let Some(f) = Font::parse_ttf_at(data, off) { return Some(f); }
                } else if let Some(f) = Font::parse_ttf(data) { return Some(f); }
            }
        }
        None
    }
    fn parse_ttf(data: Vec<u8>) -> Option<Font> { Font::parse_ttf_at(data, 0) }
    fn parse_ttf_at(data: Vec<u8>, base: usize) -> Option<Font> {
        if data.len() < base + 12 { return None; }
        let ntab = be16(&data, base + 4) as usize;
        let mut tables: HashMap<String, (usize, usize)> = HashMap::new();
        for i in 0..ntab {
            let o = base + 12 + i * 16;
            if o + 16 > data.len() { break; }
            let tag = String::from_utf8_lossy(&data[o..o + 4]).into_owned();
            tables.insert(tag, (be32(&data, o + 8) as usize, be32(&data, o + 12) as usize));
        }
        let head = tables.get("head")?.0;
        let units = be16(&data, head + 18) as f32;
        let loca_fmt = bei16(&data, head + 50);
        let maxp = tables.get("maxp")?.0;
        let num_glyphs = be16(&data, maxp + 4);
        let loca_off = tables.get("loca")?.0;
        let glyf_off = tables.get("glyf")?.0;
        let hmtx_off = tables.get("hmtx")?.0;
        let hhea = tables.get("hhea")?.0;
        let num_h = be16(&data, hhea + 34);
        // cmap: prefer format 12, else 4 (unicode BMP)
        let mut cmap4 = None;
        let mut cmap12 = None;
        if let Some(&(coff, _)) = tables.get("cmap") {
            let nsub = be16(&data, coff + 2) as usize;
            for i in 0..nsub {
                let eo = coff + 4 + i * 8;
                if eo + 8 > data.len() { break; }
                let sub = coff + be32(&data, eo + 4) as usize;
                if sub + 2 > data.len() { continue; }
                match be16(&data, sub) {
                    12 => cmap12 = Some(sub),
                    4 if cmap4.is_none() => cmap4 = Some(sub),
                    _ => {}
                }
            }
        }
        Some(Font {
            data, units_per_em: if units == 0.0 { 1000.0 } else { units }, num_glyphs,
            loca_off, glyf_off, loca_short: loca_fmt == 0, cmap4_off: cmap4, cmap12_off: cmap12,
            hmtx_off, num_h_metrics: num_h, cache: HashMap::new(),
        })
    }
    pub fn glyph_id(&self, ch: char) -> u32 {
        let cp = ch as u32;
        if let Some(off) = self.cmap12_off {
            let d = &self.data;
            let n = be32(d, off + 12) as usize;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let go = off + 16 + mid * 12;
                let (start, end) = (be32(d, go), be32(d, go + 4));
                if cp < start { hi = mid; } else if cp > end { lo = mid + 1; } else {
                    return be32(d, go + 8) + (cp - start);
                }
            }
            return 0;
        }
        if let Some(off) = self.cmap4_off {
            let d = &self.data;
            let seg2 = be16(d, off + 6) as usize;
            let seg = seg2 / 2;
            let end_off = off + 14;
            let start_off = end_off + seg2 + 2;
            let delta_off = start_off + seg2;
            let range_off = delta_off + seg2;
            for i in 0..seg {
                let endc = be16(d, end_off + i * 2) as u32;
                let startc = be16(d, start_off + i * 2) as u32;
                if cp >= startc && cp <= endc {
                    let delta = bei16(d, delta_off + i * 2) as i32;
                    let ro = be16(d, range_off + i * 2) as usize;
                    if ro == 0 { return ((cp as i32 + delta) & 0xFFFF) as u32; }
                    let gi_off = range_off + i * 2 + ro + (cp - startc) as usize * 2;
                    if gi_off + 2 > d.len() { return 0; }
                    let g = be16(d, gi_off) as i32;
                    if g == 0 { return 0; }
                    return ((g + delta) & 0xFFFF) as u32;
                }
            }
        }
        0
    }
    pub fn advance(&self, gid: u32) -> f32 {
        let i = (gid as u16).min(self.num_h_metrics.saturating_sub(1)) as usize;
        let aw = be16(&self.data, self.hmtx_off + i * 4) as f32;
        aw / self.units_per_em
    }
    fn glyph_range(&self, gid: u32) -> Option<(usize, usize)> {
        if gid as u16 >= self.num_glyphs && gid > 0xFFFF { return None; }
        let (a, b) = if self.loca_short {
            (be16(&self.data, self.loca_off + gid as usize * 2) as usize * 2, be16(&self.data, self.loca_off + (gid as usize + 1) * 2) as usize * 2)
        } else {
            (be32(&self.data, self.loca_off + gid as usize * 4) as usize, be32(&self.data, self.loca_off + (gid as usize + 1) * 4) as usize)
        };
        if b <= a { None } else { Some((self.glyf_off + a, self.glyf_off + b)) }
    }
    fn outline(&self, gid: u32, depth: u32) -> Vec<(f32, f32)> {
        if depth > 4 { return vec![]; }
        let Some((start, end)) = self.glyph_range(gid) else { return vec![] };
        let d = &self.data;
        if start + 10 > d.len() { return vec![]; }
        let ncont = bei16(d, start);
        if ncont >= 0 {
            // simple glyph
            let n = ncont as usize;
            let ins_len = be16(d, start + 10) as usize;
            let mut p = start + 10 + ins_len;
            let flags_off = p;
            let mut flags: Vec<u8> = Vec::new();
            let total_points = if n == 0 { 0 } else { (bei16(d, start + 2 + (n - 1) * 2) as usize) + 1 };
            while flags.len() < total_points {
                if p >= end || p >= d.len() { break; }
                let f = d[p]; p += 1;
                flags.push(f);
                if f & 8 != 0 {
                    if p >= d.len() { break; }
                    let rep = d[p] as usize; p += 1;
                    for _ in 0..rep { flags.push(f); }
                }
            }
            let np = flags.len();
            let mut xs: Vec<i32> = Vec::with_capacity(np);
            let mut x = 0i32;
            for &f in &flags {
                if f & 2 != 0 {
                    if p >= d.len() { break; }
                    let d8 = d[p] as i32; p += 1;
                    x += if f & 16 != 0 { d8 } else { -d8 };
                } else if f & 16 == 0 {
                    if p + 1 >= d.len() { break; }
                    x += bei16(d, p) as i32; p += 2;
                }
                xs.push(x);
            }
            let mut ys: Vec<i32> = Vec::with_capacity(np);
            let mut y = 0i32;
            for &f in &flags {
                if f & 4 != 0 {
                    if p >= d.len() { break; }
                    let d8 = d[p] as i32; p += 1;
                    y += if f & 32 != 0 { d8 } else { -d8 };
                } else if f & 32 == 0 {
                    if p + 1 >= d.len() { break; }
                    y += bei16(d, p) as i32; p += 2;
                }
                ys.push(y);
            }
            let mut contour_pts: Vec<Vec<(f32, f32, bool)>> = Vec::new();
            let mut idx = 0usize;
            for ci in 0..n {
                let ep = bei16(d, start + 2 + ci * 2) as usize;
                let cstart = if ci == 0 { 0 } else { bei16(d, start + 2 + (ci - 1) * 2) as usize + 1 };
                let mut pts = Vec::new();
                for k in cstart..=ep.min(np.saturating_sub(1)) {
                    pts.push((xs.get(k).copied().unwrap_or(0) as f32, ys.get(k).copied().unwrap_or(0) as f32, flags.get(k).map(|f| f & 1 != 0).unwrap_or(true)));
                }
                let _ = idx;
                idx = ep + 1;
                contour_pts.push(pts);
            }
            flatten_contours(&contour_pts)
        } else {
            // composite glyph: xy-offset components
            let mut out = Vec::new();
            let mut p = start + 10;
            loop {
                if p + 4 > end || p + 4 > d.len() { break; }
                let flags = be16(d, p);
                let comp = be16(d, p + 2) as u32;
                p += 4;
                let (arg1, arg2) = if flags & 1 != 0 { let v = (bei16(d, p) as i32, bei16(d, p + 2) as i32); p += 4; v } else { ((d[p] as i8) as i32, (d[p + 1] as i8) as i32) };
                let mut sub = self.outline(comp, depth + 1);
                let (dx, dy) = if flags & 2 != 0 { (arg1 as f32, arg2 as f32) } else { (0.0, 0.0) }; // ARGS_ARE_XY_VALUES = 0x0002
                for pt in sub.iter_mut() { pt.0 += dx; pt.1 += dy; }
                out.extend(sub);
                if flags & 32 == 0 { break; } // MORE_COMPONENTS
            }
            out
        }
    }
    pub fn rasterize(&mut self, ch: char, px: u32) -> GlyphImg {
        let gid = self.glyph_id(ch);
        let key = (gid, px);
        if let Some(g) = self.cache.get(&key) {
            return GlyphImg { w: g.w, h: g.h, bearing_x: g.bearing_x, bearing_y: g.bearing_y, cov: g.cov.clone() };
        }
        let scale = px as f32 / self.units_per_em;
        let pts = self.outline(gid, 0);
        let img = if pts.is_empty() || gid == 0 {
            GlyphImg { w: 0, h: 0, bearing_x: 0, bearing_y: 0, cov: vec![] }
        } else {
            let min_x = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min);
            let max_x = pts.iter().map(|p| p.0).fold(f32::MIN, f32::max);
            let min_y = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min);
            let max_y = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            let w = ((((max_x - min_x) * scale).ceil() as i32).max(1)).min(512);
            let h = ((((max_y - min_y) * scale).ceil() as i32).max(1)).min(512);
            let mut cov = vec![0u8; (w * h) as usize];
            // scanline even-odd fill over flattened outline segments (contours concatenated; breaks are long jumps — acceptable GC raster approximation by segment pairs in order)
            let scaled: Vec<(f32, f32)> = pts.iter().map(|p| ((p.0 - min_x) * scale, (max_y - p.1) * scale)).collect();
            for row in 0..h {
                let y = row as f32 + 0.5;
                let mut nodes: Vec<f32> = Vec::new();
                for s in 0..scaled.len() {
                    // segments: consecutive points; contour breaks unknown post-flatten -> connect successive only when close
                    let a = scaled[s];
                    let b = scaled[(s + 1) % scaled.len()];
                    if a == b { continue; }
                    if (a.1 <= y && b.1 > y) || (b.1 <= y && a.1 > y) {
                        let x = a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1);
                        nodes.push(x);
                    }
                }
                nodes.sort_by(|a, b| a.partial_cmp(b).unwrap());
                for pair in nodes.chunks(2) {
                    if pair.len() < 2 { break; }
                    let x0 = pair[0].floor() as i32;
                    let x1 = pair[1].ceil() as i32;
                    for x in x0.max(0)..x1.min(w) {
                        cov[(row * w + x) as usize] = 255;
                    }
                }
            }
            GlyphImg { w, h, bearing_x: (min_x * scale).floor() as i32, bearing_y: (max_y * scale).ceil() as i32, cov }
        };
        self.cache.insert(key, GlyphImg { w: img.w, h: img.h, bearing_x: img.bearing_x, bearing_y: img.bearing_y, cov: img.cov.clone() });
        img
    }
    pub fn text_width(&mut self, text: &str, px: f32) -> f32 {
        let mut w = 0.0f32;
        for ch in text.chars() {
            let gid = self.glyph_id(ch);
            w += if gid == 0 { px * 0.5 } else { self.advance(gid) * px };
        }
        w
    }
}

fn flatten_contours(contours: &[Vec<(f32, f32, bool)>]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    for contour in contours {
        if contour.is_empty() { continue; }
        // rotate so first point is on-curve
        let mut pts: Vec<(f32, f32, bool)> = contour.clone();
        if !pts[0].2 {
            if pts.last().map(|p| p.2).unwrap_or(false) {
                let last = pts.pop().unwrap();
                pts.insert(0, last);
            } else {
                let (x0, y0, _) = pts[0];
                let (x1, y1, _) = pts[pts.len() - 1];
                let mid = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, true);
                pts[0] = mid;
            }
        }
        out.push((pts[0].0, pts[0].1));
        let n = pts.len();
        for i in 0..n {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % n];
            if p1.2 {
                out.push((p1.0, p1.1));
            } else {
                let p2 = pts[(i + 2) % n];
                let end = if p2.2 { p2 } else { ((p1.0 + p2.0) / 2.0, (p1.1 + p2.1) / 2.0, true) };
                for step in 1..=8 {
                    let t = step as f32 / 8.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * end.0;
                    let y = mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * end.1;
                    out.push((x, y));
                }
                if !p2.2 { /* implied on-curve consumed as next start via modulo handling approx */ }
            }
        }
    }
    out
}

// ---------- Layout ----------

pub const BLOCK_TAGS: &[&str] = &[
    "html","body","div","p","h1","h2","h3","h4","h5","h6","ul","ol","li","section","article","header","footer","main","nav","aside","form","fieldset","table","thead","tbody","tfoot","tr","blockquote","pre","figure","figcaption","dl","dt","dd","address","hr","center",
];
const SKIP_TAGS: &[&str] = &["script","style","noscript","template","head","meta","link","base","title"];

#[derive(Clone, Debug)]
pub struct TextRun {
    pub x: i32,
    pub y: i32,
    pub text: String,
    pub size: f32,
    pub color: (u8, u8, u8),
}

#[derive(Default)]
pub struct Layout {
    pub rects: HashMap<usize, (i32, i32, i32, i32)>,
    pub backgrounds: Vec<((i32, i32, i32, i32), (u8, u8, u8))>,
    pub runs: Vec<TextRun>,
    pub height: i32,
}

fn ua_font_size(tag: &str, parent: f32) -> f32 {
    match tag {
        "h1" => parent * 2.0,
        "h2" => parent * 1.5,
        "h3" => parent * 1.17,
        "h4" => parent * 1.0,
        "h5" => parent * 0.83,
        "h6" => parent * 0.67,
        "small" => parent * 0.8,
        "sub" | "sup" => parent * 0.8,
        _ => parent,
    }
}

fn font_size_of(doc: &Doc, rules: &[Rule], node: usize, parent: f32) -> f32 {
    if let Some(v) = computed(doc, rules, node, "font-size") {
        if let Some(p) = v.trim().strip_suffix('%') {
            if let Ok(n) = p.trim().parse::<f32>() { return parent * n / 100.0; }
        }
        if let Some(s) = px(&v, parent) { return s; }
    }
    ua_font_size(&doc.nodes[node].tag, parent)
}

fn spacing(doc: &Doc, rules: &[Rule], node: usize, kind: &str, side: &str, fs: f32) -> f32 {
    let prop = format!("{kind}-{side}");
    computed(doc, rules, node, &prop).and_then(|v| px(&v, fs)).unwrap_or(0.0)
}

fn ua_margin_v(tag: &str, fs: f32) -> f32 {
    match tag {
        "p" | "blockquote" | "figure" | "ul" | "ol" | "dl" | "fieldset" => fs,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => fs * 0.67,
        "pre" => fs * 0.67,
        "hr" => fs * 0.5,
        _ => 0.0,
    }
}

pub fn layout(doc: &Doc, rules: &[Rule], viewport_w: u32, font: &mut Option<Font>) -> Layout {
    let mut lay = Layout::default();
    let root = doc.root;
    let h = layout_block(doc, rules, root, 0, 0, viewport_w as i32, 16.0, &mut lay, font);
    lay.height = h.max(1);
    lay
}

struct InlinePiece {
    text: String,
    size: f32,
    color: (u8, u8, u8),
    break_line: bool,
}

fn collect_inline(doc: &Doc, rules: &[Rule], id: usize, size: f32, color: (u8, u8, u8), out: &mut Vec<InlinePiece>, lay: &mut Layout, x: i32, y: i32, avail_w: i32, _font: &mut Option<Font>) {
    let _ = (x, y, avail_w); let _ = &*lay;
    let n = &doc.nodes[id];
    match n.kind {
        Kind::Text => {
            let t = if doc.nodes.get(id).and_then(|_| n.parent).map(|p| doc.nodes[p].tag.as_str()) == Some("pre") { n.data.clone() } else { n.data.split_whitespace().collect::<Vec<_>>().join(" ") };
            if !t.is_empty() { out.push(InlinePiece { text: t, size, color, break_line: false }); }
        }
        Kind::Element => {
            if SKIP_TAGS.contains(&n.tag.as_str()) { return; }
            if n.tag == "br" { out.push(InlinePiece { text: String::new(), size, color, break_line: true }); return; }
            if n.tag == "img" {
                let alt = n.attr("alt").unwrap_or("");
                if !alt.is_empty() { out.push(InlinePiece { text: alt.to_string(), size, color, break_line: false }); }
                return;
            }
            let sz = font_size_of(doc, rules, id, size);
            let col = computed(doc, rules, id, "color").and_then(|v| parse_color(&v)).unwrap_or(color);
            for c in n.children.clone() { collect_inline(doc, rules, c, sz, col, out, lay, x, y, avail_w, _font); }
        }
        _ => {}
    }
}

fn layout_block(doc: &Doc, rules: &[Rule], id: usize, x: i32, y: i32, avail_w: i32, parent_fs: f32, lay: &mut Layout, font: &mut Option<Font>) -> i32 {
    let n = &doc.nodes[id];
    if n.kind == Kind::Element {
        if computed(doc, rules, id, "display").as_deref() == Some("none") { return 0; }
        if SKIP_TAGS.contains(&n.tag.as_str()) && n.tag != "head" { return 0; }
        if n.tag == "head" { return 0; }
    }
    let fs = if n.kind == Kind::Element { font_size_of(doc, rules, id, parent_fs) } else { parent_fs };
    let is_doc = n.kind == Kind::Document;
    let ml = if is_doc { 0.0 } else { spacing(doc, rules, id, "margin", "left", fs) };
    let mr = if is_doc { 0.0 } else { spacing(doc, rules, id, "margin", "right", fs) };
    let mt0 = spacing(doc, rules, id, "margin", "top", fs);
    let mb0 = spacing(doc, rules, id, "margin", "bottom", fs);
    let mt = if is_doc { 0.0 } else if mt0 == 0.0 { ua_margin_v(&n.tag, fs) } else { mt0 };
    let mb = if is_doc { 0.0 } else if mb0 == 0.0 { ua_margin_v(&n.tag, fs) } else { mb0 };
    let pl = spacing(doc, rules, id, "padding", "left", fs);
    let pr = spacing(doc, rules, id, "padding", "right", fs);
    let pt = spacing(doc, rules, id, "padding", "top", fs);
    let pb = spacing(doc, rules, id, "padding", "bottom", fs);
    let body_ua_ml = if n.tag == "body" && ml == 0.0 { 8.0 } else { 0.0 };

    let y0 = y + mt as i32;
    let bx = x + (ml + body_ua_ml) as i32;
    let mut content_w = avail_w - (ml + mr + body_ua_ml) as i32 - pl as i32 - pr as i32;
    if let Some(wv) = computed(doc, rules, id, "width") {
        if let Some(w) = px(&wv, fs) { content_w = w as i32; }
        if wv.trim().ends_with('%') {
            if let Ok(p) = wv.trim().trim_end_matches('%').parse::<f32>() { content_w = (avail_w as f32 * p / 100.0) as i32; }
        }
    }
    let cx = bx + pl as i32;
    let mut cy = y0 + pt as i32;
    let color = computed(doc, rules, id, "color").and_then(|v| parse_color(&v)).unwrap_or((0, 0, 0));
    let pre = n.tag == "pre";

    let mut inline_buf: Vec<InlinePiece> = Vec::new();
    let mut flush = |lay: &mut Layout, buf: &mut Vec<InlinePiece>, cy: &mut i32, font: &mut Option<Font>| {
        if buf.is_empty() { return; }
        let line_h = buf.iter().map(|p| p.size).fold(0.0f32, f32::max) * 1.35;
        // flatten words with per-piece style
        let mut words: Vec<(String, f32, (u8, u8, u8))> = Vec::new();
        for p in buf.drain(..) {
            if p.break_line { words.push(("\n".into(), p.size, p.color)); continue; }
            for w in p.text.split(' ') { if !w.is_empty() { words.push((w.to_string(), p.size, p.color)); } }
        }
        let width_of = |text: &str, size: f32, font: &mut Option<Font>| -> f32 {
            match font { Some(f) => f.text_width(text, size), None => text.chars().count() as f32 * size * 0.52 }
        };
        let mut lx = cx;
        let mut line_top = *cy;
        let mut first_in_line = true;
        let mut pending_space = 0.0f32;
        for (wtext, sz, col) in words {
            if wtext == "\n" {
                *cy = line_top + line_h as i32;
                line_top = *cy;
                lx = cx;
                first_in_line = true;
                continue;
            }
            let ww = width_of(&wtext, sz, font);
            if !first_in_line && lx as f32 + pending_space + ww > (cx + content_w) as f32 && content_w > 40 {
                *cy = line_top + line_h as i32;
                line_top = *cy;
                lx = cx;
                first_in_line = true;
            }
            if !first_in_line { lx += pending_space as i32; }
            lay.runs.push(TextRun { x: lx, y: line_top + (line_h - sz * 1.2) as i32 / 2, text: wtext, size: sz, color: col });
            lx += ww as i32;
            pending_space = sz * 0.3;
            first_in_line = false;
            let _ = pre;
        }
        *cy = line_top + line_h as i32;
    };

    let disp = if n.kind == Kind::Element { computed(doc, rules, id, "display") } else { None };
    let is_flex = matches!(disp.as_deref(), Some("flex") | Some("inline-flex"));

    if is_flex {
        // Flexbox subset: `inline-flex` renders as block-level flex (no real inline
        // level yet). column / column-reverse stack items like block flow but honor
        // align-items; anything else (row, row-reverse, unset) lays out as a single
        // no-wrap row (flex-wrap ignored).
        let dir = computed(doc, rules, id, "flex-direction").map(|d| d.trim().to_lowercase()).unwrap_or_default();
        cy = if dir.contains("column") {
            layout_flex_column(doc, rules, id, cx, cy, content_w, fs, color, lay, font)
        } else {
            layout_flex_row(doc, rules, id, cx, cy, content_w, fs, color, lay, font)
        };
    } else {
        for child in n.children.clone() {
            let c = &doc.nodes[child];
            if c.kind == Kind::Element && BLOCK_TAGS.contains(&c.tag.as_str()) {
                flush(lay, &mut inline_buf, &mut cy, font);
                let ch = layout_block(doc, rules, child, cx, cy, content_w, fs, lay, font);
                cy += ch;
            } else if c.kind == Kind::Text || c.kind == Kind::Element {
                collect_inline(doc, rules, child, fs, color, &mut inline_buf, lay, cx, cy, content_w, font);
            }
        }
        flush(lay, &mut inline_buf, &mut cy, font);
    }

    let total_h = (cy - y0) + pb as i32;
    let total_w = content_w + pl as i32 + pr as i32;
    lay.rects.insert(id, (bx, y0, total_w, total_h));
    if let Some(bg) = computed(doc, rules, id, "background-color").and_then(|v| parse_color(&v)) {
        lay.backgrounds.push(((bx, y0, total_w, total_h), bg));
    }
    if n.tag == "hr" && total_h < 2 {
        lay.backgrounds.push(((bx, y0, total_w, 2), (128, 128, 128)));
    }
    total_h + mb as i32
}

// ---------- Flexbox subset ----------
//
// Supported: display:flex / inline-flex (treated identically), flex-direction
// row (default; row-reverse renders as row) and column (column-reverse as
// column), single line only (flex-wrap ignored), flex-grow via the
// `flex: <grow>` shorthand (like real CSS `flex: 1` == `1 1 0%`, a shorthand
// with no basis token sizes from 0 and grows) or the `flex-grow` property
// (content-sized basis), explicit child width in px or % of the container
// content width, `gap` in px (with column-gap / row-gap fallbacks),
// justify-content flex-start | center | flex-end | space-between, align-items
// stretch (default) | flex-start | center | flex-end, and anonymous items for
// runs of inline content.
//
// Known deviations/limits: no flex-shrink, no wrap; an element item's natural
// (content) width is estimated from its inline text (fixed-width nested
// blocks are underestimated); an item with both an explicit width and a grow
// factor keeps its explicit width (no growth — layout_block draws the width
// property); item cross size uses the border box; anonymous items record text
// runs only (no rect key exists for them); <br> inside inline runs is ignored;
// align-content/order and gap in em/% are not supported.

struct FlexItem {
    node: Option<usize>, // None => anonymous inline run
    pieces: Vec<InlinePiece>,
    explicit_w: Option<f32>,
    basis0: bool, // `flex: <n>` shorthand without a basis token: size from 0
    grow: f32,
    natural_w: f32,
    w: f32, // final main size
    h: f32, // natural cross size
    ml: f32,
    mr: f32,
}

fn text_width_of(text: &str, size: f32, font: &mut Option<Font>) -> f32 {
    match font {
        Some(f) => f.text_width(text, size),
        None => text.chars().count() as f32 * size * 0.52,
    }
}

fn length_or_pct(v: &str, fs: f32, container_w: f32) -> Option<f32> {
    let v = v.trim();
    if v.ends_with('%') {
        v.trim_end_matches('%').trim().parse::<f32>().ok().map(|p| container_w * p / 100.0)
    } else {
        px(v, fs)
    }
}

fn flex_shorthand(doc: &Doc, rules: &[Rule], node: usize) -> Option<(f32, Option<String>)> {
    // `flex: <grow> [<shrink>] [<basis>]` — returns (grow, basis token).
    // Keyword-only values (none/auto) parse as no number and are ignored here.
    let v = computed(doc, rules, node, "flex")?;
    let tokens: Vec<&str> = v.trim().split_whitespace().collect();
    let grow: f32 = tokens.first()?.trim().parse().ok()?;
    Some((grow.max(0.0), tokens.get(2).map(|s| s.to_string())))
}

fn flex_gap(doc: &Doc, rules: &[Rule], id: usize, fs: f32, cross_prop: &str, second: bool) -> f32 {
    // `gap: <row-gap> <column-gap>`: a row's main-axis gap is the column gap
    // (second value), a column's is the row gap (first value). A single value
    // applies to both; row-gap/column-gap properties are fallbacks.
    let v = match computed(doc, rules, id, "gap").or_else(|| computed(doc, rules, id, cross_prop)) {
        Some(v) => v,
        None => return 0.0,
    };
    let tokens: Vec<&str> = v.trim().split_whitespace().collect();
    let pick = if tokens.len() > 1 && second { tokens[1] } else { tokens[0] };
    px(pick, fs).unwrap_or(0.0)
}

fn anon_words(pieces: &[InlinePiece]) -> Vec<(String, f32, (u8, u8, u8))> {
    let mut words = Vec::new();
    for p in pieces {
        if p.break_line { continue; }
        for w in p.text.split(' ') {
            if !w.is_empty() { words.push((w.to_string(), p.size, p.color)); }
        }
    }
    words
}

fn anon_width(pieces: &[InlinePiece], font: &mut Option<Font>) -> f32 {
    let words = anon_words(pieces);
    let mut w = 0.0f32;
    for (i, (word, sz, _)) in words.iter().enumerate() {
        if i > 0 { w += sz * 0.3; }
        w += text_width_of(word, *sz, font);
    }
    w
}

fn anon_height(pieces: &[InlinePiece]) -> f32 {
    pieces.iter().filter(|p| !p.break_line).map(|p| p.size).fold(0.0f32, f32::max) * 1.35
}

fn natural_elem_width(doc: &Doc, rules: &[Rule], node: usize, fs: f32, font: &mut Option<Font>) -> f32 {
    // Estimate an element item's content width from its inline text; nested
    // block boxes with fixed widths are underestimated (documented limit).
    let cfs = font_size_of(doc, rules, node, fs);
    let mut buf: Vec<InlinePiece> = Vec::new();
    let mut scratch = Layout::default();
    collect_inline(doc, rules, node, cfs, (0, 0, 0), &mut buf, &mut scratch, 0, 0, 0, font);
    let mut w = anon_width(&buf, font);
    w += spacing(doc, rules, node, "padding", "left", cfs) + spacing(doc, rules, node, "padding", "right", cfs);
    w
}

fn collect_flex_items(doc: &Doc, rules: &[Rule], id: usize, fs: f32, color: (u8, u8, u8), lay: &mut Layout, font: &mut Option<Font>) -> Vec<FlexItem> {
    let has_text = |p: &Vec<InlinePiece>| p.iter().any(|p| !p.break_line && !p.text.is_empty());
    let mut items: Vec<FlexItem> = Vec::new();
    let mut pending: Vec<InlinePiece> = Vec::new();
    for child in doc.nodes[id].children.clone() {
        let c = &doc.nodes[child];
        if c.kind == Kind::Element {
            if SKIP_TAGS.contains(&c.tag.as_str()) || computed(doc, rules, child, "display").as_deref() == Some("none") { continue; }
            if has_text(&pending) {
                items.push(FlexItem { node: None, pieces: std::mem::take(&mut pending), explicit_w: None, basis0: false, grow: 0.0, natural_w: 0.0, w: 0.0, h: 0.0, ml: 0.0, mr: 0.0 });
            } else {
                pending.clear();
            }
            items.push(FlexItem { node: Some(child), pieces: Vec::new(), explicit_w: None, basis0: false, grow: 0.0, natural_w: 0.0, w: 0.0, h: 0.0, ml: 0.0, mr: 0.0 });
        } else {
            collect_inline(doc, rules, child, fs, color, &mut pending, lay, 0, 0, 0, font);
        }
    }
    if has_text(&pending) {
        items.push(FlexItem { node: None, pieces: pending, explicit_w: None, basis0: false, grow: 0.0, natural_w: 0.0, w: 0.0, h: 0.0, ml: 0.0, mr: 0.0 });
    }
    items
}

fn layout_flex_row(doc: &Doc, rules: &[Rule], id: usize, cx: i32, cy: i32, content_w: i32, fs: f32, color: (u8, u8, u8), lay: &mut Layout, font: &mut Option<Font>) -> i32 {
    let gap = flex_gap(doc, rules, id, fs, "column-gap", true);
    let justify = computed(doc, rules, id, "justify-content").map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let align = computed(doc, rules, id, "align-items").map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let mut items = collect_flex_items(doc, rules, id, fs, color, lay, font);
    if items.is_empty() { return cy; }

    // base main sizes
    for it in items.iter_mut() {
        if let Some(node) = it.node {
            let cfs = font_size_of(doc, rules, node, fs);
            let width_prop = computed(doc, rules, node, "width").and_then(|v| length_or_pct(&v, cfs, content_w as f32));
            let mut basis: Option<String> = None;
            let mut from_shorthand = false;
            if let Some((g, b)) = flex_shorthand(doc, rules, node) { it.grow = g; basis = b; from_shorthand = true; }
            if !from_shorthand {
                if let Some(v) = computed(doc, rules, node, "flex-grow") {
                    if let Ok(g) = v.trim().parse::<f32>() { it.grow = g.max(0.0); }
                }
            }
            it.explicit_w = width_prop.or_else(|| basis.as_deref().and_then(|b| {
                if b.eq_ignore_ascii_case("auto") { None } else { length_or_pct(b, cfs, content_w as f32) }
            }));
            it.basis0 = from_shorthand && it.explicit_w.is_none() && basis.is_none();
            it.ml = spacing(doc, rules, node, "margin", "left", cfs);
            it.mr = spacing(doc, rules, node, "margin", "right", cfs);
            if it.explicit_w.is_none() && !it.basis0 {
                it.natural_w = natural_elem_width(doc, rules, node, fs, font);
            }
        } else {
            it.natural_w = anon_width(&it.pieces, font);
        }
        it.w = if it.basis0 { 0.0 } else { it.explicit_w.unwrap_or(it.natural_w) };
    }

    // distribute free space to growers, then justify the leftover
    let gap_total = gap * (items.len().saturating_sub(1)) as f32;
    let sum_w: f32 = items.iter().map(|i| i.w + i.ml + i.mr).sum();
    let mut free = content_w as f32 - sum_w - gap_total;
    let total_grow: f32 = items.iter().filter(|i| i.grow > 0.0 && i.explicit_w.is_none()).map(|i| i.grow).sum();
    if total_grow > 0.0 {
        if free > 0.0 {
            for it in items.iter_mut() {
                if it.grow > 0.0 && it.explicit_w.is_none() { it.w += free * it.grow / total_grow; }
            }
        }
        free = 0.0; // overflow when free < 0: no flex-shrink support yet
    }
    let leftover = free.max(0.0);

    // cross sizes: measure each element item at its final main size
    let mut scratch = Layout::default();
    for it in items.iter_mut() {
        if let Some(node) = it.node {
            scratch.rects.clear();
            let avail = (it.w + it.ml + it.mr).max(0.0) as i32;
            layout_block(doc, rules, node, cx, cy, avail, fs, &mut scratch, font);
            it.h = scratch.rects.get(&node).map(|r| r.3).unwrap_or(0) as f32;
        } else {
            it.h = anon_height(&it.pieces);
        }
    }
    let row_h = items.iter().map(|i| i.h).fold(0.0f32, f32::max);

    let stretch = !matches!(align.as_str(), "flex-start" | "start" | "center" | "flex-end" | "end");
    let (mut xcur, between) = match justify.as_str() {
        "center" => (cx + (leftover / 2.0) as i32, 0.0),
        "flex-end" | "end" => (cx + leftover as i32, 0.0),
        "space-between" if items.len() > 1 => (cx, leftover / (items.len() - 1) as f32),
        _ => (cx, 0.0), // flex-start (default) and unknown values
    };
    let n = items.len();
    for (idx, it) in items.iter_mut().enumerate() {
        let y_off = match align.as_str() {
            "center" => (row_h - it.h) / 2.0,
            "flex-end" | "end" => row_h - it.h,
            _ => 0.0, // stretch (default), flex-start, unknown
        };
        if let Some(node) = it.node {
            let bg_start = lay.backgrounds.len();
            let avail = (it.w + it.ml + it.mr).max(0.0) as i32;
            layout_block(doc, rules, node, xcur, cy + y_off as i32, avail, fs, lay, font);
            if stretch && row_h as i32 > 0 {
                // stretch: item rect (and background) height = row height
                if let Some(old) = lay.rects.get(&node).copied() {
                    if old.3 < row_h as i32 {
                        lay.rects.insert(node, (old.0, old.1, old.2, row_h as i32));
                        for bg in lay.backgrounds[bg_start..].iter_mut() {
                            if bg.0 == old { bg.0.3 = row_h as i32; break; }
                        }
                    }
                }
            }
        } else if it.h > 0.0 {
            let words = anon_words(&it.pieces);
            let mut wx = xcur as f32;
            for (wi, (word, sz, col)) in words.iter().enumerate() {
                if wi > 0 { wx += sz * 0.3; }
                let run_y = cy + y_off as i32 + ((it.h - sz * 1.2) as i32 / 2);
                lay.runs.push(TextRun { x: wx as i32, y: run_y, text: word.clone(), size: *sz, color: *col });
                wx += text_width_of(word, *sz, font);
            }
        }
        xcur += (it.w + it.ml + it.mr) as i32;
        if idx + 1 < n { xcur += (gap + between) as i32; }
    }
    cy + row_h as i32
}

fn layout_flex_column(doc: &Doc, rules: &[Rule], id: usize, cx: i32, cy: i32, content_w: i32, fs: f32, color: (u8, u8, u8), lay: &mut Layout, font: &mut Option<Font>) -> i32 {
    let gap = flex_gap(doc, rules, id, fs, "row-gap", false);
    let align = computed(doc, rules, id, "align-items").map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let items = collect_flex_items(doc, rules, id, fs, color, lay, font);
    let mut cur = cy;
    for (idx, it) in items.iter().enumerate() {
        if idx > 0 { cur += gap as i32; }
        if let Some(node) = it.node {
            let cfs = font_size_of(doc, rules, node, fs);
            let wv = computed(doc, rules, node, "width").and_then(|v| length_or_pct(&v, cfs, content_w as f32));
            let x = match (wv, align.as_str()) {
                (Some(w), "center") => cx + ((content_w as f32 - w) / 2.0) as i32,
                (Some(w), "flex-end") | (Some(w), "end") => cx + (content_w as f32 - w) as i32,
                _ => cx, // stretch (default) / flex-start / no explicit width: fill from cx
            };
            cur += layout_block(doc, rules, node, x, cur, content_w, fs, lay, font);
        } else {
            let w = anon_width(&it.pieces, font);
            let line_h = anon_height(&it.pieces);
            let x_off = match align.as_str() {
                "center" => ((content_w as f32 - w) / 2.0).max(0.0) as i32,
                "flex-end" | "end" => (content_w as f32 - w).max(0.0) as i32,
                _ => 0,
            };
            let words = anon_words(&it.pieces);
            let mut wx = (cx + x_off) as f32;
            for (wi, (word, sz, col)) in words.iter().enumerate() {
                if wi > 0 { wx += sz * 0.3; }
                let run_y = cur + ((line_h - sz * 1.2) as i32 / 2);
                lay.runs.push(TextRun { x: wx as i32, y: run_y, text: word.clone(), size: *sz, color: *col });
                wx += text_width_of(word, *sz, font);
            }
            cur += line_h as i32;
        }
    }
    cur
}

// ---------- Paint + PNG ----------

pub fn paint(doc: &Doc, rules: &[Rule], viewport_w: u32, viewport_h: u32, font: &mut Option<Font>) -> (Vec<u8>, u32, u32, Layout) {
    let lay = layout(doc, rules, viewport_w, font);
    if std::env::var("DIXIE_DEBUG").is_ok() { eprintln!("[paint] layout height={} runs={} rects={}", lay.height, lay.runs.len(), lay.rects.len()); }
    let h = if viewport_h == 0 { (lay.height as u32).clamp(1, 20000) } else { viewport_h };
    let w = viewport_w.max(1);
    let mut fb = vec![255u8; (w * h * 3) as usize];
    let mut fill = |fb: &mut Vec<u8>, x: i32, y: i32, rw: i32, rh: i32, c: (u8, u8, u8)| {
        let x0 = x.max(0); let y0 = y.max(0);
        let x1 = (x + rw).min(w as i32); let y1 = (y + rh).min(h as i32);
        for yy in y0..y1 {
            for xx in x0..x1 {
                let idx = ((yy as u32 * w + xx as u32) * 3) as usize;
                if idx + 2 < fb.len() { fb[idx] = c.0; fb[idx + 1] = c.1; fb[idx + 2] = c.2; }
            }
        }
    };
    for (rect, c) in &lay.backgrounds { fill(&mut fb, rect.0, rect.1, rect.2, rect.3, *c); }
    // img placeholders: light gray boxes with border
    for (&id, rect) in &lay.rects {
        if doc.nodes[id].tag == "img" && rect.2 > 0 && rect.3 > 0 {
            fill(&mut fb, rect.0, rect.1, rect.2, rect.3, (220, 220, 220));
        }
    }
    let mut fg_font = Font::load_default();
    if font.is_none() { *font = fg_font.take(); }
    if let Some(f) = font.as_mut() {
        for run in &lay.runs {
            if std::env::var("DIXIE_DEBUG").is_ok() { eprintln!("[paint] run {:?} size={} at {},{}", run.text, run.size, run.x, run.y); }
            let px_size = run.size.round() as u32;
            if px_size == 0 { continue; }
            let mut pen_x = run.x;
            let baseline = run.y + (run.size * 0.85) as i32;
            for ch in run.text.chars() {
                let gid = f.glyph_id(ch);
                let adv = if gid == 0 { run.size * 0.5 } else { f.advance(gid) * run.size };
                let img = f.rasterize(ch, px_size);
                let gx = pen_x + img.bearing_x;
                let gy = baseline - img.bearing_y;
                for row in 0..img.h {
                    let yy = gy + row;
                    if yy < 0 || yy as u32 >= h { continue; }
                    for col in 0..img.w {
                        let xx = gx + col;
                        if xx < 0 || xx as u32 >= w { continue; }
                        let cov = img.cov[(row * img.w + col) as usize] as u16;
                        if cov == 0 { continue; }
                        let idx = ((yy as u32 * w + xx as u32) * 3) as usize;
                        for chn in 0..3 {
                            let fg = [run.color.0, run.color.1, run.color.2][chn] as u16;
                            fb[idx + chn] = ((fg * cov + fb[idx + chn] as u16 * (255 - cov)) / 255) as u8;
                        }
                    }
                }
                pen_x += adv as i32;
            }
        }
    }
    (fb, w, h, lay)
}

pub fn encode_png(rgb: &[u8], w: u32, h: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 { c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 }; }
            table[i as usize] = c;
        }
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data { crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8); }
        crc ^ 0xFFFF_FFFF
    }
    fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_data = Vec::with_capacity(4 + data.len());
        crc_data.extend_from_slice(tag);
        crc_data.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
    }
    let mut raw: Vec<u8> = Vec::with_capacity((w * 3 + 1) as usize * h as usize);
    for y in 0..h {
        raw.push(0u8); // filter none
        let start = (y * w * 3) as usize;
        raw.extend_from_slice(&rgb[start..start + (w * 3) as usize]);
    }
    // zlib stored blocks
    let mut idat: Vec<u8> = vec![0x78, 0x01];
    let mut off = 0;
    loop {
        let take = (raw.len() - off).min(65535);
        let last = off + take >= raw.len();
        idat.push(if last { 1 } else { 0 });
        idat.extend_from_slice(&(take as u16).to_le_bytes());
        idat.extend_from_slice(&(!(take as u16)).to_le_bytes());
        idat.extend_from_slice(&raw[off..off + take]);
        off += take;
        if last { break; }
    }
    // adler32 of raw
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw { a = (a + x as u32) % 65521; b = (b + a) % 65521; }
    idat.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_signature() {
        let png = encode_png(&[255, 0, 0, 0, 255, 0], 2, 1);
        assert_eq!(&png[0..8], [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    }
    #[test]
    fn color_parse() {
        assert_eq!(parse_color("#f00"), Some((255, 0, 0)));
        assert_eq!(parse_color("rgb(1, 2, 3)"), Some((1, 2, 3)));
    }
    #[test]
    fn flex_row_grow_ratio() {
        let doc = crate::dom::parse_html("<html><body><div id=\"c\"><div id=\"a\">a</div><div id=\"b\">b</div></div></body></html>");
        let rules = parse_css("#c { display: flex; width: 400px; } #a { flex: 1; } #b { flex: 3; }", 1280);
        let mut font: Option<Font> = None;
        let lay = layout(&doc, &rules, 1280, &mut font);
        let a = lay.rects[&doc.query_all("#a", doc.root)[0]];
        let b = lay.rects[&doc.query_all("#b", doc.root)[0]];
        assert!((a.2 - 100).abs() <= 1, "a rect {:?}", a);
        assert!((b.2 - 300).abs() <= 1, "b rect {:?}", b);
        assert!((a.2 as f32 / b.2 as f32 - 1.0 / 3.0).abs() < 0.02, "ratio {}", a.2 as f32 / b.2 as f32);
    }
    #[test]
    fn flex_justify_center() {
        let doc = crate::dom::parse_html("<html><body><div id=\"c\"><div id=\"k\">x</div></div></body></html>");
        let rules = parse_css("#c { display: flex; width: 400px; justify-content: center; } #k { width: 100px; }", 1280);
        let mut font: Option<Font> = None;
        let lay = layout(&doc, &rules, 1280, &mut font);
        let c = lay.rects[&doc.query_all("#c", doc.root)[0]];
        let k = lay.rects[&doc.query_all("#k", doc.root)[0]];
        let off = k.0 - c.0;
        assert!((off - 150).abs() <= 1, "c {:?} k {:?} off {}", c, k, off);
    }
    #[test]
    fn flex_align_center() {
        let doc = crate::dom::parse_html("<html><body><div id=\"c\"><div id=\"t\">t</div><div id=\"s\">s</div></div></body></html>");
        let rules = parse_css("#c { display: flex; width: 400px; align-items: center; } #t { padding: 20px 0; }", 1280);
        let mut font: Option<Font> = None;
        let lay = layout(&doc, &rules, 1280, &mut font);
        let c = lay.rects[&doc.query_all("#c", doc.root)[0]];
        let t = lay.rects[&doc.query_all("#t", doc.root)[0]];
        let s = lay.rects[&doc.query_all("#s", doc.root)[0]];
        // short item sits midway: its top offset == (row height - its height) / 2
        let expect = (c.3 - s.3) as f32 / 2.0;
        let got = (s.1 - c.1) as f32;
        assert!((got - expect).abs() <= 2.0, "c {:?} t {:?} s {:?} got {} expect {}", c, t, s, got, expect);
        assert_eq!(t.1, c.1, "tall item tops the row");
    }
}
