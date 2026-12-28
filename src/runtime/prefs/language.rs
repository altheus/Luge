// ISO aliases from Silo Android ba1894e0, SubtitleLanguage.kt (AGPL-3.0).
// English ICU names and regional labels from Luge languageNames.ts.
use serde_json::{json, Value};

fn primary(code: &str) -> Option<&'static str> {
    Some(match code {
        "aar" => "aa", "abk" => "ab", "ave" => "ae", "afr" => "af", "aka" => "ak", "amh" => "am",
        "arg" => "an", "ara" => "ar", "asm" => "as", "ava" => "av", "aym" => "ay", "aze" => "az",
        "bak" => "ba", "bel" => "be", "bul" => "bg", "bih" => "bh", "bis" => "bi", "bam" => "bm",
        "ben" => "bn", "tib" | "bod" => "bo", "bre" => "br", "bos" => "bs", "cat" => "ca",
        "che" => "ce", "cha" => "ch", "cos" => "co", "cre" => "cr", "cze" | "ces" => "cs",
        "chu" => "cu", "chv" => "cv", "wel" | "cym" => "cy", "dan" => "da", "ger" | "deu" => "de",
        "div" => "dv", "dzo" => "dz", "ewe" => "ee", "gre" | "ell" => "el", "eng" => "en",
        "epo" => "eo", "spa" => "es", "est" => "et", "baq" | "eus" => "eu", "per" | "fas" => "fa",
        "ful" => "ff", "fin" => "fi", "fij" => "fj", "fao" => "fo", "fre" | "fra" => "fr",
        "fry" => "fy", "gle" => "ga", "gla" => "gd", "glg" => "gl", "grn" => "gn", "guj" => "gu",
        "glv" => "gv", "hau" => "ha", "heb" => "he", "hin" => "hi", "hmo" => "ho", "hrv" => "hr",
        "hat" => "ht", "hun" => "hu", "arm" | "hye" => "hy", "her" => "hz", "ina" => "ia",
        "ind" => "id", "ile" => "ie", "ibo" => "ig", "iii" => "ii", "ipk" => "ik", "ido" => "io",
        "ice" | "isl" => "is", "ita" => "it", "iku" => "iu", "jpn" => "ja", "jav" => "jv",
        "geo" | "kat" => "ka", "kon" => "kg", "kik" => "ki", "kua" => "kj", "kaz" => "kk",
        "kal" => "kl", "khm" => "km", "kan" => "kn", "kor" => "ko", "kau" => "kr", "kas" => "ks",
        "kur" => "ku", "kom" => "kv", "cor" => "kw", "kir" => "ky", "lat" => "la", "ltz" => "lb",
        "lug" => "lg", "lim" => "li", "lin" => "ln", "lao" => "lo", "lit" => "lt", "lub" => "lu",
        "lav" => "lv", "mlg" => "mg", "mah" => "mh", "mao" | "mri" => "mi", "mac" | "mkd" => "mk",
        "mal" => "ml", "mon" => "mn", "mar" => "mr", "may" | "msa" => "ms", "mlt" => "mt",
        "bur" | "mya" => "my", "nau" => "na", "nob" => "nb", "nde" => "nd", "nep" => "ne",
        "ndo" => "ng", "dut" | "nld" => "nl", "nno" => "nn", "nor" => "no", "nbl" => "nr",
        "nav" => "nv", "nya" => "ny", "oci" => "oc", "oji" => "oj", "orm" => "om", "ori" => "or",
        "oss" => "os", "pan" => "pa", "pli" => "pi", "pol" => "pl", "pus" => "ps", "por" => "pt",
        "que" => "qu", "roh" => "rm", "run" => "rn", "rum" | "ron" => "ro", "rus" => "ru",
        "kin" => "rw", "san" => "sa", "srd" => "sc", "snd" => "sd", "sme" => "se", "sag" => "sg",
        "sin" => "si", "slo" | "slk" => "sk", "slv" => "sl", "smo" => "sm", "sna" => "sn",
        "som" => "so", "alb" | "sqi" => "sq", "srp" => "sr", "ssw" => "ss", "sot" => "st",
        "sun" => "su", "swe" => "sv", "swa" => "sw", "tam" => "ta", "tel" => "te", "tgk" => "tg",
        "tha" => "th", "tir" => "ti", "tuk" => "tk", "tgl" => "tl", "tsn" => "tn", "ton" => "to",
        "tur" => "tr", "tso" => "ts", "tat" => "tt", "twi" => "tw", "tah" => "ty", "uig" => "ug",
        "ukr" => "uk", "urd" => "ur", "uzb" => "uz", "ven" => "ve", "vie" => "vi", "vol" => "vo",
        "wln" => "wa", "wol" => "wo", "xho" => "xh", "yid" => "yi", "yor" => "yo", "zha" => "za",
        "chi" | "zho" => "zh", "zul" => "zu",
        _ => return None,
    })
}

fn english(code: &str) -> Option<&'static str> {
    Some(match code {
        "aa" => "Afar", "ab" => "Abkhazian", "ae" => "Avestan", "af" => "Afrikaans",
        "ak" | "tw" => "Akan", "am" => "Amharic", "an" => "Aragonese", "ar" => "Arabic",
        "as" => "Assamese", "av" => "Avaric", "ay" => "Aymara", "az" => "Azerbaijani",
        "ba" => "Bashkir", "be" => "Belarusian", "bg" => "Bulgarian", "bh" => "Bhojpuri",
        "bi" => "Bislama", "bm" => "Bambara", "bn" => "Bangla", "bo" => "Tibetan", "br" => "Breton",
        "bs" => "Bosnian", "ca" => "Catalan", "ce" => "Chechen", "ch" => "Chamorro", "co" => "Corsican",
        "cr" => "Cree", "cs" => "Czech", "cu" => "Church Slavic", "cv" => "Chuvash", "cy" => "Welsh",
        "da" => "Danish", "de" => "German", "dv" => "Divehi", "dz" => "Dzongkha", "ee" => "Ewe",
        "el" => "Greek", "en" => "English", "eo" => "Esperanto", "es" => "Spanish", "et" => "Estonian",
        "eu" => "Basque", "fa" => "Persian", "ff" => "Fula", "fi" => "Finnish", "fj" => "Fijian",
        "fo" => "Faroese", "fr" => "French", "fy" => "Western Frisian", "ga" => "Irish",
        "gd" => "Scottish Gaelic", "gl" => "Galician", "gn" => "Guarani", "gu" => "Gujarati",
        "gv" => "Manx", "ha" => "Hausa", "he" => "Hebrew", "hi" => "Hindi", "ho" => "Hiri Motu",
        "hr" => "Croatian", "ht" => "Haitian Creole", "hu" => "Hungarian", "hy" => "Armenian",
        "hz" => "Herero", "ia" => "Interlingua", "id" => "Indonesian", "ie" => "Interlingue",
        "ig" => "Igbo", "ii" => "Sichuan Yi", "ik" => "Inupiaq", "io" => "Ido", "is" => "Icelandic",
        "it" => "Italian", "iu" => "Inuktitut", "ja" => "Japanese", "jv" => "Javanese",
        "ka" => "Georgian", "kg" => "Kongo", "ki" => "Kikuyu", "kj" => "Kuanyama", "kk" => "Kazakh",
        "kl" => "Kalaallisut", "km" => "Khmer", "kn" => "Kannada", "ko" => "Korean", "kr" => "Kanuri",
        "ks" => "Kashmiri", "ku" => "Kurdish", "kv" => "Komi", "kw" => "Cornish", "ky" => "Kyrgyz",
        "la" => "Latin", "lb" => "Luxembourgish", "lg" => "Ganda", "li" => "Limburgish",
        "ln" => "Lingala", "lo" => "Lao", "lt" => "Lithuanian", "lu" => "Luba-Katanga",
        "lv" => "Latvian", "mg" => "Malagasy", "mh" => "Marshallese", "mi" => "Māori",
        "mk" => "Macedonian", "ml" => "Malayalam", "mn" => "Mongolian", "mr" => "Marathi",
        "ms" => "Malay", "mt" => "Maltese", "my" => "Burmese", "na" => "Nauru",
        "nb" => "Norwegian Bokmål", "nd" => "North Ndebele", "ne" => "Nepali", "ng" => "Ndonga",
        "nl" => "Dutch", "nn" => "Norwegian Nynorsk", "no" => "Norwegian", "nr" => "South Ndebele",
        "nv" => "Navajo", "ny" => "Nyanja", "oc" => "Occitan", "oj" => "Ojibwa", "om" => "Oromo",
        "or" => "Odia", "os" => "Ossetic", "pa" => "Punjabi", "pi" => "Pali", "pl" => "Polish",
        "ps" => "Pashto", "pt" => "Portuguese", "qu" => "Quechua", "rm" => "Romansh", "rn" => "Rundi",
        "ro" => "Romanian", "ru" => "Russian", "rw" => "Kinyarwanda", "sa" => "Sanskrit",
        "sc" => "Sardinian", "sd" => "Sindhi", "se" => "Northern Sami", "sg" => "Sango",
        "si" => "Sinhala", "sk" => "Slovak", "sl" => "Slovenian", "sm" => "Samoan", "sn" => "Shona",
        "so" => "Somali", "sq" => "Albanian", "sr" => "Serbian", "ss" => "Swati",
        "st" => "Southern Sotho", "su" => "Sundanese", "sv" => "Swedish", "sw" => "Swahili",
        "ta" => "Tamil", "te" => "Telugu", "tg" => "Tajik", "th" => "Thai", "ti" => "Tigrinya",
        "tk" => "Turkmen", "tl" => "Filipino", "tn" => "Tswana", "to" => "Tongan", "tr" => "Turkish",
        "ts" => "Tsonga", "tt" => "Tatar", "ty" => "Tahitian", "ug" => "Uyghur", "uk" => "Ukrainian",
        "ur" => "Urdu", "uz" => "Uzbek", "ve" => "Venda", "vi" => "Vietnamese", "vo" => "Volapük",
        "wa" => "Walloon", "wo" => "Wolof", "xh" => "Xhosa", "yi" => "Yiddish", "yo" => "Yoruba",
        "za" => "Zhuang", "zh" => "Chinese", "zu" => "Zulu",
        _ => return None,
    })
}

fn variant(code: &str) -> Option<&'static str> {
    Some(match code {
        "fil" => "Filipino", "yue" => "Cantonese", "tl" => "Tagalog", "en-gb" => "British English",
        "en-us" => "American English", "es-419" => "Latin American Spanish",
        "es-es" => "European Spanish", "es-mx" => "Mexican Spanish", "fr-ca" => "Canadian French",
        "pt-br" => "Brazilian Portuguese", "pt-pt" => "European Portuguese",
        "zh-hans" => "Simplified Chinese", "zh-hant" => "Traditional Chinese",
        "zh-cn" => "Chinese (China)", "zh-tw" => "Chinese (Taiwan)", "zh-hk" => "Chinese (Hong Kong)",
        _ => return None,
    })
}

pub(crate) fn language_base(code: &str) -> Option<String> {
    let code = code.trim().to_lowercase();
    let part = code.split(['-', '_']).next()?;
    match part {
        "" | "und" | "undetermined" => None,
        _ => Some(primary(part).unwrap_or(part).to_owned()),
    }
}

pub(crate) fn language_display_name(code: &str) -> String {
    let Some(base) = language_base(code) else { return String::new() };
    let code = code.trim();
    let tag = code.to_lowercase().replace('_', "-");
    let suffix = tag.split_once('-').map(|(_, region)| region);
    let canonical = suffix.map(|s| format!("{base}-{s}")).unwrap_or_else(|| base.clone());
    if let Some(name) = variant(&canonical) { return name.to_owned() }
    if base.encode_utf16().count() > 3 {
        let mut chars = code.chars();
        if let Some(first) = chars.next() { return format!("{}{}", first.to_uppercase(), chars.as_str()) }
    }
    let name = english(&base).map(str::to_owned).unwrap_or_else(|| base.to_uppercase());
    match suffix {
        Some(s) => format!("{name} ({})", s.to_uppercase()),
        None => name,
    }
}

pub(crate) fn language_name(code: &str) -> String {
    let name = language_display_name(code);
    if name.is_empty() { code.to_owned() } else { name }
}

pub(crate) fn server_language_tag(language: &str) -> String {
    let tag = language.trim().to_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    let base = parts.next().unwrap_or_default();
    if matches!(base, "und" | "zxx" | "mis" | "mul") { return String::new() }
    let private = matches!(base, "i" | "x") && tag.contains('-');
    if !(private || (2..=3).contains(&base.len()) && base.bytes().all(|c| c.is_ascii_lowercase())) {
        return String::new();
    }
    if parts.any(|part| !(1..=8).contains(&part.len()) || !part.bytes().all(|c| c.is_ascii_alphanumeric())) {
        return String::new();
    }
    tag
}

pub(crate) fn is_original_language(value: &Value) -> bool {
    value.as_str().is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(),
        "x-silo-original" | "original" | "originallanguage"))
}

#[derive(Default)]
pub(crate) struct AudioLanguage<'a> {
    pub(crate) revision: Option<u32>,
    pub(crate) unset_label: Option<&'a str>,
    pub(crate) device_override: bool,
}

impl AudioLanguage<'_> {
    pub(crate) fn lead_choices(&self) -> Vec<Value> {
        let modern = self.revision.is_some_and(|rev| rev >= 35);
        let mut rows = Vec::new();
        if !modern {
            let label = self.unset_label.filter(|s| !s.is_empty()).unwrap_or("No preference");
            rows.push(json!({"label":label, "value":null}));
        }
        if self.revision.is_none_or(|rev| rev >= 9) {
            let tag = (!modern || self.device_override).then_some("x-silo-original");
            rows.push(json!({"label":"Original language", "value":tag}));
        }
        rows
    }

    pub(crate) fn picker_value(&self, value: &Value) -> Value {
        let original = is_original_language(value);
        if !original && !value.is_null() && value != "" { return value.clone() }
        let rows = self.lead_choices();
        rows[if original { rows.len() - 1 } else { 0 }]["value"].clone()
    }

    pub(crate) fn special_label(&self, value: &Value) -> Option<String> {
        if is_original_language(value) { return Some("Original language".into()) }
        if value.is_null() || value == "" {
            return self.lead_choices()[0]["label"].as_str().map(str::to_owned);
        }
        None
    }
}
