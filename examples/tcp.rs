//! Prints a short receipt on a network printer.
//!
//! ```sh
//! cargo run --example tcp -- 192.168.1.50:9100
//! ```

use appforge_escpos::{DrawerPin, Printer, Profile};

fn main() -> Result<(), appforge_escpos::Error> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "192.168.1.50:9100".to_owned());
    let mut printer = Printer::connect_tcp(addr.as_str(), Profile::epson_tm_80())?;
    let receipt = printer
        .receipt()
        .title("Teszt nyomtatás")
        .line("Árvíztűrő tükörfúrógép — 12,50 €")
        .qr("https://example.org/receipt/42")?
        .feed(3)
        .cut()
        .open_cash_drawer(DrawerPin::Pin2);
    printer.print(&receipt)
}
