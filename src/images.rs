//! Image placements in page space. No raster decoding or pixel copies.
use super::*;
use hayro::hayro_interpret::{self as hi, font::GlyphRun};
use hayro::kurbo::{self, Shape};

/// One placement of a raster image, in paint order. Width and height are
/// declared pixel dimensions before the page transform. Bounds are the full
/// transformed rectangle, before clipping. Reusing an image adds a placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImagePlacement {
    pub bounds: Rect,
    pub width: u32,
    pub height: u32,
    /// Conservative layout hint for rectangular images with no detected
    /// clipping, masking or overlapping marks. Not a visibility guarantee.
    pub isolated: bool,
}

const LIMIT: usize = 4096;
const MAX_MARKS: usize = 32_768;

#[derive(Default)]
struct Images {
    images: Vec<ImagePlacement>,
    marks: Vec<Rect>,
    clips: Vec<Option<kurbo::Rect>>,
    groups: Vec<bool>,
    complex: bool,
}

fn touches(a: Rect, b: Rect) -> bool {
    // Treat seams between adjoining tiles as contact even after rounding.
    a.x0 <= b.x1 + 0.25 && a.y0 <= b.y1 + 0.25 && b.x0 <= a.x1 + 0.25 && b.y0 <= a.y1 + 0.25
}

impl Images {
    fn mark(&mut self, r: Rect) {
        if self.marks.len() < MAX_MARKS {
            self.marks.push(r);
        } else {
            self.complex = true;
        }
    }
}

impl<'a> hi::Device<'a> for Images {
    fn push_clip_path(&mut self, clip: &hi::ClipPath) {
        use kurbo::PathEl::{ClosePath, LineTo, MoveTo};
        // The page crop itself can arrive as a path in either winding.
        let rect = match clip.path.elements() {
            [MoveTo(a), LineTo(b), LineTo(c), LineTo(d), ClosePath]
                if (a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y)
                    || (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x) =>
            {
                Some(kurbo::Rect::from_points(*a, *c))
            }
            _ => None,
        };
        self.clips.push(rect);
    }
    fn push_clip_rect(&mut self, r: &kurbo::Rect) {
        self.clips.push(Some(*r));
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn push_transparency_group(
        &mut self,
        opacity: f32,
        mask: Option<hi::SoftMask<'a>>,
        blend: hi::BlendMode,
        _: bool,
        knockout: bool,
    ) {
        self.groups.push(
            opacity == 1. && mask.is_none() && matches!(blend, hi::BlendMode::Normal) && !knockout,
        );
    }
    fn pop_transparency_group(&mut self) {
        self.groups.pop();
    }

    fn draw_path(&mut self, path: &kurbo::BezPath, props: hi::DrawProps<'a>, mode: &hi::DrawMode) {
        let r = path.bounding_box();
        let pad = match mode {
            hi::DrawMode::Invisible => return,
            hi::DrawMode::Stroke(s) | hi::DrawMode::FillAndStroke(_, s) => {
                f64::from(s.line_width) / 2.
            }
            _ => 0.,
        };
        self.mark(Rect::new(r.x0 - pad, r.y0 - pad, r.x1 + pad, r.y1 + pad).map(props.transform));
    }
    fn draw_glyph_run(
        &mut self,
        run: &GlyphRun<'_, 'a>,
        props: hi::DrawProps<'a>,
        mode: &hi::DrawMode,
    ) {
        if matches!(mode, hi::DrawMode::Invisible) {
            return;
        }
        for g in run.glyphs() {
            if self.complex {
                break;
            }
            // Allow overhang beyond the nominal 1000-unit em square.
            self.mark(Rect::new(-250., -350., 1250., 1100.).map(props.transform * g.transform()));
        }
    }
    fn draw_image(&mut self, image: hi::Image<'a, '_>, props: hi::ImageDrawProps<'a>) {
        if self.images.len() > LIMIT {
            return;
        }
        let (width, height) = (image.width(), image.height());
        let bounds = Rect::new(0., 0., width.into(), height.into()).map(props.transform);
        if !bounds.valid() {
            return;
        }
        let hi::Image::Raster(raster) = image else {
            self.mark(bounds);
            return;
        };
        let [a, b, c, d, _, _] = props.transform.as_coeffs();
        let dict = raster.stream().dict();
        let isolated = ((a == 0. && d == 0.) || (b == 0. && c == 0.))
            && !dict.contains_key("Mask")
            && !dict.contains_key("SMask")
            && !dict.contains_key("SMaskInData")
            && props.soft_mask.is_none()
            && matches!(props.blend_mode, hi::BlendMode::Normal)
            && self.groups.iter().all(|ok| *ok)
            && self.clips.iter().all(|clip| {
                clip.is_some_and(|r| {
                    r.x0 <= bounds.x0 + 0.01
                        && r.y0 <= bounds.y0 + 0.01
                        && r.x1 >= bounds.x1 - 0.01
                        && r.y1 >= bounds.y1 - 0.01
                })
            });
        self.images.push(ImagePlacement {
            bounds,
            width,
            height,
            isolated,
        });
    }
}
impl Reader<'_> {
    /// Enumerate page-content raster placements without decoding their samples.
    /// Stencils are paint masks. Annotation appearances are excluded.
    pub fn images(&self, index: usize) -> Result<Vec<ImagePlacement>> {
        let p = self.doc.page(index)?;
        let mut ctx = hi::Context::new(
            p.transform,
            kurbo::Rect::new(0., 0., p.bounds.x1, p.bounds.y1),
            &self.interpret,
            p.raw.xref(),
            InterpreterSettings {
                render_content: RenderContent::PAGE,
                ..Default::default()
            },
        );
        let mut scan = Images::default();
        hi::interpret_page(p.raw, &mut ctx, &mut scan);
        if scan.images.len() > LIMIT {
            return Err(Error::ImageLimit);
        }
        if scan.images.is_empty() {
            return Ok(Vec::new());
        }
        for a in p.annotations() {
            scan.mark(a.bounds);
        }
        // Bound comparisons even on pages composed of thousands of strips.
        let simple = !scan.complex
            && scan.images.len() * (scan.images.len() + scan.marks.len()) <= 1_000_000;
        for i in 0..scan.images.len() {
            let b = scan.images[i].bounds;
            let alone = simple
                && p.bounds.contains(Point::new(b.x0, b.y0))
                && p.bounds.contains(Point::new(b.x1, b.y1))
                && !scan.marks.iter().any(|m| touches(*m, b))
                && !scan
                    .images
                    .iter()
                    .enumerate()
                    .any(|(j, other)| i != j && touches(other.bounds, b));
            scan.images[i].isolated &= alone;
        }
        Ok(scan.images)
    }
}
