//! Multi-language round trips through the encoder and the preview decoder.

use appforge_escpos::{CodePage, Error, FallbackPolicy, Profile, Receipt, Utf8Mode, preview_with};

/// `ESC t n` selections in order of appearance.
fn selections(bytes: &[u8]) -> Vec<u8> {
    bytes
        .windows(3)
        .filter(|w| w[0] == 0x1B && w[1] == b't')
        .map(|w| w[2])
        .collect()
}

fn round_trip(profile: &Profile, text: &str) -> (String, Vec<u8>) {
    let bytes = Receipt::new(profile.clone()).line(text).build().unwrap();
    (preview_with(&bytes, profile), bytes)
}

#[test]
fn exact_round_trips_on_epson() {
    let p = Profile::epson_tm_80();
    let cases = [
        ("Hungarian", "Árvíztűrő tükörfúrógép €", vec![45]),
        ("German", "Größe Straße 12,50 €", vec![19]),
        ("Polish", "Zażółć gęślą jaźń", vec![18]),
        ("Czech", "Příliš žluťoučký kůň úpěl ďábelské ódy", vec![18]),
        ("Slovak", "Ľúbostné ťahy, ôsmy diel", vec![18]),
        ("French", "Œuvre « déjà vu » à 12,50 €, garçon", vec![16]),
        ("Spanish", "¿Señor Muñoz? ¡Año nuevo!", vec![0]),
        ("Nordic", "Blåbærsyltetøy på smørbrød", vec![2]),
        (
            "Russian",
            "Съешь же ещё этих мягких французских булок",
            vec![17],
        ),
        ("Ukrainian", "Їжак і ґава: це є", vec![46]),
        ("Greek", "Ξεσκεπάζω την ψυχοφθόρα βδελυγμία", vec![14]),
        (
            "Turkish",
            "Pijamalı hasta yağız şoföre çabucak güvendi",
            vec![13],
        ),
        ("Lithuanian", "Įlinkę šešėliai, ąžuolų ūksmė", vec![51]),
    ];
    for (lang, text, expected) in cases {
        let (out, bytes) = round_trip(&p, text);
        assert_eq!(out, format!("{text}\n"), "{lang}");
        assert_eq!(selections(&bytes), expected, "{lang}");
    }
}

#[test]
fn mixed_language_line_switches_mid_line() {
    let p = Profile::epson_tm_80();
    let text = "ő ß ł € Ж Ω ğ";
    let (out, bytes) = round_trip(&p, text);
    assert_eq!(out, format!("{text}\n"));
    // WPC1250 (ő ß ł €) → CP866 (Ж) → CP437 (Ω) → CP857 (ğ)
    assert_eq!(selections(&bytes), vec![45, 17, 0, 13]);
}

#[test]
fn generic_profile_switches_cp852_then_cp858_for_euro() {
    let p = Profile::generic_80();
    let (out, bytes) = round_trip(&p, "Árvíztűrő tükörfúrógép €");
    assert_eq!(out, "Árvíztűrő tükörfúrógép €\n");
    assert_eq!(selections(&bytes), vec![18, 19]);
    assert!(bytes.ends_with(&[0x1B, b't', 19, 0xD5, 0x0A]));
}

#[test]
fn romanian_comma_below_falls_back_to_cedilla_forms() {
    let p = Profile::epson_tm_80();
    let (out, _) = round_trip(&p, "Știință și țară");
    assert_eq!(out, "Ştiinţă şi ţară\n");
}

#[test]
fn transliteration_without_matching_tables() {
    let latin_only = Profile::generic_58().with_codepages(&[(CodePage::Cp437, 0)]);
    let (out, _) = round_trip(&latin_only, "Привет, мир — „ok” 5 € ő");
    assert_eq!(out, "Privet, mir - \"ok\" 5 EUR ö\n");
}

#[test]
fn nfd_input_prints_precomposed() {
    let p = Profile::epson_tm_80();
    let (out, _) = round_trip(&p, "A\u{301}rvi\u{301}zt\u{171}ro\u{30B}");
    assert_eq!(out, "Árvíztűrő\n");
}

#[test]
fn replace_and_error_policies() {
    let p = Profile::generic_58().with_codepages(&[(CodePage::Cp437, 0)]);
    let bytes = Receipt::new(p.clone())
        .fallback(FallbackPolicy::Replace('*'))
        .line("€ ő")
        .build()
        .unwrap();
    assert_eq!(preview_with(&bytes, &p), "* *\n");

    let err = Receipt::new(p.with_fallback(FallbackPolicy::Error))
        .line("ok ő")
        .build()
        .unwrap_err();
    assert!(matches!(err, Error::UnmappableCharacter('ő')));
}

#[test]
fn utf8_mode_when_profile_supports_it() {
    let p = Profile::generic_80()
        .with_codepages(&[(CodePage::Cp437, 0)])
        .with_utf8_mode(Utf8Mode::EpsonFsParenC);
    let bytes = Receipt::new(p.clone()).line("é 東京 ő").build().unwrap();
    // é fits CP437; 東京 has no single-byte table, so UTF-8 mode is selected via FS ( C.
    assert!(
        bytes
            .windows(7)
            .any(|w| w == [0x1C, 0x28, 0x43, 0x02, 0x00, 0x30, 0x02])
    );
    assert_eq!(preview_with(&bytes, &p), "é 東京 ő\n");
}
