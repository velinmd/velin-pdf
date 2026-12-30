use std::io::Write;
use velin_pdf::*;

// Generate the entire document from public test data. Exercise both PDF
// cross-reference representations and an indirect annotation array.
fn fixture(stream: bool) -> Vec<u8> {
    let content = "/P << /MCID 0 >> BDC BT /F1 14 Tf 30 180 Td (Hello reader) Tj 0 -18 Td (another line) Tj ET EMC\n/H1 << /MCID 1 >> BDC BT /F1 14 Tf 30 130 Td (Chapter two) Tj ET EMC";
    fixture_with_content(stream, content)
}

fn fixture_with_content(stream: bool, content: &str) -> Vec<u8> {
    let body = format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R /Lang (en) /PageLabels << /Nums [0 << /S /r >> 1 << /S /D /P (p-) /St 9 >>] >> /Names << /Dests << /Names [(next) [4 0 R /XYZ 40 170 2]] >> >> /StructTreeRoot 10 0 R >>",
        "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 12 0 R] /MediaBox [0 0 300 220] /Resources << /Font << /F1 5 0 R >> >> >>",
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Annots 11 0 R /Extra << /Annots (test \\( /Annots \\)) >> >>",
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Rotate 90 /CropBox [10 10 280 210] /Annots [<< /Subtype /Text /Rect [20 20 40 40] /Contents (Existing) >>] >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &body,
        "<< /Type /Outlines /First 8 0 R /Last 8 0 R >>",
        "<< /Title (Part one) /Dest (next) /First 9 0 R /Next 8 0 R >>",
        "<< /Title (Start) /Dest [3 0 R /Fit] >>",
        "<< /Type /StructTreeRoot /RoleMap << /Title /H1 >> /K [<< /S /Title /Pg 3 0 R /K 1 >> << /S /P /Pg 3 0 R /K << /Type /MCR /MCID 0 >> >> << /S /Figure /Alt (A diagram) /Pg 3 0 R /K 2 >>] >>",
        "[<< /Type /Annot /Subtype /Link /Rect [30 175 90 192] /Dest (next) >> << /Subtype /Link /Rect [10 15 50 30] /A << /S /URI /URI (https://example.org) >> >> << /Subtype /Link /Rect [12 50 60 65] /A << /S /GoToR /F (book.pdf) /D [2 /Fit] >> >> << /Subtype /Link /Rect [0 0 1 1] /A << /S /JavaScript /JS (never) >> >>]",
        "<< /Type /Page /Parent 2 0 R >>",
        "<< /Title (Example) /Author (Reader) /Subject (Test) /CreationDate (D:20250606130102Z) >>",
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![];
    for (n, obj) in objects.iter().enumerate() {
        offsets.push(bytes.len() as u32);
        writeln!(bytes, "{} 0 obj\n{obj}\nendobj", n + 1).unwrap();
    }
    let pos = bytes.len();
    if stream {
        offsets.push(pos as u32);
        writeln!(bytes,"14 0 obj\n<< /Type /XRef /Size 15 /Root 1 0 R /Info 13 0 R /W [1 4 2] /Length 105 >>\nstream").unwrap();
        bytes.extend([0, 0, 0, 0, 0, 255, 255]);
        for offset in offsets {
            bytes.push(1);
            bytes.extend(offset.to_be_bytes());
            bytes.extend([0, 0])
        }
        writeln!(bytes, "\nendstream\nendobj").unwrap();
    } else {
        writeln!(bytes, "xref\n0 14\n0000000000 65535 f ").unwrap();
        for offset in offsets {
            writeln!(bytes, "{offset:010} 00000 n ").unwrap()
        }
        writeln!(bytes, "trailer\n<< /Size 14 /Root 1 0 R /Info 13 0 R >>").unwrap();
    }
    writeln!(bytes, "startxref\n{pos}\n%%EOF").unwrap();
    bytes
}
#[test]
fn navigation() -> Result<()> {
    let d = Document::from_bytes(fixture(false))?;
    assert_eq!(d.page_count(), 3);
    assert_eq!(d.page_labels(), ["i", "p-9", "p-10"]);
    assert_eq!(d.page_by_label("p-9"), Some(1));
    let m = d.metadata();
    assert_eq!(m.title.as_deref(), Some("Example"));
    assert_eq!(m.language.as_deref(), Some("en"));
    assert!(m.created.unwrap().starts_with("2025"));
    let o = d.outline();
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].children[0].title, "Start");
    let links = d.page(0)?.links();
    assert_eq!(links.len(), 3);
    assert_eq!(Some(&links[0].target), o[0].target.as_ref());
    let Target::Internal(ref dest) = links[0].target else {
        panic!()
    };
    assert_eq!(dest.page, 1);
    assert_eq!(dest.zoom, Some(2.));
    assert_eq!((dest.x, dest.y), (Some(160.), Some(30.)));
    assert!(matches!(links[1].target, Target::Uri(_)));
    assert!(matches!(
        links[2].target,
        Target::Remote { page: Some(2), .. }
    ));
    assert_eq!(links[0].bounds, Rect::new(30., 28., 90., 45.));
    Ok(())
}
#[test]
fn transparent_paper_preserves_painted_white_and_straight_alpha() -> Result<()> {
    let d = Document::from_bytes(fixture_with_content(
        false,
        "1 g 10 10 30 30 re f 1 0 0 rg 60.5 10 30 30 re f",
    ))?;
    let reader = d.reader();
    let transparent = reader.render_transparent(0, 1., Layer::Page)?;
    let white = reader.render(0, 1., Layer::Page)?;
    assert_eq!(
        (transparent.width, transparent.height),
        (white.width, white.height)
    );
    assert!(white.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    assert_eq!(&transparent.rgba[..4], &[0, 0, 0, 0]);
    let pixels = transparent.rgba.as_chunks::<4>().0.iter();
    assert!(pixels.clone().any(|p| *p == [255, 255, 255, 255]));
    assert!(
        pixels
            .clone()
            .any(|p| (1..255).contains(&p[3]) && p[0] == 255)
    );
    for (p, q) in pixels.zip(white.rgba.as_chunks::<4>().0.iter()) {
        for c in 0..3 {
            let on_white = (p[c] as u16 * p[3] as u16 + 127) / 255 + (255 - p[3]) as u16;
            assert!(on_white.abs_diff(q[c] as u16) <= 1);
        }
    }
    assert!(reader.render_transparent(0, 0., Layer::All).is_err());
    Ok(())
}

#[test]
fn text_and_geometry() -> Result<()> {
    let d = Document::from_bytes(fixture(false))?;
    let r = d.reader();
    for i in [0, 1] {
        let t = r.text(i)?;
        assert!(t.text.starts_with("Hello reader"), "{:?}", t.text);
        assert_eq!(t.words.len(), 6);
        let p = d.page(i)?;
        let w = &t.words[0];
        let center = w.bounds.center();
        assert_eq!(t.word_at(center).unwrap().range, 0..5);
        let q = p.from_pdf(p.to_pdf(center));
        assert!((q.x - center.x).abs() + (q.y - center.y).abs() < 1e-6);
        let b = r.render(i, 2., Layer::Page)?;
        assert_eq!(b.width as f64, p.bounds().width() * 2.);
        let rect = w.bounds;
        assert!((rect.y0 as usize * 2..rect.y1 as usize * 2).any(|y| {
            (rect.x0 as usize * 2..rect.x1 as usize * 2)
                .any(|x| b.rgba[4 * (y * b.width as usize + x)] < 100)
        }));
        let pass = t
            .select(t.glyphs[4].bounds.center(), t.glyphs[0].bounds.center())
            .unwrap();
        assert_eq!(pass.text, "Hello");
        let hits = t.search("READER  another");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rectangles.len(), 2);
        let a = t.anchor(hits[0].range.clone()).unwrap();
        let saved = serde_json::to_string(&a).unwrap();
        let found = r.resolve(&serde_json::from_str(&saved).unwrap())?.unwrap();
        assert_eq!(found.page, i);
        assert_eq!(found.text, hits[0].text);
    }
    assert_eq!(r.search("hello")?.len(), 2);
    let mut a = r.text(0)?.anchor(0..5).unwrap();
    a.page = 2;
    assert!(r.resolve(&a)?.is_none());
    assert_eq!(d.page(1)?.bounds(), Rect::new(0., 0., 200., 270.));
    Ok(())
}
#[test]
fn structure_order() -> Result<()> {
    let d = Document::from_bytes(fixture(false))?;
    let tree = d.structure();
    let blocks = d.reader().text(0)?.reflow(&tree);
    assert_eq!(blocks[0].role, "H1");
    assert_eq!(blocks[0].text, "Chapter two");
    assert_eq!(blocks[1].text, "Hello reader another line");
    assert_eq!(blocks[2].alt.as_deref(), Some("A diagram"));
    Ok(())
}
#[test]
fn annotation_roundtrip() -> Result<()> {
    for stream in [false, true] {
        let input = fixture(stream);
        let d = Document::from_bytes(input.clone())?;
        let r = d.reader();
        let mark = r.text(0)?.search("reader another").remove(0);
        let mut notes = vec![];
        for kind in [Kind::Highlight, Kind::Underline, Kind::StrikeOut] {
            notes.push(Annotation::markup(&mark, kind)?)
        }
        let mut note = Annotation::note(1, Point::new(20., 40.), "Žąsis 🦆 (test) >>");
        note.author = Some("A & B".into());
        notes.push(note.clone());
        notes.push(Annotation::ink(
            1,
            vec![vec![Point::new(100., 50.), Point::new(20., 120.)]],
        )?);
        let saved = d.annotated(&notes)?;
        assert!(saved.starts_with(&input));
        let edited = Document::from_bytes(saved)?;
        assert_eq!(edited.page(0)?.links().len(), 3);
        let marks = edited.page(0)?.annotations();
        assert_eq!(marks.len(), 3);
        assert_eq!(marks[0].quads.len(), 2);
        let ann = edited.page(1)?.annotations();
        assert_eq!(ann.len(), 3);
        assert_eq!(ann[0].contents, "Existing");
        assert_eq!(ann[1].contents, note.contents);
        assert_eq!(ann[1].author, note.author);
        assert_eq!(ann[1].bounds, note.bounds);
        assert_eq!(ann[2].strokes, notes[4].strokes);
        let pixels = edited.reader().render(0, 1., Layer::All)?.rgba;
        assert!(
            pixels
                .iter()
                .zip(r.render(0, 1., Layer::Page)?.rgba)
                .any(|(&a, b)| a != b)
        );
        let twice = Document::from_bytes(edited.annotated(&[note])?)?;
        assert_eq!(twice.page(1)?.annotations().len(), 4);
        assert_eq!(twice.metadata().title.as_deref(), Some("Example"));
    }
    Ok(())
}
struct Recognizer;
impl Ocr for Recognizer {
    fn recognize(&self, b: &Bitmap) -> Result<Vec<OcrWord>> {
        assert_eq!(b.width, 900);
        Ok(vec![OcrWord {
            text: "Žodis".into(),
            bounds: Rect::new(0.1, 0.2, 0.5, 0.3),
        }])
    }
}
#[test]
fn ocr_fallback() -> Result<()> {
    let d = Document::from_bytes(fixture(false))?;
    let r = d.reader();
    assert!(!r.text_with_ocr(0, &Recognizer)?.recognized);
    let t = r.text_with_ocr(2, &Recognizer)?;
    assert!(t.recognized);
    assert_eq!(t.search("ŽODIS")[0].text, "Žodis");
    assert_eq!(t.words[0].bounds, Rect::new(30., 44., 150., 66.));
    assert!(t.passage(1..3).is_none());
    Ok(())
}
#[test]
fn invalid_inputs() -> Result<()> {
    assert!(Document::from_bytes(vec![1, 2, 3]).is_err());
    let d = Document::from_bytes(fixture(false))?;
    assert!(d.page(3).is_err());
    for size in [0., f32::NAN, -1., 900.] {
        assert!(d.reader().render(0, size, Layer::All).is_err())
    }
    let a = Annotation::note(0, Point::new(f64::NAN, 0.), "bad");
    assert!(d.annotated(&[a]).is_err());
    Ok(())
}
#[test]
fn display_rotation() -> Result<()> {
    let d = Document::from_bytes(fixture(false))?;
    let r = d.reader();
    let p = d.page(0)?;
    let image = r.thumbnail(0, 150)?;
    assert_eq!((image.width, image.height), (150, 110));
    let original = image.rgba.clone();
    let rotated = image.rotated(Rotation::Right);
    assert_eq!((rotated.width, rotated.height), (110, 150));
    assert_eq!(rotated.rotated(Rotation::Left).rgba, original);
    let hit = r.text(0)?.search("Hello").remove(0).rectangles[0];
    for angle in [
        Rotation::None,
        Rotation::Right,
        Rotation::Half,
        Rotation::Left,
    ] {
        let center = angle.display_rect(p, hit).center();
        assert!(hit.contains(angle.page_point(p, center)));
    }
    Ok(())
}

#[test]
fn markup_follows_the_rotated_baseline() -> Result<()> {
    let d = Document::from_bytes(fixture(true))?;
    let t = d.reader().text(1)?;
    let mark = Annotation::markup(&t.search("reader").remove(0), Kind::Underline)?;
    let [a, b, c, _] = mark.quads[0];
    assert!(a.x == b.x && b.y > a.y && c.x < a.x);
    let bytes = d.annotated(&[mark])?;
    let xref = bytes.windows(9).rposition(|v| v == b"startxref").unwrap();
    let pos = std::str::from_utf8(&bytes[xref + 9..])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!(bytes[pos..xref].windows(11).any(|s| s == b"/Type /XRef"));
    Ok(())
}
