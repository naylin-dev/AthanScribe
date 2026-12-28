//! Myanmar text handling: Unicode/Zawgyi detection, conversion and cleanup.
//!
//! Canonical storage is always Myanmar Unicode. `raw_text` is never mutated by
//! anything in this module — every function returns a new `String`.
//!
//! Zawgyi conversion implements the core orthographic rules that differ from
//! Unicode: preposed vowels/medials (`ေ`, ra-hanging) are reordered, kinzi
//! (`ၤ` U+1064) expands to `င` + asat + virama, and the Zawgyi virama used as
//! a final asat becomes U+103A except in known Pali stacked consonants.
//! Zawgyi-extension code points U+1060–U+106F other than kinzi are preserved
//! unchanged.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

/// Script encoding used when rendering text for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    /// Standard Myanmar Unicode (canonical storage format).
    #[default]
    Unicode,
    /// Legacy Zawgyi encoding, offered for older viewers and fonts.
    Zawgyi,
}

impl Encoding {
    /// Stable string used in JSON payloads and headers.
    pub fn as_str(&self) -> &'static str {
        match self {
            Encoding::Unicode => "unicode",
            Encoding::Zawgyi => "zawgyi",
        }
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Encoding {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "unicode" => Ok(Encoding::Unicode),
            "zawgyi" => Ok(Encoding::Zawgyi),
            other => Err(CoreError::InvalidConfig(format!(
                "unknown encoding `{other}`"
            ))),
        }
    }
}

// Myanmar code points used by the conversion and detection rules.
const CONSONANT_START: char = '\u{1000}';
const CONSONANT_END: char = '\u{1021}';
const LETTER_NGA: char = '\u{1004}'; // င
const VIRAMA: char = '\u{1039}'; // ္
const ASAT: char = '\u{103A}'; // ်
const VOWEL_E: char = '\u{1031}'; // ေ
const MEDIAL_YA: char = '\u{103B}'; // ျ
const MEDIAL_RA: char = '\u{103C}'; // ြ
const MEDIAL_WA: char = '\u{103D}'; // ွ
const MEDIAL_HA: char = '\u{103E}'; // ှ
const KINZI: char = '\u{1064}'; // ၤ (Zawgyi kinzi)

/// Zawgyi consonants that legitimately keep the virama U+1039 in Unicode
/// because they form Pali stacked consonants (e.g. ဏ္ဍ, ဒ္ဓ, ဟ္မ).
const STACK_PAIRS: &[(char, char)] = &[
    ('\u{100F}', '\u{100D}'), // ဏ္ဍ
    ('\u{100F}', '\u{100B}'), // ဏ္ဋ
    ('\u{100F}', '\u{100F}'), // ဏ္ဏ
    ('\u{100F}', '\u{1010}'), // ဏ္တ
    ('\u{1012}', '\u{1013}'), // ဒ္ဓ
    ('\u{1012}', '\u{1012}'), // ဒ္ဒ
    ('\u{1013}', '\u{1013}'), // ဓ္ဓ
    ('\u{101F}', '\u{1019}'), // ဟ္မ
    ('\u{1017}', '\u{1017}'), // ဗ္ဗ
    ('\u{1007}', '\u{1008}'), // ဇ္ဈ
    ('\u{1007}', '\u{1007}'), // ဇ္ဇ
    ('\u{1010}', '\u{1011}'), // တ္ထ
    ('\u{101E}', '\u{101E}'), // သ္သ
    ('\u{1000}', '\u{1000}'), // က္က
    ('\u{1002}', '\u{1002}'), // ဂ္ဂ
];

fn is_consonant(c: char) -> bool {
    (CONSONANT_START..=CONSONANT_END).contains(&c)
}

fn is_medial(c: char) -> bool {
    matches!(c, MEDIAL_YA | MEDIAL_RA | MEDIAL_WA | MEDIAL_HA)
}

/// Whether `(previous, next)` is a preserved Pali stacked consonant pair.
fn is_stack_pair(previous: Option<char>, next: Option<char>) -> bool {
    match (previous, next) {
        (Some(prev), Some(next)) => STACK_PAIRS.contains(&(prev, next)),
        _ => false,
    }
}

fn is_kinzi(chars: &[char], index: usize) -> bool {
    // Unicode kinzi: U+1004 U+103A U+1039 + consonant
    index >= 2
        && chars[index] == VIRAMA
        && chars[index - 1] == ASAT
        && chars[index - 2] == LETTER_NGA
        && chars.get(index + 1).is_some_and(|c| is_consonant(*c))
}

/// Detect whether `text` is legacy Zawgyi or standard Unicode.
///
/// Empty input and ASCII-only input report [`Encoding::Unicode`]. Latin
/// characters mixed into Burmese text are ignored by the scorer.
pub fn detect_encoding(text: &str) -> Encoding {
    let chars: Vec<char> = text.chars().collect();
    let mut zawgyi_score: i32 = 0;
    let mut unicode_score: i32 = 0;

    for (i, &c) in chars.iter().enumerate() {
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();

        match c {
            KINZI => {
                // ၤ only exists in Zawgyi.
                zawgyi_score += 3;
            }
            VOWEL_E => {
                // `ေ` before a following consonant (optionally with medials in
                // between) is the Zawgyi preposed form; `ေ` after a consonant
                // is normal Unicode.
                let mut j = i + 1;
                while j < chars.len() && is_medial(chars[j]) && j <= i + 3 {
                    j += 1;
                }
                if chars.get(j).is_some_and(|c| is_consonant(*c)) {
                    zawgyi_score += 1;
                }
                if prev.is_some_and(is_consonant) {
                    unicode_score += 2;
                }
            }
            MEDIAL_YA | MEDIAL_RA => {
                // A medial directly before a consonant is the Zawgyi preposed
                // form; a medial after a consonant is normal Unicode.
                if next.is_some_and(is_consonant) {
                    zawgyi_score += 2;
                }
                if prev.is_some_and(is_consonant) {
                    if c == MEDIAL_RA {
                        unicode_score += 2;
                    } else {
                        unicode_score += 1;
                    }
                }
            }
            VIRAMA => {
                if is_kinzi(&chars, i) {
                    // Unicode kinzi uses U+1039 very deliberately.
                    unicode_score += 3;
                } else if is_stack_pair(prev, next) {
                    unicode_score += 1;
                } else {
                    // Zawgyi borrows U+1039 as the final asat.
                    zawgyi_score += 2;
                }
            }
            ASAT => {
                if prev.is_some_and(is_consonant) {
                    unicode_score += 1;
                }
            }
            '\u{1060}'..='\u{1063}' | '\u{1065}'..='\u{106F}' => {
                // Zawgyi extension code points in the Myanmar block.
                zawgyi_score += 3;
            }
            _ => {}
        }
    }

    if zawgyi_score == 0 && unicode_score == 0 {
        Encoding::Unicode
    } else if zawgyi_score > unicode_score {
        Encoding::Zawgyi
    } else {
        Encoding::Unicode
    }
}

/// Whether `text` looks like legacy Zawgyi.
pub fn is_zawgyi(text: &str) -> bool {
    detect_encoding(text) == Encoding::Zawgyi
}

/// Convert Zawgyi text to Myanmar Unicode.
///
/// Text that is already Unicode (or has no Myanmar characters) passes through
/// unchanged; conversion only runs when [`detect_encoding`] reports Zawgyi.
pub fn zawgyi_to_unicode(text: &str) -> String {
    if detect_encoding(text) != Encoding::Zawgyi {
        return text.to_string();
    }

    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + 4);
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // Preposed vowels/medials (ေ, ျ, ြ) before a consonant are moved after
        // the consonant and re-ordered into canonical Unicode medial order.
        if matches!(c, VOWEL_E | MEDIAL_YA | MEDIAL_RA) {
            let mut j = i;
            let mut has_e = false;
            let mut medials: Vec<char> = Vec::new();
            while j < chars.len() && matches!(chars[j], VOWEL_E | MEDIAL_YA | MEDIAL_RA) {
                match chars[j] {
                    VOWEL_E => has_e = true,
                    MEDIAL_YA => medials.push(MEDIAL_RA), // Zawgyi preposed ျ = Unicode ြ
                    MEDIAL_RA => medials.push(MEDIAL_YA), // swap for symmetry
                    _ => {}
                }
                j += 1;
            }
            if j < chars.len() && is_consonant(chars[j]) {
                medials.sort_unstable();
                out.push(chars[j]);
                out.extend(medials);
                if has_e {
                    out.push(VOWEL_E);
                }
                i = j + 1;
                continue;
            }
        }

        if c == KINZI {
            // [consonant] + ၤ  →  င + ် + ္ + [consonant]
            if let Some(base) = out.last().copied().filter(|last| is_consonant(*last)) {
                out.pop();
                out.push(LETTER_NGA);
                out.push(ASAT);
                out.push(VIRAMA);
                out.push(base);
            } else {
                out.push(KINZI);
            }
            i += 1;
            continue;
        }

        if c == VIRAMA {
            let prev = out.last().copied();
            let next = chars.get(i + 1).copied();
            if is_stack_pair(prev, next) {
                out.push(VIRAMA);
            } else {
                out.push(ASAT);
            }
            i += 1;
            continue;
        }

        out.push(c);
        i += 1;
    }

    out.into_iter().collect()
}

/// Convert Myanmar Unicode text to legacy Zawgyi.
///
/// Text that is already Zawgyi is passed through unchanged by these rules.
pub fn unicode_to_zawgyi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + 4);
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // Kinzi: င ် ္ + consonant  →  consonant + ၤ
        if c == LETTER_NGA
            && chars.get(i + 1) == Some(&ASAT)
            && chars.get(i + 2) == Some(&VIRAMA)
            && chars.get(i + 3).is_some_and(|c| is_consonant(*c))
        {
            let base = chars[i + 3];
            out.push(base);
            out.push(KINZI);
            i += 4;
            continue;
        }

        if is_consonant(c) {
            // Collect following medials and a preposed-vowel `ေ`.
            let mut j = i + 1;
            let mut has_e = false;
            let mut medials: Vec<char> = Vec::new();
            while j < chars.len() {
                match chars[j] {
                    VOWEL_E => {
                        has_e = true;
                        j += 1;
                    }
                    m if is_medial(m) => {
                        medials.push(m);
                        j += 1;
                    }
                    _ => break,
                }
            }

            if has_e || medials.contains(&MEDIAL_RA) {
                // Zawgyi stores `ေ` and ra-hanging before the consonant,
                // `ေ` first, then medials.
                if has_e {
                    out.push(VOWEL_E);
                }
                let ra_count = medials.iter().filter(|m| **m == MEDIAL_RA).count();
                out.extend(std::iter::repeat_n(MEDIAL_YA, ra_count));
                out.push(c);
                for m in medials.into_iter().filter(|m| *m != MEDIAL_RA) {
                    out.push(m);
                }
                i = j;
                continue;
            }
        }

        if c == ASAT {
            // Zawgyi writes final consonants with U+1039.
            out.push(VIRAMA);
            i += 1;
            continue;
        }

        out.push(c);
        i += 1;
    }

    out.into_iter().collect()
}

/// Render `text` in the requested output encoding.
pub fn convert_text(text: &str, encoding: Encoding) -> String {
    match encoding {
        Encoding::Unicode => text.to_string(),
        Encoding::Zawgyi => unicode_to_zawgyi(text),
    }
}

/// Convert an ordered list of texts with [`convert_text`], preserving order.
///
/// Zawgyi remains a preview/export rendering only; stored text stays
/// canonical Myanmar Unicode.
pub fn convert_texts(texts: &[String], encoding: Encoding) -> Vec<String> {
    texts
        .iter()
        .map(|text| convert_text(text, encoding))
        .collect()
}

/// Options for [`clean_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupOptions {
    /// Collapse runs of whitespace (including newlines) into a single space.
    pub collapse_whitespace: bool,
    /// Trim leading and trailing whitespace.
    pub trim: bool,
    /// Remove spaces placed directly before Myanmar punctuation `၊` / `။`.
    pub normalize_punctuation: bool,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            collapse_whitespace: true,
            trim: true,
            normalize_punctuation: true,
        }
    }
}

/// Lightweight Burmese text cleanup that never touches combining marks or
/// ligature-building sequences; it only adjusts whitespace and spacing around
/// `၊` (U+104A) and `။` (U+104B).
pub fn clean_text(text: &str, options: &CleanupOptions) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut pending_space = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if options.collapse_whitespace {
                if !cleaned.is_empty() {
                    pending_space = true;
                }
            } else {
                cleaned.push(ch);
            }
            continue;
        }
        if pending_space {
            cleaned.push(' ');
            pending_space = false;
        }
        cleaned.push(ch);
    }

    let mut result = cleaned;
    if options.trim {
        result = result.trim().to_string();
    }
    if options.normalize_punctuation {
        result = remove_space_before_punctuation(&result);
    }
    result
}

fn remove_space_before_punctuation(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\u{104A}' | '\u{104B}') {
            while matches!(out.last(), Some(' ')) {
                out.pop();
            }
        }
        out.push(ch);
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_parses_and_formats() {
        assert_eq!("unicode".parse::<Encoding>().ok(), Some(Encoding::Unicode));
        assert_eq!("Zawgyi".parse::<Encoding>().ok(), Some(Encoding::Zawgyi));
        assert!("klingon".parse::<Encoding>().is_err());
        assert_eq!(Encoding::Unicode.as_str(), "unicode");
        assert_eq!(Encoding::Zawgyi.as_str(), "zawgyi");
        assert_eq!(Encoding::default(), Encoding::Unicode);
    }

    #[test]
    fn detects_real_zawgyi_and_unicode_phrases() {
        // "မင်္ဂလာပါ" in Unicode vs "မဂၤလာပါ" in Zawgyi.
        assert_eq!(detect_encoding("မင်္ဂလာပါ"), Encoding::Unicode);
        assert!(is_zawgyi("မဂၤလာပါ"));

        // "နေကောင်းလား" in Unicode vs "ေနေကာင္းလား" in Zawgyi.
        assert_eq!(detect_encoding("နေကောင်းလား"), Encoding::Unicode);
        assert!(is_zawgyi("ေနေကာင္းလား"));

        // "မြန်မာ" in Unicode vs "ျမန္မာ" in Zawgyi.
        assert_eq!(detect_encoding("မြန်မာ"), Encoding::Unicode);
        assert!(is_zawgyi("ျမန္မာ"));

        // "ပြော" in Unicode vs "ေျပာ" in Zawgyi.
        assert_eq!(detect_encoding("ပြော"), Encoding::Unicode);
        assert!(is_zawgyi("ေျပာ"));

        // A longer Unicode sentence stays Unicode.
        assert_eq!(
            detect_encoding("AthanScribe မှ ကြိုဆိုပါတယ်"),
            Encoding::Unicode
        );
        assert!(!is_zawgyi("မင်္ဂလာပါ ကျွန်တော်"));
    }

    #[test]
    fn detects_mixed_latin_and_burmese() {
        assert!(is_zawgyi("Hello မဂၤလာပါ world"));
        assert!(is_zawgyi("AthanScribe ေနေကာင္းလား"));
        assert!(!is_zawgyi("Hello နေကောင်းလား world"));
        assert!(!is_zawgyi("AthanScribe မှ ကြိုဆိုပါတယ်"));
    }

    #[test]
    fn detects_empty_and_ascii_input_as_unicode() {
        assert_eq!(detect_encoding(""), Encoding::Unicode);
        assert_eq!(detect_encoding("   "), Encoding::Unicode);
        assert_eq!(detect_encoding("Hello, world!"), Encoding::Unicode);
        assert_eq!(detect_encoding("12345 - AthanScribe v0.1.0"), Encoding::Unicode);
        assert!(!is_zawgyi(""));
        assert!(!is_zawgyi("plain ascii"));
    }

    #[test]
    fn zawgyi_to_unicode_spot_checks() {
        assert_eq!(zawgyi_to_unicode("မဂၤလာပါ"), "မင်္ဂလာပါ");
        assert_eq!(zawgyi_to_unicode("ေနေကာင္းလား"), "နေကောင်းလား");
        assert_eq!(zawgyi_to_unicode("ျမန္မာ"), "မြန်မာ");
        assert_eq!(zawgyi_to_unicode("ေျပာ"), "ပြော");
        assert_eq!(
            zawgyi_to_unicode("Hello မဂၤလာပါ world"),
            "Hello မင်္ဂလာပါ world"
        );
        // Already-Unicode text passes through unchanged.
        assert_eq!(zawgyi_to_unicode("မင်္ဂလာပါ"), "မင်္ဂလာပါ");
        assert_eq!(zawgyi_to_unicode(""), "");
        assert_eq!(zawgyi_to_unicode("plain ascii"), "plain ascii");
        // Pali stacked consonant keeps the virama.
        assert_eq!(zawgyi_to_unicode("ပဏ္ဍိတ"), "ပဏ္ဍိတ");
    }

    #[test]
    fn unicode_to_zawgyi_spot_checks() {
        assert_eq!(unicode_to_zawgyi("မင်္ဂလာပါ"), "မဂၤလာပါ");
        assert_eq!(unicode_to_zawgyi("နေကောင်းလား"), "ေနေကာင္းလား");
        assert_eq!(unicode_to_zawgyi("မြန်မာ"), "ျမန္မာ");
        assert_eq!(unicode_to_zawgyi("ပြော"), "ေျပာ");
        assert_eq!(unicode_to_zawgyi(""), "");
        assert_eq!(unicode_to_zawgyi("plain ascii"), "plain ascii");
    }

    #[test]
    fn conversions_round_trip() {
        let unicode_samples = [
            "မင်္ဂလာပါ",
            "နေကောင်းလား",
            "မြန်မာ",
            "ပြော",
            "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆိုပါတယ်",
        ];
        for sample in unicode_samples {
            let zawgyi = unicode_to_zawgyi(sample);
            let back = zawgyi_to_unicode(&zawgyi);
            assert_eq!(back, sample, "round trip failed for `{sample}` via `{zawgyi}`");
        }

        let zawgyi_samples = ["မဂၤလာပါ", "ေနေကာင္းလား", "ျမန္မာ", "ေျပာ"];
        for sample in zawgyi_samples {
            let unicode = zawgyi_to_unicode(sample);
            let back = unicode_to_zawgyi(&unicode);
            assert_eq!(back, sample, "reverse round trip failed for `{sample}`");
        }
    }

    #[test]
    fn convert_text_respects_encoding_toggle() {
        let text = "မင်္ဂလာပါ";
        assert_eq!(convert_text(text, Encoding::Unicode), "မင်္ဂလာပါ");
        assert_eq!(convert_text(text, Encoding::Zawgyi), "မဂၤလာပါ");
    }

    #[test]
    fn bulk_conversion_matches_single_conversion_in_order() {
        let texts = vec![
            "မင်္ဂလာပါ".to_string(),
            "AthanScribe မှ ကြိုဆိုပါတယ်".to_string(),
            String::new(),
            "အသံဖိုင်ကို အပိုင်းများခွဲ၍".to_string(),
            "AthanScribe".to_string(),
        ];
        for encoding in [Encoding::Unicode, Encoding::Zawgyi] {
            let bulk = convert_texts(&texts, encoding);
            let single: Vec<String> = texts
                .iter()
                .map(|text| convert_text(text, encoding))
                .collect();
            assert_eq!(bulk, single, "bulk != single for {encoding}");
            assert_eq!(bulk.len(), texts.len());
            for (index, original) in texts.iter().enumerate() {
                assert_eq!(bulk[index], convert_text(original, encoding));
            }
        }
        // Zawgyi really converts Burmese while leaving ASCII and order intact.
        let zawgyi = convert_texts(&texts, Encoding::Zawgyi);
        assert_ne!(zawgyi[0], texts[0]);
        assert_eq!(zawgyi[1], convert_text(&texts[1], Encoding::Zawgyi));
        assert_eq!(zawgyi[2], "");
        assert_eq!(zawgyi[4], "AthanScribe");
    }

    #[test]
    fn clean_text_normalizes_whitespace_and_punctuation() {
        let cleaned = clean_text("  မင်္ဂလာပါ \n\t  ကျွန်တော်  ", &CleanupOptions::default());
        assert_eq!(cleaned, "မင်္ဂလာပါ ကျွန်တော်");

        // Spaces before Myanmar punctuation are removed, ligatures untouched.
        let cleaned = clean_text("ပြီးပါပြီ ။ နောက်တစ်ကြောင်း ၊ ဒီလိုပဲ", &CleanupOptions::default());
        assert_eq!(cleaned, "ပြီးပါပြီ။ နောက်တစ်ကြောင်း၊ ဒီလိုပဲ");

        // Default options keep combining marks intact.
        let original = "မင်္ဂလာပါခင်ဗျာ";
        assert_eq!(clean_text(original, &CleanupOptions::default()), original);

        let keep_ws = CleanupOptions {
            collapse_whitespace: false,
            trim: false,
            normalize_punctuation: false,
        };
        assert_eq!(clean_text(" a  b ", &keep_ws), " a  b ");

        let punctuation_off = CleanupOptions {
            normalize_punctuation: false,
            ..CleanupOptions::default()
        };
        assert_eq!(clean_text("ပြီးပါပြီ ။", &punctuation_off), "ပြီးပါပြီ ။");
    }
}
