//! A small lazy JSON reader.
//!
//! Hook payloads can carry megabytes of tool output that the island never
//! looks at, so nothing is parsed into a tree. Values are found by skipping
//! over the text in place, and only the strings actually asked for are decoded.

/// A slice of text holding one JSON value.
#[derive(Clone, Copy)]
pub struct Json<'a>(&'a [u8]);

impl<'a> Json<'a> {
    /// The first value in `text`. Anything unreadable behaves like an empty
    /// document: every lookup on it returns `None`.
    pub fn new(text: &'a [u8]) -> Json<'a> {
        let start = skip_space(text, 0);
        match skip_value(text, start) {
            Some(end) => Json(&text[start..end]),
            None => Json(&[]),
        }
    }

    /// The members of an object, in order. Empty for anything else.
    pub fn members(self) -> Members<'a> {
        let is_object = self.0.first() == Some(&b'{');
        Members { text: if is_object { self.0 } else { &[] }, at: 1 }
    }

    pub fn get(self, key: &str) -> Option<Json<'a>> {
        self.members().find(|(name, _)| name == key).map(|(_, value)| value)
    }

    /// The elements of an array, in order. Empty for anything else.
    pub fn items(self) -> impl Iterator<Item = Json<'a>> {
        let text = if self.0.first() == Some(&b'[') { self.0 } else { &[] };
        let mut at = 1;
        std::iter::from_fn(move || {
            let mut start = skip_space(text, at);
            if text.get(start) == Some(&b',') {
                start = skip_space(text, start + 1);
            }
            // At the closing bracket there is no value, now or later.
            let end = skip_value(text, start).filter(|_| text[start] != b']')?;
            at = end;
            Some(Json(&text[start..end]))
        })
    }

    /// The first element of an array.
    pub fn first(self) -> Option<Json<'a>> {
        self.items().next()
    }

    pub fn as_string(self) -> Option<String> {
        if self.0.first() != Some(&b'"') {
            return None;
        }
        decode_string(self.0)
    }

    pub fn as_bool(self) -> Option<bool> {
        match self.0 {
            b"true" => Some(true),
            b"false" => Some(false),
            _ => None,
        }
    }

    pub fn as_f64(self) -> Option<f64> {
        let first = *self.0.first()?;
        if first != b'-' && !first.is_ascii_digit() {
            return None;
        }
        std::str::from_utf8(self.0).ok()?.parse().ok()
    }
}

pub struct Members<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Iterator for Members<'a> {
    type Item = (String, Json<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let member = self.read();
        if member.is_none() {
            self.at = self.text.len(); // the end, or malformed: stop for good
        }
        member
    }
}

impl<'a> Members<'a> {
    fn read(&mut self) -> Option<(String, Json<'a>)> {
        let text = self.text;
        let mut at = skip_space(text, self.at);
        if text.get(at) == Some(&b',') {
            at = skip_space(text, at + 1);
        }
        if text.get(at) != Some(&b'"') {
            return None;
        }
        let key_end = skip_string(text, at)?;
        let key = decode_string(&text[at..key_end])?;
        at = skip_space(text, key_end);
        if text.get(at) != Some(&b':') {
            return None;
        }
        at = skip_space(text, at + 1);
        let end = skip_value(text, at)?;
        self.at = end;
        Some((key, Json(&text[at..end])))
    }
}

fn skip_space(text: &[u8], mut at: usize) -> usize {
    while matches!(text.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
}

/// The index just past the string whose opening quote is at `at`.
fn skip_string(text: &[u8], mut at: usize) -> Option<usize> {
    at += 1;
    while at < text.len() {
        match text[at] {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
    None
}

/// The index just past the value that starts at `at`.
fn skip_value(text: &[u8], mut at: usize) -> Option<usize> {
    match *text.get(at)? {
        b'"' => skip_string(text, at),
        b'{' | b'[' => {
            // Brackets inside strings don't count, so strings are stepped over whole.
            let mut depth = 0usize;
            while at < text.len() {
                match text[at] {
                    b'"' => {
                        at = skip_string(text, at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            None
        }
        _ => {
            let start = at;
            while at < text.len() && !matches!(text[at], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                at += 1;
            }
            (at > start).then_some(at)
        }
    }
}

/// Decodes a string, given with its surrounding quotes.
fn decode_string(quoted: &[u8]) -> Option<String> {
    let inner = quoted.get(1..quoted.len().checked_sub(1)?)?;
    if !inner.contains(&b'\\') {
        return Some(String::from_utf8_lossy(inner).into_owned());
    }

    let mut out = Vec::with_capacity(inner.len());
    let mut at = 0;
    while at < inner.len() {
        if inner[at] != b'\\' {
            out.push(inner[at]);
            at += 1;
            continue;
        }
        let escape = *inner.get(at + 1)?;
        at += 2;
        match escape {
            b'"' | b'\\' | b'/' => out.push(escape),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0C),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'u' => {
                let mut code = hex4(inner, at)?;
                at += 4;
                // Characters outside the basic plane come as a surrogate pair.
                if (0xD800..0xDC00).contains(&code) && inner.get(at..at + 2) == Some(&b"\\u"[..]) {
                    if let Some(low) = hex4(inner, at + 2).filter(|low| (0xDC00..0xE000).contains(low)) {
                        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                        at += 6;
                    }
                }
                let character = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
            }
            _ => return None,
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn hex4(text: &[u8], at: usize) -> Option<u32> {
    let digits = std::str::from_utf8(text.get(at..at + 4)?).ok()?;
    u32::from_str_radix(digits, 16).ok()
}

/// `text` as a JSON string literal, quotes included.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(json: Json, key: &str) -> Option<String> {
        json.get(key).and_then(Json::as_string)
    }

    #[test]
    fn reads_members_past_values_it_skips() {
        let text = br#"  {"a": {"deep": [1, {"x": "}]\""}], "n": null}, "b" : "found", "c": 12.5, "d": true}  "#;
        let json = Json::new(text);
        assert_eq!(string(json, "b").as_deref(), Some("found"));
        assert_eq!(json.get("c").and_then(Json::as_f64), Some(12.5));
        assert_eq!(json.get("d").and_then(Json::as_bool), Some(true));
        assert!(json.get("missing").is_none());
        let keys: Vec<String> = json.members().map(|(key, _)| key).collect();
        assert_eq!(keys, ["a", "b", "c", "d"]);
    }

    #[test]
    fn reaches_into_nested_values() {
        let text = br#"{"message": {"content": [{"type": "text", "text": "hello"}, {"type": "x"}]}}"#;
        let first = Json::new(text).get("message").unwrap().get("content").unwrap().first().unwrap();
        assert_eq!(string(first, "text").as_deref(), Some("hello"));
        assert!(Json::new(b"[]").first().is_none());
        let items = |text: &'static str| Json::new(text.as_bytes()).items().map(|item| item.0).collect::<Vec<_>>();
        assert_eq!(items(r#"[ {"a": "],"} , 2,[3, 4] ]"#), [&br#"{"a": "],"}"#[..], b"2", b"[3, 4]"]);
        assert!(items("[ ]").is_empty() && items("[").is_empty() && items("7").is_empty());
        assert!(Json::new(br#"{"a": 1}"#).first().is_none());
    }

    #[test]
    fn decodes_escapes() {
        // An escaped e-acute, an escaped surrogate pair, and unescaped UTF-8.
        let text = r#"{"s": "line\nbreak \"quoted\" back\\slash \u00e9 \ud83d\ude00 tab\t", "plain": "café"}"#;
        let json = Json::new(text.as_bytes());
        assert_eq!(
            string(json, "s").as_deref(),
            Some("line\nbreak \"quoted\" back\\slash \u{e9} \u{1F600} tab\t")
        );
        assert_eq!(string(json, "plain").as_deref(), Some("café"));
    }

    #[test]
    fn only_strings_are_strings() {
        let json = Json::new(br#"{"n": 5, "o": {"a": "b"}, "s": "5"}"#);
        assert!(string(json, "n").is_none());
        assert!(string(json, "o").is_none());
        assert_eq!(string(json, "s").as_deref(), Some("5"));
        assert!(json.get("s").and_then(Json::as_f64).is_none());
    }

    #[test]
    fn unreadable_input_is_empty() {
        for text in [&b""[..], b"   ", b"{\"a\": \"unterminated", b"{\"a\": [1, 2", b"nonsense"] {
            assert!(Json::new(text).get("a").is_none(), "{:?}", String::from_utf8_lossy(text));
        }
        // A broken member ends the listing instead of looping or panicking.
        assert_eq!(Json::new(br#"{"a": 1, "b" 2, "c": 3}"#).members().count(), 1);
        assert_eq!(Json::new(br#"{"a": "\q"}"#).members().count(), 1);
        assert!(string(Json::new(br#"{"a": "\q"}"#), "a").is_none());
    }

    #[test]
    fn quote_round_trips() {
        for text in ["plain", "with \"quotes\" and \\", "new\nline\ttab\r", "\u{1}control", "üñí 😀", ""] {
            let quoted = quote(text);
            assert_eq!(Json::new(quoted.as_bytes()).as_string().as_deref(), Some(text));
        }
    }
}
