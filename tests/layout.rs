//! Column layout on 58 mm (32 columns) and 80 mm (48 columns) paper.

use appforge_escpos::{CodePage, Column, Font, Profile, Receipt, preview_with};

fn render(profile: &Profile, build: impl FnOnce(Receipt) -> Receipt) -> String {
    let bytes = build(Receipt::new(profile.clone())).build().unwrap();
    preview_with(&bytes, profile)
}

#[test]
fn key_value_fills_exact_width_on_both_papers() {
    for (profile, cols) in [(Profile::epson_tm_58(), 32), (Profile::epson_tm_80(), 48)] {
        let out = render(&profile, |r| {
            r.key_value("Kürtőskalács", "1 850 Ft")
                .key_value("Töltött káposzta tejföllel és friss kenyérrel", "4 290 Ft")
        });
        for line in out.lines() {
            assert!(line.chars().count() <= cols, "{line:?}");
        }
        let first = out.lines().next().unwrap();
        assert_eq!(first.chars().count(), cols);
        assert!(first.starts_with("Kürtőskalács") && first.ends_with("1 850 Ft"));
        assert!(out.lines().nth(1).unwrap().ends_with("4 290 Ft"));
    }
}

#[test]
fn key_value_wraps_long_label_under_price_on_58mm() {
    let out = render(&Profile::epson_tm_58(), |r| {
        r.key_value("Töltött káposzta tejföllel és friss kenyérrel", "4 290 Ft")
    });
    assert_eq!(
        out,
        "Töltött káposzta        4 290 Ft\ntejföllel és friss\nkenyérrel\n"
    );
}

#[test]
fn table_columns_with_wrapping() {
    let p = Profile::epson_tm_80();
    let out = render(&p, |r| {
        r.columns(&[
            Column::left("Tétel"),
            Column::right("Db").width(4),
            Column::right("Összeg").width(10),
        ])
        .columns(&[
            Column::left("Rántott sajt hasábburgonyával és tartármártással"),
            Column::right("2").width(4),
            Column::right("7 980 Ft").width(10),
        ])
    });
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        format!("{:<32} {:>4} {:>10}", "Tétel", "Db", "Összeg")
    );
    assert_eq!(
        lines[1],
        format!(
            "{:<32} {:>4} {:>10}",
            "Rántott sajt hasábburgonyával és", "2", "7 980 Ft"
        )
    );
    assert_eq!(lines[2], "tartármártással");
}

#[test]
fn font_b_and_double_width_change_line_width() {
    let p = Profile::epson_tm_80();
    assert_eq!(Receipt::new(p.clone()).line_width(), 48);
    assert_eq!(Receipt::new(p.clone()).font(Font::B).line_width(), 64);
    assert_eq!(Receipt::new(p.clone()).size(2, 1).line_width(), 24);
    assert_eq!(Receipt::new(Profile::epson_tm_58()).line_width(), 32);
    let out = render(&p, |r| r.font(Font::B).rule_char('='));
    assert_eq!(out, format!("{}\n", "=".repeat(64)));
}

#[test]
fn transliterated_text_keeps_alignment() {
    // CP437 only: € prints as "EUR" (3 columns) and padding must account for it.
    let p = Profile::generic_58().with_codepages(&[(CodePage::Cp437, 0)]);
    let out = render(&p, |r| r.key_value("Total €", "12,50 €"));
    assert_eq!(out, "Total EUR              12,50 EUR\n");
    assert_eq!(out.trim_end().chars().count(), 32);
}

#[test]
fn line_wraps_words_and_center_right_restore_alignment() {
    let p = Profile::epson_tm_58();
    let out = render(&p, |r| {
        r.line("Köszönjük a vásárlást, várjuk vissza hamarosan!")
            .center("Viszontlátásra")
            .right("v1.0")
            .line("bal")
    });
    assert_eq!(
        out,
        "Köszönjük a vásárlást, várjuk\nvissza hamarosan!\n         Viszontlátásra\n                            v1.0\nbal\n"
    );
}

#[test]
fn box_drawing_rule_on_cp437() {
    let p = Profile::generic_58();
    let bytes = Receipt::new(p.clone()).rule_char('─').build().unwrap();
    assert!(bytes.ends_with(&[0xC4, 0x0A]));
    assert_eq!(preview_with(&bytes, &p), format!("{}\n", "─".repeat(32)));
}
