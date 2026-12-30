![Velin PDF. A Rust engine for PDF readers.](https://raw.githubusercontent.com/velinmd/velin-pdf/main/.github/brand/preview.png)

# Velin PDF

A Rust library for building PDF readers. Open a document, render pages, extract
text with geometry, follow destinations and save a selection as a passage link.
Built on [Hayro](https://github.com/LaurenzV/hayro). The core has no windowing
or application dependencies.

Early development. The API and serialized types may change. Pin a commit if
you persist data between versions.

## Getting started

Install from GitHub with Rust 1.92 or newer.

```toml
[dependencies]
velin-pdf = { git = "https://github.com/velinmd/velin-pdf" }
```

```rust,no_run
use velin_pdf::{Annotation, Document, Kind, Layer, Result};

fn main() -> Result<()> {
    let doc = Document::open("manual.pdf")?;
    let reader = doc.reader();
    let page = doc.page(0)?;
    let preview = reader.thumbnail(0, 180)?;
    let full = reader.render(0, 2.0, Layer::All)?;
    println!("Page {} at {} × {} pixels", page.label(), full.width, full.height);

    let text = reader.text(0)?;
    if let Some(hit) = text.search("installation").first() {
        let anchor = text.anchor(hit.range.clone()).unwrap();
        // Keep this with your application's document identifier.
        let restored = reader.resolve(&anchor)?;
        let highlight = Annotation::markup(hit, Kind::Highlight)?;
        let copy = doc.annotated(&[highlight])?;
        std::fs::write("manual-with-highlight.pdf", copy)?;
    }
    Ok(())
}
```

## What the library provides

| Area | API |
| --- | --- |
| Opening | Use `Document::open` for paths or `from_bytes` for owned buffers. Retry `PasswordRequired` with `Document::with_password(bytes, password)`. |
| Navigation | `metadata`, `outline`, `page_labels`, `page_by_label` and `Page::links` expose book structure, named destinations, internal jumps, URLs and remote document targets. |
| Rendering | `render` draws on white paper. `render_transparent` preserves unpainted areas as transparent. Both return straight RGBA. Choose page content, annotation appearances or both. `thumbnail` scales the longest side. `Bitmap::rotated` applies an extra quarter or half turn. |
| Images | `Reader::images` lists raster placements in paint order with page bounds, declared pixel dimensions and a conservative hint for isolated images. Repeated uses are separate. `Reader::extract_image` takes a zero-based placement and returns native RGBA pixels plus original JPEG bytes when available. Extraction is limited to 40 megapixels. Stencils and annotation appearances are excluded. Pages above 4,096 placements return `ImageLimit`. |
| Selection | `PageText` exposes glyphs, words, lines and paragraphs. Use `word_at`, `select` or `passage` to get text and per-line rectangles. |
| Search | Search a single `PageText` or all native text with `Reader::search`. Index pages separately to support library-wide search and cancellation. |
| Passage links | Serialize an `Anchor` with Serde. It contains the quote, surrounding text, page and byte offset. `resolve` looks for a unique best match and can follow a passage to another page. |
| Tagged content | `Document::structure` preserves nested roles including tables, rows and cells. `PageText::reflow` projects page content into ordered blocks with language and image descriptions where present. |
| Annotations | Read existing marks with `Page::annotations`. Add highlights, underlines, strikeouts, sticky notes, ink and comments using `Document::annotated`. |
| Scans | `text_with_ocr` falls back to optical character recognition on empty pages. `ocr` forces recognition on a mixed page. Supply an `Ocr` implementation or use the included macOS helper. |

Page indices start at zero. Geometry uses points from the top left of the
visible page, including its crop and intrinsic rotation. Multiply by render scale
for pixels. For extra display rotation, use `Rotation::display_rect` and
`Rotation::page_point` before applying scale or viewport offsets. Text offsets
are half-open UTF-8 byte ranges. Selections cover one page. Combine passages in
the host for a multi-page selection.

Keep the document and a reusable reader on a worker thread. Drop the reader
to release its caches. The host owns view state, keyboard and gesture handling,
spreads, bookmarks, history, persistence, search indexing and the note link
format. Link targets are untrusted data. The library never follows them or
executes PDF actions. Validate URLs and paths before opening them. Treat
anchors, recognized text and caches as potentially private document content.

### Document metadata

`Document::metadata()` keeps the document information dictionary and catalog
language separate from the optional `xmp` field. `Document::xmp()` reads just
the catalog XMP packet. When both sources supply a title or a date, the caller
can inspect both values.

`Xmp::properties` uses qualified keys such as `dc:title`. Language alternatives
are keyed by language, lists are arrays in packet order, nested records are
objects and simple values stay strings. `Xmp::namespaces` maps each prefix to
its URI. URLs are data and are never fetched.

The reader accepts UTF-8 XML
in unfiltered or Flate-compressed document streams up to 2 MiB before and
after decoding. DTDs are disabled. The parser limits XML nodes, namespaces
and nesting. Unreadable packets leave the rest of the document available.

## Local OCR on macOS

Compile the optional Apple Vision helper with Swift.

```sh
mkdir -p target
swiftc tools/vision.swift -o target/vision
```

```rust,no_run
use velin_pdf::{Document, Result, VisionOcr};

fn main() -> Result<()> {
    let doc = Document::open("scan.pdf")?;
    let reader = doc.reader();
    let ocr = VisionOcr { executable: "target/vision".into() };
    let page = reader.text_with_ocr(0, &ocr)?;
    for hit in page.search("chapter") {
        println!("{:?}", hit.rectangles);
    }
    Ok(())
}
```

Use a trusted executable path supplied by the host. The helper receives width
and height as arguments, reads raw RGBA bytes from standard input and writes a
JSON array of words with normalized top-left bounds to standard output. The
library creates no temporary image files. Cache recognized pages and use
`Anchor::resolve_with` to search that cache. OCR geometry is word-level.

## Current limits

- Text order, paragraph boundaries and character boxes are estimates. Complex
  columns, mixed directions, vertical writing, missing font mappings and
  unusual clipping can produce incorrect results. Search normalizes whitespace,
  case and common ligatures within a page. An edited quote may no longer match.
- Tagged reading depends on usable page-level marked content IDs. Structure in
  nested form streams, incomplete tagging and advanced table layout can lose
  information. Untagged pages fall back to inferred paragraphs.
- Annotation export appends a revision to a new byte buffer. It preserves
  existing objects and writes normal appearances for new marks. It cannot
  remove prior content, redact, edit existing annotations or validate signatures.
  It rejects encrypted files, likely signed files, hybrid cross-reference
  tables and some malformed or unusual revisions. Keep the original.
- Rendering is limited to 8192 pixels per side. Text collection is capped at
  500,000 glyphs per page. These limits do not sandbox PDF processing. Use
  process isolation and resource budgets when handling untrusted documents.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --example inspect -- path/to/document.pdf
# Additional macOS interoperability test with Swift, Apple Vision and PDFKit
cargo test --locked --test macos -- --ignored
```

Tests generate their own PDFs. Please reproduce issues with small, shareable
fixtures and avoid attaching private documents.

## License

Available under either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE),
at your option.
