//! Precision-first code location hints from an indexed symbol table.
//!
//! The locator is pure and deterministic: for a prompt and a slice of symbols
//! it returns a small, ordered list of `path:line` pointers. It deliberately
//! returns nothing unless the prompt contains an exact code identifier or file
//! reference, or at least two distinct informative terms overlap a single
//! symbol (with at least one hitting the symbol name).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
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

const EXACT_NAME: f64 = 1000.0;
const EXACT_QUALIFIED_CONTEXT: f64 = 850.0;
const EXACT_QUALIFIED_LAST: f64 = 500.0;
const EXACT_PLAIN: f64 = 100.0;
const PATH_EXACT: f64 = 300.0;
const PATH_SUFFIX: f64 = 260.0;
const PATH_BASENAME: f64 = 220.0;
const PATH_DIRECTORY: f64 = 150.0;
const NAME_WEIGHT: f64 = 4.0;
const PATH_WEIGHT: f64 = 0.75;
const MAX_HINTS_PER_FILE: usize = 3;

/// Stop words, greetings/chatter and generic coding verbs in English and
/// Turkish. Words here never contribute evidence; their light stems are also
/// ignored so forms such as `fixing`, `fixed` or `makes` are skipped too.
const STOP_WORDS: &str = r#"
a an the this that these those it its i me my mine myself you your yours yourself we us
our ours ourselves they them their theirs themselves he him his she her hers who whom whose
which what when where why how is am are was were be been being have has had having do does
did doing done will would shall should can could may might must ought to of in on at by for
with from about into over under between through during before after above below up down out
off again further then once here there all any both each few more most other some such no nor
not only own same so than too very just also even still yet ever never always often sometimes
now today tomorrow yesterday and or but if because while although though unless until since
as yes yeah yep nope ok okay sure fine good great nice cool awesome perfect thanks thank
please sorry hello hi hey greetings bye goodbye cheerio cheers welcome np nvm btw imo tldr
lol haha huh hmm um uh well anyway anyways actually basically literally really quite rather
perhaps maybe probably definitely absolutely totally exactly simply merely unfortunately
fortunately honestly seriously obviously clearly apparently hopefully let lets start stop
continue wait done ready think thought know understand feel want need needs seem look looks
looking sound sounds seemed seems makes making make made got get gets getting go goes going
went gone come comes coming came keep keeps keeping put puts putting said say says saying
tell tells telling ask asks asking give gives giving find finds finding found tried try tries
trying used use uses using work works worked working need needed help helps helping please
kind kindly already still soon later ago next previous last first second third something
anything nothing everything thing things stuff way ways right wrong better best worse worst
question answer problem solution issue fix fixes fixing fixed add adds adding added change
changes changing changed update updates updating updated modify modifies modifying modified
edit edits editing edited create creates creating created remove removes removing removed
delete deletes deleting deleted insert inserts inserting inserted append appends appending
replace replaces replacing replaced refactor refactors refactoring refactored implement
implements implementing implemented improve improves improving improved clean cleanup cleanups
move moves moving moved rename renames renaming renamed rewrite rewrites rewriting rewritten
write writes writing written read reads reading run runs running execute executes executing
call calls calling invoke invokes invoking check checks checking look look at show shows
showing print prints printing explain explains explaining describe describes describing say
asks give try find search searches searching commit commits committing committed push pushes
pushing pushed pull pulls pulling fetched fetch merge merges merging merged rebase rebasing
branch branches ship ships compare compares comparing analyze analyses analyzing analysis
debug debugs debugging reproduce reproduces reproducing review reviews reviewing comment
comments commenting note notes noting todo fixme per via define defines defined defining
merhaba selam selamlar günaydın iyiyim iyi kötü güzel harika süper mükemmel hoşça kal
görüşürüz nasılsın nasılsınız naber nehaber teşekkür teşekkürler teşekkür ederim sağol
sağolun rica ederim tamam evet hayır lütfen peki olur olmaz tabii tabi aynen kesinlikle belki
galiba sanırım bence sence anladım anlıyorum anlat bakalım hadi devam et
ve veya ya yada ama fakat ancak lakin çünkü ki de da te ta mi mı mu mü misin mısın musun
müsün misiniz mısınız bir bu şu o bunu şunu onu bunun şunun onun bunlar şunlar onlar ben sen
biz siz bana sana ona bize size onlara beni seni onu bizi sizi onları benim senin bizim sizin
onların için ile olarak olan olur olmak olabilir oldu oldun oldum var yok değil gibi kadar
daha çok az en ne neden niçin niye nasıl nerede nereye nereden hangi hangisi hangisini kim
kime kimi kimin kaç zaman sonra önce şimdi hemen biraz biri bir şey şeyler her hiç tüm bütün
bazı başka diğer aynı öyle şöyle böyle ise eğer yani işte çok mu acaba
düzelt düzeltir düzeltin düzeltme düzeltelim düzeltiyor düzeltiyorum düzeltildi düzeltilir
düzeltilecek düzeltmemiz düzeltmek
ekle ekler ekleyin ekleme ekleyelim ekliyor ekliyorum eklendi eklenir eklenecek eklemek
yap yapar yapın yapma yapalım yapıyor yapıyorum yapıldı yapılır yapılacak yapmak yapabilir
et eder edin etme edelim ediyor ediyorum edildi edilir edilecek etmek
değiştir değiştirir değiştirin değiştirme değiştirelim değiştiriyor değiştiriyorum
değiştirildi değiştirilir değiştirilecek değiştirmek değişiklik değişiklikler
kaldır kaldırır kaldırın kaldırma kaldıralım kaldırıldı kaldırılır kaldırmak
sil siler silin silme silelim silindi silinir silmek
oluştur oluşturur oluşturun oluşturma oluşturalım oluşturuldu oluşturulur oluşturmak
güncelle günceller güncelleyin güncelleme güncelleyelim güncellendi güncellenir güncellemek
bak bakar bakın bakalım bakıyor bakıyorum bakmak
bul bulur bulun bulma bulalım buluyor bulundu bulunur bulmak
ara arar arayın arama arayalım arıyor arandı aranır aramak
yaz yazar yazın yazma yazalım yazıyor yazıldı yazmak
oku okur okuyun okuma okuyalım okumak
çalıştır çalıştırır çalıştırın çalıştırma çalıştıralım çalıştırmak
dene dener deneyin deneme deneyelim denemek
anlat anlatır anlatın anlatma anlatalım anlatmak
göster gösterir gösterin gösterme gösterelim göstermek
söyle söyler söyleyin söyleme söyleyelim söylemek
aç açar açın açma açalım açıyor açmak
kapat kapatır kapatın kapatma kapatalım kapatmak
çöz çözer çözün çözme çözelim çözmek
incele inceler inceleyin inceleme inceleyelim incelemek
düzenle düzenler düzenleyin düzenleme düzenleyelim düzenlemek
fonksiyon fonksiyonu fonksiyonunu fonksiyonlar fonksiyonların sınıf sınıfı sınıfını sınıflar
dosya dosyası dosyasını dosyalar dosyaları kod kodu kodunu kodlar hata hatayı hatasını hatalar
metot metodu metodunu değişken değişkeni değişkenler modül modülü modülleri proje projeyi projeler
src crates crate lib bin pkg rs ts tsx js jsx mjs cjs py pyi kt kts cs cpp cc cxx hpp hh rb
php sh bash zsh ps1 md mdx json jsonc toml yaml yml xml html htm css scss less txt cfg ini
conf proto prisma vue svelte gradle
"#;

static STOP_SET: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut set = HashSet::new();
    for word in STOP_WORDS.split_whitespace() {
        let lower = word.to_lowercase();
        if lower.is_empty() {
            continue;
        }
        set.insert(stem(&lower));
        set.insert(lower);
    }
    set
});

static IDENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z_$][A-Za-z0-9_$]*(?:::[A-Za-z_$][A-Za-z0-9_$]*)*").unwrap()
});
static PATH_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_.\-\\/]+").unwrap());

/// Light, deterministic English stemmer. It folds common plural/verb suffixes
/// and trailing `e`/`y` so `lock`/`locks`/`locking` and `expire`/`expiry` all
/// agree without pulling in a stemming crate.
fn stem(word: &str) -> String {
    let lower = word.to_lowercase();
    stem_lower_cow(&lower).into_owned()
}

fn stem_char_len(value: &str) -> usize {
    if value.is_ascii() {
        value.len()
    } else {
        value.chars().count()
    }
}

fn drop_last_char(value: &str) -> &str {
    match value.char_indices().next_back() {
        Some((index, _)) => &value[..index],
        None => value,
    }
}

/// Hot-path stemmer for already-lowercase tokens. Most words need no rewrite
/// at all, so the common case borrows the input slice instead of allocating.
fn stem_lower_cow(input: &str) -> Cow<'_, str> {
    let ascii = input.is_ascii();
    let mut end = input.len();
    let mut len = if ascii {
        input.len()
    } else {
        input.chars().count()
    };
    if len <= 2 {
        return Cow::Borrowed(input);
    }

    let mut value = &input[..end];
    if let Some(base) = value.strip_suffix("ies") {
        if stem_char_len(base) >= 2 {
            let consonant_before = base
                .chars()
                .next_back()
                .is_some_and(|ch| !matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u'));
            if consonant_before {
                end = base.len();
                len -= 3;
                value = base;
            } else {
                return Cow::Owned(format!("{base}y"));
            }
        }
    } else if value.ends_with("ches")
        || value.ends_with("shes")
        || value.ends_with("xes")
        || value.ends_with("zes")
        || value.ends_with("sses")
    {
        end -= 2;
        len -= 2;
        value = &input[..end];
    } else if value.ends_with('s')
        && !value.ends_with("ss")
        && !value.ends_with("us")
        && !value.ends_with("is")
        && len > 3
    {
        end -= 1;
        len -= 1;
        value = &input[..end];
    }

    let mut stripped = false;
    if len > 4 && value.ends_with("ing") {
        end -= 3;
        len -= 3;
        stripped = true;
        value = &input[..end];
    } else if len > 3 && value.ends_with("ed") && !value.ends_with("eed") {
        end -= 2;
        len -= 2;
        stripped = true;
        value = &input[..end];
    }
    if stripped && len > 3 {
        let mut rev = value.chars().rev();
        if let (Some(first), Some(second)) = (rev.next(), rev.next()) {
            if first == second && !matches!(first, 'l' | 's' | 'z') {
                let trimmed = drop_last_char(value);
                end = trimmed.len();
                len -= 1;
                value = trimmed;
            }
        }
    }

    if value.ends_with('y') && len > 3 {
        let before = value[..value.len() - 1].chars().next_back();
        if !before.is_some_and(|ch| matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u')) {
            end -= 1;
            value = &input[..end];
        }
    }
    if value.ends_with('e') && len >= 3 {
        end -= 1;
    }
    Cow::Borrowed(&input[..end])
}

fn stem_any_cow(input: &str) -> Cow<'_, str> {
    if input.bytes().any(|byte| byte.is_ascii_uppercase()) {
        let lower = input.to_lowercase();
        Cow::Owned(stem_lower_cow(&lower).into_owned())
    } else {
        stem_lower_cow(input)
    }
}

/// Visit lowercase alphanumeric tokens in `input` without allocating when the
/// input is ASCII (the overwhelmingly common case for stored symbol terms).
fn for_each_word_slice(input: &str, visit: &mut impl FnMut(&str)) {
    if input.is_ascii() {
        let bytes = input.as_bytes();
        let mut start: Option<usize> = None;
        for (index, byte) in bytes.iter().enumerate() {
            if byte.is_ascii_alphanumeric() {
                if start.is_none() {
                    start = Some(index);
                }
            } else if let Some(begin) = start.take() {
                visit(&input[begin..index]);
            }
        }
        if let Some(begin) = start {
            visit(&input[begin..]);
        }
        return;
    }
    let mut start: Option<usize> = None;
    for (index, ch) in input.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(index);
            }
        } else if let Some(begin) = start.take() {
            visit(&input[begin..index]);
        }
    }
    if let Some(begin) = start {
        visit(&input[begin..]);
    }
}

/// Visit camelCase/snake/digit-split lowercase words of a symbol name, reusing
/// scratch buffers across symbols to keep the hot path allocation-light.
fn visit_identifier_words(
    input: &str,
    chars: &mut Vec<char>,
    buffer: &mut String,
    visit: &mut impl FnMut(&str),
) {
    if input.is_ascii() {
        buffer.clear();
        let bytes = input.as_bytes();
        let mut current_is_digit: Option<bool> = None;
        for index in 0..bytes.len() {
            let byte = bytes[index];
            if !byte.is_ascii_alphanumeric() {
                if !buffer.is_empty() {
                    visit(buffer);
                    buffer.clear();
                }
                current_is_digit = None;
                continue;
            }
            let is_digit = byte.is_ascii_digit();
            let mut boundary = false;
            if let Some(previous_digit) = current_is_digit {
                if !buffer.is_empty() && previous_digit != is_digit {
                    boundary = true;
                }
            }
            if !is_digit && !buffer.is_empty() && current_is_digit == Some(false) {
                let previous = bytes[index - 1];
                boundary = (previous.is_ascii_lowercase() && byte.is_ascii_uppercase())
                    || (previous.is_ascii_uppercase()
                        && byte.is_ascii_uppercase()
                        && bytes
                            .get(index + 1)
                            .is_some_and(|next| next.is_ascii_lowercase()));
            }
            if boundary {
                visit(buffer);
                buffer.clear();
            }
            buffer.push(byte.to_ascii_lowercase() as char);
            current_is_digit = Some(is_digit);
        }
        if !buffer.is_empty() {
            visit(buffer);
            buffer.clear();
        }
        return;
    }
    chars.clear();
    chars.extend(input.chars());
    let mut current_is_digit: Option<bool> = None;
    let flush = |buffer: &mut String, visit: &mut dyn FnMut(&str)| {
        if !buffer.is_empty() {
            visit(buffer);
            buffer.clear();
        }
    };
    for index in 0..chars.len() {
        let ch = chars[index];
        if !ch.is_alphanumeric() {
            flush(buffer, visit);
            current_is_digit = None;
            continue;
        }
        let is_digit = ch.is_ascii_digit();
        let mut boundary = false;
        if let Some(previous_digit) = current_is_digit {
            if !buffer.is_empty() && previous_digit != is_digit {
                boundary = true;
            }
        }
        if !is_digit && !buffer.is_empty() && current_is_digit == Some(false) {
            let previous = chars[index - 1];
            boundary = (previous.is_lowercase() && ch.is_uppercase())
                || (previous.is_uppercase()
                    && ch.is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase()));
        }
        if boundary {
            flush(buffer, visit);
        }
        for lower in ch.to_lowercase() {
            buffer.push(lower);
        }
        current_is_digit = Some(is_digit);
    }
    flush(buffer, visit);
}

/// Split arbitrary text into lowercase alphanumeric words, splitting camelCase,
/// acronyms, snake/kebab separators and digits like the symbol extractor.
fn split_words(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    let mut current_is_digit: Option<bool> = None;

    let flush = |current: &mut String, words: &mut Vec<String>| {
        if !current.is_empty() {
            words.push(std::mem::take(current));
        }
    };

    for index in 0..chars.len() {
        let ch = chars[index];
        if !ch.is_alphanumeric() {
            flush(&mut current, &mut words);
            current_is_digit = None;
            continue;
        }
        let is_digit = ch.is_ascii_digit();
        let mut boundary = false;
        if let Some(previous_digit) = current_is_digit {
            if !current.is_empty() && previous_digit != is_digit {
                boundary = true;
            }
        }
        if !is_digit && !current.is_empty() && current_is_digit == Some(false) {
            let previous = chars[index - 1];
            boundary = (previous.is_lowercase() && ch.is_uppercase())
                || (previous.is_uppercase()
                    && ch.is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase()));
        }
        if boundary {
            flush(&mut current, &mut words);
        }
        for lower in ch.to_lowercase() {
            current.push(lower);
        }
        current_is_digit = Some(is_digit);
    }
    flush(&mut current, &mut words);
    words
}

fn is_stop(raw: &str, stemmed: &str) -> bool {
    STOP_SET.contains(raw) || STOP_SET.contains(stemmed)
}

fn informative_stem(word: &str) -> Option<String> {
    if word.is_empty() || word.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let lower = word.to_lowercase();
    let stemmed = stem(&lower);
    if stemmed.chars().count() < 2 || is_stop(&lower, &stemmed) {
        return None;
    }
    Some(stemmed)
}

#[derive(Debug, Clone)]
struct ExactToken {
    raw: String,
    code_like: bool,
    qualified: bool,
    parts: Vec<String>,
}

fn extract_exact_tokens(prompt: &str) -> Vec<ExactToken> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for found in IDENT_RE.find_iter(prompt) {
        let raw = found.as_str();
        if raw.chars().count() < 3 {
            continue;
        }
        let parts: Vec<String> = raw.split("::").map(str::to_string).collect();
        let last = parts.last().map(String::as_str).unwrap_or(raw);
        let lower_raw = raw.to_lowercase();
        let lower_last = last.to_lowercase();
        let stem_last = stem(&lower_last);
        if STOP_SET.contains(&lower_raw) || is_stop(&lower_last, &stem_last) {
            continue;
        }
        if !seen.insert(raw.to_string()) {
            continue;
        }
        let code_like = raw
            .chars()
            .any(|ch| ch.is_uppercase() || ch.is_ascii_digit())
            || raw.contains('_')
            || raw.contains('$')
            || raw.contains("::");
        tokens.push(ExactToken {
            raw: raw.to_string(),
            code_like,
            qualified: parts.len() > 1,
            parts,
        });
    }
    tokens
}

fn known_extension(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "pyi"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "cs"
            | "c"
            | "h"
            | "cpp"
            | "cc"
            | "cxx"
            | "hpp"
            | "hh"
            | "rb"
            | "php"
            | "swift"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "sql"
            | "md"
            | "mdx"
            | "json"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "less"
            | "txt"
            | "cfg"
            | "ini"
            | "conf"
            | "lock"
            | "proto"
            | "prisma"
            | "vue"
            | "svelte"
            | "gradle"
            | "cmake"
            | "rst"
            | "adoc"
    )
}

#[derive(Debug, Clone)]
struct PathRef {
    token: String,
    is_file: bool,
}

fn trim_path_token(raw: &str) -> String {
    let mut token = raw.replace('\\', "/");
    loop {
        if let Some(rest) = token.strip_prefix("./") {
            token = rest.to_string();
        } else if let Some(rest) = token.strip_prefix('/') {
            token = rest.to_string();
        } else {
            break;
        }
    }
    let mut trimmed = token
        .trim_end_matches(|ch: char| {
            matches!(
                ch,
                '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | ')' | ']' | '}' | '/'
            )
        })
        .to_string();
    // Preserve a leading dot for dotfiles only if it is not a relative marker.
    if trimmed.starts_with('/') {
        trimmed = trimmed.trim_start_matches('/').to_string();
    }
    trimmed
}

fn extract_path_refs(prompt: &str) -> Vec<PathRef> {
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for found in PATH_TOKEN_RE.find_iter(prompt) {
        let raw = found.as_str();
        if raw.contains("://") {
            continue;
        }
        let token = trim_path_token(raw).to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        let has_slash = token.contains('/');
        let last_segment = token.rsplit('/').next().unwrap_or(&token);
        let (stem_part, ext) = last_segment.rsplit_once('.').unwrap_or((last_segment, ""));
        let known_ext = !ext.is_empty() && known_extension(ext);
        let is_file = known_ext && !stem_part.is_empty();
        if !has_slash && !is_file {
            continue;
        }
        if has_slash && last_segment.is_empty() {
            continue;
        }
        if seen.insert(token.clone()) {
            refs.push(PathRef { token, is_file });
        }
    }
    refs
}

fn path_boost_for(symbol_path: &str, refs: &[PathRef]) -> f64 {
    if refs.is_empty() {
        return 0.0;
    }
    let normalized = if symbol_path
        .bytes()
        .any(|byte| byte == b'\\' || byte.is_ascii_uppercase())
    {
        Cow::Owned(symbol_path.replace('\\', "/").to_ascii_lowercase())
    } else {
        Cow::Borrowed(symbol_path)
    };
    let normalized = normalized.as_ref();
    let mut best = 0.0f64;
    for reference in refs {
        let token = reference.token.as_str();
        let boost = if normalized == token {
            if reference.is_file {
                PATH_EXACT
            } else {
                PATH_DIRECTORY
            }
        } else if reference.is_file {
            if normalized.ends_with(&format!("/{token}")) {
                if token.contains('/') {
                    PATH_SUFFIX
                } else {
                    PATH_BASENAME
                }
            } else {
                0.0
            }
        } else if normalized.starts_with(&format!("{token}/"))
            || normalized.contains(&format!("/{token}/"))
            || normalized.ends_with(&format!("/{token}"))
        {
            PATH_DIRECTORY
        } else {
            0.0
        };
        if boost > best {
            best = boost;
        }
    }
    best
}

fn kind_factor(kind: &str) -> f64 {
    match kind.to_ascii_lowercase().as_str() {
        "heading" => 0.3,
        "module" => 0.75,
        "constant" => 0.8,
        "macro" => 0.7,
        "interface" | "trait" => 1.0,
        "table" | "view" => 0.9,
        _ => 1.0,
    }
}

fn path_factor(path: &str) -> f64 {
    let normalized = if path
        .bytes()
        .any(|byte| byte == b'\\' || byte.is_ascii_uppercase())
    {
        Cow::Owned(path.replace('\\', "/").to_ascii_lowercase())
    } else {
        Cow::Borrowed(path)
    };
    let normalized = normalized.as_ref();
    let filename = normalized.rsplit('/').next().unwrap_or(normalized);
    let segments: Vec<&str> = normalized.split('/').collect();
    let mut factor = 1.0f64;

    let is_test = segments.iter().any(|segment| {
        matches!(
            *segment,
            "tests" | "test" | "spec" | "__tests__" | "testdata" | "fixtures" | "__fixtures__"
        )
    }) || filename.starts_with("test_")
        || filename.starts_with("test.")
        || filename.starts_with("spec_")
        || filename.starts_with("spec.")
        || filename.contains(".test.")
        || filename.contains(".spec.")
        || filename.ends_with("_test.rs")
        || filename.ends_with("_test.go")
        || filename.ends_with("_test.py")
        || filename.ends_with("_test.c")
        || filename.ends_with("_test.cpp")
        || filename.ends_with("_spec.rb")
        || filename.ends_with("_test.cs")
        || filename.ends_with("_test.kt")
        || filename.ends_with("_test.java");
    if is_test {
        factor *= 0.35;
    }

    let is_generated = segments.iter().any(|segment| {
        matches!(
            *segment,
            "generated"
                | "gen"
                | "vendor"
                | "vendored"
                | "third_party"
                | "third-party"
                | "external"
                | "dist"
                | "build"
                | "target"
                | "node_modules"
                | "__generated__"
        )
    }) || filename.contains(".generated.")
        || filename.contains("_generated.")
        || filename.contains(".min.")
        || filename.ends_with(".min.js")
        || filename.ends_with(".min.css")
        || filename.ends_with(".d.ts")
        || filename.ends_with(".g.dart")
        || filename.ends_with(".pb.go")
        || filename.ends_with(".pb.rs")
        || filename.ends_with(".designer.cs");
    if is_generated {
        factor *= 0.2;
    }
    factor
}

fn context_matches(symbol: &Symbol, context: &str) -> bool {
    let lower = context.to_lowercase();
    let stemmed = stem(&lower);
    let mut matched = false;
    let mut check = |token: &str| {
        if matched || token.is_empty() {
            return;
        }
        let token_stem = stem_any_cow(token);
        let token_stem = token_stem.as_ref();
        if token_stem == stemmed
            || token_stem == lower.as_str()
            || (stemmed.chars().count() >= 3 && token_stem.starts_with(&stemmed))
            || (token_stem.chars().count() >= 3 && stemmed.starts_with(token_stem))
        {
            matched = true;
        }
    };
    let terms = symbol.terms.trim();
    if terms.is_empty() {
        for word in split_words(&symbol.path) {
            check(&word);
        }
    } else {
        for_each_word_slice(terms, &mut check);
    }
    for word in split_words(&symbol.name) {
        check(&word);
    }
    matched
}

/// Locate likely code definitions for `prompt` within `symbols`.
///
/// Exact identifiers (`acquire_lock`, `Store::open`, `PolicyEngine`) and
/// explicit file paths/names are the strongest evidence. Otherwise a symbol
/// needs at least two distinct informative prompt terms matching its terms,
/// with at least one matching its name. Chatter, stop words and generic coding
/// verbs produce an empty result.
pub fn locate_code(symbols: &[Symbol], prompt: &str, limit: usize) -> Vec<CodeHint> {
    if limit == 0 || prompt.trim().is_empty() || symbols.is_empty() {
        return Vec::new();
    }

    let mut prompt_terms: Vec<String> = Vec::new();
    let mut prompt_seen: HashSet<String> = HashSet::new();
    for word in split_words(prompt) {
        if let Some(stemmed) = informative_stem(&word) {
            if prompt_seen.insert(stemmed.clone()) {
                prompt_terms.push(stemmed);
            }
        }
    }
    prompt_terms.sort_unstable();
    let exact_tokens = extract_exact_tokens(prompt);
    let path_refs = extract_path_refs(prompt);

    if prompt_terms.is_empty() && exact_tokens.is_empty() && path_refs.is_empty() {
        return Vec::new();
    }

    let k = prompt_terms.len();
    let blocks = if k == 0 { 0 } else { k.div_ceil(64) };
    let total_docs = symbols.len() as f64;
    let mut matched_bits = vec![0u64; symbols.len() * blocks];
    let mut name_bits = vec![0u64; symbols.len() * blocks];
    let mut doc_freq = vec![0u32; k];

    if k > 0 {
        let mut first_allowed = [false; 26];
        let mut any_non_ascii = false;
        for term in &prompt_terms {
            match term.as_bytes().first() {
                Some(byte) if byte.is_ascii_lowercase() => {
                    first_allowed[usize::from(byte - b'a')] = true;
                }
                Some(byte) if byte.is_ascii_uppercase() => {
                    first_allowed[usize::from(byte.to_ascii_lowercase() - b'a')] = true;
                }
                _ => any_non_ascii = true,
            }
        }
        let mut name_buffer = String::new();
        let mut name_chars = Vec::new();
        for (symbol_index, symbol) in symbols.iter().enumerate() {
            let base = symbol_index * blocks;
            {
                let mut mark_token = |token: &str, is_name: bool| {
                    if !any_non_ascii {
                        let Some(&first) = token.as_bytes().first() else {
                            return;
                        };
                        let lower = first.to_ascii_lowercase();
                        if !lower.is_ascii_lowercase() || !first_allowed[usize::from(lower - b'a')]
                        {
                            return;
                        }
                    } else if token.bytes().all(|byte| byte.is_ascii_digit()) {
                        return;
                    }
                    let stemmed = stem_any_cow(token);
                    let Ok(term_index) =
                        prompt_terms.binary_search_by(|probe| probe.as_str().cmp(stemmed.as_ref()))
                    else {
                        return;
                    };
                    let bit = 1u64 << (term_index % 64);
                    let offset = base + term_index / 64;
                    matched_bits[offset] |= bit;
                    if is_name {
                        name_bits[offset] |= bit;
                    }
                };
                let terms = symbol.terms.trim();
                if terms.is_empty() {
                    for_each_word_slice(&symbol.path, &mut |token| {
                        mark_token(token, false);
                    });
                } else {
                    for_each_word_slice(terms, &mut |token| mark_token(token, false));
                }
                visit_identifier_words(
                    &symbol.name,
                    &mut name_chars,
                    &mut name_buffer,
                    &mut |token| {
                        mark_token(token, true);
                    },
                );
            }
            for block in 0..blocks {
                let mut bits = matched_bits[base + block];
                let offset = block * 64;
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    let index = offset + bit;
                    if index < k {
                        doc_freq[index] += 1;
                    }
                    bits &= bits - 1;
                }
            }
        }
    }
    let idfs: Vec<f64> = doc_freq
        .iter()
        .map(|&freq| ((total_docs + 1.0) / (f64::from(freq) + 1.0)).ln() + 1.0)
        .collect();

    let mut hints: Vec<CodeHint> = Vec::new();
    for (symbol_index, symbol) in symbols.iter().enumerate() {
        let mut exact_score = 0.0f64;
        if !exact_tokens.is_empty() {
            for token in &exact_tokens {
                if symbol.name == token.raw {
                    if token.code_like {
                        exact_score = exact_score.max(EXACT_NAME);
                    } else if !matches!(symbol.kind.as_str(), "module" | "heading") {
                        exact_score = exact_score.max(EXACT_PLAIN);
                    }
                    continue;
                }
                if token.qualified {
                    if let Some(last) = token.parts.last() {
                        if symbol.name == *last {
                            let context_hit = token.parts[..token.parts.len() - 1]
                                .iter()
                                .any(|context| context_matches(symbol, context));
                            let score = if context_hit {
                                EXACT_QUALIFIED_CONTEXT
                            } else {
                                EXACT_QUALIFIED_LAST
                            };
                            exact_score = exact_score.max(score);
                        }
                    }
                }
            }
        }

        let path_boost = if path_refs.is_empty() {
            0.0
        } else {
            path_boost_for(&symbol.path, &path_refs)
        };

        let mut matched_distinct = 0usize;
        let mut name_hit = false;
        let mut term_score = 0.0f64;
        if blocks > 0 {
            let base = symbol_index * blocks;
            for block in 0..blocks {
                let mut bits = matched_bits[base + block];
                let offset = block * 64;
                let name_mask = name_bits[base + block];
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    let index = offset + bit;
                    if index < k {
                        matched_distinct += 1;
                        if name_mask & (1u64 << bit) != 0 {
                            name_hit = true;
                            term_score += idfs[index] * NAME_WEIGHT;
                        } else {
                            term_score += idfs[index] * PATH_WEIGHT;
                        }
                    }
                    bits &= bits - 1;
                }
            }
        }

        let has_path = path_boost > 0.0;
        let strong_terms = matched_distinct >= 2 && name_hit;
        if exact_score <= 0.0 && !has_path && !strong_terms {
            continue;
        }
        let raw_score = exact_score + path_boost + term_score;
        if raw_score <= 0.0 {
            continue;
        }
        let score = raw_score * kind_factor(&symbol.kind) * path_factor(&symbol.path);
        if score <= 0.0 {
            continue;
        }
        hints.push(CodeHint {
            path: symbol.path.clone(),
            name: symbol.name.clone(),
            kind: symbol.kind.clone(),
            line: symbol.line,
            score,
        });
    }

    hints.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.kind.cmp(&b.kind))
    });

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for hint in hints {
        let count = counts.entry(hint.path.clone()).or_insert(0);
        if *count >= MAX_HINTS_PER_FILE {
            continue;
        }
        *count += 1;
        out.push(hint);
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(path: &str, name: &str, kind: &str, line: i64) -> Symbol {
        let mut terms: Vec<String> = split_words(name)
            .into_iter()
            .chain(split_words(path))
            .filter(|word| !word.chars().all(|ch| ch.is_ascii_digit()))
            .collect();
        terms.dedup();
        Symbol {
            path: path.into(),
            name: name.into(),
            kind: kind.into(),
            line,
            terms: terms.join(" "),
        }
    }

    fn sample_symbols() -> Vec<Symbol> {
        vec![
            symbol(
                "crates/storage/src/locks.rs",
                "acquire_lock",
                "function",
                42,
            ),
            symbol("crates/storage/src/store.rs", "Store", "type", 10),
            symbol("crates/storage/src/store.rs", "open", "function", 25),
            symbol("crates/storage/src/store.rs", "close", "function", 60),
            symbol("crates/policy/src/engine.rs", "PolicyEngine", "type", 12),
            symbol("crates/policy/src/engine.rs", "evaluate", "function", 30),
            symbol(
                "crates/context/src/expiry.rs",
                "expire_locks",
                "function",
                8,
            ),
            symbol("tests/locks_test.rs", "acquire_lock", "function", 5),
            symbol("README.md", "Lock expiry", "heading", 1),
        ]
    }

    #[test]
    fn exact_identifiers_and_qualified_paths_rank_first() {
        let symbols = sample_symbols();
        let hints = locate_code(&symbols, "how does acquire_lock work", 5);
        assert!(!hints.is_empty());
        assert_eq!(hints[0].name, "acquire_lock");
        assert_eq!(hints[0].path, "crates/storage/src/locks.rs");
        assert!(
            hints
                .iter()
                .all(|hint| hint.path != "tests/locks_test.rs"
                    || hints[0].path != "tests/locks_test.rs"),
            "the real definition outranks the test copy"
        );

        let hints = locate_code(&symbols, "what happens in Store::open", 5);
        assert_eq!(hints[0].name, "open");
        assert_eq!(hints[0].path, "crates/storage/src/store.rs");

        let hints = locate_code(&symbols, "explain PolicyEngine", 5);
        assert_eq!(hints[0].name, "PolicyEngine");
        assert_eq!(hints[0].path, "crates/policy/src/engine.rs");
    }

    #[test]
    fn explicit_path_and_filename_boost_that_file() {
        let symbols = sample_symbols();
        let hints = locate_code(&symbols, "what is in crates/policy/src/engine.rs?", 5);
        assert!(!hints.is_empty());
        assert!(hints
            .iter()
            .all(|hint| hint.path == "crates/policy/src/engine.rs"));

        let hints = locate_code(&symbols, "look at expiry.rs please", 5);
        assert!(!hints.is_empty());
        assert_eq!(hints[0].path, "crates/context/src/expiry.rs");
    }

    #[test]
    fn terms_use_idf_stemming_name_weighting_and_downweight_tests_and_headings() {
        let symbols = sample_symbols();
        // "lock expiry": lock stems to lock, expiry stems to expir.
        let hints = locate_code(&symbols, "lock expiry handling", 5);
        let expiry: Vec<&CodeHint> = hints
            .iter()
            .filter(|hint| hint.name == "expire_locks")
            .collect();
        assert_eq!(expiry.len(), 1);
        assert!(expiry[0].score > 0.0);
        // Heading is down-weighted and never outranks the code definition.
        if let Some(heading) = hints.iter().find(|hint| hint.kind == "heading") {
            assert!(heading.score < expiry[0].score);
        }

        // Name matches weigh much more than path-only matches.
        let symbols = vec![
            symbol("src/alpha.rs", "parse_alpha", "function", 1),
            symbol("src/parse_alpha.rs", "render_alpha", "function", 10),
        ];
        let hints = locate_code(&symbols, "parse alpha", 5);
        assert_eq!(hints.len(), 2);
        assert_eq!(hints[0].name, "parse_alpha");
        assert!(hints[0].score > hints[1].score);

        // A test copy is heavily down-weighted.
        let symbols = vec![
            symbol("src/lock.rs", "acquire_lock", "function", 1),
            symbol("tests/lock_test.rs", "acquire_lock", "function", 1),
        ];
        let hints = locate_code(&symbols, "acquire_lock", 5);
        assert_eq!(hints[0].path, "src/lock.rs");
        assert!(hints[0].score > hints[1].score * 2.0);
    }

    #[test]
    fn requires_two_informative_terms_and_a_name_hit_without_exact_evidence() {
        let symbols = sample_symbols();
        // One informative term is not enough without exact identifier/path.
        assert!(locate_code(&symbols, "lock", 5).is_empty());
        // Two terms matching, but only in the path, are not enough.
        let symbols = vec![
            symbol("src/lock_engine.rs", "render", "function", 1),
            symbol("src/other.rs", "unrelated", "function", 2),
        ];
        assert!(locate_code(&symbols, "lock engine", 5).is_empty());
        // Two terms matching with one in the name are accepted.
        let hints = locate_code(&symbols, "render lock", 5);
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].name, "render");
    }

    #[test]
    fn chatter_and_stop_words_return_nothing() {
        let symbols = sample_symbols();
        for prompt in [
            "merhaba",
            "hello",
            "continue",
            "devam et",
            "commit and push",
            "what do you think?",
            "teşekkürler",
            "nasılsın",
            "good morning",
            "fix the code",
            "add tests",
            "make it better",
            "how does this work",
        ] {
            assert!(
                locate_code(&symbols, prompt, 5).is_empty(),
                "prompt should return nothing: {prompt}"
            );
        }
    }

    #[test]
    fn at_most_three_hints_per_file_and_respects_limit() {
        let symbols: Vec<Symbol> = (0..10)
            .map(|index| {
                symbol(
                    "src/store.rs",
                    &format!("store_method_{index}"),
                    "function",
                    index + 1,
                )
            })
            .collect();
        let hints = locate_code(&symbols, "src/store.rs", 20);
        assert_eq!(hints.len(), 3);
        let hints = locate_code(&symbols, "src/store.rs", 2);
        assert_eq!(hints.len(), 2);
        assert!(locate_code(&symbols, "src/store.rs", 0).is_empty());
    }

    #[test]
    fn output_is_deterministic() {
        let symbols = sample_symbols();
        let first = locate_code(&symbols, "lock expiry policy", 10);
        let second = locate_code(&symbols, "lock expiry policy", 10);
        assert_eq!(first, second);
    }
}
