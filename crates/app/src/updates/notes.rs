//! The Markdown used in release notes.

#[derive(Debug, PartialEq)]
pub(super) struct Block {
    pub kind: Kind,
    pub spans: Vec<Span>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Kind {
    Heading,
    Paragraph,
    Item { marker: String, nested: bool },
    Code,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

pub(super) fn parse(markdown: &str) -> Vec<Block> {
    let mut notes = markdown.to_owned();
    while let Some(start) = notes.find("<!--")
        && let Some(end) = notes[start..].find("-->")
    {
        notes.replace_range(start..start + end + 3, "");
    }

    let mut blocks = Vec::new();
    let mut continuation = false;
    let mut lines = notes.lines();
    'blocks: while let Some(raw) = lines.next() {
        let line = raw.trim();
        if line.is_empty() {
            continuation = false;
            continue;
        }
        if line.starts_with("```") {
            let mut rest = lines.clone();
            let mut code = Vec::new();
            for row in rest.by_ref() {
                if row.trim() == "```" {
                    blocks.push(Block {
                        kind: Kind::Code,
                        spans: vec![Span {
                            text: code.join("\n"),
                            code: true,
                            ..Span::default()
                        }],
                    });
                    continuation = false;
                    lines = rest;
                    continue 'blocks;
                }
                code.push(row);
            }
        }
        let title = line.trim_start_matches('#');
        let (mut kind, body) = if (1..=3).contains(&(line.len() - title.len()))
            && title.starts_with(char::is_whitespace)
        {
            (
                Kind::Heading,
                title
                    .trim()
                    .rsplit_once(' ')
                    .filter(|(_, end)| end.chars().all(|c| c == '#'))
                    .map_or(title.trim(), |(text, _)| text.trim_end()),
            )
        } else if let Some((marker, body)) = item(line) {
            (
                Kind::Item {
                    marker: marker.into(),
                    nested: raw.starts_with(char::is_whitespace),
                },
                body,
            )
        } else {
            (Kind::Paragraph, line)
        };
        let mut spans = Vec::new();
        inline(body, Span::default(), &mut spans);
        if spans.is_empty() {
            continue;
        }
        if kind == Kind::Paragraph && spans.iter().all(|s| s.bold) {
            kind = Kind::Heading;
        }
        if continuation
            && kind == Kind::Paragraph
            && let Some(previous) = blocks.last_mut()
        {
            previous.spans.push(Span {
                text: " ".into(),
                ..Span::default()
            });
            previous.spans.extend(spans);
            continue;
        }
        continuation = kind == Kind::Paragraph;
        blocks.push(Block { kind, spans });
    }
    blocks
}

fn item(line: &str) -> Option<(&str, &str)> {
    let (prefix, body) = line.split_once(char::is_whitespace)?;
    let marker = match prefix {
        "-" | "*" | "+" => "•",
        _ => {
            let number = prefix.strip_suffix('.')?;
            if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            prefix
        }
    };
    Some((marker, body.trim_start()))
}

fn inline(mut line: &str, mut span: Span, out: &mut Vec<Span>) {
    while let Some(c) = line.chars().next() {
        let rest = &line[c.len_utf8()..];
        if c == '<'
            && let Some((tag, after)) = rest.split_once('>')
        {
            let name = tag
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if !tag.starts_with(char::is_whitespace)
                && name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                line = after;
                continue;
            }
        }
        if matches!(c, '*' | '_' | '[' | '`')
            && let Some((body, after, mut style)) = marked(line, &span)
        {
            if !span.text.is_empty() {
                let text = std::mem::take(&mut span.text);
                out.push(Span {
                    text,
                    ..span.clone()
                });
            }
            if style.code {
                style.text = body.into();
                out.push(style);
            } else {
                inline(body, style, out);
            }
            line = after;
        } else {
            span.text.push(c);
            line = rest;
        }
    }
    if !span.text.is_empty() {
        out.push(span);
    }
}

fn marked<'a>(line: &'a str, span: &Span) -> Option<(&'a str, &'a str, Span)> {
    let mut style = Span {
        bold: span.bold,
        italic: span.italic,
        link: span.link.clone(),
        ..Span::default()
    };
    let c = line.chars().next()?;
    let (body, after) = match c {
        '`' => {
            style.code = true;
            line[1..].split_once('`')?
        }
        '[' if span.link.is_none() && !span.text.ends_with('!') => {
            let (body, url) = line[1..].split_once("](")?;
            let (url, after) = url.split_once(')')?;
            if body.contains(['[', ']']) || url.is_empty() {
                return None;
            }
            style.link = Some(url.to_owned());
            (body, after)
        }
        '*' | '_' if !span.text.ends_with(char::is_alphanumeric) && !span.text.ends_with(c) => {
            let bold = line[1..].starts_with(c);
            if bold && span.bold || !bold && span.italic {
                return None;
            }
            style.bold |= bold;
            style.italic |= !bold;
            let mark = &line[..if bold { 2 } else { 1 }];
            let rest = &line[mark.len()..];
            if rest.starts_with(char::is_whitespace) || rest.starts_with(c) {
                return None;
            }
            let (i, _) = rest.match_indices(mark).find(|(i, _)| {
                !rest[..*i].ends_with(char::is_whitespace)
                    && !rest[i + mark.len()..].starts_with(char::is_alphanumeric)
            })?;
            (&rest[..i], &rest[i + mark.len()..])
        }
        _ => return None,
    };
    (!body.is_empty()).then_some((body, after, style))
}
