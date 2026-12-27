//! Languages, by any of the codes that files and add-ons use for them.

/// A language with its two letter code, its three letter codes and its name.
#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    pub code: &'static str,
    others: &'static [&'static str],
    pub name: &'static str,
}

impl Language {
    /// All codes, the way mpv wants its list of preferred languages.
    pub fn codes(&self) -> String {
        let mut codes = vec![self.code];
        codes.extend(self.others);
        codes.join(",")
    }
}

const fn language(
    code: &'static str,
    others: &'static [&'static str],
    name: &'static str,
) -> Language {
    Language { code, others, name }
}

/// Sorted by name. The odd codes are the ones OpenSubtitles made up.
pub const LANGUAGES: &[Language] = &[
    language("sq", &["alb", "sqi"], "Albanian"),
    language("ar", &["ara"], "Arabic"),
    language("hy", &["arm", "hye"], "Armenian"),
    language("az", &["aze"], "Azerbaijani"),
    language("eu", &["baq", "eus"], "Basque"),
    language("be", &["bel"], "Belarusian"),
    language("bn", &["ben"], "Bengali"),
    language("bs", &["bos"], "Bosnian"),
    language("bg", &["bul"], "Bulgarian"),
    language("my", &["bur", "mya"], "Burmese"),
    language("ca", &["cat"], "Catalan"),
    language("zh", &["chi", "zho", "zht", "zhe"], "Chinese"),
    language("hr", &["hrv", "scr"], "Croatian"),
    language("cs", &["cze", "ces"], "Czech"),
    language("da", &["dan"], "Danish"),
    language("nl", &["dut", "nld"], "Dutch"),
    language("en", &["eng"], "English"),
    language("eo", &["epo"], "Esperanto"),
    language("et", &["est"], "Estonian"),
    language("fi", &["fin"], "Finnish"),
    language("fr", &["fre", "fra"], "French"),
    language("gl", &["glg"], "Galician"),
    language("ka", &["geo", "kat"], "Georgian"),
    language("de", &["ger", "deu"], "German"),
    language("el", &["gre", "ell"], "Greek"),
    language("he", &["heb", "iw"], "Hebrew"),
    language("hi", &["hin"], "Hindi"),
    language("hu", &["hun"], "Hungarian"),
    language("is", &["ice", "isl"], "Icelandic"),
    language("id", &["ind"], "Indonesian"),
    language("ga", &["gle"], "Irish"),
    language("it", &["ita"], "Italian"),
    language("ja", &["jpn"], "Japanese"),
    language("kn", &["kan"], "Kannada"),
    language("kk", &["kaz"], "Kazakh"),
    language("km", &["khm"], "Khmer"),
    language("ko", &["kor"], "Korean"),
    language("ku", &["kur"], "Kurdish"),
    language("lv", &["lav"], "Latvian"),
    language("lt", &["lit"], "Lithuanian"),
    language("mk", &["mac", "mkd"], "Macedonian"),
    language("ms", &["may", "msa"], "Malay"),
    language("ml", &["mal"], "Malayalam"),
    language("mr", &["mar"], "Marathi"),
    language("mn", &["mon"], "Mongolian"),
    language("ne", &["nep"], "Nepali"),
    language("no", &["nor", "nob", "nno", "nb", "nn"], "Norwegian"),
    language("fa", &["per", "fas"], "Persian"),
    language("pl", &["pol"], "Polish"),
    language("pt", &["por"], "Portuguese"),
    language("pt-br", &["pob", "pb"], "Portuguese (Brazil)"),
    language("ro", &["rum", "ron"], "Romanian"),
    language("ru", &["rus"], "Russian"),
    language("sr", &["srp", "scc"], "Serbian"),
    language("si", &["sin"], "Sinhala"),
    language("sk", &["slo", "slk"], "Slovak"),
    language("sl", &["slv"], "Slovenian"),
    language("es", &["spa", "spl", "spn"], "Spanish"),
    language("sw", &["swa"], "Swahili"),
    language("sv", &["swe"], "Swedish"),
    language("tl", &["tgl", "fil"], "Tagalog"),
    language("ta", &["tam"], "Tamil"),
    language("te", &["tel"], "Telugu"),
    language("th", &["tha"], "Thai"),
    language("tr", &["tur"], "Turkish"),
    language("uk", &["ukr"], "Ukrainian"),
    language("ur", &["urd"], "Urdu"),
    language("uz", &["uzb"], "Uzbek"),
    language("vi", &["vie"], "Vietnamese"),
    language("cy", &["wel", "cym"], "Welsh"),
];

/// Finds a language by any of its codes, or by its English name.
pub fn find(code: &str) -> Option<&'static Language> {
    let code = code.trim().to_ascii_lowercase().replace('_', "-");
    let known = |code: &str| {
        LANGUAGES.iter().find(|language| {
            language.code == code
                || language.others.contains(&code)
                || language.name.eq_ignore_ascii_case(code)
        })
    };
    // Regions only matter where the table has them, so `en-US` is plain English.
    known(&code).or_else(|| known(code.split_once('-')?.0))
}

/// The name to show for a code, or the code itself when nobody knows it.
pub fn name(code: &str) -> String {
    match (find(code), code.trim()) {
        (Some(language), _) => language.name.to_owned(),
        (None, "" | "und" | "unknown") => "Unknown language".to_owned(),
        (None, other) => other.to_uppercase(),
    }
}

/// Whether two codes mean the same language.
pub fn is_same(a: &str, b: &str) -> bool {
    match (find(a), find(b)) {
        (Some(a), Some(b)) => a == b,
        (None, None) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_spelling() {
        for code in ["cs", "cze", "ces", "CZE", "cs-CZ", "Czech"] {
            assert_eq!(name(code), "Czech", "{code}");
        }
        assert_eq!(name("pob"), "Portuguese (Brazil)");
        assert_eq!(name("pt_BR"), "Portuguese (Brazil)");
        assert_eq!(name("pt-PT"), "Portuguese");
        assert_eq!(name("en-US"), "English");
        assert_eq!(name("tlh"), "TLH");
        assert_eq!(name("und"), "Unknown language");
        assert_eq!(
            find("cs").map(Language::codes).as_deref(),
            Some("cs,cze,ces")
        );
    }

    #[test]
    fn compares_by_meaning() {
        assert!(is_same("eng", "en"));
        assert!(is_same("xx", "XX"));
        assert!(!is_same("pob", "por"));
        assert!(!is_same("xx", "en"));
    }

    #[test]
    fn the_table_is_sorted_and_unambiguous() {
        assert!(LANGUAGES.windows(2).all(|pair| pair[0].name < pair[1].name));
        let mut codes: Vec<&str> = LANGUAGES
            .iter()
            .flat_map(|language| {
                std::iter::once(language.code).chain(language.others.iter().copied())
            })
            .collect();
        let count = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), count);
    }
}
