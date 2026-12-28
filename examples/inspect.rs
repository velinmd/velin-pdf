//! Exercise the library without printing document text or opening links.
use velin_pdf::{Document, Result};
fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).expect("usage: inspect path.pdf");
    let doc = Document::open(path)?;
    let reader = doc.reader();
    let mut words = 0;
    let mut links = 0;
    let mut annotations = 0;
    let mut empty = 0;
    for i in 0..doc.page_count() {
        let page = doc.page(i)?;
        let text = reader.text(i)?;
        words += text.words.len();
        empty += usize::from(text.words.is_empty());
        links += page.links().len();
        annotations += page.annotations().len();
        let _thumb = reader.thumbnail(i, 160)?;
    }
    println!(
        "{} pages and thumbnails, {empty} pages without text, {words} words, {links} links, {annotations} annotations, {} outline roots, {} structure roots",
        doc.page_count(),
        doc.outline().len(),
        doc.structure().len()
    );
    Ok(())
}
