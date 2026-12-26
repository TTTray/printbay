// SPDX-License-Identifier: AGPL-3.0-or-later
//! Just enough MP4: live fragments for the browser, and whole files for timelapses.
fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend(((body.len() + 8) as u32).to_be_bytes());
    v.extend(kind);
    v.extend(body);
    v
}
fn full(kind: &[u8; 4], ver: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = ((ver as u32) << 24 | flags).to_be_bytes().to_vec();
    b.extend(body);
    bx(kind, &b)
}
fn cat(p: &[Vec<u8>]) -> Vec<u8> { p.concat() }
fn u32s(v: &[u32]) -> Vec<u8> { v.iter().flat_map(|x| x.to_be_bytes()).collect() }
const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn avc1(avcc: &[u8], w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b.extend(1u16.to_be_bytes());
    b.extend([0u8; 16]);
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend(u32s(&[0x0048_0000, 0x0048_0000, 0]));
    b.extend(1u16.to_be_bytes());
    b.extend([0u8; 32]);
    b.extend(0x18u16.to_be_bytes());
    b.extend((-1i16).to_be_bytes());
    b.extend(bx(b"avcC", avcc));
    bx(b"avc1", &b)
}
fn moov(avcc: &[u8], w: u16, h: u16, scale: u32, dur: u32, tables: &[Vec<u8>], mvex: bool) -> Vec<u8> {
    let mut mvhd = u32s(&[0, 0, scale, dur, 0x10000, 0x0100_0000, 0, 0]);
    mvhd.extend(u32s(&MATRIX));
    mvhd.extend([0u8; 24]);
    mvhd.extend(2u32.to_be_bytes());
    let mut tkhd = u32s(&[0, 0, 1, 0, dur, 0, 0, 0, 0]);
    tkhd.extend(u32s(&MATRIX));
    tkhd.extend(u32s(&[(w as u32) << 16, (h as u32) << 16]));
    let mut mdhd = u32s(&[0, 0, scale, dur]);
    mdhd.extend([0x55, 0xc4, 0, 0]);
    let mut hdlr = u32s(&[0]);
    hdlr.extend(b"vide");
    hdlr.extend([0u8; 12]);
    hdlr.extend(b"video\0");
    let mut stsd = u32s(&[1]);
    stsd.extend(avc1(avcc, w, h));
    let mut stbl = vec![full(b"stsd", 0, 0, &stsd)];
    stbl.extend_from_slice(tables);
    let dinf = bx(b"dinf", &full(b"dref", 0, 0, &cat(&[u32s(&[1]), full(b"url ", 0, 1, &[])])));
    let minf = bx(b"minf", &cat(&[full(b"vmhd", 0, 1, &[0; 8]), dinf, bx(b"stbl", &cat(&stbl))]));
    let mdia = bx(b"mdia", &cat(&[full(b"mdhd", 0, 0, &mdhd), full(b"hdlr", 0, 0, &hdlr), minf]));
    let mut parts = vec![full(b"mvhd", 0, 0, &mvhd), bx(b"trak", &cat(&[full(b"tkhd", 0, 7, &tkhd), mdia]))];
    if mvex {
        parts.push(bx(b"mvex", &full(b"trex", 0, 0, &u32s(&[1, 1, 0, 0, 0]))));
    }
    bx(b"moov", &cat(&parts))
}

pub fn init_segment(avcc: &[u8], w: u16, h: u16, scale: u32) -> Vec<u8> {
    let empty = [full(b"stts", 0, 0, &u32s(&[0])), full(b"stsc", 0, 0, &u32s(&[0])), full(b"stsz", 0, 0, &u32s(&[0, 0])), full(b"stco", 0, 0, &u32s(&[0]))];
    let mut v = bx(b"ftyp", b"iso5\0\0\x02\0iso5iso6mp41");
    v.extend(moov(avcc, w, h, scale, 0, &empty, true));
    v
}
pub fn fragment(seq: u32, time: u64, dur: u32, key: bool, data: &[u8]) -> Vec<u8> {
    let flags = if key { 0x0200_0000u32 } else { 0x0101_0000 };
    let build = |off: u32| {
        let traf = cat(&[
            full(b"tfhd", 0, 0x020000, &u32s(&[1])),
            full(b"tfdt", 1, 0, &time.to_be_bytes()),
            full(b"trun", 0, 0x000701, &u32s(&[1, off, dur, data.len() as u32, flags])),
        ]);
        bx(b"moof", &cat(&[full(b"mfhd", 0, 0, &u32s(&[seq])), bx(b"traf", &traf)]))
    };
    let n = build(0).len() as u32;
    let mut v = build(n + 8);
    v.extend(((data.len() + 8) as u32).to_be_bytes());
    v.extend(b"mdat");
    v.extend(data);
    v
}
/// Header for a finished file. The sample data follows directly after it.
pub fn file_header(avcc: &[u8], w: u16, h: u16, fps: u32, sizes: &[u32], keys: &[u32]) -> Vec<u8> {
    let n = sizes.len() as u32;
    let ftyp = bx(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41");
    let build = |off: u32| {
        let t = [
            full(b"stts", 0, 0, &u32s(&[1, n, 1])),
            full(b"stss", 0, 0, &cat(&[u32s(&[keys.len() as u32]), u32s(keys)])),
            full(b"stsc", 0, 0, &u32s(&[1, 1, n, 1])),
            full(b"stsz", 0, 0, &cat(&[u32s(&[0, n]), u32s(sizes)])),
            full(b"stco", 0, 0, &u32s(&[1, off])),
        ];
        moov(avcc, w, h, fps, n, &t, false)
    };
    let len = build(0).len();
    let mut v = ftyp;
    let off = (v.len() + len + 8) as u32;
    v.extend(build(off));
    v.extend((sizes.iter().sum::<u32>() + 8).to_be_bytes());
    v.extend(b"mdat");
    v
}
pub fn make_avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    v.extend((sps.len() as u16).to_be_bytes());
    v.extend(sps);
    v.push(1);
    v.extend((pps.len() as u16).to_be_bytes());
    v.extend(pps);
    v
}
