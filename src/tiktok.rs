//! "Keep TikTok from re-compressing": the patch compressbase.com makes ("OBX patch"), done here.
//!
//! The picture is not touched. The last four AAC sound frames of the finished mp4 are overwritten
//! with a program config element (PCE) and zeros, byte for byte as that site writes them. The PCE
//! says the sound has two LFE channels, a layout ffmpeg cannot resample: a server that converts
//! the sound with ffmpeg fails at the very end, and TikTok then serves the uploaded file as it is
//! instead of its own 540p 30 fps copy. Players skip those last ~80 ms of sound. Nobody documents
//! this, so TikTok can stop it working any day.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

/// How many sound frames at the end are overwritten.
const FRAMES: usize = 4;

/// AAC sampling frequency indexes (ISO 14496-3, table 1.18).
const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

/// What goes at the start of each overwritten frame; the rest of the frame becomes zeros.
/// Bits: element id 5 (PCE), tag 0, profile LC, then the sampling frequency index.
fn pce(rate: u32) -> Option<[u8; 15]> {
    let index = RATES.iter().position(|&r| r == rate)? as u8;
    Some([0xA0, 0x80 | index << 3, 0x00, 0x40, 0x01, 0x28, 0x00, 0x64, 0x00, 0x00, 0x03, 0x50, 0x00, 0x00, 0x38])
}

/// Box type and the range of its body in `data`.
fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let head = data.get(at..at + 8)?;
        let mut size = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = head[4..8].try_into().unwrap();
        let mut skip = 8;
        if size == 1 {
            size = u64::from_be_bytes(data.get(at + 8..at + 16)?.try_into().unwrap()) as usize;
            skip = 16;
        } else if size == 0 {
            size = data.len() - at;
        }
        let body = data.get(at + skip..at + size)?;
        at += size;
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| k == kind).map(|(_, b)| b)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().unwrap()))
}

/// Offsets and sizes of every sample of a track, from its sample table.
fn samples(stbl: &[u8]) -> Option<Vec<(u64, u32)>> {
    let stsz = child(stbl, b"stsz")?;
    let (fixed, count) = (u32_at(stsz, 4)?, u32_at(stsz, 8)? as usize);
    let sizes = (0..count).map(|i| if fixed > 0 { Some(fixed) } else { u32_at(stsz, 12 + 4 * i) }).collect::<Option<Vec<_>>>()?;
    let chunks: Vec<u64> = match (child(stbl, b"stco"), child(stbl, b"co64")) {
        (Some(c), _) => (0..u32_at(c, 4)? as usize).map(|i| u32_at(c, 8 + 4 * i).map(u64::from)).collect::<Option<_>>()?,
        (None, Some(c)) => (0..u32_at(c, 4)? as usize)
            .map(|i| Some(u64::from_be_bytes(c.get(8 + 8 * i..16 + 8 * i)?.try_into().unwrap())))
            .collect::<Option<_>>()?,
        _ => return None,
    };
    let stsc = child(stbl, b"stsc")?;
    let runs = (0..u32_at(stsc, 4)? as usize)
        .map(|i| Some((u32_at(stsc, 8 + 12 * i)? as usize, u32_at(stsc, 12 + 12 * i)? as usize)))
        .collect::<Option<Vec<_>>>()?;
    let mut out = Vec::with_capacity(sizes.len());
    for (c, &start) in chunks.iter().enumerate() {
        let per = runs.iter().rev().find(|(first, _)| *first <= c + 1)?.1;
        let mut at = start;
        for _ in 0..per {
            let Some(&size) = sizes.get(out.len()) else { break };
            out.push((at, size));
            at += size as u64;
        }
    }
    (out.len() == sizes.len()).then_some(out)
}

/// The sample rate and samples of the first AAC sound track in `moov`.
fn aac_track(moov: &[u8]) -> Option<(u32, Vec<(u64, u32)>)> {
    boxes(moov).filter(|(k, _)| k == b"trak").find_map(|(_, trak)| {
        let mdia = child(trak, b"mdia")?;
        (child(mdia, b"hdlr")?.get(8..12)? == b"soun").then_some(())?;
        let stbl = child(child(mdia, b"minf")?, b"stbl")?;
        let stsd = child(stbl, b"stsd")?;
        let (kind, entry) = boxes(stsd.get(8..)?).next()?;
        (&kind == b"mp4a").then_some(())?;
        // Sample entry (8) + version, revision, vendor (8) + channels, bits, compression, packet (8),
        // then the rate as 16.16.
        let rate = u32_at(entry, 24)? >> 16;
        Some((rate, samples(stbl)?))
    })
}

/// Patches the mp4 at `path` in place.
pub fn patch(path: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("TikTok patch: {e}");
    let mut file = File::options().read(true).write(true).open(path).map_err(fail)?;
    let len = file.metadata().map_err(fail)?.len();
    // Top-level boxes, reading only their headers: mdat can be gigabytes.
    let mut at = 0u64;
    let mut moov = None;
    while at + 8 <= len {
        let mut head = [0u8; 16];
        file.seek(SeekFrom::Start(at)).map_err(fail)?;
        file.read_exact(&mut head[..8]).map_err(fail)?;
        let mut size = u32::from_be_bytes(head[..4].try_into().unwrap()) as u64;
        let mut skip = 8;
        if size == 1 {
            file.read_exact(&mut head[8..]).map_err(fail)?;
            size = u64::from_be_bytes(head[8..].try_into().unwrap());
            skip = 16;
        } else if size == 0 {
            size = len - at;
        }
        if size < skip {
            break;
        }
        if &head[4..8] == b"moov" {
            let mut body = vec![0; (size - skip) as usize];
            file.read_exact(&mut body).map_err(fail)?;
            moov = Some(body);
            break;
        }
        at += size;
    }
    let moov = moov.ok_or("TikTok patch: this is not an mp4 file.")?;
    let (rate, all) = aac_track(&moov).ok_or("TikTok patch: needs AAC sound, and this export has none.")?;
    let head = pce(rate).ok_or(format!("TikTok patch: {rate} Hz sound is not an AAC rate."))?;
    if all.len() < FRAMES {
        return Err("TikTok patch: the clip is too short.".into());
    }
    for &(offset, size) in &all[all.len() - FRAMES..] {
        let mut frame = vec![0u8; size as usize];
        let n = head.len().min(frame.len());
        frame[..n].copy_from_slice(&head[..n]);
        file.seek(SeekFrom::Start(offset)).map_err(fail)?;
        file.write_all(&frame).map_err(fail)?;
    }
    file.flush().map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg;

    fn made(name: &str, audio: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("trimmify-tiktok-test");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join(name);
        let ok = ffmpeg::command("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=320x240:r=120:d=2"])
            .args(audio)
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(ok.success());
        out
    }

    #[test]
    fn bits_match_the_site() {
        // Both seen in compressbase.com's output: 44.1 kHz and 48 kHz sound.
        assert_eq!(pce(44100).unwrap()[..2], [0xA0, 0xA0]);
        assert_eq!(pce(48000).unwrap()[..2], [0xA0, 0x98]);
        assert!(pce(44000).is_none());
    }

    #[test]
    fn only_the_last_sound_frames_change() {
        let src = made("a.mp4", &["-f", "lavfi", "-i", "sine=f=440:d=2:sample_rate=48000", "-c:a", "aac", "-shortest"]);
        let out = src.with_file_name("b.mp4");
        std::fs::copy(&src, &out).unwrap();
        patch(&out).unwrap();
        let (a, b) = (std::fs::read(&src).unwrap(), std::fs::read(&out).unwrap());
        assert_eq!(a.len(), b.len());
        let moov = boxes(&a).find(|(k, _)| k == b"moov").unwrap().1;
        let (_, all) = aac_track(moov).unwrap();
        let last = &all[all.len() - FRAMES..];
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            let inside = last.iter().any(|&(o, s)| (o as usize..o as usize + s as usize).contains(&i));
            assert!(x == y || inside, "byte {i} changed outside the last sound frames");
        }
        for &(o, s) in last {
            let f = &b[o as usize..(o + s as u64) as usize];
            assert_eq!(f[..15], pce(48000).unwrap());
            assert!(f[15..].iter().all(|&x| x == 0));
        }
        // The picture still decodes; converting the sound fails on the LFE+LFE2 layout, which is the point.
        let read = |map: &str| {
            let c = ffmpeg::command("ffmpeg").args(["-v", "error", "-i"]).arg(&out).args(["-map", map, "-f", "null", "-"]).output();
            c.unwrap()
        };
        assert!(read("0:v").status.success());
        let sound = read("0:a");
        assert!(!sound.status.success());
        assert!(String::from_utf8_lossy(&sound.stderr).contains("LFE"));
    }

    /// `TIKTOK_PATCH_FILE=x.mp4 cargo test tiktok::tests::by_hand -- --ignored`: patches that file.
    #[test]
    #[ignore]
    fn by_hand() {
        patch(Path::new(&std::env::var("TIKTOK_PATCH_FILE").unwrap())).unwrap();
    }

    #[test]
    fn no_sound_is_refused() {
        let out = made("c.mp4", &[]);
        assert!(patch(&out).unwrap_err().contains("AAC"));
    }
}
