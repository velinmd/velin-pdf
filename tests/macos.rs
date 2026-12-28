#![cfg(target_os = "macos")]
use std::process::Command;
use velin_pdf::*;

#[test]
#[ignore = "requires macOS with Swift, PDFKit and local Apple Vision models"]
fn vision_and_passwords() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("velin-pdf-test-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let exe = dir.join("vision");
    assert!(
        Command::new("swift")
            .arg("tests/fixtures.swift")
            .arg(&dir)
            .status()?
            .success()
    );
    assert!(
        Command::new("swiftc")
            .args(["tools/vision.swift", "-o"])
            .arg(&exe)
            .status()?
            .success()
    );
    let path = dir.join("protected.pdf");
    assert!(matches!(
        Document::open(&path),
        Err(Error::PasswordRequired)
    ));
    assert!(matches!(
        Document::with_password(std::fs::read(&path)?, "wrong"),
        Err(Error::PasswordRequired)
    ));
    let protected = Document::with_password(std::fs::read(&path)?, "sample")?;
    assert_eq!(protected.page_count(), 1);
    assert!(matches!(
        protected.annotated(&[Annotation::note(0, Point::new(1., 1.), "test")]),
        Err(Error::UnsupportedEdit(_))
    ));
    let d = Document::open(dir.join("scan.pdf"))?;
    assert!(d.reader().text(0)?.text.is_empty());
    assert!(
        d.page(0)?
            .annotations()
            .iter()
            .any(|a| a.contents == "From PDFKit")
    );
    let ocr = VisionOcr { executable: exe };
    let scan = d.reader().text_with_ocr(0, &ocr)?;
    assert!(scan.recognized);
    assert_eq!(scan.search("hello reader").len(), 1, "{}", scan.text);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
