use std::{fs, path::Path, process::Command};
use tom_core::{Span, Time};
use tom_media::{AudioUse, Cancel, Composition, Ffmpeg, Member, render};

#[test]
fn finite_computation_with_no_object_or_authority() {
    let scratch = std::env::temp_dir().join(format!("tom-direct-test-{}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/mono.wav");
    let tools = Ffmpeg::default();
    let cancel = Cancel::default();
    let input = tools.bind(&source, None, &cancel).unwrap();
    let end = Time::new(1, 25).unwrap();
    let span = Span::new(Time::ZERO, end).unwrap();
    let output = scratch.join("direct.mkv");
    let receipt = render(
        &tools,
        &Composition {
            end,
            rate: 44100,
            frames_per_second: 25,
            width: 16,
            height: 16,
            audio: vec![AudioUse {
                provider: &input,
                member: Member {
                    stream: 0,
                    channel: Some(0),
                },
                source: span,
                target: span,
                gain_milli: 500,
            }],
            visual: vec![],
        },
        &output,
        &cancel,
    )
    .unwrap();
    assert_eq!((receipt.samples, receipt.frames), (1764, 1));
    let decode = |p: &Path| {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(p)
            .args(["-vn", "-f", "s16le", "-c:a", "pcm_s16le", "pipe:1"])
            .output()
            .unwrap();
        assert!(out.status.success());
        out.stdout
    };
    let result = decode(&output);
    let source = decode(&source);
    assert_eq!(result.len(), 1764 * 2);
    for (value, original) in result
        .as_chunks::<2>()
        .0
        .iter()
        .zip(source.as_chunks::<2>().0)
    {
        assert_eq!(
            i16::from_le_bytes(*value),
            i16::from_le_bytes(*original) / 2
        );
    }
    fs::remove_dir_all(scratch).unwrap();
}
