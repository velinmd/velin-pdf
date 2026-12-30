//! PDF reader primitives. Pages are zero-based. Coordinates are in points
//! from the visible top left after the page's intrinsic rotation and crop.
#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
mod annotations;
mod images;
mod navigation;
mod ocr;
mod structure;
mod text;
mod write;
mod xmp;
pub use annotations::*;
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::{
    AlphaColor, Srgb,
    palette::css::{TRANSPARENT, WHITE},
};
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::{
    RenderCache,
    hayro_interpret::{InterpreterCache, InterpreterSettings, RenderContent, TransformExt},
    hayro_syntax::{
        Pdf,
        object::{Array, Dict, MaybeRef, Name, ObjRef, Object},
    },
};
pub use images::*;
pub use navigation::*;
pub use ocr::*;
use serde::{Deserialize, Serialize};
use std::{cell::OnceCell, collections::HashMap, path::Path};
pub use structure::*;
pub use text::*;
pub use xmp::Xmp;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    PasswordRequired,
    InvalidPdf,
    UnsupportedEncryption,
    NoPage(usize),
    InvalidSize,
    InvalidAnnotation,
    UnsupportedEdit(&'static str),
    Ocr(String),
    TextLimit,
    ImageLimit,
    InvalidImage,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::PasswordRequired => f.write_str("missing or incorrect password"),
            Self::InvalidPdf => f.write_str("invalid PDF"),
            Self::UnsupportedEncryption => f.write_str("unsupported or invalid encryption"),
            Self::NoPage(n) => write!(f, "page index {n} out of range"),
            Self::InvalidSize => f.write_str("invalid or excessive page dimensions"),
            Self::InvalidAnnotation => f.write_str("invalid annotation"),
            Self::UnsupportedEdit(reason) => f.write_str(reason),
            Self::Ocr(reason) => write!(f, "recognition failed: {reason}"),
            Self::InvalidImage => f.write_str("missing or undecodable image"),
            Self::ImageLimit => f.write_str("page image limit exceeded"),
            Self::TextLimit => f.write_str("page text limit exceeded"),
        }
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}
impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    fn map(self, a: Affine) -> Self {
        let p = a * hayro::kurbo::Point::new(self.x, self.y);
        Self::new(p.x, p.y)
    }
    fn finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}
impl Rect {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub fn width(self) -> f64 {
        self.x1 - self.x0
    }
    pub fn height(self) -> f64 {
        self.y1 - self.y0
    }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }
    pub fn center(self) -> Point {
        Point::new((self.x0 + self.x1) / 2., (self.y0 + self.y1) / 2.)
    }
    fn union(self, b: Self) -> Self {
        Self::new(
            self.x0.min(b.x0),
            self.y0.min(b.y0),
            self.x1.max(b.x1),
            self.y1.max(b.y1),
        )
    }
    fn valid(self) -> bool {
        self.width().is_finite()
            && self.height().is_finite()
            && self.width() > 0.
            && self.height() > 0.
    }
    fn map(self, a: Affine) -> Self {
        let r = a.transform_rect_bbox(hayro::kurbo::Rect::new(self.x0, self.y0, self.x1, self.y1));
        Self::new(r.x0, r.y0, r.x1, r.y1)
    }
}
/// Unpremultiplied RGBA, one row at a time from the top left. No toolkit or window required.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
#[derive(Clone, Copy, Debug, Default)]
pub enum Layer {
    #[default]
    All,
    Page,
    Annotations,
}
/// Immutable PDF bytes and lazy navigation indexes. Keep the document and its reader on a worker thread.
pub struct Document {
    pdf: Pdf,
    pages: HashMap<ObjRef, usize>,
    labels: OnceCell<Vec<String>>,
    destinations: OnceCell<HashMap<Vec<u8>, Destination>>,
}
impl Document {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_bytes(std::fs::read(path)?)
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::with_password(bytes, "")
    }
    pub fn with_password(bytes: Vec<u8>, password: &str) -> Result<Self> {
        use hayro::hayro_syntax::{DecryptionError, LoadPdfError};
        let pdf = Pdf::new_with_password(bytes, password).map_err(|e| match e {
            LoadPdfError::Decryption(DecryptionError::PasswordProtected) => Error::PasswordRequired,
            LoadPdfError::Decryption(_) => Error::UnsupportedEncryption,
            LoadPdfError::Invalid => Error::InvalidPdf,
        })?;
        let pages = pdf
            .pages()
            .iter()
            .enumerate()
            .filter_map(|(i, p)| Some((ObjRef::from(p.raw().obj_id()?), i)))
            .collect();
        Ok(Self {
            pdf,
            pages,
            labels: OnceCell::new(),
            destinations: OnceCell::new(),
        })
    }
    pub fn page_count(&self) -> usize {
        self.pdf.pages().len()
    }
    pub fn page(&self, index: usize) -> Result<Page<'_>> {
        let raw = self.pdf.pages().get(index).ok_or(Error::NoPage(index))?;
        let (w, h) = raw.render_dimensions();
        let bounds = Rect::new(0., 0., w.into(), h.into());
        if !bounds.valid() {
            return Err(Error::InvalidSize);
        }
        Ok(Page {
            doc: self,
            index,
            raw,
            bounds,
            transform: raw.initial_transform(true).to_kurbo(),
        })
    }
    fn root(&self) -> Dict<'_> {
        self.pdf
            .xref()
            .get(self.pdf.xref().root_id())
            .unwrap_or_else(Dict::empty)
    }
    pub fn reader(&self) -> Reader<'_> {
        Reader {
            doc: self,
            render: RenderCache::new(),
            interpret: InterpreterCache::new(),
        }
    }
}
#[derive(Clone, Copy)]
pub struct Page<'a> {
    doc: &'a Document,
    index: usize,
    raw: &'a hayro::hayro_syntax::page::Page<'a>,
    bounds: Rect,
    transform: Affine,
}
impl Page<'_> {
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn bounds(&self) -> Rect {
        self.bounds
    }
    pub fn to_pdf(&self, p: Point) -> Point {
        p.map(self.transform.inverse())
    }
    pub fn from_pdf(&self, p: Point) -> Point {
        p.map(self.transform)
    }
    pub fn label(&self) -> &str {
        &self.doc.page_labels()[self.index]
    }
}
/// Reuse this between page requests. Drop to reclaim render and font caches.
pub struct Reader<'a> {
    doc: &'a Document,
    render: RenderCache<'a>,
    interpret: InterpreterCache<'a>,
}
impl Reader<'_> {
    /// Draw on opaque white paper.
    pub fn render(&self, page: usize, scale: f32, layer: Layer) -> Result<Bitmap> {
        self.render_on(page, scale, layer, WHITE)
    }

    /// Draw on a transparent surface. Unpainted areas have zero alpha.
    /// White marks, images and explicit page backgrounds remain part of the content.
    pub fn render_transparent(&self, page: usize, scale: f32, layer: Layer) -> Result<Bitmap> {
        self.render_on(page, scale, layer, TRANSPARENT)
    }

    fn render_on(
        &self,
        page: usize,
        scale: f32,
        layer: Layer,
        bg_color: AlphaColor<Srgb>,
    ) -> Result<Bitmap> {
        let p = self.doc.page(page)?;
        let (w, h) = p.raw.render_dimensions();
        if !scale.is_finite()
            || !(1.0..=8192.).contains(&(w * scale))
            || !(1.0..=8192.).contains(&(h * scale))
        {
            return Err(Error::InvalidSize);
        }
        let render_content = match layer {
            Layer::All => RenderContent::all(),
            Layer::Page => RenderContent::PAGE,
            Layer::Annotations => RenderContent::ANNOTATIONS,
        };
        let image = hayro::render(
            p.raw,
            &self.render,
            &InterpreterSettings {
                render_content,
                ..Default::default()
            },
            &Default::default(),
            &hayro::PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color,
            },
        );
        Ok(Bitmap {
            width: image.width().into(),
            height: image.height().into(),
            rgba: image.take_rgba8(ImageAlphaType::Alpha),
        })
    }
}

/// Extra clockwise rotation chosen by a reader, after PDF crop and rotation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    None,
    Right,
    Half,
    Left,
}
impl Rotation {
    fn transform(self, b: Rect) -> Affine {
        match self {
            Self::None => Affine::IDENTITY,
            Self::Right => Affine::new([0., 1., -1., 0., b.height(), 0.]),
            Self::Half => Affine::new([-1., 0., 0., -1., b.width(), b.height()]),
            Self::Left => Affine::new([0., -1., 1., 0., 0., b.width()]),
        }
    }
    pub fn display_rect(self, p: Page<'_>, rect: Rect) -> Rect {
        rect.map(self.transform(p.bounds))
    }
    pub fn page_point(self, p: Page<'_>, display: Point) -> Point {
        display.map(self.transform(p.bounds).inverse())
    }
}
impl Bitmap {
    pub fn rotated(self, rotation: Rotation) -> Self {
        let (w, h) = (self.width as usize, self.height as usize);
        if rotation == Rotation::None {
            return self;
        }
        let mut rgba = vec![0; self.rgba.len()];
        for (i, pixel) in self.rgba.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let dest = match rotation {
                Rotation::Right => x * h + (h - 1 - y),
                Rotation::Left => (w - 1 - x) * h + y,
                Rotation::Half => w * h - 1 - i,
                Rotation::None => unreachable!(),
            };
            rgba[4 * dest..4 * dest + 4].copy_from_slice(pixel)
        }
        let (width, height) = if rotation == Rotation::Half {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        };
        Self {
            width,
            height,
            rgba,
        }
    }
}
impl Reader<'_> {
    /// Render a preview whose longest side is approximately max_pixels.
    pub fn thumbnail(&self, index: usize, max_pixels: u32) -> Result<Bitmap> {
        let b = self.doc.page(index)?.bounds;
        self.render(
            index,
            (f64::from(max_pixels) / b.width().max(b.height())) as f32,
            Layer::All,
        )
    }
}
