use super::*;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Highlight,
    Underline,
    StrikeOut,
    Note,
    Ink,
    Other(String),
}
impl Kind {
    pub(crate) fn subtype(&self) -> &str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::StrikeOut => "StrikeOut",
            Self::Note => "Text",
            Self::Ink => "Ink",
            Self::Other(s) => s,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    pub page: usize,
    pub kind: Kind,
    pub bounds: Rect,
    pub quads: Vec<[Point; 4]>,
    pub strokes: Vec<Vec<Point>>,
    pub contents: String,
    pub author: Option<String>,
    pub id: Option<String>,
    pub color: Vec<f32>,
    pub flags: i32,
}
impl Annotation {
    pub fn note(page: usize, at: Point, contents: impl Into<String>) -> Self {
        Self {
            page,
            kind: Kind::Note,
            bounds: Rect::new(at.x, at.y, at.x + 18., at.y + 18.),
            quads: vec![],
            strokes: vec![],
            contents: contents.into(),
            author: None,
            id: None,
            color: vec![1., 0.85, 0.2],
            flags: 4,
        }
    }
    pub fn markup(p: &Passage, kind: Kind) -> Result<Self> {
        if !matches!(kind, Kind::Highlight | Kind::Underline | Kind::StrikeOut) {
            return Err(Error::InvalidAnnotation);
        }
        let mut a = Self::note(p.page, Point::default(), "");
        a.kind = kind;
        a.bounds = p
            .rectangles
            .iter()
            .copied()
            .reduce(Rect::union)
            .ok_or(Error::InvalidAnnotation)?;
        for r in &p.rectangles {
            if !r.valid() {
                return Err(Error::InvalidAnnotation);
            }
            let [tl, tr, bl, br] = [
                Point::new(r.x0, r.y0),
                Point::new(r.x1, r.y0),
                Point::new(r.x0, r.y1),
                Point::new(r.x1, r.y1),
            ];
            a.quads.push(match p.direction {
                Rotation::None => [tl, tr, bl, br],
                Rotation::Right => [tr, br, tl, bl],
                Rotation::Half => [br, bl, tr, tl],
                Rotation::Left => [bl, tl, br, tr],
            });
        }
        Ok(a)
    }
    pub fn ink(page: usize, strokes: Vec<Vec<Point>>) -> Result<Self> {
        let mut a = Self::note(page, Point::default(), "");
        a.kind = Kind::Ink;
        a.color = vec![0.1, 0.3, 0.9];
        a.bounds = strokes
            .iter()
            .flatten()
            .map(|p| Rect::new(p.x - 1., p.y - 1., p.x + 1., p.y + 1.))
            .reduce(Rect::union)
            .ok_or(Error::InvalidAnnotation)?;
        a.strokes = strokes;
        Ok(a)
    }
}
impl Page<'_> {
    fn annots(&self) -> impl Iterator<Item = Dict<'_>> {
        self.raw
            .raw()
            .get::<Array>("Annots")
            .into_iter()
            .flat_map(|a| a.filter_iter::<Dict>().collect::<Vec<_>>())
    }
    fn rect(&self, d: &Dict<'_>) -> Option<Rect> {
        let [x, y, u, v]: [f32; 4] = d
            .get::<Array>("Rect")?
            .iter()
            .take(5)
            .collect::<Vec<_>>()
            .try_into()
            .ok()?;
        Some(
            Rect::new(
                x.min(u).into(),
                y.min(v).into(),
                x.max(u).into(),
                y.max(v).into(),
            )
            .map(self.transform),
        )
    }
    fn points(&self, a: Array<'_>) -> Vec<Point> {
        let mut it = a.iter::<f32>();
        let mut v = vec![];
        while let (Some(x), Some(y)) = (it.next(), it.next()) {
            v.push(self.from_pdf(Point::new(x.into(), y.into())))
        }
        v
    }
    pub fn links(&self) -> Vec<Link> {
        self.annots()
            .filter_map(|d| {
                if name(&d, "Subtype")? != "Link" || d.get::<i32>("F").unwrap_or(0) & 34 != 0 {
                    return None;
                }
                Some(Link {
                    bounds: self.rect(&d)?,
                    target: self.doc.target(&d)?,
                })
            })
            .collect()
    }
    pub fn annotations(&self) -> Vec<Annotation> {
        self.annots()
            .filter_map(|d| {
                let kind = match name(&d, "Subtype")?.as_str() {
                    "Link" => return None,
                    "Highlight" => Kind::Highlight,
                    "Underline" => Kind::Underline,
                    "StrikeOut" => Kind::StrikeOut,
                    "Text" => Kind::Note,
                    "Ink" => Kind::Ink,
                    s => Kind::Other(s.into()),
                };
                let quads = d
                    .get::<Array>("QuadPoints")
                    .map(|a| self.points(a).as_chunks::<4>().0.to_vec())
                    .unwrap_or_default();
                let strokes = d
                    .get::<Array>("InkList")
                    .into_iter()
                    .flat_map(|a| a.filter_iter::<Array>().collect::<Vec<_>>())
                    .map(|a| self.points(a))
                    .collect();
                Some(Annotation {
                    page: self.index,
                    kind,
                    bounds: self.rect(&d)?,
                    quads,
                    strokes,
                    contents: string(&d, "Contents").unwrap_or_default(),
                    author: string(&d, "T"),
                    id: string(&d, "NM"),
                    flags: d.get("F").unwrap_or(0),
                    color: d
                        .get::<Array>("C")
                        .into_iter()
                        .flat_map(|a| a.iter::<f32>())
                        .take(4)
                        .collect(),
                })
            })
            .collect()
    }
}
