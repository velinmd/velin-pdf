use serde_json::json;
use std::io::Write;
use velin_pdf::{Document, Result};

fn pdf(packet: &[u8], compressed: bool) -> Result<Document> {
    let (filter, bytes) = if compressed {
        let mut writer = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        writer.write_all(packet)?;
        (" /Filter [/FlateDecode]", writer.finish()?)
    } else {
        ("", packet.to_owned())
    };
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![];
    for (n, obj) in [
        "<< /Type /Catalog /Metadata 5 0 R /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>",
        "<< /Title (Earlier title) >>",
    ]
    .iter()
    .enumerate()
    {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{obj}\nendobj", n + 1)?;
    }
    offsets.push(pdf.len());
    writeln!(
        pdf,
        "5 0 obj\n<< /Type /Metadata /Subtype /XML /Length {}{filter} >>\nstream",
        bytes.len()
    )?;
    pdf.extend(bytes);
    writeln!(pdf, "\nendstream\nendobj")?;
    let pos = pdf.len();
    writeln!(pdf, "xref\n0 6\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    writeln!(
        pdf,
        "trailer\n<< /Size 6 /Root 1 0 R /Info 4 0 R >>\nstartxref\n{pos}\n%%EOF"
    )?;
    Document::from_bytes(pdf)
}

const PACKET: &str = r#"<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/">
<r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<r:Description r:about="" xmlns:d="http://purl.org/dc/elements/1.1/" xmlns:p="http://ns.adobe.com/pdf/1.3/" p:Producer="Example">
<d:title><r:Alt><r:li xml:lang="x-default">New &amp; improved</r:li><r:li xml:lang="lt">Žodis</r:li></r:Alt></d:title>
<d:creator><r:Seq><r:li>One</r:li><r:li>Two</r:li></r:Seq></d:creator>
<d:subject><r:Bag><r:li>Test</r:li></r:Bag></d:subject>
</r:Description>
<r:Description xmlns:q="urn:test">
<q:contact r:parseType="Resource"><q:url r:resource="https://example.org/"/><q:name><![CDATA[May & June]]></q:name></q:contact>
<q:item><r:Description q:id="007"/></q:item>
</r:Description>
<r:Description xmlns:q="urn:other" q:item="kept"/>
</r:RDF></x:xmpmeta><?xpacket end="w"?>"#;

#[test]
fn nested_document_metadata_is_independent_of_info() -> Result<()> {
    for compressed in [true, false] {
        let doc = pdf(PACKET.as_bytes(), compressed)?;
        let metadata = doc.metadata();
        assert_eq!(metadata.title.as_deref(), Some("Earlier title"));
        let xmp = metadata.xmp.unwrap();
        assert_eq!(xmp.namespaces["q"], "urn:test");
        assert_eq!(xmp.namespaces["q2"], "urn:other");
        assert_eq!(
            xmp.properties["dc:title"],
            json!({"x-default":"New & improved","lt":"Žodis"})
        );
        assert_eq!(xmp.properties["dc:creator"], json!(["One", "Two"]));
        assert_eq!(xmp.properties["dc:subject"], json!(["Test"]));
        assert_eq!(xmp.properties["pdf:Producer"], "Example");
        assert_eq!(
            xmp.properties["q:contact"],
            json!({"q:url":"https://example.org/","q:name":"May & June"})
        );
        assert_eq!(xmp.properties["q:item"], json!({"q:id":"007"}));
        assert_eq!(xmp.properties["q2:item"], "kept");
    }
    Ok(())
}

#[test]
fn invalid_or_excessive_packets_leave_the_document_readable() -> Result<()> {
    let dtd = format!("<!DOCTYPE x [<!ENTITY test 'value'>]>{PACKET}");
    let nested = PACKET.replace(
        "Žodis",
        &format!("{}x{}", "<d:n>".repeat(40), "</d:n>".repeat(40)),
    );
    let large = PACKET.replace("Žodis", &"z".repeat(2 * 1024 * 1024));
    for bytes in [
        b"<broken".as_slice(),
        dtd.as_bytes(),
        nested.as_bytes(),
        large.as_bytes(),
    ] {
        let doc = pdf(bytes, true)?;
        assert_eq!(doc.page_count(), 1);
        assert!(doc.xmp().is_none());
        assert_eq!(doc.metadata().title.as_deref(), Some("Earlier title"));
    }
    Ok(())
}
