use super::*;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
/// A word with top-left coordinates normalized to 0..1 on both axes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub bounds: Rect,
}
pub trait Ocr {
    fn recognize(&self, image: &Bitmap) -> Result<Vec<OcrWord>>;
}
/// Run a trusted, host-supplied executable speaking the tools/vision.swift protocol.
pub struct VisionOcr {
    pub executable: PathBuf,
}
impl Ocr for VisionOcr {
    fn recognize(&self, image: &Bitmap) -> Result<Vec<OcrWord>> {
        let mut child = Command::new(&self.executable)
            .arg(image.width.to_string())
            .arg(image.height.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let sent = child.stdin.take().unwrap().write_all(&image.rgba);
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(Error::Ocr(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        sent?;
        serde_json::from_slice(&output.stdout).map_err(|e| Error::Ocr(e.to_string()))
    }
}
impl Reader<'_> {
    pub fn text_with_ocr(&self, index: usize, ocr: &dyn Ocr) -> Result<PageText> {
        let t = self.text(index)?;
        if t.text
            .trim_matches(|c: char| c.is_whitespace() || c == '�')
            .is_empty()
        {
            self.ocr(index, ocr)
        } else {
            Ok(t)
        }
    }
    pub fn ocr(&self, index: usize, ocr: &dyn Ocr) -> Result<PageText> {
        let p = self.doc.page(index)?;
        let scale = (4096. / p.bounds.width().max(p.bounds.height())).min(3.) as f32;
        let words = ocr.recognize(&self.render(index, scale, Layer::Page)?)?;
        if words.len() > 500_000 {
            return Err(Error::TextLimit);
        }
        let mut pieces = vec![];
        for w in words {
            let r = w.bounds;
            if !r.valid() || r.x0 < 0. || r.y0 < 0. || r.x1 > 1. || r.y1 > 1. {
                return Err(Error::Ocr("invalid word coordinates".into()));
            }
            pieces.push(Piece {
                text: w.text,
                bounds: r.map(Affine::scale_non_uniform(
                    p.bounds.width(),
                    p.bounds.height(),
                )),
                rotation: 0,
                mcid: None,
            });
        }
        Ok(layout(index, pieces, true))
    }
}
