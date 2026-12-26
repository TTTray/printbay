// SPDX-License-Identifier: AGPL-3.0-or-later
//! Failed-print detection with the "Light" model from PrintGuard by Oliver Bravery
//! (github.com/oliverbravery/PrintGuard), used under AGPL-3.0. Loaded for a print, dropped after.
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, imageops::FilterType};
use parking_lot::Mutex;
use std::{path::PathBuf, sync::Arc, time::{Duration, Instant}};
use tract_onnx::prelude::*;

type Model = TypedRunnableModel<TypedModel>;
pub struct Detect { path: PathBuf, held: Mutex<Option<(Arc<Model>, Instant)>> }
const SHORT: u32 = 293;
const SIZE: usize = 256;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

impl Detect {
    pub fn new(path: PathBuf) -> Self { Self { path, held: Mutex::new(None) } }
    pub fn present(&self) -> bool { self.path.exists() }
    pub fn rest(&self) {
        let mut h = self.held.lock();
        if h.as_ref().is_some_and(|x| x.1.elapsed() > Duration::from_secs(90)) { *h = None; }
    }
    fn model(&self) -> Result<Arc<Model>> {
        let mut h = self.held.lock();
        if let Some(x) = h.as_mut() { x.1 = Instant::now(); return Ok(x.0.clone()) }
        ensure!(self.present(), "The detection model is missing.");
        let m = tract_onnx::onnx().model_for_path(&self.path)?.with_input_fact(0, f32::fact([1, 3, SIZE, SIZE]).into())?.into_optimized()?.into_runnable()?;
        let m = Arc::new(m);
        *h = Some((m.clone(), Instant::now()));
        Ok(m)
    }
    /// Highest score over overlapping squares, so the edges of a wide picture count too.
    pub fn score(&self, jpeg: &[u8]) -> Result<f64> {
        let img = image::load_from_memory(jpeg).context("Not a picture")?;
        let m = self.model()?;
        let (w, h) = (img.width(), img.height());
        ensure!(w >= 32 && h >= 32, "Picture too small");
        let (long, short) = (w.max(h), w.min(h));
        let mut best = 0f64;
        for at in squares(long, short) {
            let sq = if w >= h { img.crop_imm(at, 0, short, short) } else { img.crop_imm(0, at, short, short) };
            let out = m.run(tvec!(tensor(&sq).into()))?;
            let v = *out[0].to_array_view::<f32>()?.iter().next().context("No answer")? as f64;
            ensure!(v.is_finite(), "The model gave no usable answer");
            best = best.max(v);
        }
        Ok(best)
    }
}
fn squares(long: u32, short: u32) -> Vec<u32> {
    let span = long.min(short * 4);
    let ratio = span as f64 / short as f64;
    if ratio <= 1.2 { return vec![(long - short) / 2] }
    let n = ((ratio - 0.2) / 0.8).ceil() as u32;
    let (margin, step) = ((long - span) / 2, (span - short) as f64 / (n - 1) as f64);
    (0..n).map(|i| margin + (i as f64 * step).round() as u32).collect()
}
fn tensor(sq: &DynamicImage) -> Tensor {
    let r = sq.resize_exact(SHORT, SHORT, FilterType::Triangle).to_rgb8();
    let off = ((SHORT as usize - SIZE) as f32 / 2.0).round_ties_even() as u32;
    tract_ndarray::Array4::from_shape_fn((1, 3, SIZE, SIZE), |(_, c, y, x)| (r.get_pixel(x as u32 + off, y as u32 + off)[c] as f32 / 255.0 - MEAN[c]) / STD[c]).into()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiles() {
        assert_eq!(squares(720, 720), [0]);
        assert_eq!(squares(1280, 720), [0, 560]); // 16:9 is covered edge to edge
    }
}
