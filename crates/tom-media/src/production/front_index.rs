//! Bound the leading MP4 index so the muxer can write the media payload once.
use super::pipeline::{Container, Input, VideoCodec, VideoPlan, frames_to_time};
use std::{fs::File, os::unix::fs::FileExt};
use tom_core::original::OriginalSignal;

pub(super) fn reservation(plan: &VideoPlan, inputs: &[Input], output_limit: u64) -> Option<u32> {
    let tuning = plan.tuning?;
    if !tuning.fast_start
        || plan.container != Container::Mp4
        || !matches!(
            plan.codec,
            VideoCodec::H264Videotoolbox | VideoCodec::HevcVideotoolbox
        )
    {
        return None;
    }
    let input_headers = inputs.iter().try_fold(0_u64, |total, source| {
        if !source.media.evidence.container.starts_with("mov,") {
            return None;
        }
        total.checked_add(header_extent(&source.file)?)
    })?;
    let duration = frames_to_time(plan.frames, plan.rate).ok()?;
    let audio_packets = if let Some(audio) = plan.audio {
        let OriginalSignal::Audio(signal) = inputs.get(audio.input)?.media.signal else {
            return None;
        };
        // AAC LC writes 1024 samples per packet. Allow shorter packets and
        // encoder priming while sizing the sample tables.
        duration.ceil_sample(signal.format.rate).ok()?.div_ceil(512) + 4
    } else {
        0
    };
    // Bound the sample, chunk, timing and sync tables independently of the
    // encoded payload. Allow room for metadata copied from the inputs.
    let packets = plan.frames.checked_add(audio_packets)?;
    let bytes = packets
        .checked_mul(80)?
        .checked_add(input_headers.checked_mul(3)?)?
        .checked_add(32 * 1024)?;
    let bits_per_second = u128::from(plan.bitrate)
        + if plan.audio.is_some() {
            u128::from(tuning.aac_bitrate)
        } else {
            0
        };
    let (numerator, denominator) = duration.parts();
    let nominal_bytes = bits_per_second.checked_mul(u128::try_from(numerator).ok()?)?
        / (8 * u128::try_from(denominator).ok()?);
    // For short edits from a long source the metadata bound can dominate the file.
    // Keep the original relocation path when the reservation is disproportionate or
    // leaves too little output space for the encoder's requested payload.
    if bytes > output_limit / 16
        || u128::from(bytes) > nominal_bytes / 16
        || nominal_bytes + u128::from(bytes) > u128::from(output_limit)
    {
        return None;
    }
    u32::try_from(i32::try_from(bytes).ok()?).ok()
}

fn header_extent(file: &File) -> Option<u64> {
    let end = file.metadata().ok()?.len();
    let mut at = 0_u64;
    let mut headers = 0_u64;
    let mut found_index = false;
    // Most files have fewer than ten top-level boxes. Unusual layouts keep
    // the ordinary fast-start finalization.
    for _ in 0..64 {
        let mut header = [0; 8];
        file.read_exact_at(&mut header, at).ok()?;
        let length = match u32::from_be_bytes(header[..4].try_into().ok()?) {
            0 => end.checked_sub(at)?,
            1 => {
                let mut extended = [0_u8; 8];
                file.read_exact_at(&mut extended, at.checked_add(8)?).ok()?;
                let size = u64::from_be_bytes(extended);
                if size < 16 {
                    return None;
                }
                size
            }
            size => u64::from(size),
        };
        if length < 8 || length > end.checked_sub(at)? {
            return None;
        }
        match &header[4..] {
            b"moov" => {
                found_index = true;
                headers = headers.checked_add(length)?;
            }
            b"mdat" | b"free" | b"skip" | b"wide" => {}
            _ => headers = headers.checked_add(length)?,
        }
        at = at.checked_add(length)?;
        if at == end {
            return found_index.then_some(headers);
        }
    }
    None
}
