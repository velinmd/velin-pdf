use super::*;
use hayro::hayro_interpret::{
    self as hi,
    font::{Glyph, GlyphRun},
    hayro_cmap::BfString,
};
use std::ops::Range;

/// All ranges are UTF-8 byte ranges in the parent PageText.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Span {
    pub range: Range<usize>,
    pub bounds: Rect,
    pub mcid: Option<i32>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PageText {
    pub page: usize,
    pub text: String,
    pub words: Vec<Span>,
    pub lines: Vec<Span>,
    pub paragraphs: Vec<Span>,
    pub glyphs: Vec<Span>,
    pub recognized: bool,
    pub direction: Rotation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Passage {
    pub page: usize,
    pub range: Range<usize>,
    pub text: String,
    pub rectangles: Vec<Rect>,
    pub direction: Rotation,
}
/// Store alongside the host's document ID. A quote may contain private text.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Anchor {
    pub page: usize,
    pub offset: usize,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
}

pub(crate) struct Piece {
    pub text: String,
    pub bounds: Rect,
    pub mcid: Option<i32>,
    pub rotation: u8,
}
struct Mark {
    start: usize,
    mcid: Option<i32>,
    actual: Option<String>,
}
#[derive(Default)]
struct Extract {
    pieces: Vec<Piece>,
    marks: Vec<Mark>,
    count: usize,
}
impl<'a> hi::Device<'a> for Extract {
    fn draw_path(&mut self, _: &hayro::kurbo::BezPath, _: hi::DrawProps<'a>, _: &hi::DrawMode) {}
    fn push_clip_path(&mut self, _: &hi::ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<hi::SoftMask<'a>>,
        _: hi::BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: hi::Image<'a, '_>, _: hi::ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn begin_marked_content(&mut self, _: &[u8], d: Option<&Dict<'_>>) {
        self.marks.push(Mark {
            start: self.pieces.len(),
            mcid: d
                .and_then(|d| d.get("MCID"))
                .or_else(|| self.marks.last()?.mcid),
            actual: d.and_then(|d| string(d, "ActualText")),
        });
    }
    fn end_marked_content(&mut self) {
        let Some(m) = self.marks.pop() else { return };
        if let Some(text) = m.actual
            && m.start < self.pieces.len()
        {
            let rotation = self.pieces[m.start].rotation;
            let bounds = self
                .pieces
                .drain(m.start..)
                .map(|p| p.bounds)
                .reduce(Rect::union)
                .unwrap();
            if !text.is_empty() {
                self.pieces.push(Piece {
                    text,
                    bounds,
                    mcid: m.mcid,
                    rotation,
                })
            }
        }
    }
    fn draw_glyph_run(
        &mut self,
        run: &GlyphRun<'_, 'a>,
        props: hi::DrawProps<'a>,
        _: &hi::DrawMode,
    ) {
        for g in run.glyphs() {
            self.count += 1;
            if self.count > 500_000 {
                return;
            }
            let a = props.transform * g.transform();
            let [dx, dy, ..] = a.as_coeffs();
            let rotation = if dx.abs() >= dy.abs() {
                if dx >= 0. { 0 } else { 2 }
            } else if dy >= 0. {
                1
            } else {
                3
            };
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            }
            .unwrap_or(500.)
            .max(1.);
            let bounds = Rect::new(0., -200., advance.into(), 800.).map(a);
            if !bounds.valid() {
                continue;
            }
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => "�".into(),
            };
            self.pieces.push(Piece {
                text,
                bounds,
                rotation,
                mcid: self.marks.last().and_then(|m| m.mcid),
            });
        }
    }
}
impl Reader<'_> {
    pub fn text(&self, index: usize) -> Result<PageText> {
        let p = self.doc.page(index)?;
        let mut ctx = hi::Context::new(
            p.transform,
            hayro::kurbo::Rect::new(0., 0., p.bounds.x1, p.bounds.y1),
            &self.interpret,
            p.raw.xref(),
            InterpreterSettings {
                render_content: RenderContent::PAGE,
                ..Default::default()
            },
        );
        let mut extract = Extract::default();
        hi::interpret_page(p.raw, &mut ctx, &mut extract);
        if extract.count > 500_000 {
            return Err(Error::TextLimit);
        }
        extract.pieces.retain(|g| {
            g.bounds.x1 > 0.
                && g.bounds.y1 > 0.
                && g.bounds.x0 < p.bounds.x1
                && g.bounds.y0 < p.bounds.y1
        });
        Ok(layout(index, extract.pieces, false))
    }
    pub fn search(&self, query: &str) -> Result<Vec<Passage>> {
        let mut results = vec![];
        if !query.trim().is_empty() {
            for i in 0..self.doc.page_count() {
                results.extend(self.text(i)?.search(query));
            }
        }
        Ok(results)
    }
    /// Prefer the original page. Only relocate off-page when the best context is unique.
    pub fn resolve(&self, a: &Anchor) -> Result<Option<Passage>> {
        a.resolve_with(self.doc.page_count(), |i| self.text(i))
    }
}
impl Anchor {
    /// Resolve against an application index, cached OCR or freshly read pages.
    /// Read the original page first and avoid scanning the book on an exact hit.
    pub fn resolve_with(
        &self,
        page_count: usize,
        mut load: impl FnMut(usize) -> Result<PageText>,
    ) -> Result<Option<Passage>> {
        let a = self;
        if a.quote.trim().is_empty() {
            return Ok(None);
        }
        let mut best = None;
        let mut tied = false;
        for i in std::iter::once(a.page)
            .filter(|i| *i < page_count)
            .chain((0..page_count).filter(|i| *i != a.page))
        {
            let t = load(i)?;
            for p in t.search(&a.quote) {
                let score = context_score(a, &t.text, &p);
                if i == a.page
                    && p.range.start == a.offset
                    && score == a.prefix.chars().count() + a.suffix.chars().count()
                {
                    return Ok(Some(p));
                }
                let key = (score, i == a.page);
                match &best {
                    Some((k, _)) if *k > key => {}
                    Some((k, _)) if *k == key => tied = true,
                    _ => {
                        best = Some((key, p));
                        tied = false
                    }
                }
            }
        }
        Ok(if tied { None } else { best.map(|(_, p)| p) })
    }
}
fn context_score(a: &Anchor, s: &str, p: &Passage) -> usize {
    a.prefix
        .chars()
        .rev()
        .zip(s[..p.range.start].chars().rev())
        .take_while(|(a, b)| a == b)
        .count()
        + a.suffix
            .chars()
            .zip(s[p.range.end..].chars())
            .take_while(|(a, b)| a == b)
            .count()
}
fn extend(spans: &mut Vec<Span>, g: &Span, new: bool) {
    if !new && let Some(s) = spans.last_mut() {
        s.range.end = g.range.end;
        s.bounds = s.bounds.union(g.bounds);
        if s.mcid != g.mcid {
            s.mcid = None
        }
    } else {
        spans.push(g.clone())
    }
}
struct Row {
    rect: Rect,
    pieces: Vec<Piece>,
}
// Split at full-height whitespace, then at horizontal bands. A spanning heading
// can hide the gutter, so split it off before looking for columns again.
fn order(rows: &mut [Row], depth: usize) {
    if rows.len() < 2 {
        return;
    }
    if depth > 32 {
        rows.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        return;
    }
    rows.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    let mut right = rows[0].rect.x1;
    for j in 1..rows.len() {
        if rows[j].rect.x0 - right > rows[j].rect.height() * 1.5 {
            order(&mut rows[..j], depth + 1);
            order(&mut rows[j..], depth + 1);
            return;
        }
        right = right.max(rows[j].rect.x1);
    }
    rows.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
    let mut bottom = rows[0].rect.y1;
    let mut gap = 0.;
    let mut cut = 0usize;
    for (j, r) in rows.iter().enumerate().skip(1) {
        if r.rect.y0 - bottom > gap + 0.001
            || ((r.rect.y0 - bottom - gap).abs() < 0.001
                && j.abs_diff(rows.len() / 2) < cut.abs_diff(rows.len() / 2))
        {
            gap = r.rect.y0 - bottom;
            cut = j
        }
        bottom = bottom.max(r.rect.y1);
    }
    if cut > 0 {
        order(&mut rows[..cut], depth + 1);
        order(&mut rows[cut..], depth + 1)
    }
}
pub(crate) fn layout(page: usize, mut pieces: Vec<Piece>, recognized: bool) -> PageText {
    let mut out = PageText {
        page,
        recognized,
        ..Default::default()
    };
    if pieces.is_empty() {
        return out;
    }
    let mut counts = [0usize; 4];
    for p in &pieces {
        counts[p.rotation as usize] += 1
    }
    let angle = counts.iter().enumerate().max_by_key(|(_, n)| *n).unwrap().0;
    out.direction = [
        Rotation::None,
        Rotation::Right,
        Rotation::Half,
        Rotation::Left,
    ][angle];
    let restore = out.direction.transform(Rect::default());
    let local = restore.inverse();
    for p in &mut pieces {
        p.bounds = p.bounds.map(local)
    }
    pieces.sort_by(|a, b| a.bounds.center().y.total_cmp(&b.bounds.center().y));
    let mut rows: Vec<Row> = vec![];
    let mut iter = pieces.into_iter().peekable();
    while let Some(first) = iter.next() {
        let base = first.bounds;
        let mut band = vec![first];
        while iter.peek().is_some_and(|p| {
            p.bounds.center().y - base.center().y < base.height().min(p.bounds.height()) * 0.48
        }) {
            band.push(iter.next().unwrap());
        }
        band.sort_by(|a, b| a.bounds.x0.total_cmp(&b.bounds.x0));
        band.dedup_by(|a, b| {
            a.text == b.text
                && (a.bounds.x0 - b.bounds.x0).abs() < 0.3
                && (a.bounds.y0 - b.bounds.y0).abs() < 0.3
        });
        let mut start = true;
        for p in band {
            if start
                || rows
                    .last()
                    .is_some_and(|r| p.bounds.x0 - r.rect.x1 > base.height() * 1.6)
            {
                rows.push(Row {
                    rect: p.bounds,
                    pieces: vec![],
                });
                start = false;
            }
            let row = rows.last_mut().unwrap();
            row.rect = row.rect.union(p.bounds);
            row.pieces.push(p);
        }
    }
    order(&mut rows, 0);
    let mut prev: Option<Rect> = None;
    for row in rows {
        let r = row.rect;
        let paragraph = prev.is_none_or(|b| {
            r.y0 - b.y1 > r.height() * 0.55
                || r.y0 < b.center().y
                || (r.x0 - b.x0).abs() > r.height() * 1.5
        });
        let mut last: Option<Rect> = None;
        let mut space = false;
        for p in row.pieces {
            if p.text.trim().is_empty() {
                space = true;
                continue;
            }
            let word =
                space || recognized || last.is_none_or(|b| p.bounds.x0 - b.x1 > b.height() * 0.14);
            if last.is_none() && !out.text.is_empty() {
                out.text.push('\n');
                if paragraph {
                    out.text.push('\n')
                }
            } else if word && last.is_some() {
                out.text.push(' ')
            }
            let start = out.text.len();
            out.text.push_str(&p.text);
            let g = Span {
                range: start..out.text.len(),
                bounds: p.bounds.map(restore),
                mcid: p.mcid,
            };
            extend(&mut out.words, &g, word);
            extend(&mut out.lines, &g, last.is_none());
            extend(&mut out.paragraphs, &g, paragraph && last.is_none());
            out.glyphs.push(g);
            last = Some(p.bounds);
            space = false;
        }
        if last.is_some() {
            prev = Some(r)
        }
    }
    out
}
fn fold(s: &str) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut map = vec![];
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            if text.ends_with(' ') {
                continue;
            }
            text.push(' ')
        } else {
            match c {
                'ﬀ' => text.push_str("ff"),
                'ﬁ' => text.push_str("fi"),
                'ﬂ' => text.push_str("fl"),
                'ﬃ' => text.push_str("ffi"),
                'ﬄ' => text.push_str("ffl"),
                'ß' | 'ẞ' => text.push_str("ss"),
                'ς' => text.push('σ'),
                _ => text.extend(c.to_lowercase()),
            }
        }
        map.resize(text.len(), i);
    }
    map.push(s.len());
    (text, map)
}
impl PageText {
    pub fn word_at(&self, p: Point) -> Option<&Span> {
        self.words.iter().find(|w| w.bounds.contains(p))
    }
    pub fn select(&self, from: Point, to: Point) -> Option<Passage> {
        let nearest = |p: Point| {
            self.glyphs.iter().min_by(|a, b| {
                let dist = |r: Rect| {
                    (r.x0 - p.x)
                        .max(p.x - r.x1)
                        .max(0.)
                        .hypot((r.y0 - p.y).max(p.y - r.y1).max(0.))
                };
                dist(a.bounds).total_cmp(&dist(b.bounds))
            })
        };
        let (a, b) = (nearest(from)?, nearest(to)?);
        self.passage(a.range.start.min(b.range.start)..a.range.end.max(b.range.end))
    }
    pub fn passage(&self, range: Range<usize>) -> Option<Passage> {
        let text = self.text.get(range.clone())?;
        if text.trim().is_empty() {
            return None;
        }
        let mut rectangles = vec![];
        let mut i = self.glyphs.partition_point(|g| g.range.end <= range.start);
        for line in &self.lines[self.lines.partition_point(|l| l.range.end <= range.start)..] {
            if line.range.start >= range.end {
                break;
            }
            let start = i;
            while i < self.glyphs.len()
                && self.glyphs[i].range.start < line.range.end.min(range.end)
            {
                i += 1
            }
            if let Some(rect) = self.glyphs[start..i]
                .iter()
                .map(|g| g.bounds)
                .reduce(Rect::union)
            {
                rectangles.push(rect)
            }
        }
        Some(Passage {
            page: self.page,
            range,
            text: text.into(),
            rectangles,
            direction: self.direction,
        })
    }
    pub fn search(&self, query: &str) -> Vec<Passage> {
        let needle = fold(query.trim()).0;
        if needle.is_empty() {
            return vec![];
        }
        let (s, map) = fold(&self.text);
        s.match_indices(&needle)
            .filter_map(|(i, m)| {
                let last = map[i + m.len() - 1];
                let end = last + self.text[last..].chars().next()?.len_utf8();
                self.passage(map[i]..end)
            })
            .collect()
    }
    pub fn anchor(&self, range: Range<usize>) -> Option<Anchor> {
        let quote = self.text.get(range.clone())?;
        if quote.trim().is_empty() {
            return None;
        }
        let prefix = &self.text[..range.start];
        let start = prefix.char_indices().rev().nth(31).map_or(0, |(i, _)| i);
        Some(Anchor {
            page: self.page,
            offset: range.start,
            quote: quote.into(),
            prefix: prefix[start..].into(),
            suffix: self.text[range.end..].chars().take(32).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(s: &str, x: f64, y: f64) -> Piece {
        Piece {
            text: s.into(),
            bounds: Rect::new(x, y, x + 30., y + 10.),
            mcid: None,
            rotation: 0,
        }
    }
    #[test]
    fn columns_follow_a_spanning_heading() {
        let mut heading = word("Heading", 10., 5.);
        heading.bounds.x1 = 160.;
        let t = layout(
            0,
            vec![
                heading,
                word("first", 10., 30.),
                word("third", 130., 30.),
                word("second", 10., 42.),
                word("fourth", 130., 42.),
            ],
            true,
        );
        assert_eq!(
            t.text.split_whitespace().collect::<Vec<_>>(),
            ["Heading", "first", "second", "third", "fourth"]
        );
    }
    #[test]
    fn normalized_search_preserves_source_ranges() {
        let t = layout(0, vec![word("ﬁnd", 0., 0.), word("Straße", 35., 0.)], true);
        let p = t.search("find STRASSE").remove(0);
        assert_eq!(p.text, "ﬁnd Straße");
        let mut a = t.anchor(p.range).unwrap();
        a.page = 4;
        assert_eq!(
            a.resolve_with(1, |_| Ok(t.clone())).unwrap().unwrap().page,
            0
        );
    }
    #[test]
    fn context_relocates_a_repeated_word() {
        let t = layout(
            0,
            vec![
                word("red", 0., 0.),
                word("fox", 35., 0.),
                word("gray", 70., 0.),
                word("fox", 105., 0.),
            ],
            true,
        );
        let a = t.anchor(13..16).unwrap();
        let moved = layout(
            1,
            vec![
                word("one", 0., 0.),
                word("red", 35., 0.),
                word("fox", 70., 0.),
                word("gray", 105., 0.),
                word("fox", 140., 0.),
            ],
            true,
        );
        let found = a
            .resolve_with(2, |i| {
                if i == 0 {
                    Ok(PageText::default())
                } else {
                    Ok(moved.clone())
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!((found.page, found.range), (1, 17..20));
    }
}
