//! Facts about a stream, read out of the text add-ons put next to it.
//!
//! The protocol has no fields for resolution, size or seeds. Add-ons like Torrentio write
//! them into the title with emoji as labels. This module reads that text back into facts,
//! so the interface can set them in columns and sort by them.

/// What is known about the file behind a stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    /// The name of the release, without the decoration around it.
    pub name: String,
    /// Lines of the picture, `2160` for 4K.
    pub height: Option<u32>,
    pub medium: Option<&'static str>,
    pub codec: Option<&'static str>,
    pub ten_bit: bool,
    pub dolby_vision: bool,
    pub hdr: Option<&'static str>,
    pub audio: Option<String>,
    pub languages: Vec<&'static str>,
    pub bytes: Option<u64>,
    pub seeds: Option<u32>,
    /// The site the release was found on.
    pub indexer: Option<String>,
    /// For debrid services: whether the file is ready there or has to be fetched first.
    pub cached: Option<bool>,
    /// Filmed off a cinema screen.
    pub is_recording: bool,
}

impl Release {
    /// Reads the facts out of a stream's label, its details and its file name.
    pub fn read(label: &str, details: &str, file: Option<&str>) -> Self {
        let mut release = Self::default();
        let mut name = None;

        for line in details
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if release.read_labelled(line) || release.read_languages(line) {
                continue;
            }
            if name.is_none() && !opens_with_decoration(line) {
                name = Some(plain(line)).filter(|name| !name.is_empty());
            }
        }

        let file = file.map(plain).filter(|file| !file.is_empty());
        let everything = format!("{label} {details} {}", file.as_deref().unwrap_or_default());
        let words = Words::of(&everything);

        release.height = Words::of(label)
            .height()
            .or_else(|| file.as_deref().and_then(|file| Words::of(file).height()))
            .or_else(|| words.height());
        release.medium = words.medium();
        release.codec = words.codec();
        release.ten_bit = words.any(&["10bit", "hi10p"]) || words.phrase("10 bit");
        release.dolby_vision =
            words.any(&["dv", "dovi", "dolbyvision"]) || words.phrase("dolby vision");
        release.hdr = if words.any(&["hdr10+", "hdr10plus"]) {
            Some("HDR10+")
        } else if words.any(&["hdr", "hdr10"]) {
            Some("HDR")
        } else {
            None
        };
        release.audio = words.audio(&everything);
        release.is_recording = words.any(&[
            "cam", "camrip", "hdcam", "hdts", "telesync", "hdtc", "telecine", "tsrip",
        ]) || Words::of(label).any(&["ts", "tc", "scr"]);
        if release.is_recording {
            release.medium = Some("Cinema recording");
        }
        release.bytes = release.bytes.or_else(|| size_in(details));
        release.seeds = release.seeds.or_else(|| seeds_in(details));
        release.cached = cached_in(label);
        release.name = name.or(file).unwrap_or_else(|| plain(label));
        release
    }

    /// The facts that do not have a column of their own, in reading order.
    pub fn facts(&self) -> Vec<String> {
        let mut facts = Vec::new();
        if self.dolby_vision {
            facts.push("Dolby Vision".to_owned());
        }
        facts.extend(self.hdr.map(str::to_owned));
        facts.extend(self.medium.map(str::to_owned));
        match (self.codec, self.ten_bit) {
            (Some(codec), true) => facts.push(format!("{codec} 10-bit")),
            (Some(codec), false) => facts.push(codec.to_owned()),
            (None, true) => facts.push("10-bit".to_owned()),
            (None, false) => {}
        }
        facts.extend(self.audio.clone());
        facts
    }

    /// Reads a line such as `👤 49 💾 4.35 GB ⚙️ YTS`. Returns whether it was one.
    fn read_labelled(&mut self, line: &str) -> bool {
        let labels: Vec<(usize, char)> = line
            .char_indices()
            .filter(|(_, c)| "👤👥🌱💾📦⚙🔎🔍🔗".contains(*c))
            .collect();
        for (index, (start, label)) in labels.iter().enumerate() {
            let end = labels.get(index + 1).map_or(line.len(), |(next, _)| *next);
            let value = plain(&line[start + label.len_utf8()..end]);
            match label {
                '👤' | '👥' | '🌱' => self.seeds = first_number(&value).or(self.seeds),
                '💾' | '📦' => self.bytes = size_in(&value).or(self.bytes),
                _ if !value.is_empty() => self.indexer = Some(value),
                _ => {}
            }
        }
        !labels.is_empty()
    }

    /// Reads a line made of flags, such as `Multi Subs / 🇬🇧 / 🇮🇹`.
    fn read_languages(&mut self, line: &str) -> bool {
        let letters: Vec<char> = line
            .chars()
            .filter(|c| ('\u{1F1E6}'..='\u{1F1FF}').contains(c))
            .map(|c| char::from_u32(u32::from(c) - 0x1F1E6 + u32::from('A')).unwrap_or_default())
            .collect();
        for flag in letters.chunks_exact(2) {
            if let Some(language) = language_of(&flag.iter().collect::<String>())
                && !self.languages.contains(&language)
            {
                self.languages.push(language);
            }
        }
        let rest = plain(line).to_lowercase();
        let only_notes = rest
            .split('/')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .all(|part| ["multi audio", "dual audio", "multi subs", "dubbed"].contains(&part));
        only_notes && !line.is_empty()
    }
}

/// The words of a release name, lowercase and without punctuation.
struct Words {
    list: Vec<String>,
    joined: String,
}

impl Words {
    fn of(text: &str) -> Self {
        let list: Vec<String> = text
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '+')
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        let joined = format!(" {} ", list.join(" "));
        Self { list, joined }
    }

    fn any(&self, words: &[&str]) -> bool {
        self.list.iter().any(|word| words.contains(&word.as_str()))
    }

    fn starts(&self, prefix: &str) -> bool {
        self.list.iter().any(|word| word.starts_with(prefix))
    }

    fn phrase(&self, phrase: &str) -> bool {
        self.joined.contains(&format!(" {phrase} "))
    }

    fn height(&self) -> Option<u32> {
        if self.any(&["4k", "uhd", "2160p"]) {
            return Some(2160);
        }
        self.list.iter().find_map(|word| {
            let digits = word.strip_suffix(['p', 'i'])?;
            digits
                .parse()
                .ok()
                .filter(|height| (240..=4320).contains(height))
        })
    }

    fn medium(&self) -> Option<&'static str> {
        let is_disc = self.any(&["bluray", "bdremux", "bdrip", "brrip", "bd", "bdmv"])
            || self.phrase("blu ray");
        if self.list.iter().any(|word| word.contains("remux")) {
            Some("Remux")
        } else if is_disc {
            Some("BluRay")
        } else if self.any(&["webdl"]) || self.phrase("web dl") {
            Some("WEB-DL")
        } else if self.any(&["webrip"]) || self.phrase("web rip") {
            Some("WEBRip")
        } else if self.any(&["web"]) {
            Some("WEB")
        } else if self.any(&["hdtv"]) {
            Some("HDTV")
        } else if self.any(&["hdrip"]) {
            Some("HDRip")
        } else if self.any(&["dvd", "dvdrip", "dvd5", "dvd9"]) {
            Some("DVD")
        } else {
            None
        }
    }

    fn codec(&self) -> Option<&'static str> {
        if self.any(&["hevc", "x265", "h265"]) || self.phrase("h 265") {
            Some("HEVC")
        } else if self.any(&["av1"]) {
            Some("AV1")
        } else if self.any(&["avc", "x264", "h264"]) || self.phrase("h 264") {
            Some("H.264")
        } else if self.any(&["xvid", "divx"]) {
            Some("XviD")
        } else {
            None
        }
    }

    fn audio(&self, text: &str) -> Option<String> {
        let atmos = self.any(&["atmos"]);
        let format = if self.starts("truehd") {
            if atmos { "TrueHD Atmos" } else { "TrueHD" }
        } else if self.phrase("dts hd") || self.starts("dtshd") {
            "DTS-HD"
        } else if self.any(&["dtsx"]) || self.phrase("dts x") {
            "DTS:X"
        } else if self.starts("dts") {
            "DTS"
        } else if atmos {
            "Atmos"
        } else if self.starts("ddp") || self.starts("dd+") || self.starts("eac3") {
            "Dolby Digital+"
        } else if self.starts("ac3") || self.starts("dd5") || self.any(&["dd"]) {
            "Dolby Digital"
        } else if self.starts("flac") {
            "FLAC"
        } else if self.starts("lpcm") || self.starts("pcm") {
            "PCM"
        } else if self.starts("aac") {
            "AAC"
        } else if self.starts("opus") {
            "Opus"
        } else {
            return None;
        };
        Some(match channels_in(text) {
            Some(channels) => format!("{format} {channels}"),
            None => format.to_owned(),
        })
    }
}

/// Finds a channel layout that is not part of a longer number, as in `S05.1080p`.
fn channels_in(text: &str) -> Option<&'static str> {
    ["7.1", "5.1", "2.0"].into_iter().find(|channels| {
        text.match_indices(channels).any(|(start, found)| {
            let before = text[..start].chars().next_back();
            let after = text[start + found.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_digit())
                && !after.is_some_and(|c| c.is_ascii_digit())
        })
    })
}

/// Reads the first size in a text, like `4.35 GB`.
fn size_in(text: &str) -> Option<u64> {
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let units: [(&str, f64); 6] = [
        ("tb", 1e12),
        ("tib", 1_099_511_627_776.0),
        ("gb", 1e9),
        ("gib", 1_073_741_824.0),
        ("mb", 1e6),
        ("mib", 1_048_576.0),
    ];
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_digit() || b".,".contains(&bytes[index]))
        {
            index += 1;
        }
        let number = lower[start..index].replace(',', ".");
        let unit: String = lower[index..]
            .trim_start()
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        if let Some((_, scale)) = units.iter().find(|(name, _)| *name == unit)
            && let Ok(number) = number.trim_end_matches('.').parse::<f64>()
        {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "sizes are positive and far below 2^53"
            )]
            return Some((number * scale) as u64);
        }
    }
    None
}

/// Reads seeds that are spelled out, like `Seeders: 12`.
fn seeds_in(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();
    let start = ["seeders", "seeds", "seeder"]
        .iter()
        .find_map(|word| lower.find(word).map(|start| start + word.len()))?;
    let rest = lower[start..].trim_start_matches([':', ' ', '=']);
    rest.starts_with(|c: char| c.is_ascii_digit())
        .then(|| first_number(rest))
        .flatten()
}

fn first_number(text: &str) -> Option<u32> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Reads the debrid marks in labels like `[RD+] Torrentio` and `[RD download] Torrentio`.
fn cached_in(label: &str) -> Option<bool> {
    if label.contains('⚡') {
        return Some(true);
    }
    if label.contains('⬇') || label.contains('⏳') {
        return Some(false);
    }
    let start = label.find('[')?;
    let mark = &label[start + 1..start + label[start..].find(']')?];
    if mark.ends_with('+') {
        Some(true)
    } else if mark.ends_with("download") {
        Some(false)
    } else {
        None
    }
}

fn is_decoration(c: char) -> bool {
    matches!(u32::from(c),
        0x1F000..=0x1FAFF      // pictographs, flags
        | 0x2300..=0x23FF      // clocks and media symbols
        | 0x2500..=0x27BF      // boxes, stars, dingbats
        | 0x2B00..=0x2BFF
        | 0xFE00..=0xFE0F      // variation selectors
        | 0x200B..=0x200D
        | 0x20E3
        | 0xE0020..=0xE007F)
}

/// Whether a line is a fact with an emoji label rather than a name. A name may still have
/// a document or film symbol in front.
fn opens_with_decoration(line: &str) -> bool {
    line.chars()
        .next()
        .is_some_and(|c| is_decoration(c) && !"📄📁📂🗂🎬🎥🎞🍿📺".contains(c))
}

/// Text without emoji and doubled spaces.
pub fn plain(text: &str) -> String {
    let kept: String = text
        .chars()
        .map(|c| {
            if is_decoration(c) || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The language add-ons mean by a country's flag.
fn language_of(country: &str) -> Option<&'static str> {
    Some(match country {
        "GB" | "US" => "English",
        "CZ" => "Czech",
        "SK" => "Slovak",
        "DE" => "German",
        "FR" => "French",
        "ES" => "Spanish",
        "MX" => "Latin American Spanish",
        "IT" => "Italian",
        "PT" => "Portuguese",
        "BR" => "Brazilian Portuguese",
        "NL" => "Dutch",
        "PL" => "Polish",
        "RU" => "Russian",
        "UA" => "Ukrainian",
        "HU" => "Hungarian",
        "RO" => "Romanian",
        "BG" => "Bulgarian",
        "RS" => "Serbian",
        "HR" => "Croatian",
        "SI" => "Slovenian",
        "GR" => "Greek",
        "TR" => "Turkish",
        "SE" => "Swedish",
        "NO" => "Norwegian",
        "DK" => "Danish",
        "FI" => "Finnish",
        "EE" => "Estonian",
        "LV" => "Latvian",
        "LT" => "Lithuanian",
        "JP" => "Japanese",
        "KR" => "Korean",
        "CN" => "Chinese",
        "TW" => "Taiwanese",
        "IN" => "Hindi",
        "TH" => "Thai",
        "VN" => "Vietnamese",
        "ID" => "Indonesian",
        "MY" => "Malay",
        "SA" => "Arabic",
        "IR" => "Persian",
        "IL" => "Hebrew",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_torrentio() {
        let release = Release::read(
            "Torrentio\n4k HDR",
            "Night Of The Living Dead 1968 Upscaled BluRay 2160p HDR10 HEVC LPCM 1.0 x265-E\n\
             👤 4 💾 15.77 GB ⚙️ 1337x\n🇬🇧 / 🇪🇸",
            Some("Night Of The Living Dead 1968.mkv"),
        );
        assert_eq!(release.height, Some(2160));
        assert_eq!(release.seeds, Some(4));
        assert_eq!(release.bytes, Some(15_770_000_000));
        assert_eq!(release.indexer.as_deref(), Some("1337x"));
        assert_eq!(release.languages, ["English", "Spanish"]);
        assert_eq!(release.facts(), ["HDR", "BluRay", "HEVC", "PCM"]);
        assert!(
            release
                .name
                .starts_with("Night Of The Living Dead 1968 Upscaled")
        );
        assert_eq!(release.cached, None);
    }

    #[test]
    fn the_label_decides_the_resolution() {
        let release = Release::read(
            "Torrentio\n4k",
            "Sintel [2010] Ultra Hi-Def 4K 1744p DTS DD x264\n👤 0 💾 4.93 GB ⚙️ ThePirateBay",
            None,
        );
        assert_eq!(release.height, Some(2160));
        assert_eq!(release.seeds, Some(0));
        assert_eq!(release.audio.as_deref(), Some("DTS"));

        let odd = Release::read("Torrentio\n1226p", "Sintel (2010) h.264 2880x1226", None);
        assert_eq!((odd.height, odd.codec), (Some(1226), Some("H.264")));
    }

    #[test]
    fn a_pack_is_named_after_its_first_line() {
        let release = Release::read(
            "Torrentio\n1080p",
            "sintel.-2010.1080p\nSintel.2010.1080p.mp4\n👤 3 💾 87.91 MB ⚙️ EXT\n🇬🇧 / 🇷🇺 / 🇬🇧",
            Some("Sintel.2010.1080p.mp4"),
        );
        assert_eq!(release.name, "sintel.-2010.1080p");
        assert_eq!(release.bytes, Some(87_910_000));
        assert_eq!(release.languages, ["English", "Russian"]);
    }

    #[test]
    fn languages_may_come_with_notes() {
        let release = Release::read(
            "Torrentio",
            "Sintel [H264 - Eng]\n👤 0 💾 441.52 MB ⚙️ ThePirateBay\nMulti Subs / 🇬🇧",
            None,
        );
        assert_eq!(release.name, "Sintel [H264 - Eng]");
        assert_eq!(release.languages, ["English"]);
    }

    #[test]
    fn debrid_marks() {
        let cached = |label| Release::read(label, "", None).cached;
        assert_eq!(cached("[RD+] Torrentio\n1080p"), Some(true));
        assert_eq!(cached("[RD download] Torrentio\n1080p"), Some(false));
        assert_eq!(cached("[TB⚡] Comet 1080p"), Some(true));
        assert_eq!(cached("Torrentio\n1080p"), None);
    }

    #[test]
    fn other_layouts() {
        let public_domain = Release::read("1080p", "💾 1.51 GB", None);
        assert_eq!(public_domain.height, Some(1080));
        assert_eq!(public_domain.bytes, Some(1_510_000_000));
        assert_eq!(public_domain.name, "1080p");

        let comet = Release::read(
            "[RD⚡] Comet 2160p",
            "📄 Sintel.2010.2160p.WEB-DL.DV.HDR10+.DDP5.1.H.265\n💿 WEB-DL|HEVC\n💾 5 GB 🔎 Sintel Index",
            None,
        );
        assert_eq!(
            comet.name,
            "Sintel.2010.2160p.WEB-DL.DV.HDR10+.DDP5.1.H.265"
        );
        assert_eq!(
            comet.facts(),
            [
                "Dolby Vision",
                "HDR10+",
                "WEB-DL",
                "HEVC",
                "Dolby Digital+ 5.1"
            ]
        );
        assert_eq!(comet.indexer.as_deref(), Some("Sintel Index"));

        let spelled = Release::read("Direct", "Seeders: 12, size 700 MiB", None);
        assert_eq!(
            (spelled.seeds, spelled.bytes),
            (Some(12), Some(734_003_200))
        );
    }

    #[test]
    fn channels_are_not_read_from_resolutions() {
        assert_eq!(channels_in("Show.S05.1080p.AAC"), None);
        assert_eq!(channels_in("DTS-HD.MA.5.1-GRP"), Some("5.1"));
        assert_eq!(channels_in("TrueHD 7.1 Atmos"), Some("7.1"));
    }

    #[test]
    fn recordings_are_marked() {
        assert!(Release::read("Torrentio\nCAM", "Film 2026 HDCAM", None).is_recording);
        assert!(!Release::read("Torrentio\n1080p", "Film 2026 1080p.ts", None).is_recording);
    }

    #[test]
    fn nothing_known_still_has_a_name() {
        let release = Release::read("🎬 Watch here", "", None);
        assert_eq!(release.name, "Watch here");
        assert_eq!(release.facts(), Vec::<String>::new());
    }
}
