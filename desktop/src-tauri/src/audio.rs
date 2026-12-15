use std::{
    fs::File,
    io::{self, BufWriter, Cursor, Seek, Write},
    path::{Path, PathBuf},
};

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};
use symphonia::{
    core::{
        formats::{probe::Hint, TrackType},
        io::MediaSourceStream,
    },
    default::{get_codecs, get_probe},
};

use crate::Result;

const EXPORT_SPEC: WavSpec = WavSpec {
    channels: 1,
    sample_rate: 24_000,
    bits_per_sample: 16,
    sample_format: SampleFormat::Int,
};
const MAX_EXPORT_FRAMES: u64 = (u32::MAX as u64 - 128) / 2;
const FILE_EXISTS: &str = "Tệp đã tồn tại. Chọn tên khác để lưu audio.";
const INVALID_WAV: &str = "Không đọc được nội dung PCM của bản thu.";
const INVALID_REFERENCE: &str =
    "Không đọc được tệp audio. Hãy chọn WAV PCM, MP3, M4A hoặc FLAC hợp lệ.";
const REFERENCE_TOO_LARGE: &str = "Giọng mẫu sau khi chuyển sang WAV vượt quá 5 MiB.";

pub const REFERENCE_FORMATS: &[&str] = &["wav", "mp3", "m4a", "flac"];

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioEdit {
    pub start_ms: u32,
    pub end_ms: Option<u32>,
    pub speed: f64,
    pub semitones: i8,
}

impl AudioEdit {
    pub fn validate(self) -> Result<()> {
        if !(0.5..=2.0).contains(&self.speed)
            || !(-12..=12).contains(&self.semitones)
            || self.end_ms.is_some_and(|end| end <= self.start_ms)
        {
            return Err("Kiểm tra khoảng cắt, tốc độ và cao độ.".into());
        }
        Ok(())
    }
}

pub fn waveform(source: &Path) -> Result<Vec<f32>> {
    let mut reader = WavReader::open(source)?;
    let spec = reader.spec();
    let mut peaks = vec![0.0_f32; 160];
    let count = u64::from(reader.len()).max(1);
    let scale = 2_f32.powi(i32::from(spec.bits_per_sample) - 1);
    for (index, sample) in reader.samples::<i32>().enumerate() {
        let bin = (index as u64 * peaks.len() as u64 / count) as usize;
        peaks[bin] = peaks[bin].max((sample? as f32 / scale).abs());
    }
    Ok(peaks)
}

pub fn render(source: &Path, edit: AudioEdit) -> Result<Vec<u8>> {
    edit.validate()?;
    let mut normalized = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(&mut normalized, EXPORT_SPEC)?;
    append_wav(
        &mut writer,
        source,
        crate::project::MAX_RESULT_BYTES as u64 / 2,
    )?;
    writer.finalize()?;
    normalized.set_position(0);
    let mut reader = WavReader::new(normalized)?;
    let duration = u64::from(reader.duration());
    let frames_per_ms = u64::from(EXPORT_SPEC.sample_rate / 1000);
    let start = u64::from(edit.start_ms) * frames_per_ms;
    let end = edit
        .end_ms
        .map_or(duration, |ms| (u64::from(ms) * frames_per_ms).min(duration));
    if start >= end {
        return Err("Khoảng cắt nằm ngoài bản thu.".into());
    }
    reader.seek(start as u32)?;
    let samples = reader
        .samples::<i16>()
        .take((end - start) as usize)
        .map(|sample| sample.map(f32::from))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(reader);
    let pitch = 2_f64.powf(f64::from(edit.semitones) / 12.0);
    let frames = (samples.len() as f64 / edit.speed).round().max(1.0) as usize;
    let stretched = (frames as f64 * pitch).ceil() as usize;
    let samples = stretch(samples, stretched);
    let mut output = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(&mut output, EXPORT_SPEC)?;
    for index in 0..frames {
        let position = index as f64 * pitch;
        let left = (position as usize).min(samples.len() - 1);
        let right = (left + 1).min(samples.len() - 1);
        let sample = samples[left] + (samples[right] - samples[left]) * position.fract() as f32;
        writer.write_sample(sample.round() as i16)?;
    }
    writer.finalize()?;
    Ok(output.into_inner())
}

// Waveform similarity overlap-add preserves the local pitch while changing duration.
fn stretch(input: Vec<f32>, length: usize) -> Vec<f32> {
    const SEARCH: usize = 144;
    if input.len() == length {
        return input;
    }
    let hop = (input.len() / 2).clamp(1, 480);
    let mut output = vec![0.0; length];
    let seed = (hop * 2).min(input.len()).min(length);
    output[..seed].copy_from_slice(&input[..seed]);
    let max_start = input.len().saturating_sub(hop * 2);
    let output_span = length.saturating_sub(hop * 2).max(1) as f64;
    for offset in (hop..length).step_by(hop) {
        let overlap = hop.min(length - offset);
        let expected = ((offset as f64 * max_start as f64 / output_span) as usize).min(max_start);
        let start = (expected.saturating_sub(SEARCH)..=(expected + SEARCH).min(max_start))
            .step_by(2)
            .max_by(|&left, &right| {
                let score = |candidate: usize| {
                    let (dot, energy) =
                        (0..overlap)
                            .step_by(12)
                            .fold((0.0, 1.0), |(dot, energy), i| {
                                let sample = input.get(candidate + i).copied().unwrap_or_default();
                                (dot + output[offset + i] * sample, energy + sample * sample)
                            });
                    dot / energy.sqrt() - expected.abs_diff(candidate) as f32 * 0.001
                };
                score(left).total_cmp(&score(right))
            })
            .unwrap_or(expected);
        for (i, target) in output[offset..].iter_mut().take(hop * 2).enumerate() {
            let sample = input.get(start + i).copied().unwrap_or_default();
            let weight = (i as f32 / hop as f32).min(1.0);
            *target += (sample - *target) * weight;
        }
    }
    output
}

pub fn decode_reference(
    audio: Vec<u8>,
    extension: &str,
    max_seconds: u32,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(audio)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let mut format = get_probe()
        .probe(&hint, source, Default::default(), Default::default())
        .map_err(|_| INVALID_REFERENCE)?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or(INVALID_REFERENCE)?;
    let track_id = track.id;
    let codec = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or(INVALID_REFERENCE)?;
    let mut decoder = get_codecs()
        .make_audio_decoder(codec, &Default::default())
        .map_err(|_| INVALID_REFERENCE)?;
    let mut sample_rate = None;
    let mut mono = Vec::<i16>::new();
    let mut interleaved = Vec::<i16>::new();
    while let Some(packet) = format.next_packet().map_err(|_| INVALID_REFERENCE)? {
        if packet.track_id != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(|_| INVALID_REFERENCE)?;
        if decoded.is_empty() {
            continue;
        }
        let rate = decoded.spec().rate();
        let channels = decoded.num_planes();
        if channels == 0
            || rate == 0
            || rate.checked_mul(2).is_none()
            || *sample_rate.get_or_insert(rate) != rate
        {
            return Err(INVALID_REFERENCE.into());
        }
        let frames = (mono.len() + decoded.frames()) as u64;
        if frames > u64::from(rate) * u64::from(max_seconds) {
            return Err(format!("Giọng mẫu chỉ được dài tối đa {max_seconds} giây.").into());
        }
        if frames > (max_bytes / 2) as u64 {
            return Err(REFERENCE_TOO_LARGE.into());
        }
        decoded.copy_to_vec_interleaved(&mut interleaved);
        mono.extend(interleaved.chunks_exact(channels).map(|frame| {
            let sum: i64 = frame.iter().map(|&sample| i64::from(sample)).sum();
            (sum / channels as i64) as i16
        }));
    }

    let sample_rate = sample_rate.ok_or(INVALID_REFERENCE)?;
    let mut wav = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(
        &mut wav,
        WavSpec {
            sample_rate,
            ..EXPORT_SPEC
        },
    )?;
    for sample in mono {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    let bytes = wav.into_inner();
    if bytes.len() > max_bytes {
        return Err(REFERENCE_TOO_LARGE.into());
    }
    Ok(bytes)
}

pub fn export_wav(
    destination: &Path,
    sources: impl Iterator<Item = Result<(PathBuf, Option<AudioEdit>)>>,
) -> Result<()> {
    if destination.try_exists()? {
        return Err(FILE_EXISTS.into());
    }
    let directory = destination
        .parent()
        .ok_or("Không tìm thấy thư mục lưu audio.")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    let mut writer = WavWriter::new(BufWriter::new(file.as_file_mut()), EXPORT_SPEC)?;
    let mut remaining = MAX_EXPORT_FRAMES;
    for source in sources {
        let (path, edit) = source?;
        if let Some(edit) = edit {
            let mut rendered = WavReader::new(Cursor::new(render(&path, edit)?))?;
            let frames = u64::from(rendered.duration());
            if frames > remaining {
                return Err("Bản thu gộp vượt quá kích thước tối đa của tệp WAV.".into());
            }
            for sample in rendered.samples::<i16>() {
                writer.write_sample(sample?)?;
            }
            remaining -= frames;
        } else {
            remaining -= append_wav(&mut writer, &path, remaining)?;
        }
    }
    writer.finalize()?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(destination) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Err(FILE_EXISTS.into()),
        Err(error) => Err(error.into()),
    }
}

fn append_wav(
    writer: &mut WavWriter<impl Write + Seek>,
    source: &Path,
    remaining: u64,
) -> Result<u64> {
    let mut reader =
        WavReader::new(io::BufReader::new(File::open(source)?)).map_err(|_| INVALID_WAV)?;
    let spec = reader.spec();
    if spec.sample_format != SampleFormat::Int
        || spec.channels == 0
        || spec.sample_rate == 0
        || reader.duration() == 0
    {
        return Err(INVALID_WAV.into());
    }
    let source_rate = u64::from(spec.sample_rate);
    let target_rate = u64::from(EXPORT_SPEC.sample_rate);
    let source_frames = u64::from(reader.duration());
    let target_frames = (source_frames * target_rate).div_ceil(source_rate);
    if target_frames > remaining {
        return Err("Bản thu gộp vượt quá kích thước tối đa của tệp WAV.".into());
    }

    let scale = 2_f64
        .powi(i32::from(EXPORT_SPEC.bits_per_sample) - i32::from(spec.bits_per_sample))
        / f64::from(spec.channels);
    let mut samples = reader.samples::<i32>();
    let mut frames = (0..source_frames).map(|_| -> Result<f64> {
        let mut total = 0_i64;
        for _ in 0..spec.channels {
            total += i64::from(
                samples
                    .next()
                    .ok_or(INVALID_WAV)?
                    .map_err(|_| INVALID_WAV)?,
            );
        }
        Ok(total as f64 * scale)
    });

    let mut left = frames.next().transpose()?.ok_or(INVALID_WAV)?;
    let mut right = frames.next().transpose()?.unwrap_or(left);
    let mut source_index = 0;
    for index in 0..target_frames {
        let position = index * source_rate;
        while source_index < position / target_rate {
            left = right;
            right = frames.next().transpose()?.unwrap_or(left);
            source_index += 1;
        }
        let fraction = (position % target_rate) as f64 / target_rate as f64;
        let sample = left + (right - left) * fraction;
        writer.write_sample(sample.round() as i16)?;
    }
    for frame in frames {
        frame?;
    }
    Ok(target_frames)
}
