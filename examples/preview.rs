//! Builds a multi-language receipt and prints the virtual preview: no printer needed.
//!
//! ```sh
//! cargo run --example preview
//! ```

use appforge_escpos::{Column, Profile, Receipt, Symbology, preview_with};

fn main() -> Result<(), appforge_escpos::Error> {
    let profile = Profile::epson_tm_58();
    // A 48x16 RGBA "logo": opaque black bar on a transparent background.
    let mut logo = vec![0u8; 48 * 16 * 4];
    for px in logo.chunks_exact_mut(4).skip(48 * 4).take(48 * 8) {
        px[3] = 255;
    }
    let receipt = Receipt::new(profile.clone())
        .bitmap(48, 16, &logo)?
        .title("Bistro Alpha")
        .center("1054 Budapest, Example u. 1.")
        .rule()
        .columns(&[
            Column::left("Tétel"),
            Column::right("Db").width(3),
            Column::right("Összeg").width(9),
        ])
        .columns(&[
            Column::left("Kürtőskalács (fahéjas)"),
            Column::right("1").width(3),
            Column::right("1 850 Ft").width(9),
        ])
        .key_value("Größe Straße", "12,50 €")
        .key_value("Zażółć gęślą jaźń", "9 zł")
        .key_value("Ştiinţă / Știință", "5 lei")
        .rule()
        .bold(true)
        .key_value("ÖSSZESEN", "2 840 Ft")
        .bold(false)
        .qr("https://example.org/receipt/42")?
        .barcode("5901234123457", Symbology::Ean13)?
        .feed(3)
        .cut();
    print!("{}", preview_with(&receipt.build()?, &profile));
    Ok(())
}
