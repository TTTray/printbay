// SPDX-License-Identifier: AGPL-3.0-or-later
//! Picture conversions: H.264 keyframe to JPEG, and JPEG frames to a timelapse.
use crate::mp4;
use anyhow::{Result, anyhow, bail};
use openh264::{OpenH264API, decoder::Decoder, encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod}, formats::{RgbSliceU8, YUVBuffer, YUVSource}};
use std::{fs::File, io::{BufWriter, Read, Seek, SeekFrom, Write}, path::Path};

pub const FPS: u32 = 30;

/// Length-prefixed NAL units plus codec header, to start-code form.
fn annexb(avcc: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 128);
    let mut put = |n: &[u8]| { out.extend([0, 0, 0, 1]); out.extend(n) };
    let mut i = 6;
    let take = |i: &mut usize| -> Option<std::ops::Range<usize>> {
        let n = u16::from_be_bytes([*avcc.get(*i)?, *avcc.get(*i + 1)?]) as usize;
        let r = *i + 2..*i + 2 + n;
        *i = r.end;
        (r.end <= avcc.len()).then_some(r)
    };
    for _ in 0..avcc.get(5).copied().unwrap_or(0) & 31 { if let Some(r) = take(&mut i) { put(&avcc[r]) } }
    let n = avcc.get(i).copied().unwrap_or(0);
    i += 1;
    for _ in 0..n { if let Some(r) = take(&mut i) { put(&avcc[r]) } }
    let mut p = 0;
    while p + 4 <= data.len() {
        let n = u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]) as usize;
        p += 4;
        if p + n > data.len() { break }
        put(&data[p..p + n]);
        p += n;
    }
    out
}

/// Start-code form to its NAL units.
pub fn nals(b: &[u8]) -> Vec<&[u8]> {
    let mut at = vec![];
    let mut i = 0;
    while i + 3 <= b.len() { if b[i..i + 3] == [0, 0, 1] { at.push(i); i += 3 } else { i += 1 } }
    (0..at.len()).map(|k| {
        let mut n = &b[at[k] + 3..at.get(k + 1).copied().unwrap_or(b.len())];
        while let [r @ .., 0] = n { n = r }
        n
    }).filter(|n| !n.is_empty()).collect()
}

pub fn keyframe_to_jpeg(avcc: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let mut d = Decoder::new()?;
    let b = annexb(avcc, data);
    // The decoder may hold the picture until it is flushed.
    let grab = |y: &openh264::decoder::DecodedYUV| -> Result<Vec<u8>> {
        let (w, h) = y.dimensions();
        let mut rgb = vec![0u8; w * h * 3];
        y.write_rgb8(&mut rgb);
        to_jpeg(&rgb, w, h)
    };
    if let Some(y) = d.decode(&b)? { return grab(&y); }
    match d.flush_remaining()?.first() {
        Some(y) => grab(y),
        None => bail!("No picture in the keyframe"),
    }
}
pub fn to_jpeg(rgb: &[u8], w: usize, h: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h / 6);
    jpeg_encoder::Encoder::new(&mut out, 80).encode(rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)?;
    Ok(out)
}
fn from_jpeg(b: &[u8]) -> Result<(Vec<u8>, usize, usize)> {
    use zune_jpeg::JpegDecoder;
    let o = zune_core::options::DecoderOptions::default().jpeg_set_out_colorspace(zune_core::colorspace::ColorSpace::RGB);
    let mut d = JpegDecoder::new_with_options(zune_core::bytestream::ZCursor::new(b), o);
    let px = d.decode().map_err(|e| anyhow!("Bad picture: {e:?}"))?;
    let (w, h) = d.dimensions().ok_or_else(|| anyhow!("Bad picture"))?;
    Ok((px, w, h))
}

fn jpeg_size(b: &[u8]) -> Result<(usize, usize)> {
    let mut d = zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(b));
    d.decode_headers().map_err(|e| anyhow!("Bad picture: {e:?}"))?;
    d.dimensions().ok_or_else(|| anyhow!("Bad picture"))
}

/// Keeps pictures on disk and turns every 30 into video at once. The encoder needs tens of MB,
/// so it exists only for those moments, not for the whole print.
pub struct Recorder {
    raw: BufWriter<File>,
    pics: File,
    waiting: usize,
    sizes: Vec<u32>,
    keys: Vec<u32>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    w: usize,
    h: usize,
}
/// Pictures not yet turned into video, next to the recording.
pub fn pics_path(tmp: &Path) -> std::path::PathBuf { tmp.with_extension("pics") }

impl Recorder {
    pub fn new(tmp: &Path) -> Result<Self> {
        let _ = std::fs::remove_file(pics_path(tmp));
        Self::open(File::create(tmp)?, tmp)
    }
    fn open(raw: File, tmp: &Path) -> Result<Self> {
        let pics = File::options().read(true).write(true).create(true).truncate(false).open(pics_path(tmp))?;
        Ok(Self { raw: BufWriter::new(raw), pics, waiting: 0, sizes: vec![], keys: vec![], sps: vec![], pps: vec![], w: 0, h: 0 })
    }
    /// Carry on with the pictures of a recording that a restart cut off.
    pub fn resume(tmp: &Path) -> Result<Self> {
        let b = std::fs::read(tmp)?;
        let (mut at, mut sizes, mut keys) = (0usize, vec![], vec![]);
        while let Some(n) = b.get(at..at + 4).map(|x| u32::from_be_bytes(x.try_into().unwrap()) as usize) {
            let Some(u) = b.get(at + 4..at + 4 + n).filter(|u| u.len() > 1) else { break }; // half written
            // The top bit after the header says this piece begins a new picture.
            if u[1] & 0x80 != 0 || sizes.is_empty() { sizes.push(0u32); if u[0] & 31 == 5 { keys.push(sizes.len() as u32) } }
            *sizes.last_mut().unwrap() += n as u32 + 4;
            at += 4 + n;
        }
        let mut f = std::fs::OpenOptions::new().write(true).open(tmp)?;
        f.set_len(at as u64)?;
        f.seek(SeekFrom::End(0))?;
        let mut r = Self::open(f, tmp)?;
        (r.sizes, r.keys) = (sizes, keys);
        let mut end = 0;
        while let Some(j) = r.next_pic()? {
            if r.w == 0 { if let Ok((w, h)) = jpeg_size(&j) { (r.w, r.h) = (w & !1, h & !1) } }
            r.waiting += 1;
            end += 4 + j.len() as u64;
        }
        r.pics.set_len(end)?;
        r.pics.seek(SeekFrom::End(0))?;
        Ok(r)
    }
    fn next_pic(&mut self) -> Result<Option<Vec<u8>>> {
        let mut n = [0u8; 4];
        if self.pics.read_exact(&mut n).is_err() { return Ok(None) }
        let n = u32::from_be_bytes(n) as usize;
        if n > 32 << 20 { return Ok(None) }
        let mut j = vec![0u8; n];
        Ok(self.pics.read_exact(&mut j).is_ok().then_some(j))
    }
    pub fn frames(&self) -> usize { self.sizes.len() + self.waiting }
    pub fn add(&mut self, jpeg: &[u8]) -> Result<()> {
        let (w, h) = jpeg_size(jpeg)?;
        let (ew, eh) = (w & !1, h & !1);
        if self.w == 0 { (self.w, self.h) = (ew, eh) }
        if (ew, eh) != (self.w, self.h) { bail!("Camera size changed") }
        self.pics.write_all(&[&(jpeg.len() as u32).to_be_bytes()[..], jpeg].concat())?;
        self.waiting += 1;
        if self.waiting >= FPS as usize { self.encode()? }
        Ok(())
    }
    fn encode(&mut self) -> Result<()> {
        if self.waiting == 0 { return Ok(()) }
        let c = EncoderConfig::new().bitrate(BitRate::from_bps(6_000_000)).max_frame_rate(FrameRate::from_hz(FPS as f32))
            .intra_frame_period(IntraFramePeriod::from_num_frames(FPS)).num_threads(1);
        let mut enc = Encoder::with_api_config(OpenH264API::from_source(), c)?;
        self.pics.seek(SeekFrom::Start(0))?;
        while let Some(j) = self.next_pic()? {
            if let Err(e) = self.frame(&mut enc, &j) { tracing::warn!("timelapse picture skipped: {e:#}") }
        }
        self.raw.flush()?;
        self.pics.set_len(0)?;
        self.pics.seek(SeekFrom::Start(0))?;
        self.waiting = 0;
        Ok(())
    }
    fn frame(&mut self, enc: &mut Encoder, jpeg: &[u8]) -> Result<()> {
        let (px, w, h) = from_jpeg(jpeg)?;
        let (ew, eh) = (self.w, self.h);
        if (w & !1, h & !1) != (ew, eh) { bail!("Camera size changed") }
        let px = if ew == w { px } else { px.chunks(w * 3).take(eh).flat_map(|r| r[..ew * 3].to_vec()).collect() };
        let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&px[..ew * eh * 3], (ew, eh)));
        drop(px);
        let bits = enc.encode(&yuv)?;
        let (mut n, mut key) = (0u32, false);
        for l in 0..bits.num_layers() {
            let Some(layer) = bits.layer(l) else { continue };
            for i in 0..layer.nal_count() {
                let Some(u) = layer.nal_unit(i) else { continue };
                let z = u.iter().position(|b| *b == 1).map(|p| p + 1).unwrap_or(0);
                let u = &u[z..];
                match u.first().map(|b| b & 31) {
                    Some(7) => self.sps = u.to_vec(),
                    Some(8) => self.pps = u.to_vec(),
                    Some(t) => {
                        key |= t == 5;
                        self.raw.write_all(&(u.len() as u32).to_be_bytes())?;
                        self.raw.write_all(u)?;
                        n += u.len() as u32 + 4;
                    }
                    None => {}
                }
            }
        }
        if n > 0 {
            self.sizes.push(n);
            if key { self.keys.push(self.sizes.len() as u32) }
        }
        Ok(())
    }
    pub fn finish(mut self, tmp: &Path, out: &Path) -> Result<u64> {
        self.encode()?;
        self.raw.flush()?;
        drop(self.raw);
        if self.sizes.is_empty() || self.sps.len() < 4 { bail!("Nothing recorded") }
        let mut o = BufWriter::new(File::create(out)?);
        o.write_all(&mp4::file_header(&mp4::make_avcc(&self.sps, &self.pps), self.w as u16, self.h as u16, FPS, &self.sizes, &self.keys))?;
        let mut f = File::open(tmp)?;
        f.seek(SeekFrom::Start(0))?;
        let mut b = vec![0u8; 256 * 1024];
        loop {
            let n = f.read(&mut b)?;
            if n == 0 { break }
            o.write_all(&b[..n])?;
        }
        o.flush()?;
        Ok(std::fs::metadata(out)?.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_start_codes() {
        assert_eq!(nals(&[0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x65, 0, 0, 3, 1]), [&[9u8, 16][..], &[0x67, 1, 2], &[0x65, 0, 0, 3, 1]]);
        assert!(nals(&[1, 2, 3]).is_empty() && nals(&[]).is_empty());
    }
    #[test]
    fn survives_a_restart() {
        let d = std::env::temp_dir().join(format!("pb-{}", crate::auth::random_token(6)));
        std::fs::create_dir_all(&d).unwrap();
        let t = d.join("t.h264");
        let pic = |i: usize| { let mut px = vec![30u8; 320 * 180 * 3]; for y in 0..180 { for x in 0..320 { if (x + i * 5) % 70 < 25 { px[(y * 320 + x) * 3 + 1] = 220 } } } to_jpeg(&px, 320, 180).unwrap() };
        let mut r = Recorder::new(&t).unwrap();
        for i in 0..45 { r.add(&pic(i)).unwrap() }
        drop(r);
        std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(&t).unwrap(), &[0, 0, 9, 9, 1, 2]).unwrap(); // cut off mid-write
        std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(pics_path(&t)).unwrap(), &[0, 0, 9, 9, 1, 2]).unwrap();
        let mut r = Recorder::resume(&t).unwrap();
        assert_eq!((r.frames(), r.waiting), (45, 15));
        for i in 45..70 { r.add(&pic(i)).unwrap() }
        assert_eq!((r.sizes.len(), r.keys.clone()), (60, vec![1, 31]));
        let out = d.join("o.mp4");
        r.finish(&t, &out).unwrap();
        if let Ok(o) = std::process::Command::new("ffprobe").args(["-v", "error", "-count_frames", "-select_streams", "v", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"]).arg(&out).output() {
            assert_eq!((String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&o.stderr).trim()), ("70", ""));
        }
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn records_a_playable_file() {
        let d = std::env::temp_dir().join(format!("pb-{}", crate::auth::random_token(6)));
        std::fs::create_dir_all(&d).unwrap();
        let mut r = Recorder::new(&d.join("t")).unwrap();
        for i in 0..40usize {
            let (w, h) = (322, 181); // odd height on purpose
            let mut px = vec![40u8; w * h * 3];
            for y in 0..h { for x in 0..w { if (x + i * 4) % 60 < 20 { px[(y * w + x) * 3] = 230 } } }
            r.add(&to_jpeg(&px, w, h).unwrap()).unwrap();
        }
        assert_eq!(r.frames(), 40);
        let out = d.join("o.mp4");
        assert!(r.finish(&d.join("t"), &out).unwrap() > 1000);
        if let Ok(o) = std::process::Command::new("ffprobe").args(["-v", "error", "-count_frames", "-select_streams", "v", "-show_entries", "stream=codec_name,width,height,nb_read_frames", "-of", "csv=p=0"]).arg(&out).output() {
            assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "h264,322,180,40", "{}", String::from_utf8_lossy(&o.stderr));
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
