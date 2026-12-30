use std::io::Write;
use velin_pdf::{Document, Error, Rect};

fn fixture(content: &str, page: &str, image: &str) -> Document {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] {page} /Resources << /XObject << /I 4 0 R >> /Font << /F 6 0 R >> >> /Contents 5 0 R >>"
        ),
        format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 {image} /Length 6 >>\nstream\nABCDEF\nendstream"
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut xref = String::new();
    for (i, object) in objects.iter().enumerate() {
        xref.push_str(&format!("{:010} 00000 n \n", bytes.len()));
        writeln!(bytes, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
    }
    let pos = bytes.len();
    writeln!(bytes,"xref\n0 7\n0000000000 65535 f \n{xref}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF").unwrap();
    Document::from_bytes(bytes).unwrap()
}

const IMAGE: &str = "q 80 0 0 40 30 110 cm /I Do Q";

#[test]
fn placements_follow_page_coordinates_and_reuse() {
    let doc = fixture(&format!("{IMAGE} q 50 0 0 40 145 40 cm /I Do Q"), "", "");
    let reader = doc.reader();
    let images = reader.images(0).unwrap();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].bounds, Rect::new(30., 50., 110., 90.));
    assert_eq!(images[1].bounds, Rect::new(145., 120., 195., 160.));
    assert!(
        images
            .iter()
            .all(|i| i.isolated && i.width == 2 && i.height == 1)
    );
    assert!(matches!(reader.images(1), Err(Error::NoPage(1))));
    let doc = fixture(IMAGE, "/Rotate 90 /CropBox [10 10 270 190]", "");
    let rotated = &doc.reader().images(0).unwrap()[0];
    assert_eq!(rotated.bounds, Rect::new(100., 20., 140., 100.));
    assert!(rotated.isolated);
}

#[test]
fn decorated_or_partial_pictures_are_not_isolated() {
    for s in [
        format!("{IMAGE} q 80 0 0 40 110 110 cm /I Do Q"),
        format!("q 40 110 40 40 re W n {IMAGE} Q"),
        format!("q 30 110 m 60 150 l 90 110 l h W n {IMAGE} Q"),
        format!("10 100 200 60 re f {IMAGE}"),
        format!("{IMAGE} BT /F 12 Tf 35 120 Td (label) Tj ET"),
        "q 80 5 0 40 30 110 cm /I Do Q".into(),
    ] {
        let doc = fixture(&s, "", "");
        let images = doc.reader().images(0).unwrap();
        assert!(
            !images.is_empty() && images.iter().all(|i| !i.isolated),
            "{s}: {images:?}"
        );
    }
    let doc = fixture(IMAGE, "", "/Mask [0 2 0 2 0 2]");
    assert!(!doc.reader().images(0).unwrap()[0].isolated);
    assert!(fixture("", "", "").reader().images(0).unwrap().is_empty());
}

#[test]
fn excessive_placements_do_not_return_a_partial_index() {
    let doc = fixture(&format!("{IMAGE}\n").repeat(4097), "", "");
    assert!(matches!(doc.reader().images(0), Err(Error::ImageLimit)));
}

#[test]
fn extract_native_samples_independent_of_page_placement() {
    let doc = fixture(
        &format!("{IMAGE} q 50 0 0 40 145 40 cm /I Do Q"),
        "/Rotate 90",
        "",
    );
    let r = doc.reader();
    for i in [0, 1] {
        let source = r.extract_image(0, i).unwrap();
        assert_eq!((source.bitmap.width, source.bitmap.height), (2, 1));
        assert_eq!(source.bitmap.rgba, b"ABC\xffDEF\xff");
        assert!(source.jpeg.is_none());
    }
    assert!(matches!(r.extract_image(0, 2), Err(Error::InvalidImage)));
    assert!(matches!(r.extract_image(1, 0), Err(Error::NoPage(1))));
}
