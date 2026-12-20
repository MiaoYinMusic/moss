//! The part of a GitHub release that fits in a dialog or notice.

pub(super) fn preview(markdown: &str, limit: usize) -> (String, bool) {
    let mut notes = markdown.to_owned();
    while let Some(start) = notes.find("<!--") {
        let end = notes[start..]
            .find("-->")
            .map_or(notes.len(), |i| start + i + 3);
        notes.replace_range(start..end, "");
    }

    let mut text = String::new();
    let mut remaining = limit;
    let mut last_body = 0;
    let mut blank = false;
    for line in notes.lines().map(str::trim) {
        let (plain, heading) = plain_line(line);
        let line = plain.trim();
        if line.is_empty() {
            blank = true;
            continue;
        }
        let separator = if text.is_empty() {
            ""
        } else if blank {
            "\n\n"
        } else {
            "\n"
        };
        let chars = line.chars().count();
        let length = separator.len() + chars;
        if length > remaining {
            if last_body == 0 && chars > limit {
                let mut start: String = line.chars().take(limit).collect();
                if let Some(space) = start.rfind(' ').filter(|&i| &start[..i] != "•") {
                    start.truncate(space);
                } else {
                    start.pop();
                }
                start.push('…');
                return (start, true);
            }
            text.truncate(last_body);
            return (text, true);
        }
        text.push_str(separator);
        text.push_str(line);
        remaining -= length;
        blank = false;
        if !heading {
            last_body = text.len();
        }
    }
    (text, false)
}

fn plain_line(line: &str) -> (String, bool) {
    let title = line.trim_start_matches('#');
    if title.starts_with(char::is_whitespace) {
        return (inline(title.trim_end_matches('#').trim()), true);
    }
    for bullet in ["- ", "* ", "+ "] {
        if let Some(item) = line.strip_prefix(bullet) {
            return (format!("• {}", inline(item.trim_start())), false);
        }
    }
    // Releases also use a line in bold as a heading.
    let heading = ["**", "__"]
        .iter()
        .any(|mark| line.starts_with(mark) && line.ends_with(mark));
    (inline(line), heading)
}

fn inline(mut line: &str) -> String {
    let mut text = String::new();
    while let Some(c) = line.chars().next() {
        let rest = &line[c.len_utf8()..];
        if c == '<'
            && rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            && let Some((_, after)) = rest.split_once('>')
        {
            line = after;
            continue;
        }
        if c == '['
            && let Some((label, url)) = rest.split_once("](")
            && let Some((_, after)) = url.split_once(')')
        {
            text.push_str(&inline(label));
            line = after;
            continue;
        }
        if c == '`'
            && let Some((code, after)) = rest.split_once('`')
        {
            text.push_str(code);
            line = after;
            continue;
        }
        if matches!(c, '*' | '_') && !text.ends_with(char::is_alphanumeric) {
            let mark = &line[..if rest.starts_with(c) { 2 } else { 1 }];
            let body = &line[mark.len()..];
            if !body.starts_with(char::is_whitespace)
                && let Some((i, _)) = body.match_indices(mark).find(|(i, _)| {
                    !body[..*i].ends_with(char::is_whitespace)
                        && !body[i + mark.len()..].starts_with(char::is_alphanumeric)
                })
            {
                text.push_str(&inline(&body[..i]));
                line = &body[i + mark.len()..];
                continue;
            }
        }
        text.push(c);
        line = rest;
    }
    text
}
