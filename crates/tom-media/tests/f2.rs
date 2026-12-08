use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};
use tom_core::{AudioVersion, Edit, Model, ObjectVersion, Pcm, Span, Time, Use, VisualVersion};
use tom_media::{
    AudioBlocks, AudioUse, BLOCK, Cancel, Composition, Error, Ffmpeg, Format, Member, Provider,
    VisualUse, render,
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let mut n = [0; 8];
        getrandom::fill(&mut n).unwrap();
        let p = std::env::temp_dir().join(format!("tom-f2-{:016x}", u64::from_ne_bytes(n)));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture(s: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/media")
        .join(s)
}
fn t(n: i64, d: i64) -> Time {
    Time::new(n, d).unwrap()
}
fn span(a: Time, b: Time) -> Span {
    Span::new(a, b).unwrap()
}
fn sound(stream: u32, channel: u32) -> Member {
    Member {
        stream,
        channel: Some(channel),
    }
}
const VISUAL: Member = Member {
    stream: 0,
    channel: None,
};
fn take(mut stream: Box<dyn AudioBlocks + '_>) -> Vec<i16> {
    let mut out = Vec::new();
    let mut buffer = [0; BLOCK];
    loop {
        let n = stream.read(&mut buffer).unwrap();
        if n == 0 {
            return out;
        }
        out.extend_from_slice(&buffer[..n]);
    }
}
fn digest(s: &str) -> [u8; 32] {
    std::array::from_fn(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
}
fn independent_decode(path: &Path, kind: &str) -> Vec<u8> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-threads", "1", "-i"])
        .arg(path);
    if kind == "s16le" {
        cmd.args(["-vn", "-f", "s16le", "-c:a", "pcm_s16le", "pipe:1"]);
    } else {
        cmd.args(["-an", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    }
    let result = cmd.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn f2_01_02_03_rebinding_members_audio_and_visual() {
    let backend = Ffmpeg::default();
    let c = Cancel::default();
    let w = Temp::new();
    let unsupported = w.0.join("playlist");
    fs::write(
        &unsupported,
        "ffconcat version 1.0
file another.wav
",
    )
    .unwrap();
    assert!(backend.bind(&unsupported, None, &c).is_err());
    let original = fixture("av25.mp4");
    let copy = w.0.join("copy.mp4");
    fs::copy(&original, &copy).unwrap();
    let port = backend.bind(&copy, None, &c).unwrap();
    assert_eq!(port.members(), vec![VISUAL, sound(1, 0), sound(1, 1)]);
    let sha = port.container_sha256().to_owned();
    let left = port.identity(sound(1, 0), &c).unwrap();
    let right = port.identity(sound(1, 1), &c).unwrap();
    assert_ne!(left, right);
    let actual = independent_decode(&original, "s16le");
    let lc = take(port.audio(sound(1, 0), 0..96_000, 48000, &c).unwrap());
    let rc = take(port.audio(sound(1, 1), 0..96_000, 48000, &c).unwrap());
    for (i, word) in actual.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(lc[i], i16::from_le_bytes([word[0], word[1]]));
        assert_eq!(rc[i], i16::from_le_bytes([word[2], word[3]]));
    }
    let relocated = w.0.join("moved.mp4");
    fs::rename(&copy, &relocated).unwrap();
    assert_eq!(
        backend
            .bind(&relocated, Some(&sha), &c)
            .unwrap()
            .identity(sound(1, 0), &c)
            .unwrap(),
        left
    );
    fs::copy(fixture("ntsc.mp4"), &copy).unwrap();
    assert!(matches!(
        backend.bind(&copy, Some(&sha), &c),
        Err(Error::Replaced)
    ));
    assert_eq!(
        take(port.audio(sound(1, 0), 100..127, 48000, &c).unwrap()),
        lc[100..127]
    );
    let wav = backend.bind(&fixture("mono.wav"), None, &c).unwrap();
    let Format::Audio(a) = wav.identity(sound(0, 0), &c).unwrap().format else {
        panic!()
    };
    assert_eq!((a.rate, a.samples), (44100, 88200));
    let all = take(wav.audio(sound(0, 0), 0..96_000, 48000, &c).unwrap());
    let mut joined = Vec::new();
    for r in [0..1602, 1602..48328, 48328..96000] {
        joined.extend(take(wav.audio(sound(0, 0), r, 48000, &c).unwrap()));
    }
    assert_eq!(all, joined);
    // The same samples with a different rate have the same decoded byte hash, not the same identity.
    let mut raw = fs::read(fixture("mono.wav")).unwrap();
    assert_eq!(&raw[12..16], b"fmt ");
    raw[24..28].copy_from_slice(&48000u32.to_le_bytes());
    raw[28..32].copy_from_slice(&96000u32.to_le_bytes());
    let other = w.0.join("rate.wav");
    fs::write(&other, raw).unwrap();
    let ida = wav.identity(sound(0, 0), &c).unwrap();
    let idb = backend
        .bind(&other, None, &c)
        .unwrap()
        .identity(sound(0, 0), &c)
        .unwrap();
    assert_eq!(ida.digest, idb.digest);
    assert_ne!(ida, idb);
    for (name, step, last) in [("av25.mp4", t(1, 25), 49), ("ntsc.mp4", t(1001, 30000), 59)] {
        let path = fixture(name);
        let bound = backend.bind(&path, None, &c).unwrap();
        let Format::Visual(format) = bound.identity(VISUAL, &c).unwrap().format else {
            panic!()
        };
        assert_eq!(format.boundaries[1], step);
        let reference = independent_decode(&path, "rgb");
        for i in [0, 7, last] {
            let frame = bound.frame(VISUAL, format.boundaries[i], &c).unwrap();
            assert_eq!(frame.interval.end(), format.boundaries[i + 1]);
            let n = format.bytes().unwrap();
            assert_eq!(frame.rgb, reference[i * n..(i + 1) * n]);
        }
        assert!(
            bound
                .frame(VISUAL, *format.boundaries.last().unwrap(), &c)
                .is_err()
        );
    }
    let png = w.0.join("still.png");
    assert!(
        Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(fixture("av25.mp4"))
            .args(["-frames:v", "1", "-threads", "1"])
            .arg(&png)
            .status()
            .unwrap()
            .success()
    );
    let bound = backend.bind(&png, None, &c).unwrap();
    assert_eq!(
        bound.frame(VISUAL, t(1, 2), &c).unwrap().rgb,
        independent_decode(&png, "rgb")
    );
}

#[test]
fn f2_04_05_07_08_model_runtime_output_and_compatibility() {
    let b = Ffmpeg::default();
    let c = Cancel::default();
    let w = Temp::new();
    let wav = b.bind(&fixture("mono.wav"), None, &c).unwrap();
    let av = b.bind(&fixture("av25.mp4"), None, &c).unwrap();
    let ntsc = b.bind(&fixture("ntsc.mp4"), None, &c).unwrap();
    let mut model = Model::new().unwrap();
    let key = model.new_object_ref().unwrap();
    let visual = model.new_object_ref().unwrap();
    let id = wav.identity(sound(0, 0), &c).unwrap();
    let vis = ntsc.identity(VISUAL, &c).unwrap();
    let Format::Visual(f) = vis.format else {
        panic!()
    };
    let r = model
        .commit(
            model.revision(),
            [
                Edit::RegisterObject(ObjectVersion::Audio(AudioVersion {
                    key,
                    resource: "file".into(),
                    pcm: Pcm {
                        sample_rate: 44100,
                        frames: 88200,
                    },
                    sha256: digest(&id.digest),
                })),
                Edit::RegisterObject(ObjectVersion::Visual(VisualVersion {
                    key: visual,
                    resource: "video".into(),
                    width: f.width,
                    height: f.height,
                    boundaries: f.boundaries,
                    sha256: digest(&vis.digest),
                })),
                Edit::AddUse {
                    id: "a".into(),
                    usage: Use {
                        object: key,
                        source: span(t(0, 1), t(1, 1)),
                        target: span(t(0, 1), t(1, 1)),
                    },
                },
                Edit::AddUse {
                    id: "v".into(),
                    usage: Use {
                        object: visual,
                        source: span(t(0, 1), t(1, 2)),
                        target: span(t(1, 1), t(3, 2)),
                    },
                },
            ],
        )
        .unwrap();
    let r = model
        .commit(
            r,
            [
                Edit::TrimUse {
                    id: "a".into(),
                    source: span(t(1, 4), t(3, 4)),
                },
                Edit::MoveUse {
                    id: "a".into(),
                    start: t(1, 2),
                },
            ],
        )
        .unwrap();
    let query = model.query();
    let a = query.usage("a").unwrap();
    let v = query.usage("v").unwrap();
    let plan = Composition {
        end: t(2, 1),
        rate: 48000,
        frames_per_second: 25,
        width: 64,
        height: 48,
        audio: vec![
            AudioUse {
                provider: &wav,
                member: sound(0, 0),
                source: a.source,
                target: a.target,
                gain_milli: 500,
            },
            AudioUse {
                provider: &av,
                member: sound(1, 1),
                source: span(t(1, 2), t(1, 1)),
                target: span(t(3, 4), t(5, 4)),
                gain_milli: 250,
            },
        ],
        visual: vec![
            VisualUse {
                provider: &av,
                member: VISUAL,
                source: span(t(0, 1), t(1, 2)),
                target: span(t(0, 1), t(1, 2)),
                x: 0,
                y: 0,
            },
            VisualUse {
                provider: &ntsc,
                member: VISUAL,
                source: v.source,
                target: v.target,
                x: 0,
                y: 0,
            },
        ],
    };
    let out = w.0.join("real.mkv");
    let receipt = render(&b, &plan, &out, &c).unwrap();
    assert_eq!((receipt.frames, receipt.samples), (50, 96000));
    assert_eq!(model.revision(), r);
    let ar = take(wav.audio(sound(0, 0), 12000..36000, 48000, &c).unwrap());
    let br = take(av.audio(sound(1, 1), 24000..48000, 48000, &c).unwrap());
    let pcm = independent_decode(&out, "s16le");
    assert_eq!(pcm.len(), 192000);
    for (i, word) in pcm.as_chunks::<2>().0.iter().enumerate() {
        let a = if (24000..48000).contains(&i) {
            ar[i - 24000] as i64 * 500
        } else {
            0
        };
        let b = if (36000..60000).contains(&i) {
            br[i - 36000] as i64 * 250
        } else {
            0
        };
        assert_eq!(
            i16::from_le_bytes([word[0], word[1]]),
            ((a + b) / 1000) as i16
        );
    }
    let out_video = independent_decode(&out, "rgb");
    let v25 = independent_decode(&fixture("av25.mp4"), "rgb");
    let vnt = independent_decode(&fixture("ntsc.mp4"), "rgb");
    let frame_size = 64 * 48 * 3;
    let empty = vec![0; frame_size];
    assert_eq!(out_video.len(), 50 * frame_size);
    for (i, rgb) in out_video.chunks_exact(frame_size).enumerate() {
        let expected = match i {
            0..=12 => &v25[i * frame_size..(i + 1) * frame_size],
            25..=37 => {
                let j = (i - 25) * 30000 / (25 * 1001);
                &vnt[j * frame_size..(j + 1) * frame_size]
            }
            _ => &empty,
        };
        assert_eq!(rgb, expected, "frame {i}");
    }
    let pts = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "frame=pts_time",
            "-select_streams",
            "v:0",
            "-of",
            "csv=p=0",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let pts = String::from_utf8(pts.stdout).unwrap();
    assert_eq!(pts.lines().count(), 50);
    assert_eq!(pts.lines().last(), Some("1.960000"));
    let before = fs::read(&out).unwrap();
    assert!(render(&b, &plan, &out, &c).is_err());
    assert_eq!(fs::read(&out).unwrap(), before);
    assert!(render(&b, &plan, &w.0.join("no-dir/output.mkv"), &c).is_err());
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(matches!(
        render(&b, &plan, &w.0.join("cancel.mkv"), &cancel),
        Err(Error::Cancelled)
    ));
    assert!(!w.0.join("cancel.mkv").exists());
    assert_eq!(model.revision(), r);
    if let Some(path) = std::env::var_os("TOM_F2_OUTPUT") {
        fs::copy(out, path).unwrap();
    }
    println!("F2 composite independently read: 50 exact RGB frames, 96000 exact mono samples");
}

#[test]
fn f2_06_long_bounded_and_cancel() {
    let t0 = Instant::now();
    let backend = Ffmpeg::default();
    let cancel = Cancel::default();
    let w = Temp::new();
    let path = w.0.join("long.wav");
    // 20 minutes 1 second. Known waveform and markers independent of the decoder.
    let total = 48000u64 * 1201;
    let mut file = std::io::BufWriter::new(fs::File::create(&path).unwrap());
    let bytes = (total * 2) as u32;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&(36 + bytes).to_le_bytes()).unwrap();
    file.write_all(b"WAVEfmt ").unwrap();
    for word in [16u32, 0x00010001, 48000, 96000, 0x00100002] {
        file.write_all(&word.to_le_bytes()).unwrap();
    }
    file.write_all(b"data").unwrap();
    file.write_all(&bytes.to_le_bytes()).unwrap();
    let mut block = [0u8; 96000];
    for (i, s) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        s.copy_from_slice(&(i as i16).to_le_bytes());
    }
    for _ in 0..1201 {
        file.write_all(&block).unwrap();
    }
    drop(file);
    let port = backend.bind(&path, None, &cancel).unwrap();
    let Format::Audio(id) = port.identity(sound(0, 0), &cancel).unwrap().format else {
        panic!()
    };
    assert_eq!(id.samples, total);
    for offset in [0, total / 2 + 17, total - 2536, 275749] {
        let received = take(
            port.audio(sound(0, 0), offset..offset + 32, 48000, &cancel)
                .unwrap(),
        );
        assert_eq!(
            received,
            (offset..offset + 32)
                .map(|n| (n % 48000) as i16)
                .collect::<Vec<_>>()
        );
    }
    fn memory(pid: u32) -> (usize, usize, Vec<u32>) {
        let ps = Command::new("ps")
            .args(["-axo", "pid=,ppid=,rss="])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let mut host = 0;
        let mut child = 0;
        let mut children = Vec::new();
        for line in String::from_utf8(ps.stdout).unwrap().lines() {
            let n = line
                .split_whitespace()
                .filter_map(|x| x.parse::<u32>().ok())
                .collect::<Vec<_>>();
            if let [id, ppid, rss] = n[..] {
                if id == pid {
                    host = rss as usize;
                }
                if ppid == pid {
                    child = child.max(rss as usize);
                    children.push(id);
                }
            }
        }
        (host, child, children)
    }
    let mut full = port.audio(sound(0, 0), 0..total, 48000, &cancel).unwrap();
    let mut buf = [0; BLOCK];
    let mut consumed = 0;
    let mut peaks = (0, 0);
    let mut poll = 0;
    loop {
        let n = full.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        for (i, s) in buf[..n].iter().enumerate() {
            assert_eq!(*s, ((consumed + i as u64) % 48000) as i16);
        }
        consumed += n as u64;
        if consumed >= poll {
            let (a, b, _) = memory(std::process::id());
            peaks = (peaks.0.max(a), peaks.1.max(b));
            poll = consumed + 2400000;
        }
    }
    assert_eq!(consumed, total);
    assert!(
        peaks.0 > 0 && peaks.1 > 0 && peaks.0 < 96 * 1024 && peaks.1 < 192 * 1024,
        "{peaks:?}"
    );
    drop(full);
    let stop = Cancel::default();
    let mut premature = port.audio(sound(0, 0), 0..total, 48000, &stop).unwrap();
    assert_eq!(premature.read(&mut buf).unwrap(), BLOCK);
    let (_, _, children) = memory(std::process::id());
    stop.cancel();
    assert!(matches!(premature.read(&mut buf), Err(Error::Cancelled)));
    drop(premature);
    let (_, _, remaining) = memory(std::process::id());
    assert!(children.iter().any(|id| !remaining.contains(id)));
    assert_eq!(fs::read_dir(&w.0).unwrap().count(), 1);
    println!(
        "long PCM {consumed} samples; each buffer {} bytes; sampled RSS host/child {:?} KiB; {} ms; cancelled decoder reaped",
        BLOCK * 2,
        peaks,
        t0.elapsed().as_millis()
    );
}
