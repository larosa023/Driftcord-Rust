//! Discord-flavored markdown → styled text.

use std::ops::Range;

pub const BOLD: u16 = 1;
pub const ITALIC: u16 = 2;
pub const UNDERLINE: u16 = 4;
pub const STRIKE: u16 = 8;
pub const CODE: u16 = 16;
pub const SPOILER: u16 = 32;
pub const MENTION: u16 = 64;
pub const LINK: u16 = 128;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Inline {
    pub text: String,
    /// Formatting runs (only non-zero formats are recorded).
    pub spans: Vec<(Range<usize>, u16)>,
    pub links: Vec<(Range<usize>, String)>,
    /// Custom emoji drawn as images: (range of a placeholder char, id, animated).
    pub emojis: Vec<(Range<usize>, u64, bool)>,
}

/// Stands in for an inline emoji image in `Inline::text`.
pub const EMOJI_PLACEHOLDER: char = '\u{FFFC}';

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph(Inline),
    Quote(Inline),
    Heading(u8, Inline),
    Subtext(Inline),
    ListItem(Inline),
    Code { lang: String, code: String },
}

/// Turns `<@id>`-style tokens into display text. Returns `(text, is_mention)`.
pub type Resolver<'a> = &'a dyn Fn(&str) -> Option<(String, bool)>;

struct Builder {
    out: Inline,
}

impl Builder {
    fn push(&mut self, s: &str, fmt: u16) {
        if s.is_empty() {
            return;
        }
        let start = self.out.text.len();
        self.out.text.push_str(s);
        let end = self.out.text.len();
        if fmt != 0 {
            match self.out.spans.last_mut() {
                Some((r, f)) if *f == fmt && r.end == start => r.end = end,
                _ => self.out.spans.push((start..end, fmt)),
            }
        }
    }
}

const MARKERS: [(&str, u16); 7] =
    [("`", CODE), ("**", BOLD), ("__", UNDERLINE), ("~~", STRIKE), ("||", SPOILER), ("*", ITALIC), ("_", ITALIC)];

fn url_end(s: &str) -> usize {
    let end = s.find(|c: char| c.is_whitespace() || c == '<' || c == '>').unwrap_or(s.len());
    // Don't swallow trailing punctuation.
    s[..end].trim_end_matches(['.', ',', ')', '!', '?', ':', ';', '\'', '"']).len()
}

fn parse_into(s: &str, fmt: u16, b: &mut Builder, resolve: Resolver) {
    let mut i = 0;
    let mut plain = String::new();
    let flush = |plain: &mut String, b: &mut Builder| {
        b.push(plain, fmt);
        plain.clear();
    };
    while i < s.len() {
        let rest = &s[i..];
        // Escapes
        if let Some(c) = rest.strip_prefix('\\').and_then(|r| r.chars().next()) {
            if "*_~|`\\<>[]#-".contains(c) {
                plain.push(c);
                i += 1 + c.len_utf8();
                continue;
            }
        }
        // Links
        if rest.starts_with("http://") || rest.starts_with("https://") {
            flush(&mut plain, b);
            let e = url_end(rest);
            let start = b.out.text.len();
            b.push(&rest[..e], fmt | LINK);
            b.out.links.push((start..b.out.text.len(), rest[..e].to_string()));
            i += e;
            continue;
        }
        if rest.starts_with('[') {
            if let Some(close) = rest.find("](") {
                if let Some(paren) = rest[close + 2..].find(')') {
                    let label = &rest[1..close];
                    let url = &rest[close + 2..close + 2 + paren];
                    if url.starts_with("http") && !label.is_empty() {
                        flush(&mut plain, b);
                        let start = b.out.text.len();
                        parse_into(label, fmt | LINK, b, resolve);
                        b.out.links.push((start..b.out.text.len(), url.to_string()));
                        i += close + 3 + paren;
                        continue;
                    }
                }
            }
        }
        // Mentions, channels, emoji, timestamps
        if rest.starts_with('<') {
            if let Some(end) = rest.find('>') {
                let parts: Vec<&str> = rest[1..end].split(':').collect();
                if parts.len() == 3 && (parts[0].is_empty() || parts[0] == "a") {
                    if let Ok(id) = parts[2].parse::<u64>() {
                        flush(&mut plain, b);
                        let start = b.out.text.len();
                        b.out.text.push(EMOJI_PLACEHOLDER);
                        b.out.emojis.push((start..b.out.text.len(), id, parts[0] == "a"));
                        i += end + 1;
                        continue;
                    }
                }
                if let Some((text, mention)) = resolve(&rest[1..end]) {
                    flush(&mut plain, b);
                    b.push(&text, if mention { fmt | MENTION } else { fmt });
                    i += end + 1;
                    continue;
                }
            }
        }
        // Formatting markers
        let mut matched = false;
        for (m, f) in MARKERS {
            if !rest.starts_with(m) {
                continue;
            }
            let inner_start = m.len();
            let Some(mut close) = rest[inner_start..].find(m) else { continue };
            if close == 0 {
                continue;
            }
            // In a run like `***`, the closing marker is the last one (`**x *y***`).
            let mc = m.as_bytes()[0];
            if m.bytes().all(|b| b == mc) {
                let bytes = rest[inner_start..].as_bytes();
                while bytes.get(close + m.len()) == Some(&mc) {
                    close += 1;
                }
            }
            // `_` only counts at word boundaries (snake_case stays plain).
            if m == "_" {
                let before = s[..i].chars().last();
                let after = rest[inner_start + close + 1..].chars().next();
                if before.is_some_and(|c| c.is_alphanumeric()) || after.is_some_and(|c| c.is_alphanumeric()) {
                    continue;
                }
            }
            flush(&mut plain, b);
            let inner = &rest[inner_start..inner_start + close];
            if f == CODE {
                b.push(inner, fmt | CODE);
            } else {
                parse_into(inner, fmt | f, b, resolve);
            }
            i += inner_start + close + m.len();
            matched = true;
            break;
        }
        if matched {
            continue;
        }
        let c = rest.chars().next().unwrap();
        plain.push(c);
        i += c.len_utf8();
    }
    flush(&mut plain, b);
}

pub fn inline(s: &str, resolve: Resolver) -> Inline {
    let mut b = Builder { out: Inline::default() };
    parse_into(s, 0, &mut b, resolve);
    b.out
}

fn heading(l: &str) -> Option<(u8, &str)> {
    for (p, n) in [("### ", 3), ("## ", 2), ("# ", 1)] {
        if let Some(t) = l.strip_prefix(p) {
            return Some((n, t));
        }
    }
    None
}

pub fn parse(content: &str, resolve: Resolver) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let flush_para = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph(inline(&para.join("\n"), resolve)));
            para.clear();
        }
    };
    let mut rest = content;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("```") {
            if let Some(end) = after.find("```") {
                flush_para(&mut para, &mut blocks);
                let body = &after[..end];
                let (lang, code) = match body.split_once('\n') {
                    Some((l, c)) if !l.contains(' ') => (l.to_string(), c),
                    _ => (String::new(), body),
                };
                blocks.push(Block::Code { lang, code: code.trim_end_matches('\n').to_string() });
                rest = after[end + 3..].strip_prefix('\n').unwrap_or(&after[end + 3..]);
                continue;
            }
        }
        let (line, next) = match rest.find('\n') {
            Some(n) => {
                // A code fence mid-line starts a new block.
                (&rest[..n], &rest[n + 1..])
            }
            None => (rest, ""),
        };
        if let Some(fence) = line.find("```").filter(|f| *f > 0) {
            para.push(&line[..fence]);
            rest = &rest[fence..];
            continue;
        }
        if let Some(q) = line.strip_prefix("> ").or_else(|| (line == ">").then_some("")) {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Quote(inline(q, resolve)));
        } else if let Some(t) = line.strip_prefix("-# ") {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Subtext(inline(t, resolve)));
        } else if let Some((n, t)) = heading(line) {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::Heading(n, inline(t, resolve)));
        } else if let Some(t) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            flush_para(&mut para, &mut blocks);
            blocks.push(Block::ListItem(inline(t, resolve)));
        } else {
            para.push(line);
        }
        rest = next;
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<(String, bool)> {
        None
    }

    #[test]
    fn nested_formatting() {
        let i = inline("a **bold *both*** `c*o*de` ~~x~~", &none);
        assert_eq!(i.text, "a bold both c*o*de x");
        assert!(i.spans.contains(&(2..7, BOLD)));
        assert!(i.spans.contains(&(7..11, BOLD | ITALIC)));
        assert!(i.spans.contains(&(12..18, CODE)));
        assert!(i.spans.contains(&(19..20, STRIKE)));
    }

    #[test]
    fn snake_case_is_not_italic() {
        let i = inline("my_var_name and _it_", &none);
        assert_eq!(i.text, "my_var_name and it");
        assert_eq!(i.spans, vec![(16..18, ITALIC)]);
    }

    #[test]
    fn links_and_masked_links() {
        let i = inline("see https://a.com/x. or [docs](https://b.dev)", &none);
        assert_eq!(i.text, "see https://a.com/x. or docs");
        assert_eq!(i.links[0], (4..19, "https://a.com/x".to_string()));
        assert_eq!(i.links[1].1, "https://b.dev");
    }

    #[test]
    fn mentions_use_resolver() {
        let r = |t: &str| (t == "@5").then(|| ("@ant".to_string(), true));
        let i = inline("hi <@5>!", &r);
        assert_eq!(i.text, "hi @ant!");
        assert_eq!(i.spans, vec![(3..7, MENTION)]);
    }

    #[test]
    fn blocks() {
        let b = parse("# Title\n> quoted\ntext\nmore\n```rs\nfn x() {}\n```\n-# small\n- item", &none);
        assert!(matches!(&b[0], Block::Heading(1, i) if i.text == "Title"));
        assert!(matches!(&b[1], Block::Quote(i) if i.text == "quoted"));
        assert!(matches!(&b[2], Block::Paragraph(i) if i.text == "text\nmore"));
        assert!(matches!(&b[3], Block::Code { lang, code } if lang == "rs" && code == "fn x() {}"));
        assert!(matches!(&b[4], Block::Subtext(i) if i.text == "small"));
        assert!(matches!(&b[5], Block::ListItem(i) if i.text == "item"));
    }

    #[test]
    fn custom_emoji_placeholders() {
        let i = inline("hi <:wave:42> there", &none);
        assert_eq!(i.text, format!("hi {EMOJI_PLACEHOLDER} there"));
        assert_eq!(i.emojis[0].1, 42);
    }

    #[test]
    fn escapes() {
        assert_eq!(inline(r"\*not italic\*", &none).text, "*not italic*");
    }
}
