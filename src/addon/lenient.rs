//! Forgiving deserialisers.
//!
//! Add-ons are written by many people, and fields arrive as `null`, as numbers or not at
//! all. One odd field must not cost the user a whole catalog, so everything optional goes
//! through here.

use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;

/// The default for anything that does not fit, `null` included.
pub fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// A list that drops entries it cannot read instead of failing as a whole.
pub fn list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

/// Text, or a number written out. Blank text counts as missing.
pub fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(text_from(Value::deserialize(deserializer)?))
}

/// A list of texts, or a single text with commas in it.
pub fn texts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items.into_iter().filter_map(text_from).collect(),
        Value::String(joined) => unescaped(&joined)
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    })
}

/// A number, also when it is written as text.
pub fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "seasons and sizes are whole"
        )]
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|n| n as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

fn text_from(value: Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| unescaped(trimmed))
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Some add-ons send text the way it stands in a web page, such as `O&apos;Dea`.
fn unescaped(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        plain.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(';').unwrap_or_default();
        if let Some(letter) = rest.get(1..end).and_then(entity) {
            plain.push(letter);
            rest = &rest[end + 1..];
        } else {
            plain.push('&');
            rest = &rest[1..];
        }
    }
    plain.push_str(rest);
    plain
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?).filter(|letter| !letter.is_control())?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_web_pages_reads_well() {
        assert_eq!(unescaped("Judith O&apos;Dea"), "Judith O'Dea");
        assert_eq!(unescaped("Fast &amp; Furious"), "Fast & Furious");
        assert_eq!(unescaped("It&#39;s &#x201C;x&#x201D;"), "It's “x”");
        assert_eq!(unescaped("&amp;lt;"), "&lt;", "only once");
        for plain in [
            "Tom & Jerry; again",
            "AT&T",
            "&",
            "&;",
            "a &unknown; b",
            "&#0;",
            "é&ü;",
        ] {
            assert_eq!(unescaped(plain), plain);
        }
    }
}
