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

/// An embedded raster in its native pixel orientation, before placement on the page.
pub struct ExtractedImage {
    /// Decoded source pixels, including any associated alpha channel.
    pub bitmap: Bitmap,
    /// Original JPEG bytes when the stream is a standalone JPEG without an
    /// external mask or PDF-specific sample mapping.
    pub jpeg: Option<Vec<u8>>,
}

fn extract(raster: &hi::RasterImage<'_>) -> Result<ExtractedImage> {
    const MAX_PIXELS: u64 = 40_000_000;
    let valid = |w: u32, h: u32| w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS;
    if !valid(raster.width(), raster.height()) {
        return Err(Error::ImageLimit);
    }
    let mut bitmap = None;
    raster.with_rgba(
        |pixels, mask| {
            let (width, height) = (pixels.width(), pixels.height());
            if !valid(width, height) {
                return;
            }
            let n = width as usize * height as usize;
            let mut rgba = Vec::with_capacity(n * 4);
            match pixels {
                hi::ImageData::Rgb(rgb) if rgb.data.len() == 3 * n => {
                    for pixel in rgb.data.as_chunks::<3>().0 {
                        rgba.extend_from_slice(pixel);
                        rgba.push(255);
                    }
                }
                hi::ImageData::Luma(luma) if luma.data.len() == n => {
                    for v in luma.data {
                        rgba.extend_from_slice(&[v, v, v, 255]);
                    }
                }
                _ => return,
            }
            if let Some(alpha) = mask {
                if !valid(alpha.width, alpha.height)
                    || alpha.data.len() != alpha.width as usize * alpha.height as usize
                {
                    return;
                }
                for (i, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let x = ((i % width as usize) as u64 * u64::from(alpha.width)
                        / u64::from(width)) as usize;
                    let y = ((i / width as usize) as u64 * u64::from(alpha.height)
                        / u64::from(height)) as usize;
                    pixel[3] = alpha.data[y * alpha.width as usize + x];
                }
            }
            bitmap = Some(Bitmap {
                width,
                height,
                rgba,
            });
        },
        None,
    );
    let bitmap = bitmap.ok_or(Error::InvalidImage)?;
    let dict = raster.stream().dict();
    let filter = dict.get::<Name>("Filter").or_else(|| {
        let array = dict.get::<Array>("Filter")?;
        let mut filters = array.iter::<Name>();
        let first = filters.next()?;
        filters.next().is_none().then_some(first)
    });
    let jpeg = if filter.is_some_and(|f| matches!(f.as_str(), "DCTDecode" | "DCT"))
        && !["Decode", "Mask", "SMask", "SMaskInData"]
            .iter()
            .any(|key| dict.contains_key(*key))
    {
        let bytes = raster.stream().raw_data();
        (bytes.len() <= 64 * 1024 * 1024
            && bytes.starts_with(&[255, 216])
            && bytes.ends_with(&[255, 217]))
        .then(|| bytes.into_owned())
    } else {
        None
    };
    Ok(ExtractedImage { bitmap, jpeg })
}

#[derive(Default)]
struct Images {
    target: Option<usize>,
    extracted: Option<Result<ExtractedImage>>,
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
        if self.target == Some(self.images.len()) {
            self.extracted = Some(extract(&raster));
        }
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
    fn scan_images(&self, index: usize, target: Option<usize>) -> Result<Images> {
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
        let mut scan = Images {
            target,
            ..Default::default()
        };
        hi::interpret_page(p.raw, &mut ctx, &mut scan);
        if scan.images.len() > LIMIT {
            return Err(Error::ImageLimit);
        }
        Ok(scan)
    }
    /// Extract one source raster by its zero-based position in [Self::images].
    /// Does not render the page or apply its transform, clipping or decorations.
    pub fn extract_image(&self, index: usize, placement: usize) -> Result<ExtractedImage> {
        self.scan_images(index, Some(placement))?
            .extracted
            .unwrap_or(Err(Error::InvalidImage))
    }
    /// Enumerate page-content raster placements without decoding their samples.
    /// Stencils are paint masks. Annotation appearances are excluded.
    pub fn images(&self, index: usize) -> Result<Vec<ImagePlacement>> {
        let p = self.doc.page(index)?;
        let mut scan = self.scan_images(index, None)?;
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
