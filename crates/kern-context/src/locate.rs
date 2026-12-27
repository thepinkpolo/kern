//! Precision-first `path:line` hints from the symbol index.
//!
//! A wrong hint misleads the agent and costs tokens on every later request, so
//! the locator prefers silence. It answers only when the prompt names a
//! code-like identifier that exists, or when several informative prompt words
//! meet in one symbol: at least one in its name and two across its name and
//! doc comment. Ordinary words such as `file` never count as identifiers.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use kern_storage::Symbol;

/// A ranked pointer to a likely relevant source definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodeHint {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub line: i64,
    pub score: f64,
}

const EXACT_SCORE: f64 = 1000.0;
const NAME_WEIGHT: f64 = 1.0;
const DOC_WEIGHT: f64 = 0.7;
const PATH_WEIGHT: f64 = 0.35;
/// Summed inverse document frequency below which a match is coincidence.
const MIN_SCORE: f64 = 10.0;
/// Weaker companions of a clear best match are noise.
const MIN_RELATIVE_SCORE: f64 = 0.75;
const MAX_HINTS_PER_FILE: usize = 2;
/// A name shared by more definitions than this identifies nothing.
const MAX_EXACT_DEFINITIONS: usize = 3;

/// Words that carry no search signal: English and Turkish filler, generic
/// coding verbs, and nouns every code base uses everywhere.
const STOP: &str = "a an the this that these those and or but if then else when where which who \
what why how is are was were be been being do does did done have has had can could should would \
will may might must of in on at to for from by with without into onto over under about as it its \
their there them they you your we our me my not no only also just same more most other any all \
each every some so than too very up down out off again once here now new old add adds added fix \
fixes change changes changed make makes update updates use uses used using implement create write \
show give get set let want need please help look check run running currently existing repository \
repo project code codebase base file files path paths folder function functions method methods class struct field \
name names named line lines defined defines definition default defaults value values return returns \
result results error errors happens happen happening handled handle handles handling like way case \
cases input output data type types test tests testing work works working common usual still key \
exact mention answer situation time suppose text string number list commit push ship thanks \
continue good looks fast enough ready \
bir ve veya ile için icin bu şu mi mı mu ne neden nasıl nasil niye olsun olan olarak daha çok cok \
gibi ekle düzelt duzelt yap yapar kaldır değiştir çalışmıyor çalışıyor çalıştır oluyor dosya \
dosyası kod proje testleri merhaba devam güzel";

fn stem(word: &str) -> String {
    const SUFFIXES: &[&str] = &[
        "izations", "ization", "ations", "ation", "ings", "ing", "ized", "izes", "ize", "ies",
        "ied", "ers", "er", "ed", "es", "s", "e", "y",
    ];
    for suffix in SUFFIXES {
        if let Some(base) = word.strip_suffix(suffix) {
            if base.chars().count() >= 4 {
                return base.to_string();
            }
        }
    }
    word.to_string()
}

/// Lowercase words, splitting `camelCase` and every non-letter.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for ch in text.chars() {
        if !ch.is_alphabetic() || (ch.is_uppercase() && previous_lower) {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            if !ch.is_alphabetic() {
                previous_lower = false;
                continue;
            }
        }
        previous_lower = ch.is_lowercase();
        current.extend(ch.to_lowercase());
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn informative_terms(text: &str, stop: &HashSet<&str>) -> HashSet<String> {
    words(text)
        .into_iter()
        .filter(|word| word.chars().count() >= 3 && !stop.contains(word.as_str()))
        .map(|word| stem(&word))
        .collect()
}

/// Identifiers written as code: `snake_case`, `camelCase` or in backticks.
fn code_identifiers(prompt: &str) -> HashSet<&str> {
    let mut out: HashSet<&str> = prompt
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .filter(|token| {
            let inner = token.trim_matches('_');
            let mut previous_lower = false;
            let camel = inner.chars().any(|ch| {
                let hump = ch.is_uppercase() && previous_lower;
                previous_lower = ch.is_lowercase();
                hump
            });
            inner.contains('_') || camel
        })
        .collect();
    for quoted in prompt.split('`').skip(1).step_by(2) {
        let name = quoted.trim_end_matches("()");
        let name = name.rsplit([':', '.']).next().unwrap_or(name);
        if !name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
            out.insert(name);
        }
    }
    out
}

fn is_searchable(symbol: &Symbol) -> bool {
    const SKIPPED_DIRS: &[&str] = &[
        "test",
        "tests",
        "__tests__",
        "spec",
        "benches",
        "benchmarks",
        "examples",
        "fixtures",
        "vendor",
        "node_modules",
        "dist",
        "generated",
    ];
    !matches!(symbol.kind.as_str(), "heading" | "test")
        && !symbol
            .path
            .split('/')
            .rev()
            .skip(1)
            .any(|part| SKIPPED_DIRS.contains(&part))
        && ![".test.", ".spec.", "_test."]
            .iter()
            .any(|marker| symbol.path.contains(marker))
}

/// Up to `limit` definitions the prompt most likely refers to, best first.
/// Deterministic for a fixed symbol list.
pub fn locate_code(symbols: &[Symbol], prompt: &str, limit: usize) -> Vec<CodeHint> {
    let stop: HashSet<&str> = STOP.split_whitespace().collect();
    let wanted = informative_terms(prompt, &stop);
    let identifiers = code_identifiers(prompt);
    if limit == 0 || (wanted.is_empty() && identifiers.is_empty()) {
        return Vec::new();
    }

    struct Entry<'a> {
        symbol: &'a Symbol,
        name_terms: usize,
        in_name: Vec<String>,
        in_doc: Vec<String>,
        in_path: Vec<String>,
    }
    let mut frequency: HashMap<String, usize> = HashMap::new();
    let mut definitions: HashMap<&str, usize> = HashMap::new();
    let mut entries = Vec::new();
    let mut total = 0usize;
    for symbol in symbols.iter().filter(|symbol| is_searchable(symbol)) {
        total += 1;
        *definitions.entry(symbol.name.as_str()).or_default() += 1;
        let doc = symbol.terms.split_once('|').map_or("", |(_, doc)| doc);
        let name = informative_terms(&symbol.name, &stop);
        let hits = |terms: &HashSet<String>, skip: &[&Vec<String>]| -> Vec<String> {
            let mut found: Vec<String> = terms
                .iter()
                .filter(|term| wanted.contains(*term) && !skip.iter().any(|s| s.contains(term)))
                .cloned()
                .collect();
            found.sort();
            found
        };
        let in_name = hits(&name, &[]);
        let in_doc = hits(&informative_terms(doc, &stop), &[&in_name]);
        let in_path = hits(
            &informative_terms(&symbol.path, &stop),
            &[&in_name, &in_doc],
        );
        for term in in_name.iter().chain(&in_doc).chain(&in_path) {
            *frequency.entry(term.clone()).or_default() += 1;
        }
        entries.push(Entry {
            symbol,
            name_terms: name.len().max(1),
            in_name,
            in_doc,
            in_path,
        });
    }

    let weight = |terms: &[String]| -> f64 {
        terms
            .iter()
            .map(|term| ((total as f64 + 1.0) / (frequency[term] as f64 + 0.5)).ln())
            .sum()
    };
    let mut hints: Vec<CodeHint> = entries
        .iter()
        .filter_map(|entry| {
            let name = entry.symbol.name.as_str();
            let score = if identifiers.contains(name) && definitions[name] <= MAX_EXACT_DEFINITIONS
            {
                EXACT_SCORE
            } else if entry.in_name.is_empty() || entry.in_name.len() + entry.in_doc.len() < 2 {
                return None;
            } else {
                let coverage = entry.in_name.len() as f64 / entry.name_terms as f64;
                (NAME_WEIGHT * weight(&entry.in_name)
                    + DOC_WEIGHT * weight(&entry.in_doc)
                    + PATH_WEIGHT * weight(&entry.in_path))
                    * (0.5 + 0.5 * coverage)
            };
            (score >= MIN_SCORE).then(|| CodeHint {
                path: entry.symbol.path.clone(),
                name: name.to_string(),
                kind: entry.symbol.kind.clone(),
                line: entry.symbol.line,
                score,
            })
        })
        .collect();
    hints.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    let threshold = hints
        .first()
        .map_or(0.0, |hint| hint.score * MIN_RELATIVE_SCORE);
    let mut per_file: HashMap<String, usize> = HashMap::new();
    hints.retain(|hint| {
        let count = per_file.entry(hint.path.clone()).or_default();
        *count += 1;
        hint.score >= threshold && *count <= MAX_HINTS_PER_FILE
    });
    hints.truncate(limit);
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(path: &str, name: &str, line: i64, doc: &str) -> Symbol {
        Symbol {
            path: path.into(),
            name: name.into(),
            kind: "function".into(),
            line,
            terms: format!("x|{doc}"),
        }
    }

    /// A few interesting symbols among enough others for frequencies to mean
    /// something.
    fn sample() -> Vec<Symbol> {
        let mut symbols: Vec<Symbol> = (0..400)
            .map(|index| symbol("src/misc.rs", &format!("widget{index}"), index, "gadget"))
            .collect();
        symbols.push(symbol(
            "src/locks.rs",
            "acquire_lock",
            10,
            "Acquire a cooperative lock.",
        ));
        symbols.push(symbol(
            "src/locks.rs",
            "expire_locks",
            40,
            "Drop locks past their expiry.",
        ));
        symbols.push(symbol(
            "src/hooks.rs",
            "normalize_event",
            7,
            "Normalize a hook payload into an event envelope.",
        ));
        symbols.push(symbol("src/files.rs", "file", 1, ""));
        symbols.push(symbol("tests/locks.rs", "acquire_lock_conflicts", 1, ""));
        for index in 0..5 {
            symbols.push(symbol(&format!("src/m{index}.rs"), "from_str", 3, ""));
        }
        symbols
    }

    fn names(prompt: &str) -> Vec<String> {
        locate_code(&sample(), prompt, 5)
            .into_iter()
            .map(|hint| hint.name)
            .collect()
    }

    #[test]
    fn identifiers_and_descriptions_find_the_definition() {
        assert_eq!(names("why does acquire_lock block?")[0], "acquire_lock");
        assert_eq!(names("rename `normalize_event()`"), ["normalize_event"]);
        assert_eq!(
            names("where are hook payloads converted, is there a normalization step?"),
            ["normalize_event"]
        );
    }

    #[test]
    fn ordinary_words_chatter_and_ambiguous_names_stay_silent() {
        for prompt in [
            "which file defines the default path",
            "merhaba",
            "devam et",
            "commit and push",
            "what do you think?",
            "testleri çalıştır ve push et",
            "fix it",
            "from_str is broken",
            "the lock is broken",
        ] {
            assert!(names(prompt).is_empty(), "{prompt}: {:?}", names(prompt));
        }
    }

    #[test]
    fn output_is_limited_and_skips_tests() {
        let hints = locate_code(&sample(), "acquire lock conflicts and lock expiry", 1);
        assert!(hints.len() <= 1);
        assert!(hints.iter().all(|hint| !hint.path.starts_with("tests/")));
        assert!(locate_code(&sample(), "acquire_lock", 0).is_empty());
    }
}
