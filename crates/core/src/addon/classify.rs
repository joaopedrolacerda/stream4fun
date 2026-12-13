//! Best-effort topics and languages of an addon, for filtering lists of addons.
//!
//! The protocol only declares media types; everything else is inferred from the words the
//! author used in the name and description, so an addon may legitimately have no language.

use super::Manifest;
use std::collections::HashSet;

/// Addon covers many languages, chosen by the user.
pub const MULTIPLE_LANGUAGES: &str = "mul";

struct TopicRule {
    topic: &'static str,
    types: &'static [&'static str],
    words: &'static [&'static str],
}

const TOPIC_RULES: &[TopicRule] = &[
    TopicRule { topic: "movie", types: &["movie"], words: &[] },
    TopicRule { topic: "series", types: &["series"], words: &[] },
    TopicRule {
        topic: "anime",
        types: &["anime"],
        words: &["anime", "animes", "animeo", "kitsu", "anilist", "myanimelist", "otaku"],
    },
    TopicRule {
        topic: "cartoon",
        types: &[],
        words: &["pixar", "looney", "cartoon", "cartoons", "desenhos"],
    },
    TopicRule {
        topic: "horror",
        types: &[],
        words: &["horror", "terror", "halloween", "slashers", "zombies", "scare", "scares"],
    },
    TopicRule { topic: "superhero", types: &["Marvel", "DC"], words: &["marvel", "mcu", "dceu"] },
    TopicRule {
        topic: "sports",
        types: &["sports"],
        words: &["sport", "sports", "motorsport", "football", "futebol", "nba", "ufc"],
    },
    TopicRule {
        topic: "music",
        types: &["music", "radio"],
        words: &["radio", "radios", "música", "shoutcast"],
    },
    TopicRule { topic: "channel", types: &["channel", "tv"], words: &["iptv"] },
];

const LANGUAGE_WORDS: &[(&str, &[&str])] = &[
    (
        "por",
        &[
            "português", "portugues", "portuguese", "portuguesa", "brasil", "brazilian",
            "brasileiro", "legendas", "legendado", "legendados", "dublado", "dublados", "filmes",
        ],
    ),
    ("eng", &["english", "inglés", "inglês"]),
    ("spa", &["español", "espanol", "spanish", "castellano", "películas", "subtítulos", "subtitulos"]),
    ("fra", &["français", "francais", "french", "vostfr"]),
    ("ita", &["italiano", "italian", "italiani", "regista", "richiede"]),
    ("deu", &["deutsch", "german"]),
    ("nld", &["nederlands", "nederlandse", "dutch", "komen"]),
    ("pol", &["polski", "polskie", "polish", "napisy24"]),
    ("ron", &["română", "romana", "romanian"]),
    ("tur", &["türkçe", "turkce", "turkish", "altyazi", "altyazı"]),
    ("heb", &["hebrew", "עברית", "בעברית"]),
    ("ara", &["arabic", "العربية"]),
    ("fas", &["persian", "farsi", "فارسی"]),
    ("jpn", &["japanese", "日本語"]),
    ("rus", &["russian", "русский", "русские"]),
    ("hin", &["hindi", "indian", "bollywood"]),
];

const MULTIPLE_LANGUAGE_WORDS: &[&str] = &["multilingual", "languages"];

const MULTIPLE_LANGUAGE_PHRASES: &[&str] = &[
    "multi-language",
    "your language",
    "desired language",
    "preferred language",
    "configured language",
    "translate subtitles",
];

/// Databases that host subtitles in dozens of languages.
const MULTILINGUAL_SUBTITLE_SOURCES: &[&str] = &[
    "opensubtitles", "subdl", "subsource", "subscene", "podnapisi", "yifysubtitles", "addic7ed",
    "thesubtitledb",
];

pub fn topics(manifest: &Manifest) -> Vec<&'static str> {
    let text = searchable_text(manifest);
    let words = words(&text);
    let types: HashSet<&str> = manifest
        .types
        .iter()
        .chain(manifest.catalogs.iter().map(|c| &c.media_type))
        .map(String::as_str)
        .collect();
    TOPIC_RULES
        .iter()
        .filter(|rule| {
            rule.types.iter().any(|t| types.contains(t))
                || rule.words.iter().any(|w| words.contains(w))
        })
        .map(|rule| rule.topic)
        .collect()
}

pub fn languages(manifest: &Manifest) -> Vec<&'static str> {
    let text = searchable_text(manifest);
    let words = words(&text);
    let mut found: Vec<&'static str> = LANGUAGE_WORDS
        .iter()
        .filter(|(_, hints)| hints.iter().any(|hint| words.contains(hint)))
        .map(|(language, _)| *language)
        .collect();

    let says_multiple = MULTIPLE_LANGUAGE_WORDS.iter().any(|w| words.contains(w))
        || MULTIPLE_LANGUAGE_PHRASES.iter().any(|p| text.contains(p));
    let multilingual_source = found.is_empty()
        && manifest.resource_names().contains(&"subtitles")
        && MULTILINGUAL_SUBTITLE_SOURCES.iter().any(|source| text.contains(source));
    if says_multiple || multilingual_source {
        found.push(MULTIPLE_LANGUAGES);
    }
    found
}

fn searchable_text(manifest: &Manifest) -> String {
    let description = manifest.description.as_deref().unwrap_or_default();
    format!("{} {description}", manifest.name).to_lowercase()
}

fn words(text: &str) -> HashSet<&str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(name: &str, description: &str, types: &[&str], resource: &str) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "id": "a", "version": "1", "name": name, "description": description,
            "types": types, "resources": [resource]
        }))
        .unwrap()
    }

    #[test]
    fn infers_topics_from_types_and_words() {
        let by_type = manifest("X", "", &["movie", "anime"], "stream");
        assert_eq!(topics(&by_type), ["movie", "anime"]);
        let by_word = manifest("Animes' season", "latest anime seasons", &["series"], "catalog");
        assert_eq!(topics(&by_word), ["series", "anime"]);
        let streaming = manifest("Streaming", "Netflix, Disney+ and more", &["movie"], "catalog");
        assert_eq!(topics(&streaming), ["movie"]);
    }

    #[test]
    fn infers_languages_from_text() {
        let language = |name, description| languages(&manifest(name, description, &[], "subtitles"));
        assert_eq!(language("LegendasDivx.pt", "Legendas em português"), ["por"]);
        assert_eq!(language("Exemplo", "Assista a FILMES dublados"), ["por"]);
        assert_eq!(language("TurkceAltyazi.Org", "tüm Türkçe altyazıları alır"), ["tur"]);
        assert_eq!(language("OpenSubtitles v3", ""), [MULTIPLE_LANGUAGES]);
        assert_eq!(language("RosettaSubs", "Subtitles in 30+ languages"), [MULTIPLE_LANGUAGES]);
        assert!(language("Clockrr", "Digital clock overlay").is_empty());
    }
}
