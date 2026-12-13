//! `scanSparqlQuery` (packages/ontology/src/local-query/scan.ts): a lexical scan for the query form, `SERVICE`, and
//! whether the outermost query orders its solutions. It walks UTF-16 code units, as the JavaScript does, so an astral
//! character is two units that are neither letters nor name characters.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Select,
    Ask,
    Construct,
    Describe,
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SparqlScan {
    pub form: Option<Form>,
    pub service: bool,
    pub ordered: bool,
}

fn form_of(word: &str) -> Option<Form> {
    Some(match word {
        "SELECT" => Form::Select,
        "ASK" => Form::Ask,
        "CONSTRUCT" => Form::Construct,
        "DESCRIBE" => Form::Describe,
        "INSERT" | "DELETE" | "LOAD" | "CLEAR" | "CREATE" | "DROP" | "COPY" | "MOVE" | "ADD"
        | "WITH" => Form::Update,
        _ => return None,
    })
}

static NAME_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}_]$").unwrap());
static NAME_CHARACTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\p{L}\p{N}_\-\u{00B7}\u{0300}-\u{036F}\u{203F}-\u{2040}]$").unwrap()
});

/// One UTF-16 unit as JavaScript's `/u` regex sees a one-unit string: a lone surrogate matches no class.
fn unit_char(unit: u16) -> Option<char> {
    char::from_u32(u32::from(unit))
}

fn matches(regex: &Regex, unit: u16) -> bool {
    unit_char(unit).is_some_and(|character| {
        let mut buffer = [0; 4];
        regex.is_match(character.encode_utf8(&mut buffer))
    })
}

fn is_name_start(unit: u16) -> bool {
    matches(&NAME_START, unit)
}

fn is_name_character(unit: u16) -> bool {
    matches(&NAME_CHARACTER, unit)
}

/// JavaScript's `\s`.
pub fn is_js_space(unit: u16) -> bool {
    matches!(
        unit,
        0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}

const fn unit(character: char) -> u16 {
    character as u16
}

fn starts_with(text: &[u16], at: usize, pattern: &[u16]) -> bool {
    text.len() >= at + pattern.len() && &text[at..at + pattern.len()] == pattern
}

fn iri_end(text: &[u16], start: usize) -> Option<usize> {
    for (index, &character) in text.iter().enumerate().skip(start + 1) {
        if character == unit('>') {
            return Some(index + 1);
        }
        if character <= unit(' ')
            || "<\"{}|^`\\"
                .encode_utf16()
                .any(|forbidden| forbidden == character)
        {
            return None;
        }
    }
    None
}

fn string_end(text: &[u16], start: usize) -> usize {
    let quote = text[start];
    let triple = [quote, quote, quote];
    let long = starts_with(text, start, &triple);
    let close: &[u16] = if long { &triple } else { &triple[..1] };
    let mut index = start + if long { 3 } else { 1 };
    while index < text.len() {
        let character = text[index];
        if character == unit('\\') {
            index += 1;
        } else if starts_with(text, index, close) {
            return index + close.len();
        } else if !long && (character == unit('\n') || character == unit('\r')) {
            return index;
        }
        index += 1;
    }
    text.len()
}

fn local_end(text: &[u16], start: usize) -> usize {
    let mut index = start;
    while index < text.len() {
        let character = text[index];
        if character == unit('\\') {
            index += 2;
        } else if character == unit('%') {
            index += 3;
        } else if is_name_character(character) || character == unit(':') {
            index += 1;
        } else if character == unit('.')
            && index + 1 < text.len()
            && is_name_character(text[index + 1])
        {
            index += 1;
        } else {
            break;
        }
    }
    index
}

pub fn scan_sparql_query(text: &str) -> SparqlScan {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut form = None;
    let mut service = false;
    let mut ordered = false;
    let mut depth = 0usize;
    let mut previous_word: Option<String> = None;
    let mut index = 0;
    while index < text.len() {
        let character = text[index];
        if character == unit('#') {
            while index < text.len() && text[index] != unit('\n') && text[index] != unit('\r') {
                index += 1;
            }
            continue;
        }
        if character == unit('"') || character == unit('\'') {
            index = string_end(&text, index);
            previous_word = None;
            continue;
        }
        if character == unit('<') {
            index = iri_end(&text, index).unwrap_or(index + 1);
            previous_word = None;
            continue;
        }
        if character == unit('{') {
            depth += 1;
            index += 1;
            previous_word = None;
            continue;
        }
        if character == unit('}') {
            depth = depth.saturating_sub(1);
            index += 1;
            previous_word = None;
            continue;
        }
        if (character == unit('?') || character == unit('$') || character == unit('@'))
            && index + 1 < text.len()
        {
            let mut end = index + 1;
            while end < text.len() && (is_name_character(text[end]) || text[end] == unit('-')) {
                end += 1;
            }
            index = end.max(index + 1);
            previous_word = None;
            continue;
        }
        if character == unit('_') && text.get(index + 1) == Some(&unit(':')) {
            index = local_end(&text, index + 2);
            previous_word = None;
            continue;
        }
        if character == unit(':') {
            index = local_end(&text, index + 1);
            previous_word = None;
            continue;
        }
        if is_name_start(character) {
            let mut end = index + 1;
            while end < text.len() && (is_name_character(text[end]) || text[end] == unit('.')) {
                if text[end] == unit('.')
                    && !(end + 1 < text.len() && is_name_character(text[end + 1]))
                {
                    break;
                }
                end += 1;
            }
            if text.get(end) == Some(&unit(':')) {
                index = local_end(&text, end + 1);
                previous_word = None;
                continue;
            }
            // Name characters are never surrogates, so the word is whole characters.
            let word = String::from_utf16_lossy(&text[index..end]).to_uppercase();
            if word == "SERVICE" {
                service = true;
            }
            if depth == 0 {
                if form.is_none() {
                    form = form_of(&word);
                }
                if word == "BY" && previous_word.as_deref() == Some("ORDER") {
                    ordered = true;
                }
            }
            previous_word = Some(word);
            index = end;
            continue;
        }
        if !is_js_space(character) {
            previous_word = None;
        }
        index += 1;
    }
    SparqlScan {
        form,
        service,
        ordered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_like_the_node_cli() {
        let scan = scan_sparql_query(
            "# SELECT\nPREFIX a: <x:> CONSTRUCT { ?s a:b \"ORDER BY\" } WHERE { ?s ?p ?o } ORDER BY ?s",
        );
        assert_eq!(
            scan,
            SparqlScan {
                form: Some(Form::Construct),
                service: false,
                ordered: true
            }
        );
        let scan = scan_sparql_query(
            "SELECT * WHERE { SERVICE <x:y> { ?s ?p ?o } { SELECT * WHERE {} ORDER BY ?s } }",
        );
        assert_eq!(
            scan,
            SparqlScan {
                form: Some(Form::Select),
                service: true,
                ordered: false
            }
        );
        assert_eq!(scan_sparql_query("insert data {}").form, Some(Form::Update));
        assert_eq!(scan_sparql_query("ſelect * {}").form, Some(Form::Select));
    }
}
