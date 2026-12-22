//! iCalendar (RFC 5545) as text: read into components and their properties, and written back. What the values mean
//! (times, rules) is read by `values`, `zone` and `rule`, what an event is, by `events`.
//!
//! Read as a calendar's file comes: lines folded anywhere (a fold may fall inside a character of several bytes, so
//! lines are joined as bytes before they are read as UTF-8), ended by CRLF or LF alone, names in any case.

use std::fmt::Write as _;

/// A component (`VCALENDAR`, `VEVENT`, `VTIMEZONE`, `STANDARD`…): its properties in their order, and the components
/// within it.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Component {
    pub name: String,
    pub properties: Vec<Property>,
    pub components: Vec<Component>,
}

/// A property: its name (upper case), its parameters (names upper case, each with its values, unquoted), its value as
/// written (escapes and all: see `text`).
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Property {
    pub name: String,
    pub parameters: Vec<(String, Vec<String>)>,
    pub value: String,
}

impl Property {
    /// The first value of its parameter `name` (upper case).
    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters.iter().find(|(n, _)| n == name).and_then(|(_, values)| values.first()).map(String::as_str)
    }

    /// Its value read as TEXT (RFC 5545 3.3.11): `\n` a new line, `\,` `\,` `\\` themselves.
    pub fn text(&self) -> String {
        text(&self.value)
    }
}

impl Component {
    /// Its first property `name` (upper case).
    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|property| property.name == name)
    }

    /// All of its properties `name` (upper case).
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Property> + 'a {
        self.properties.iter().filter(move |property| property.name == name)
    }

    /// Its first property `name` read as TEXT (see `Property::text`).
    pub fn text(&self, name: &str) -> Option<String> {
        self.property(name).map(Property::text)
    }

    /// Its components named `name` (upper case), each within those within it too.
    pub fn each<'a>(&'a self, name: &'a str, found: &mut Vec<&'a Component>) {
        for component in &self.components {
            if component.name == name {
                found.push(component);
            }
            component.each(name, found);
        }
    }
}

/// What reading a calendar's text found wrong with it.
#[derive(Clone, PartialEq, Debug)]
pub enum Wrong {
    /// A line with no `:` between its name and value (its number, from 1, counted in unfolded lines).
    Line(usize),
    /// An `END` with no `BEGIN` of that name open.
    End(usize),
    /// Components begun and not ended by the end of the text.
    Open,
    /// No component at all.
    Empty,
    /// A `BEGIN` within more components than `DEEPEST` (its line's number, as for `Line`).
    Deep(usize),
}

/// The most components one may be within as it is read. (iCalendar nests four at most, an alarm or a place in an
/// event in a calendar, a part of a time zone in it. What is read is walked, written and let go of component within
/// component, so a text nesting them without end is refused as it is read, never taken in.)
pub const DEEPEST: usize = 64;

/// The components of `bytes`, a calendar's text (usually one `VCALENDAR`, a file may hold several).
pub fn read(bytes: &[u8]) -> Result<Vec<Component>, Wrong> {
    let mut done: Vec<Component> = Vec::new();
    let mut open: Vec<Component> = Vec::new();
    for (n, line) in unfolded(bytes).into_iter().enumerate() {
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            continue;
        }
        let property = content_line(line).ok_or(Wrong::Line(n + 1))?;
        match property.name.as_str() {
            "BEGIN" if open.len() >= DEEPEST => return Err(Wrong::Deep(n + 1)),
            "BEGIN" => open.push(Component { name: property.value.trim().to_ascii_uppercase(), ..Component::default() }),
            "END" => {
                let name = property.value.trim().to_ascii_uppercase();
                let Some(component) = open.pop().filter(|component| component.name == name) else { return Err(Wrong::End(n + 1)) };
                match open.last_mut() {
                    Some(parent) => parent.components.push(component),
                    None => done.push(component),
                }
            }
            _ => match open.last_mut() {
                Some(component) => component.properties.push(property),
                // A property outside any component: not iCalendar, but nothing is lost by passing it by.
                None => {}
            },
        }
    }
    if !open.is_empty() {
        return Err(Wrong::Open);
    }
    if done.is_empty() {
        return Err(Wrong::Empty);
    }
    Ok(done)
}

/// The lines of `bytes` unfolded (RFC 5545 3.1): a line begun by a space or a tab goes on the one before it, without
/// that space. As bytes: a fold may fall within a character.
fn unfolded(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    for raw in bytes.split(|&b| b == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        match raw.first() {
            Some(b' ' | b'\t') if !lines.is_empty() => lines.last_mut().unwrap().extend_from_slice(&raw[1..]),
            _ => lines.push(raw.to_vec()),
        }
    }
    lines
}

/// One unfolded content line: `name *("," param) ":" value`, a parameter's values quoted where they hold `:,,`
/// (RFC 6868's `^n` `^^` `^'` in them read too).
fn content_line(line: &str) -> Option<Property> {
    let mut chars = line.char_indices().peekable();
    let mut name = String::new();
    while let Some(&(_, c)) = chars.peek() {
        if c == ';' || c == ':' {
            break;
        }
        name.push(c);
        chars.next();
    }
    if name.trim().is_empty() {
        return None;
    }
    let mut parameters = Vec::new();
    loop {
        let (at, c) = chars.next()?;
        if c == ':' {
            return Some(Property { name: name.trim().to_ascii_uppercase(), parameters, value: line[at + 1..].to_string() });
        }
        // c == ',': a parameter, `name=value *("," value)`.
        let mut key = String::new();
        while let Some(&(_, c)) = chars.peek() {
            if c == '=' || c == ';' || c == ':' {
                break;
            }
            key.push(c);
            chars.next();
        }
        let mut values = Vec::new();
        if chars.peek().map(|&(_, c)| c) == Some('=') {
            chars.next();
            loop {
                let mut value = String::new();
                if chars.peek().map(|&(_, c)| c) == Some('"') {
                    chars.next();
                    loop {
                        let (_, c) = chars.next()?;
                        if c == '"' {
                            break;
                        }
                        value.push(c);
                    }
                } else {
                    while let Some(&(_, c)) = chars.peek() {
                        if c == ',' || c == ';' || c == ':' {
                            break;
                        }
                        value.push(c);
                        chars.next();
                    }
                }
                values.push(caret_read(&value));
                if chars.peek().map(|&(_, c)| c) == Some(',') {
                    chars.next();
                    continue;
                }
                break;
            }
        }
        parameters.push((key.trim().to_ascii_uppercase(), values));
    }
}

/// A parameter value's RFC 6868 escapes read: `^n` a new line, `^'` a double quote, `^^` a caret.
fn caret_read(value: &str) -> String {
    if !value.contains('^') {
        return value.to_string();
    }
    let mut read = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '^' {
            read.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => read.push('\n'),
            Some('\'') => read.push('"'),
            Some('^') => read.push('^'),
            Some(other) => {
                read.push('^');
                read.push(other);
            }
            None => read.push('^'),
        }
    }
    read
}

/// TEXT as written read (RFC 5545 3.3.11).
pub fn text(value: &str) -> String {
    let mut read = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            read.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => read.push('\n'),
            Some(other) => read.push(other),
            None => read.push('\\'),
        }
    }
    read
}

/// `value` written as TEXT (the reverse of `text`).
pub fn text_written(value: &str) -> String {
    let mut written = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => written.push_str("\\\\"),
            ';' => written.push_str("\\;"),
            ',' => written.push_str("\\,"),
            '\n' => written.push_str("\\n"),
            '\r' => {}
            c => written.push(c),
        }
    }
    written
}

/// `components` written as iCalendar: CRLF line ends, lines folded at 75 bytes (never within a character).
pub fn written(components: &[Component]) -> String {
    let mut out = String::new();
    for component in components {
        write_component(&mut out, component);
    }
    out
}

fn write_component(out: &mut String, component: &Component) {
    folded(out, &format!("BEGIN:{}", component.name));
    for property in &component.properties {
        folded(out, &line(property));
    }
    for inner in &component.components {
        write_component(out, inner);
    }
    folded(out, &format!("END:{}", component.name));
}

/// `property` written as its line (not folded): its name, its parameters, its value.
pub fn line(property: &Property) -> String {
    let mut line = property.name.clone();
    for (name, values) in &property.parameters {
        let _ = write!(line, ";{name}=");
        for (n, value) in values.iter().enumerate() {
            if n > 0 {
                line.push(',');
            }
            let value = value.replace('^', "^^").replace('\n', "^n").replace('"', "^'");
            if value.contains([':', ';', ',']) {
                let _ = write!(line, "\"{value}\"");
            } else {
                line.push_str(&value);
            }
        }
    }
    line.push(':');
    line.push_str(&property.value);
    line
}

/// `line` written folded: at most 75 bytes a line, a continuation begun by a space.
fn folded(out: &mut String, line: &str) {
    let mut room = 75;
    let mut used = 0;
    for c in line.chars() {
        if used + c.len_utf8() > room {
            out.push_str("\r\n ");
            used = 0;
            room = 74;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_is_read_into_its_components() {
        let text = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1@x\r\nSUMMARY:Team\\, weekly\\nnotes\r\nDTSTART;TZID=Asia/Shanghai:20261201T150000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let read = read(text).unwrap();
        assert_eq!(read.len(), 1);
        let event = &read[0].components[0];
        assert_eq!(event.name, "VEVENT");
        assert_eq!(event.text("SUMMARY").unwrap(), "Team, weekly\nnotes");
        assert_eq!(event.property("DTSTART").unwrap().parameter("TZID"), Some("Asia/Shanghai"));
        assert_eq!(event.property("DTSTART").unwrap().value, "20261201T150000");
    }

    #[test]
    fn a_line_folded_within_a_character_is_read_whole() {
        // "会议" folded between the bytes of 议 (E8 AE AE), LF alone as the line end, names in lower case.
        let mut text = b"begin:vcalendar\nbegin:vevent\nsummary:\xe4\xbc\x9a\xe8\xae".to_vec();
        text.extend_from_slice(b"\n \xae\nend:vevent\nend:vcalendar");
        let read = read(&text).unwrap();
        assert_eq!(read[0].components[0].text("SUMMARY").unwrap(), "会议");
    }

    #[test]
    fn quoted_parameters_keep_what_would_end_them() {
        let property = content_line(r#"ATTENDEE;CN="Li, Wei";DELEGATED-TO="mailto:a@x","mailto:b@x";X-NOTE=a^'b^nc:mailto:li@x"#).unwrap();
        assert_eq!(property.parameter("CN"), Some("Li, Wei"));
        assert_eq!(property.parameters[1].1, vec!["mailto:a@x".to_string(), "mailto:b@x".to_string()]);
        assert_eq!(property.parameter("X-NOTE"), Some("a\"b\nc"));
        assert_eq!(property.value, "mailto:li@x");
    }

    #[test]
    fn what_is_wrong_is_told() {
        assert_eq!(read(b"BEGIN:VCALENDAR\r\nno colon here\r\nEND:VCALENDAR"), Err(Wrong::Line(2)));
        assert_eq!(read(b"BEGIN:VCALENDAR\r\nEND:VEVENT"), Err(Wrong::End(2)));
        assert_eq!(read(b"BEGIN:VCALENDAR\r\n"), Err(Wrong::Open));
        assert_eq!(read(b"\r\n"), Err(Wrong::Empty));
        // (Components nested without end, as a calendar's answer of a few megabytes may nest them: refused at the line
        // that goes too deep, those as deep as may be read.)
        let nested = |deep: usize| "BEGIN:VCALENDAR\r\n".repeat(deep) + &"END:VCALENDAR\r\n".repeat(deep);
        assert_eq!(read(nested(1 << 20).as_bytes()), Err(Wrong::Deep(DEEPEST + 1)));
        assert_eq!(read(nested(DEEPEST).as_bytes()).map(|read| read.len()), Ok(1));
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let long = "长".repeat(40) + "; and, \\ more\nlines";
        let calendar = Component {
            name: "VCALENDAR".into(),
            properties: vec![Property { name: "VERSION".into(), parameters: vec![], value: "2.0".into() }],
            components: vec![Component {
                name: "VEVENT".into(),
                properties: vec![
                    Property { name: "SUMMARY".into(), parameters: vec![], value: text_written(&long) },
                    Property { name: "X-WHO".into(), parameters: vec![("CN".into(), vec!["Li, \"Wei\"".into()])], value: "x".into() },
                ],
                components: vec![],
            }],
        };
        let written = written(std::slice::from_ref(&calendar));
        assert!(written.split("\r\n").all(|line| line.len() <= 75));
        let read = read(written.as_bytes()).unwrap();
        assert_eq!(read[0], calendar);
        assert_eq!(read[0].components[0].text("SUMMARY").unwrap(), long);
    }
}
