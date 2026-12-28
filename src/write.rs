//! Append-only PDF revisions. Preserve page entries verbatim, including unknown
//! keys and reference generations. Never edit the original buffer or file.
use super::*;
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
const BAD: Error = Error::UnsupportedEdit("unsupported PDF revision or page dictionary");

/// A small token cursor for copying complete raw values. In particular /Annots
/// inside a string, comment or nested dictionary must not match the page key.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}
fn space(c: u8) -> bool {
    c == 0 || c.is_ascii_whitespace()
}
fn boundary(c: u8) -> bool {
    space(c) || b"()<>[]{}/%".contains(&c)
}
fn integer(v: &[u8]) -> Result<u32> {
    std::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(BAD)
}
impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }
    fn skip(&mut self) {
        while let Some(&c) = self.rest().first() {
            if c == b'%' {
                self.pos += self
                    .rest()
                    .iter()
                    .position(|v| matches!(v, b'\r' | b'\n'))
                    .unwrap_or(self.rest().len())
            } else if space(c) {
                self.pos += 1
            } else {
                break;
            }
        }
    }
    fn take(&mut self, s: &[u8]) -> bool {
        self.skip();
        if self.rest().starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }
    fn token(&mut self) -> Result<&'a [u8]> {
        self.skip();
        let start = self.pos;
        if self.rest().starts_with(b"/") {
            self.pos += 1
        }
        self.pos += self.rest().iter().take_while(|&&c| !boundary(c)).count();
        if self.pos == start {
            return Err(BAD);
        }
        Ok(&self.bytes[start..self.pos])
    }
    fn value(&mut self, depth: usize) -> Result<&'a [u8]> {
        if depth > 64 {
            return Err(BAD);
        }
        self.skip();
        let start = self.pos;
        if self.take(b"<<") {
            while !self.take(b">>") {
                self.token()?;
                self.value(depth + 1)?;
            }
        } else if self.take(b"[") {
            while !self.take(b"]") {
                self.value(depth + 1)?;
            }
        } else if self.take(b"(") {
            let mut n = 1;
            while n > 0 {
                let c = *self.rest().first().ok_or(BAD)?;
                self.pos += 1;
                match c {
                    b'(' => n += 1,
                    b')' => n -= 1,
                    b'\\' if !self.rest().is_empty() => self.pos += 1,
                    _ => {}
                }
            }
        } else if self.take(b"<") {
            self.pos += self.rest().iter().position(|&b| b == b'>').ok_or(BAD)? + 1;
        } else if integer(self.token()?).is_ok() {
            let mut next = *self;
            if next.token().and_then(integer).is_ok() && next.token().is_ok_and(|s| s == b"R") {
                *self = next
            }
        }
        Ok(&self.bytes[start..self.pos])
    }
    fn dict(&mut self) -> Result<BTreeMap<&'a [u8], &'a [u8]>> {
        if !self.take(b"<<") {
            return Err(BAD);
        }
        let mut m = BTreeMap::new();
        while !self.take(b">>") {
            let k = self.token()?;
            if !k.starts_with(b"/") || k.contains(&b'#') || m.insert(k, self.value(0)?).is_some() {
                return Err(BAD);
            }
        }
        Ok(m)
    }
}
struct Trailer<'a> {
    stream: bool,
    prev: usize,
    size: u32,
    info: Option<&'a [u8]>,
    id: Option<&'a [u8]>,
}
fn trailer(bytes: &[u8]) -> Result<Trailer<'_>> {
    let start = bytes
        .windows(9)
        .rposition(|w| w == b"startxref")
        .ok_or(BAD)?;
    let mut c = Cursor {
        bytes,
        pos: start + 9,
    };
    let prev = integer(c.token()?)? as usize;
    let mut t = Trailer {
        stream: false,
        prev,
        size: 0,
        info: None,
        id: None,
    };
    let mut pos = prev;
    let mut seen = HashSet::new();
    loop {
        if pos >= bytes.len() || !seen.insert(pos) || seen.len() > 256 {
            return Err(BAD);
        }
        let mut c = Cursor { bytes, pos };
        if c.take(b"xref") {
            c.pos += c
                .rest()
                .windows(7)
                .position(|w| w == b"trailer")
                .ok_or(BAD)?
                + 7;
        } else {
            if pos == prev {
                t.stream = true
            }
            integer(c.token()?)?;
            integer(c.token()?)?;
            if c.token()? != b"obj" {
                return Err(BAD);
            }
        }
        let dict = c.dict()?;
        let field = |k: &[u8]| dict.get(k).copied();
        if field(b"/Encrypt").is_some() {
            return Err(Error::UnsupportedEdit("cannot annotate encrypted PDFs"));
        }
        if field(b"/XRefStm").is_some() {
            return Err(Error::UnsupportedEdit(
                "unsupported hybrid cross-reference table",
            ));
        }
        t.size = t.size.max(integer(field(b"/Size").ok_or(BAD)?)?);
        t.info = t.info.or(field(b"/Info"));
        t.id = t.id.or(field(b"/ID"));
        let Some(offset) = field(b"/Prev") else { break };
        pos = integer(offset)? as usize;
    }
    Ok(t)
}
fn encoded(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("<FEFF");
    for unit in s.encode_utf16() {
        write!(out, "{unit:04X}").unwrap()
    }
    out.push('>');
    out
}
fn objects(p: Page<'_>, a: &Annotation, ap: u32) -> Result<(Vec<u8>, Vec<u8>)> {
    let r = a.bounds;
    if !r.valid()
        || r.x0 < 0.
        || r.y0 < 0.
        || r.x1 > p.bounds.x1
        || r.y1 > p.bounds.y1
        || a.color.len() != 3
        || !a.color.iter().all(|v| (0.0..=1.).contains(v))
    {
        return Err(Error::InvalidAnnotation);
    }
    let b = r.map(p.transform.inverse());
    if !b.valid() {
        return Err(Error::InvalidAnnotation);
    }
    let rect = format!("[{:.5} {:.5} {:.5} {:.5}]", b.x0, b.y0, b.x1, b.y1);
    let color = format!("{:.5} {:.5} {:.5}", a.color[0], a.color[1], a.color[2]);
    let mut obj = vec![];
    let mut paint = vec![];
    write!(
        obj,
        "<< /Type /Annot /Subtype /{} /Rect {} /F {} /C [{}] /Contents {} /AP << /N {} 0 R >>",
        a.kind.subtype(),
        rect,
        a.flags,
        color,
        encoded(&a.contents),
        ap
    )?;
    if let Some(author) = &a.author {
        write!(obj, " /T {}", encoded(author))?
    }
    if let Some(id) = &a.id {
        write!(obj, " /NM {}", encoded(id))?
    }
    let point = |q: Point| -> Result<String> {
        if !q.finite() || !r.contains(q) {
            return Err(Error::InvalidAnnotation);
        }
        let pt = p.to_pdf(q);
        Ok(format!("{:.5} {:.5}", pt.x, pt.y))
    };
    writeln!(paint, "q {color} rg {color} RG 1 w 1 J 1 j")?;
    match a.kind {
        Kind::Note => {
            write!(obj, " /Name /Note")?;
            writeln!(
                paint,
                "0 G 0.6 w {} {} {} {} re B",
                b.x0 + 0.5,
                b.y0 + 0.5,
                b.width() - 1.,
                b.height() - 1.
            )?;
        }
        Kind::Ink if !a.strokes.is_empty() => {
            write!(obj, " /InkList [")?;
            for stroke in &a.strokes {
                if stroke.len() < 2 {
                    return Err(Error::InvalidAnnotation);
                }
                write!(obj, "[")?;
                for (i, &pt) in stroke.iter().enumerate() {
                    let v = point(pt)?;
                    write!(obj, "{v} ")?;
                    writeln!(paint, "{v} {}", if i == 0 { "m" } else { "l" })?
                }
                write!(obj, "]")?;
                writeln!(paint, "S")?;
            }
            write!(obj, "]")?;
        }
        Kind::Highlight | Kind::Underline | Kind::StrikeOut if !a.quads.is_empty() => {
            write!(obj, " /QuadPoints [")?;
            if a.kind == Kind::Highlight {
                writeln!(paint, "/H gs")?
            }
            for &[tl, tr, bl, br] in &a.quads {
                write!(
                    obj,
                    "{} {} {} {} ",
                    point(tl)?,
                    point(tr)?,
                    point(bl)?,
                    point(br)?
                )?;
                if a.kind == Kind::Highlight {
                    writeln!(
                        paint,
                        "{} m {} l {} l {} l h f",
                        point(tl)?,
                        point(tr)?,
                        point(br)?,
                        point(bl)?
                    )?;
                } else {
                    let t = if a.kind == Kind::Underline { 0.9 } else { 0.5 };
                    let mix = |a: Point, b: Point| {
                        Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
                    };
                    writeln!(
                        paint,
                        "{} m {} l S",
                        point(mix(tl, bl))?,
                        point(mix(tr, br))?
                    )?;
                }
            }
            write!(obj, "]")?;
        }
        _ => return Err(Error::InvalidAnnotation),
    }
    write!(obj, " >>")?;
    writeln!(paint, "Q")?;
    let mut form = vec![];
    writeln!(
        form,
        "<< /Type /XObject /Subtype /Form /BBox {rect} /Resources << /ExtGState << /H << /ca 0.35 /BM /Multiply >> >> >> /Length {} >>\nstream",
        paint.len()
    )?;
    form.extend(paint);
    write!(form, "endstream")?;
    Ok((obj, form))
}
impl Document {
    /// Return a complete new file with annotations in an incremental revision.
    /// The caller controls where to save it. This is not a redaction API.
    pub fn annotated(&self, annotations: &[Annotation]) -> Result<Vec<u8>> {
        let bytes = self.pdf.data().as_ref();
        if annotations.is_empty() {
            return Ok(bytes.to_vec());
        }
        let root = self.root();
        if root.contains_key("Perms")
            || root
                .get::<Dict>("AcroForm")
                .is_some_and(|d| d.contains_key("SigFlags"))
            || bytes.windows(10).any(|w| w == b"/ByteRange")
        {
            return Err(Error::UnsupportedEdit("possible signature in document"));
        }
        let t = trailer(bytes)?;
        let root = ObjRef::from(self.pdf.xref().root_id());
        if root.obj_number >= t.size
            || t.size
                .checked_add(
                    u32::try_from(annotations.len())
                        .map_err(|_| BAD)?
                        .checked_mul(2)
                        .ok_or(BAD)?,
                )
                .is_none()
        {
            return Err(BAD);
        }
        let mut pending = BTreeMap::new();
        let mut pages: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
        let mut next = t.size;
        for a in annotations {
            let (obj, ap) = objects(self.page(a.page)?, a, next + 1)?;
            pages.entry(a.page).or_default().push(next);
            pending.insert(next, (0, obj));
            pending.insert(next + 1, (0, ap));
            next += 2;
        }
        for (i, refs) in pages {
            let p = self.page(i)?;
            let d = p.raw.raw();
            let id = ObjRef::from(d.obj_id().ok_or(BAD)?);
            if id.obj_number >= t.size || pending.contains_key(&id.obj_number) {
                return Err(BAD);
            }
            let fields = Cursor {
                bytes: d.data(),
                pos: 0,
            }
            .dict()?;
            let mut obj = b"<<\n".to_vec();
            for (k, v) in fields {
                if k != b"/Annots" {
                    obj.extend(k);
                    obj.push(b' ');
                    obj.extend(v);
                    obj.push(b'\n')
                }
            }
            obj.extend(b"/Annots [");
            if d.contains_key("Annots") {
                obj.extend(d.get::<Array>("Annots").ok_or(BAD)?.data());
                obj.push(b'\n')
            }
            for r in refs {
                write!(obj, " {r} 0 R")?
            }
            obj.extend(b"] >>");
            pending.insert(id.obj_number, (id.gen_number, obj));
        }
        let mut out = bytes.to_vec();
        out.push(b'\n');
        let mut offsets = vec![];
        for (id, (generation, obj)) in pending {
            let generation = u16::try_from(generation).map_err(|_| BAD)?;
            offsets.push((id, u32::try_from(out.len()).map_err(|_| BAD)?, generation));
            writeln!(out, "{id} {generation} obj")?;
            out.extend(obj);
            writeln!(out, "\nendobj")?;
        }
        let pos = u32::try_from(out.len()).map_err(|_| BAD)?;
        // Core Graphics cannot reliably follow a classic table back to a
        // linearized cross-reference stream. Keep the source's representation.
        if t.stream {
            offsets.push((next, pos, 0));
            writeln!(out, "{next} 0 obj")?;
            next = next.checked_add(1).ok_or(BAD)?;
        } else {
            writeln!(out, "xref")?;
            for (id, offset, generation) in &offsets {
                writeln!(out, "{id} 1\n{offset:010} {generation:05} n ")?
            }
            writeln!(out, "trailer")?;
        }
        write!(
            out,
            "<< /Size {next} /Root {} {} R /Prev {}",
            root.obj_number, root.gen_number, t.prev
        )?;
        if let Some(v) = t.info {
            out.extend(b" /Info ");
            out.extend(v)
        }
        if let Some(v) = t.id {
            out.extend(b" /ID ");
            out.extend(v)
        }
        if t.stream {
            write!(
                out,
                " /Type /XRef /W [1 4 2] /Length {} /Index [",
                offsets.len() * 7
            )?;
            for (id, _, _) in &offsets {
                write!(out, "{id} 1 ")?
            }
            writeln!(out, "] >>\nstream")?;
            for (_, offset, generation) in offsets {
                out.push(1);
                out.extend(offset.to_be_bytes());
                out.extend(generation.to_be_bytes());
            }
            writeln!(out, "\nendstream\nendobj")?;
        } else {
            writeln!(out, " >>")?
        }
        writeln!(out, "startxref\n{pos}\n%%EOF")?;
        Ok(out)
    }
}
