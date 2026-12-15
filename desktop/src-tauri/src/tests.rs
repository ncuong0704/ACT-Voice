use std::{
    fs,
    io::{Cursor, Write},
};

use serde_json::json;
use wiremock::{
    matchers::{body_json, header, method, path},
    Match, Mock, MockServer, Request, ResponseTemplate,
};

use crate::{
    api::{base_url, Api},
    project::Store,
};

fn wav(seconds: usize) -> Vec<u8> {
    pcm(seconds, 16, 2)
}

fn pcm(seconds: usize, bits_per_sample: u16, bytes_per_sample: u16) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new_with_spec_ex(
        &mut output,
        hound::WavSpecEx {
            spec: hound::WavSpec {
                channels: 1,
                sample_rate: 8_000,
                bits_per_sample,
                sample_format: hound::SampleFormat::Int,
            },
            bytes_per_sample,
        },
    )
    .unwrap();
    for _ in 0..seconds * 8_000 {
        writer.write_sample(0i32).unwrap();
    }
    writer.finalize().unwrap();
    output.into_inner()
}

fn body_contains(fragment: impl Into<Vec<u8>>) -> impl Match {
    let fragment = fragment.into();
    move |request: &Request| {
        request
            .body
            .windows(fragment.len())
            .any(|part| part == fragment.as_slice())
    }
}

fn word_document(body: &str) -> tempfile::NamedTempFile {
    word_document_with_styles(body, "")
}

fn word_document_with_styles(body: &str, styles: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new().suffix(".docx").tempfile().unwrap();
    let mut archive = zip::ZipWriter::new(file.as_file_mut());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("word/document.xml", options).unwrap();
    write!(archive, r#"<x:document xmlns:x="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><x:body>{body}</x:body></x:document>"#).unwrap();
    if !styles.is_empty() {
        archive.start_file("word/styles.xml", options).unwrap();
        write!(archive, r#"<x:styles xmlns:x="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{styles}</x:styles>"#).unwrap();
    }
    archive.finish().unwrap();
    file
}

#[test]
fn word_import_marks_direct_and_inherited_bold_without_nesting_speech_tags() {
    let file = word_document_with_styles(
        r#"<x:p><x:r><x:rPr><x:b/></x:rPr><x:t>Chữ </x:t></x:r>
           <x:r><x:rPr><x:rStyle x:val="Strong"/></x:rPr><x:t>đậm</x:t></x:r>
           <x:r><x:t> thường.</x:t></x:r></x:p>
           <x:p><x:r><x:rPr><x:b/></x:rPr><x:t>[slow]Chậm[/slow]</x:t><x:br/><x:t>Mới</x:t></x:r></x:p>"#,
        r#"<x:style x:type="character" x:styleId="Base"><x:rPr><x:b/></x:rPr></x:style>
           <x:style x:type="character" x:styleId="Strong"><x:basedOn x:val="Base"/></x:style>"#,
    );
    assert_eq!(
        crate::word::read(file.path()).unwrap(),
        [
            "[emphasis]Chữ đậm[/emphasis] thường.",
            "[slow]Chậm[/slow]",
            "[emphasis]Mới[/emphasis]",
        ]
    );
}

#[test]
fn edited_recording_export_matches_preview_and_keeps_original() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Edit audio").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Reference").unwrap();
    store.save_text("Text").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();
    let mut tone = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut tone,
        hound::WavSpec {
            channels: 1,
            sample_rate: 24_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for n in 0..24_000 {
        let phase = n as f64 * std::f64::consts::TAU / 120.0;
        writer
            .write_sample((phase.sin() * 10_000.0) as i16)
            .unwrap();
    }
    writer.finalize().unwrap();
    store.save_result(&id, tone.get_ref()).unwrap();
    let edit = crate::audio::AudioEdit {
        start_ms: 100,
        end_ms: Some(900),
        speed: 2.0,
        semitones: 12,
    };
    let mut studio = store.project().unwrap().studio;
    studio.audio_edits.insert(id.clone(), edit);
    store.save_studio(&studio).unwrap();

    let path = store.version_file(&id).unwrap();
    let preview = crate::audio::render(&path, edit).unwrap();
    let check_tone = |bytes: &[u8], frames, expected_cycles: usize| {
        let mut reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
        assert_eq!(reader.duration(), frames);
        let samples = reader
            .samples::<i16>()
            .collect::<hound::Result<Vec<_>>>()
            .unwrap();
        let cycles = samples
            .windows(2)
            .filter(|frame| frame[0] <= 0 && frame[1] > 0)
            .count();
        assert!(
            (expected_cycles - 5..=expected_cycles + 5).contains(&cycles),
            "{cycles} cycles"
        );
    };
    check_tone(&preview, 9_600, 160);
    check_tone(
        &crate::audio::render(
            &path,
            crate::audio::AudioEdit {
                semitones: 0,
                ..edit
            },
        )
        .unwrap(),
        9_600,
        80,
    );
    check_tone(
        &crate::audio::render(&path, crate::audio::AudioEdit { speed: 1.0, ..edit }).unwrap(),
        19_200,
        320,
    );
    let exported = directory.path().join("export.wav");
    store.export_audio(&[id.clone()], &exported).unwrap();
    assert_eq!(fs::read(exported).unwrap(), preview);
    assert_eq!(store.play_version(&id).unwrap(), tone.into_inner());
}

#[test]
fn word_import_splits_paragraphs_and_manual_breaks_in_document_order() {
    let file = word_document(
        r#"
        <x:p><x:r><x:t xml:space="preserve">Xin chào </x:t></x:r><x:r><x:t>Việt Nam &amp; ACT</x:t></x:r></x:p>
        <x:p><x:r><x:t>   </x:t></x:r></x:p>
        <x:p><x:r><x:t>Dòng A</x:t><x:br/><x:t>Dòng B</x:t><x:cr/><x:t>Dòng C</x:t></x:r></x:p>
        <x:tbl><x:tr><x:tc><x:p><x:r><x:t>Trong bảng</x:t><x:tab/><x:t>có tab</x:t></x:r></x:p></x:tc></x:tr></x:tbl>
    "#,
    );
    assert_eq!(
        crate::word::read(file.path()).unwrap(),
        [
            "Xin chào Việt Nam & ACT",
            "Dòng A",
            "Dòng B",
            "Dòng C",
            "Trong bảng\tcó tab",
        ]
    );
}

#[test]
fn word_import_reports_unreadable_and_empty_files() {
    let empty = word_document("<x:p><x:r><x:br/></x:r></x:p>");
    assert_eq!(
        crate::word::read(empty.path()).unwrap_err().to_string(),
        "Tệp Word không có nội dung văn bản."
    );
    fs::write(empty.path(), b"not a Word document").unwrap();
    assert_eq!(
        crate::word::read(empty.path()).unwrap_err().to_string(),
        "Không đọc được tệp Word (.docx)."
    );
}

#[test]
fn deleting_a_block_removes_audio_and_prevents_a_late_result_from_returning() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Delete recording").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Reference").unwrap();
    store.save_text("Text").unwrap();
    let first = store.enqueue("https://example.com", None).unwrap();
    let pending = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&first, &wav(1)).unwrap();
    let file = store.version_file(&first).unwrap();
    assert!(file
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("Đoạn 1 - Text - "));
    let studio = store.project().unwrap().studio;
    let block = studio.blocks[0].id.clone();
    assert_eq!(store.delete_block(studio, &block).unwrap(), 1);
    assert!(!file.exists());
    let _ = store.save_result(&pending, &wav(1));

    let reopened = Store::open(store.root().to_owned()).unwrap();
    let project = reopened.project().unwrap();
    assert!(project.studio.blocks.is_empty());
    assert!(project.jobs.is_empty());
    assert!(project.versions.is_empty());
    assert!(reopened.play_version(&first).is_err());
}

#[test]
fn deleting_all_blocks_removes_their_jobs_and_audio_without_removing_characters() {
    use crate::studio::{Block, Voice};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Delete all dialogue").unwrap();
    let source = directory.path().join("voice.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Sample").unwrap();
    store.save_text("Legacy dialogue").unwrap();
    let legacy = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&legacy, &wav(1)).unwrap();

    let (reference_id, reference_name) = store.import_reference(&source).unwrap();
    let mut studio = store.project().unwrap().studio;
    let voice_id = uuid::Uuid::new_v4().to_string();
    studio.voices.push(Voice {
        id: voice_id.clone(),
        name: "Narrator".into(),
        reference_id: reference_id.clone(),
        reference_name,
        transcript: "Sample".into(),
    });
    studio.default_voice_id = Some(voice_id.clone());
    let ids: Vec<_> = ["First", "Second"]
        .into_iter()
        .map(|text| {
            let id = uuid::Uuid::new_v4().to_string();
            studio.blocks.push(Block {
                id: id.clone(),
                text: text.into(),
                voice_id: None,
                active_version_id: None,
                pause_ms: 0,
            });
            id
        })
        .collect();
    studio.timeline =
        json!({"tracks": ["Narrator"], "clips": [{"blockId": ids[0]}, {"blockId": ids[1]}]});
    let revision = store.save_studio(&studio).unwrap();
    let jobs = store
        .enqueue_blocks("https://example.com", None, &ids, revision, None, false)
        .unwrap();
    store.save_result(&jobs[0], &wav(1)).unwrap();
    let files = [
        store.version_file(&legacy).unwrap(),
        store.version_file(&jobs[0]).unwrap(),
    ];

    assert!(store.delete_all_blocks(studio).is_err());
    assert!(files.iter().all(|path| path.is_file()));
    let latest = store.project().unwrap().studio;
    assert_eq!(latest.blocks.len(), 3);
    assert_eq!(store.delete_all_blocks(latest).unwrap(), revision + 1);
    assert!(files.iter().all(|path| !path.exists()));
    assert!(store.save_result(&jobs[1], &wav(1)).is_err());

    let reopened = Store::open(store.root().to_owned()).unwrap();
    let project = reopened.project().unwrap();
    assert!(project.studio.blocks.is_empty());
    assert!(project.text.is_empty());
    assert!(project.jobs.is_empty());
    assert!(project.versions.is_empty());
    assert_eq!(
        project.studio.timeline,
        json!({"tracks": ["Narrator"], "clips": []})
    );
    assert_eq!(
        project.studio.default_voice_id.as_deref(),
        Some(voice_id.as_str())
    );
    assert_eq!(reopened.play_reference(&reference_id).unwrap(), wav(1));
}

#[test]
fn deleting_one_recording_clears_the_active_version_but_keeps_the_block_and_other_wavs() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Delete one").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Reference").unwrap();
    store.save_text("Bản thu / tiếng Việt").unwrap();
    let first = store.enqueue("https://example.com", None).unwrap();
    let second = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&first, &wav(1)).unwrap();
    store.save_result(&second, &wav(1)).unwrap();
    let first_path = store.version_file(&first).unwrap();
    let legacy_path = store.root().join("versions").join(format!("{first}.wav"));
    fs::rename(&first_path, &legacy_path).unwrap();
    let store = Store::open(store.root().to_owned()).unwrap();
    assert_eq!(store.version_file(&first).unwrap(), first_path);
    assert!(!legacy_path.exists());
    let mut reordered = store.project().unwrap().studio;
    let mut preceding = serde_json::to_value(&reordered.blocks[0]).unwrap();
    preceding["id"] = json!(uuid::Uuid::new_v4().to_string());
    preceding["text"] = json!("Đoạn được đưa lên trước");
    reordered
        .blocks
        .insert(0, serde_json::from_value(preceding).unwrap());
    store.save_studio(&reordered).unwrap();
    assert!(!first_path.exists());
    let first_path = store.version_file(&first).unwrap();
    assert!(first_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("Đoạn 2 - Bản thu tiếng Việt - "));
    let mut studio = store.project().unwrap().studio;
    studio.blocks[1].active_version_id = Some(first.clone());
    store.delete_recording(studio, &first).unwrap();

    let project = store.project().unwrap();
    assert_eq!(project.studio.blocks.len(), 2);
    assert!(project.studio.blocks[1].active_version_id.is_none());
    assert!(!first_path.exists());
    assert!(store.play_version(&first).is_err());
    assert_eq!(store.play_version(&second).unwrap(), wav(1));
}

#[test]
fn clearing_recording_history_removes_audio_and_active_selections_but_keeps_dialogue() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Clear recordings").unwrap();
    let source = directory.path().join("voice.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Sample").unwrap();
    store.save_text("Dialogue").unwrap();
    let recorded = store.enqueue("https://example.com", None).unwrap();
    let pending = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&recorded, &wav(1)).unwrap();
    let path = store.version_file(&recorded).unwrap();
    let mut studio = store.project().unwrap().studio;
    studio.blocks[0].text = "Edited dialogue".into();
    studio.blocks[0].active_version_id = Some(recorded.clone());
    studio.timeline = json!({"tracks": ["original"], "clips": [{"versionId": recorded}]});

    store.delete_recording_history(studio).unwrap();

    let project = Store::open(store.root().to_path_buf())
        .unwrap()
        .project()
        .unwrap();
    assert_eq!(project.studio.blocks[0].text, "Edited dialogue");
    assert!(project.studio.blocks[0].active_version_id.is_none());
    assert!(project.versions.is_empty());
    assert!(!path.exists());
    assert_eq!(
        project
            .jobs
            .iter()
            .map(|job| job.id.as_str())
            .collect::<Vec<_>>(),
        [pending]
    );
    assert_eq!(
        project.studio.timeline,
        json!({"tracks": ["original"], "clips": []})
    );
}

#[test]
fn exporting_recordings_concatenates_pcm_in_order_and_leaves_no_partial_file_on_failure() {
    fn wave(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut output = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut output, spec).unwrap();
        for sample in samples {
            writer.write_sample(*sample).unwrap();
        }
        writer.finalize().unwrap();
        output.into_inner()
    }

    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Export recordings").unwrap();
    let source = directory.path().join("voice.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Sample").unwrap();
    store.save_text("Dialogue").unwrap();
    let first = store.enqueue("https://example.com", None).unwrap();
    let second = store.enqueue("https://example.com", None).unwrap();
    store
        .save_result(&first, &wave(24_000, 1, &[100, 200]))
        .unwrap();
    store
        .save_result(&second, &wave(12_000, 2, &[200, 400, 400, 600]))
        .unwrap();
    let destination = directory.path().join("merged.wav");
    let partial = directory.path().join("partial.wav");

    store
        .export_audio(&[first.clone(), second.clone()], &destination)
        .unwrap();
    let mut merged = hound::WavReader::open(&destination).unwrap();
    assert_eq!(merged.spec().sample_rate, 24_000);
    assert_eq!(merged.spec().channels, 1);
    assert_eq!(
        merged
            .samples::<i16>()
            .collect::<hound::Result<Vec<_>>>()
            .unwrap(),
        [100, 200, 300, 400, 500, 500]
    );
    assert!(store
        .export_audio(&[first.clone(), "missing".into()], &partial)
        .is_err());
    assert!(!partial.exists());
    assert!(store.export_audio(&[second], &destination).is_err());
}

#[test]
fn an_unconfigured_installation_uses_the_act_gateway() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("settings.json");
    let settings = crate::settings::SettingsFile::new(file);
    let visible = serde_json::to_value(settings.get().unwrap()).unwrap();
    assert_eq!(visible["baseUrl"], "https://ai.vienthongact.vn/api/v1");
}

#[test]
fn studio_only_copies_a_new_reference_when_the_character_is_saved() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "References").unwrap();
    let source = directory.path().join("voice.wav");
    fs::write(&source, wav(1)).unwrap();
    let discarded = crate::project::StagedReference::read(&source).unwrap();
    let reference = crate::project::StagedReference::read(&source).unwrap();
    assert!(!store.root().join("references").exists());

    let mut studio = store.project().unwrap().studio;
    studio.voices.push(crate::studio::Voice {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Narrator".into(),
        reference_id: reference.id.clone(),
        reference_name: reference.name.clone(),
        transcript: "Sample transcript".into(),
    });
    studio.revision += 1;
    assert!(store
        .save_studio_with_reference(&studio, Some(&reference))
        .is_err());
    assert!(store.play_reference(&reference.id).is_err());
    studio.revision -= 1;
    store
        .save_studio_with_reference(&studio, Some(&reference))
        .unwrap();
    assert_eq!(store.play_reference(&reference.id).unwrap(), wav(1));
    assert!(store.play_reference(&discarded.id).is_err());

    let (orphan, _) = store.import_reference(&source).unwrap();
    assert!(store.play_reference(&orphan).is_ok());
    let reopened = Store::open(store.root().to_owned()).unwrap();
    assert!(reopened.play_reference(&orphan).is_err());
    assert_eq!(reopened.play_reference(&reference.id).unwrap(), wav(1));
}

#[test]
fn compressed_reference_formats_keep_the_original_name_and_play_as_pcm_wav() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Compressed references").unwrap();
    for (name, bytes) in [
        (
            "Giọng mẫu.MP3",
            &include_bytes!("../fixtures/reference/tone.mp3")[..],
        ),
        (
            "Giọng mẫu.m4a",
            &include_bytes!("../fixtures/reference/tone.m4a")[..],
        ),
        (
            "Giọng mẫu lossless.m4a",
            &include_bytes!("../fixtures/reference/tone-alac.m4a")[..],
        ),
        (
            "Giọng mẫu.flac",
            &include_bytes!("../fixtures/reference/tone.flac")[..],
        ),
    ] {
        let source = directory.path().join(name);
        fs::write(&source, bytes).unwrap();
        let (id, imported_name) = store.import_reference(&source).unwrap();
        assert_eq!(imported_name, name);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        let mut wav =
            hound::WavReader::new(Cursor::new(store.play_reference(&id).unwrap())).unwrap();
        let spec = wav.spec();
        assert_eq!(spec.sample_format, hound::SampleFormat::Int);
        assert_eq!(spec.bits_per_sample, 16);
        assert!((f64::from(wav.duration()) / f64::from(spec.sample_rate) - 0.25).abs() < 0.07);
        assert!(wav
            .samples::<i16>()
            .any(|sample| sample.unwrap().unsigned_abs() > 500));
    }
}

#[test]
fn compressed_reference_rejects_audio_over_fifteen_seconds() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("Long.flac");
    fs::write(
        &source,
        include_bytes!("../fixtures/reference/too-long.flac"),
    )
    .unwrap();
    let error = crate::project::StagedReference::read(&source)
        .err()
        .unwrap();
    assert!(error.to_string().contains("15 giây"));
}

#[test]
fn studio_jobs_capture_their_own_voice_and_script_across_edits() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Studio").unwrap();
    let source = directory.path().join("voice.wav");
    fs::write(&source, wav(1)).unwrap();
    let (reference_id, reference_name) = store.import_reference(&source).unwrap();
    let mut studio = store.project().unwrap().studio;
    let voice_id = uuid::Uuid::new_v4().to_string();
    let block_id = studio.blocks[0].id.clone();
    studio.voices.push(crate::studio::Voice {
        id: voice_id.clone(),
        name: "Narrator".into(),
        reference_id,
        reference_name,
        transcript: "Original transcript".into(),
    });
    studio.default_voice_id = Some(voice_id);
    studio.blocks[0].text = "Original paragraph".into();
    studio.timeline = json!({"archived_clips": ["original"]});
    store.save_studio(&studio).unwrap();
    let id = store
        .enqueue_blocks(
            "https://example.com",
            None,
            std::slice::from_ref(&block_id),
            1,
            Some(&json!({"speed": 1.2})),
            false,
        )
        .unwrap()
        .remove(0);
    studio.revision = 1;
    studio.blocks[0].text = "Revised paragraph".into();
    studio.voices[0].transcript = "Revised transcript".into();
    store.save_studio(&studio).unwrap();
    assert!(store
        .enqueue_blocks(
            "https://example.com",
            None,
            &[block_id.clone()],
            2,
            None,
            false
        )
        .is_err());
    assert!(store.save_studio(&studio).is_err());
    let reopened = Store::open(store.root().to_owned()).unwrap();
    let job = reopened.pending_jobs().unwrap().remove(0);
    assert_eq!(job.text, "Original paragraph");
    assert_eq!(job.transcript, "Original transcript");
    assert_eq!(job.clone_settings, Some(json!({"speed": 1.2})));
    reopened.save_result(&id, &wav(1)).unwrap();
    let project = reopened.project().unwrap();
    assert_eq!(project.studio.blocks[0].text, "Revised paragraph");
    assert_eq!(
        project.studio.timeline,
        json!({"archived_clips": ["original"]})
    );
    assert_eq!(project.versions[0].block_id, block_id);
    assert_eq!(project.versions[0].duration_ms, 1000);
    assert_eq!(project.versions[0].voice_name.as_deref(), Some("Narrator"));
}

#[test]
fn studio_migrates_a_project_created_before_the_workspace_schema() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Original").unwrap();
    let source = directory.path().join("Voice.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Lời thoại mẫu").unwrap();
    store.save_text("Kịch bản gốc").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&id, &wav(1)).unwrap();
    let db = rusqlite::Connection::open(store.root().join("project.sqlite3")).unwrap();
    db.execute_batch("DROP TABLE studio_jobs; DROP TABLE studio_state; ALTER TABLE versions DROP COLUMN duration_ms").unwrap();
    drop(db);

    let reopened = Store::open(store.root().to_owned()).unwrap();
    let project = reopened.project().unwrap();
    let block = &project.studio.blocks[0];
    assert_eq!(block.text, "Kịch bản gốc");
    assert_eq!(
        project.studio.speaker(block).unwrap().reference_name,
        "Voice.wav"
    );
    assert_eq!(project.versions[0].block_id, block.id);
    assert_eq!(project.versions[0].duration_ms, 1000);
    assert_eq!(reopened.play_version(&id).unwrap(), wav(1));
}

#[test]
fn a_locally_abandoned_job_cannot_publish_a_late_result() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Disconnected").unwrap();
    let source = directory.path().join("Voice.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Lời thoại mẫu").unwrap();
    store.save_text("Đoạn cần đọc").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();
    store.abandon_jobs(Some(&id)).unwrap();
    store.save_result(&id, &wav(1)).unwrap();

    let project = store.project().unwrap();
    assert_eq!(project.jobs[0].status, "cancelled");
    assert!(project.versions.is_empty());
    assert!(!store
        .root()
        .join("versions")
        .join(format!("{id}.wav"))
        .exists());
    assert!(store.pending_jobs().unwrap().is_empty());
    store.retry_job(&id, "https://example.com", None).unwrap();
    assert_eq!(store.pending_jobs().unwrap().len(), 1);
    assert!(Store::open(store.root().to_path_buf())
        .unwrap()
        .project()
        .unwrap()
        .jobs
        .iter()
        .all(|job| job.id != id));
}

#[test]
fn clearing_finished_jobs_keeps_active_jobs_and_bulk_stop_keeps_recordings() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Queue actions").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Reference").unwrap();
    store.save_text("Text").unwrap();
    let endpoint = "https://example.com";
    let recorded = store.enqueue(endpoint, None).unwrap();
    store.save_result(&recorded, &wav(1)).unwrap();
    let failed = store.enqueue(endpoint, None).unwrap();
    store
        .update_job(&failed, "failed", None, Some("Failed"))
        .unwrap();
    let running = store.enqueue(endpoint, None).unwrap();
    store.update_job(&running, "running", None, None).unwrap();

    store.clear_finished_jobs().unwrap();
    assert!(store.job_is_active(&running).unwrap());
    assert!(store.retry_job(&failed, endpoint, None).is_err());
    let pending = store.enqueue(endpoint, None).unwrap();
    store.abandon_jobs(None).unwrap();
    assert!(store.pending_jobs().unwrap().is_empty());
    store.save_result(&pending, &wav(1)).unwrap();
    store.clear_finished_jobs().unwrap();

    let reopened = Store::open(store.root().to_path_buf()).unwrap();
    let project = reopened.project().unwrap();
    assert_eq!(project.jobs.len(), 1);
    assert_eq!(project.jobs[0].id, recorded);
    assert_eq!(reopened.play_version(&recorded).unwrap(), wav(1));
}

#[test]
fn project_reopens_with_job_snapshot_and_immutable_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let original = directory.path().join("reference.wav");
    let input = wav(1);
    fs::write(&original, &input).unwrap();
    store
        .set_reference(&original, "Reference transcript")
        .unwrap();
    store.save_text("Original script").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();
    store.save_text("Updated script").unwrap();
    fs::write(&original, wav(2)).unwrap();
    store
        .set_reference(&original, "Replacement transcript")
        .unwrap();
    let root = store.root().to_owned();
    drop(store);

    let reopened = Store::open(root).unwrap();
    let project = reopened.project().unwrap();
    assert_eq!(project.name, "Voice project");
    assert_eq!(project.text, "Updated script");
    assert_eq!(project.reference_name.as_deref(), Some("reference.wav"));
    assert_eq!(project.transcript, "Replacement transcript");

    let job = reopened.pending_jobs().unwrap().pop().unwrap();
    assert_eq!(job.id, id);
    assert_eq!(job.status, "pending");
    assert_eq!(job.text, "Original script");
    assert_eq!(job.transcript, "Reference transcript");
    assert_eq!(reopened.reference_bytes(&job).unwrap(), input);
}

#[test]
fn project_reopens_a_pre_gateway_database_with_its_existing_jobs() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Existing project").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Transcript").unwrap();
    store.save_text("Existing script").unwrap();
    let id = store.enqueue("http://127.0.0.1:8787", None).unwrap();
    let root = store.root().to_owned();
    let database = rusqlite::Connection::open(root.join("project.sqlite3")).unwrap();
    let has_project_binding: bool = database.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name = 'gateway_project_id')",
        [], |row| row.get(0),
    ).unwrap();
    if has_project_binding {
        database
            .execute_batch("ALTER TABLE jobs DROP COLUMN gateway_project_id")
            .unwrap();
    }
    let reopened = Store::open(root).unwrap();
    assert_eq!(reopened.pending_jobs().unwrap()[0].id, id);
    let project: Option<String> = database
        .query_row(
            "SELECT gateway_project_id FROM jobs WHERE id = ?",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(project.is_none());
}

#[test]
fn invalid_reference_keeps_the_current_selection() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let original = directory.path().join("original.wav");
    let replacement = directory.path().join("replacement.wav");
    fs::write(&original, wav(1)).unwrap();
    fs::write(&replacement, wav(16)).unwrap();
    store.set_reference(&original, "Transcript").unwrap();

    assert!(store.set_reference(&replacement, "Change").is_err());
    let project = store.project().unwrap();
    assert_eq!(project.reference_name.as_deref(), Some("original.wav"));
    assert_eq!(project.transcript, "Transcript");
}

#[test]
fn result_requires_valid_wav_and_is_published_only_once() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let source = directory.path().join("original.wav");
    let audio = wav(1);
    fs::write(&source, &audio).unwrap();
    store.set_reference(&source, "Transcript").unwrap();
    store.save_text("Version script").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();

    assert!(store.save_result(&id, b"invalid response").is_err());
    let mut partial_audio = pcm(1, 24, 4);
    partial_audio.pop();
    assert!(store.save_result(&id, &partial_audio).is_err());
    assert!(store.project().unwrap().versions.is_empty());

    store.save_result(&id, &audio).unwrap();
    store.save_result(&id, &audio).unwrap();
    let project = store.project().unwrap();
    assert_eq!(project.versions.len(), 1);
    assert_eq!(project.versions[0].text, "Version script");
    assert_eq!(project.jobs[0].status, "succeeded");
    assert_eq!(store.play_version(&id).unwrap(), audio);
    assert!(store.play_version("../../reference").is_err());
}

#[test]
fn reopening_recovers_a_wav_saved_before_an_interrupted_database_write() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let source = directory.path().join("original.wav");
    let audio = wav(1);
    fs::write(&source, &audio).unwrap();
    store.set_reference(&source, "Transcript").unwrap();
    store.save_text("Version script").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();

    let root = store.root().to_owned();
    let database = rusqlite::Connection::open(root.join("project.sqlite3")).unwrap();
    database.execute_batch("CREATE TRIGGER interrupt_publish BEFORE INSERT ON versions BEGIN SELECT RAISE(ABORT, 'interrupted'); END").unwrap();
    assert!(store.save_result(&id, &audio).is_err());
    assert!(store.project().unwrap().versions.is_empty());
    database
        .execute_batch("DROP TRIGGER interrupt_publish")
        .unwrap();

    let reopened = Store::open(root).unwrap();
    assert_eq!(reopened.project().unwrap().versions.len(), 1);
    assert_eq!(reopened.play_version(&id).unwrap(), audio);
}

#[cfg(windows)]
fn link_directory(source: &std::path::Path, link: &std::path::Path) {
    if std::os::windows::fs::symlink_dir(source, link).is_ok() {
        return;
    }
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ItemType Junction -Path $env:AI_VOICE_TEST_LINK -Target $env:AI_VOICE_TEST_TARGET -ErrorAction Stop | Out-Null",
        ])
        .env("AI_VOICE_TEST_LINK", link)
        .env("AI_VOICE_TEST_TARGET", source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
#[test]
fn project_wavs_cannot_resolve_outside_the_selected_folder() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let source = directory.path().join("fixture.wav");
    let audio = wav(1);
    fs::write(&source, &audio).unwrap();
    store
        .set_reference(&source, "Reference transcript")
        .unwrap();
    store.save_text("Version script").unwrap();
    let id = store.enqueue("https://example.com", None).unwrap();
    let next = store.enqueue("https://example.com", None).unwrap();
    store.save_result(&id, &audio).unwrap();

    let root = store.root().to_owned();
    let outside_references = directory.path().join("outside-references");
    let outside_versions = directory.path().join("outside-versions");
    fs::rename(root.join("references"), &outside_references).unwrap();
    fs::rename(root.join("versions"), &outside_versions).unwrap();
    link_directory(&outside_references, &root.join("references"));
    link_directory(&outside_versions, &root.join("versions"));

    let reopened = Store::open(root).unwrap();
    let pending = reopened.pending_jobs().unwrap().pop().unwrap();
    assert!(reopened.reference_bytes(&pending).is_err());
    assert!(reopened
        .set_reference(&source, "Another transcript")
        .is_err());
    assert!(reopened.play_version(&id).is_err());
    assert!(reopened.save_result(&next, &audio).is_err());
    assert_eq!(fs::read_dir(outside_references).unwrap().count(), 1);
    assert_eq!(fs::read_dir(outside_versions).unwrap().count(), 1);
}

#[test]
fn saved_reference_bytes_are_checked_again_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let source = directory.path().join("fixture.wav");
    fs::write(&source, wav(1)).unwrap();
    store
        .set_reference(&source, "Reference transcript")
        .unwrap();
    store.save_text("Version script").unwrap();
    store.enqueue("https://example.com", None).unwrap();

    let root = store.root().to_owned();
    let mut references = fs::read_dir(root.join("references")).unwrap();
    let reference = references.next().unwrap().unwrap().path();
    drop(references);
    fs::write(reference, b"not a PCM WAV").unwrap();

    let reopened = Store::open(root).unwrap();
    let job = reopened.pending_jobs().unwrap().pop().unwrap();
    assert!(reopened.reference_bytes(&job).is_err());
}

#[test]
fn credentials_require_https_or_explicit_local_loopback() {
    assert_eq!(
        base_url(" https://example.com/ ").unwrap(),
        "https://example.com"
    );
    assert_eq!(
        base_url("http://localhost:8000").unwrap(),
        "http://localhost:8000"
    );
    assert!(base_url("http://example.com").is_err());
    assert!(base_url("https://user:password@example.com").is_err());
    assert!(base_url("https://example.com?token=secret").is_err());
    assert!(base_url("http://localhost.example.com").is_err());
}

#[test]
fn a_gateway_endpoint_can_be_pasted_instead_of_the_base_url() {
    let base = "https://example.test/staging/api/v1";
    for endpoint in [
        "audio/speech",
        "audio/health",
        "audio/generations",
        "chat/completions",
    ] {
        assert_eq!(base_url(&format!("{base}/{endpoint}/")).unwrap(), base);
    }
    assert!(base_url(&format!("{base}/audio/jobs/private-id")).is_err());
    assert!(base_url(&format!("{base}/audio/speech?key=secret")).is_err());
    let prefixed = "https://example.test/other/api/v1/proxy/api/v1";
    assert_eq!(base_url(prefixed).unwrap(), prefixed);
    let worker = "https://example.test/api/v1/worker";
    assert_eq!(base_url(worker).unwrap(), worker);
}

#[tokio::test]
async fn gateway_connection_reports_project_and_uses_the_request_id_header_on_errors() {
    let server = MockServer::start().await;
    let endpoint = format!("{}/api/v1", server.uri());
    gateway_health(&server, "allowed", "project-audio", 1).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/audio/health"))
        .and(header("Authorization", "Bearer wrong-scope"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("X-Request-ID", "gateway-req-456")
                .set_body_json(json!({"error": {"code": "insufficient_scope"}})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let allowed = Api::new(&endpoint, "allowed".into()).unwrap();
    let connected = serde_json::to_value(allowed.check_connection().await.unwrap()).unwrap();
    assert_eq!(connected, "project-audio");
    let denied = Api::new(&endpoint, "wrong-scope".into()).unwrap();
    let error = denied.check_connection().await.unwrap_err().to_string();
    assert!(error.contains("audio:speech"));
    assert!(error.contains("insufficient_scope"));
    assert!(error.contains("gateway-req-456"));
}

#[tokio::test]
async fn checking_a_draft_key_does_not_save_or_forward_the_existing_key() {
    let server = MockServer::start().await;
    let endpoint = format!("{}/api/v1", server.uri());
    gateway_health(&server, "draft-key", "draft-project", 1).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let settings = crate::settings::SettingsFile::new(path.clone());

    let draft = settings
        .api_for_check(&endpoint, Some("draft-key"))
        .unwrap();
    assert_eq!(
        draft.check_connection().await.unwrap().as_deref(),
        Some("draft-project")
    );
    assert!(!path.exists());
    assert!(!settings.get().unwrap().has_token);

    let saved_endpoint = format!("{}/saved/api/v1", server.uri());
    settings.save(&saved_endpoint, Some("saved-key")).unwrap();
    let mismatch = settings.api_for_check(&endpoint, None);
    let stored = settings.api().unwrap();
    settings.save(&saved_endpoint, Some("")).unwrap();
    assert!(mismatch.is_err());
    assert!(stored.uses_credentials(&saved_endpoint, "saved-key"));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn gateway_waits_on_429_and_reuses_the_same_request_id() {
    let server = MockServer::start().await;
    let endpoint = format!("{}/api/v1", server.uri());
    let directory = tempfile::tempdir().unwrap();
    let settings = crate::settings::SettingsFile::new(directory.path().join("settings.json"));
    settings.save(&endpoint, Some("rate-limit-test")).unwrap();
    gateway_health(&server, "rate-limit-test", "project-audio", 2).await;
    let store = Store::create(directory.path(), "Gateway rate limit").unwrap();
    let wav_file = directory.path().join("reference.wav");
    fs::write(&wav_file, wav(1)).unwrap();
    store
        .set_reference(&wav_file, "Reference transcript")
        .unwrap();
    store.save_text("Nội dung cần tạo").unwrap();
    let id = store.enqueue(&endpoint, Some("project-audio")).unwrap();
    let post = || {
        Mock::given(method("POST"))
            .and(path("/api/v1/audio/generations"))
            .and(header("Idempotency-Key", id.as_str()))
    };
    let limited = post()
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    settings.api().unwrap().refresh(&store).await.unwrap();
    let job = store.project().unwrap().jobs.remove(0);
    assert_eq!(job.status, "pending");
    assert!(job.error.unwrap().contains("giây"));
    assert!(settings.api().unwrap().check_connection().await.is_err());
    settings.api().unwrap().refresh(&store).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    drop(limited);

    post()
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({
            "job_id": GATEWAY_JOB_ID, "status": "queued", "error": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    settings.api().unwrap().refresh(&store).await.unwrap();
    assert_eq!(store.pending_jobs().unwrap()[0].status, "queued");
    settings.save(&endpoint, Some("")).unwrap();
}

#[tokio::test]
async fn recovered_job_reuses_request_id_and_waits_for_valid_result() {
    let server = MockServer::start().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Voice project").unwrap();
    let source = directory.path().join("original.wav");
    let audio = wav(1);
    fs::write(&source, &audio).unwrap();
    store
        .set_reference(&source, "Reference transcript")
        .unwrap();
    store.save_text("Original script").unwrap();
    let id = store.enqueue(&server.uri(), None).unwrap();
    let remote_id = "01d9b627-7c42-4af8-88a6-a446c3de48cf";

    let post = || {
        Mock::given(method("POST"))
            .and(path("/v1/generations"))
            .and(header("Authorization", "Bearer local-test-token"))
            .and(body_contains("name=\"client_request_id\""))
            .and(body_contains(id.clone()))
            .and(body_contains("Original script"))
            .and(body_contains("Reference transcript"))
            .and(body_contains("name=\"voice_reference\""))
            .and(body_contains(audio.clone()))
    };
    post()
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let api = Api::new(&server.uri(), "local-test-token".to_owned()).unwrap();
    api.refresh(&store).await.unwrap();
    assert_eq!(store.project().unwrap().jobs[0].status, "pending");
    assert!(store.project().unwrap().jobs[0].error.is_some());
    server.verify().await;
    server.reset().await;

    let root = store.root().to_owned();
    drop(store);
    let reopened = Store::open(root).unwrap();
    reopened.save_text("Next version draft").unwrap();
    post()
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({
            "job_id": remote_id, "status": "queued"
        })))
        .expect(1)
        .mount(&server)
        .await;
    api.refresh(&reopened).await.unwrap();
    assert_eq!(reopened.project().unwrap().jobs[0].status, "queued");

    Mock::given(method("GET"))
        .and(path(format!("/v1/jobs/{remote_id}")))
        .and(header("Authorization", "Bearer local-test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "job_id": remote_id, "status": "succeeded", "error": null
        })))
        .expect(2)
        .mount(&server)
        .await;
    let get_result = || {
        Mock::given(method("GET"))
            .and(path(format!("/v1/jobs/{remote_id}/result")))
            .and(header("Authorization", "Bearer local-test-token"))
    };
    let broken_download = get_result()
        .respond_with(ResponseTemplate::new(200).set_body_raw("no audio", "audio/wav"))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    api.refresh(&reopened).await.unwrap();
    let project = reopened.project().unwrap();
    assert!(project.versions.is_empty());
    assert!(project.jobs[0].error.is_some());
    drop(broken_download);

    get_result()
        .respond_with(ResponseTemplate::new(200).set_body_raw(audio.clone(), "audio/wav"))
        .expect(1)
        .mount(&server)
        .await;
    api.refresh(&reopened).await.unwrap();
    api.refresh(&reopened).await.unwrap();
    let project = reopened.project().unwrap();
    assert_eq!(project.jobs[0].status, "succeeded");
    assert!(project.jobs[0].error.is_none());
    assert_eq!(project.versions.len(), 1);
    assert_eq!(project.versions[0].text, "Original script");
    assert_eq!(reopened.play_version(&id).unwrap(), audio);
}

const GATEWAY_JOB_ID: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

async fn gateway_health(server: &MockServer, key: &str, project: &str, count: u64) {
    Mock::given(method("GET"))
        .and(path("/api/v1/audio/health"))
        .and(header("Authorization", format!("Bearer {key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "ok", "project_id": project
        })))
        .expect(count)
        .mount(server)
        .await;
}

#[tokio::test]
async fn gateway_retries_saved_json_generation_and_downloads_the_wav_after_reopen() {
    let server = MockServer::start().await;
    let endpoint = format!("{}/api/v1", server.uri());
    let api = Api::new(&format!("{endpoint}/"), "issued-api-key".to_owned()).unwrap();
    gateway_health(&server, "issued-api-key", "original-project", 3).await;
    gateway_health(&server, "rotated-api-key", "original-project", 1).await;
    gateway_health(&server, "different-project-key", "different-project", 2).await;
    api.check_connection().await.unwrap();

    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Gateway project").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0").unwrap();
    store.set_reference(&source, "Lời thoại mẫu").unwrap();
    store.save_text("Lời thoại ban đầu").unwrap();
    let post = || {
        Mock::given(method("POST"))
            .and(path("/api/v1/audio/generations"))
            .and(header("Authorization", "Bearer issued-api-key"))
            .and(body_json(json!({
                "model": "omnivoice", "voice": "clone", "input": "Lời thoại ban đầu",
                "reference_text": "Lời thoại mẫu",
                "reference_audio": "UklGRiYAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQIAAAAAAA==",
                "response_format": "wav"
            })))
    };
    let unavailable = post()
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"error": {
            "type": "service_unavailable", "code": "service_unavailable",
            "message": "Speech generation is temporarily unavailable", "request_id": "voice-request-123"
        }})))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    api.submit(&store).await.unwrap();
    let first = store.project().unwrap().jobs.pop().unwrap();
    assert_eq!(first.status, "pending");
    assert!(uuid::Uuid::parse_str(&first.id).is_ok());
    let error = first.error.unwrap();
    assert!(error.contains("Speech generation is temporarily unavailable"));
    assert!(error.contains("voice-request-123"));
    let requests = server.received_requests().await.unwrap();
    let first_post = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert_eq!(first_post.headers["idempotency-key"], first.id);
    drop(unavailable);

    let root = store.root().to_owned();
    drop(store);
    let reopened = Store::open(root).unwrap();
    reopened.save_text("Bản nháp mới").unwrap();
    let different_project = Api::new(&endpoint, "different-project-key".to_owned()).unwrap();
    different_project.refresh(&reopened).await.unwrap();
    assert_eq!(reopened.pending_jobs().unwrap()[0].status, "pending");
    post()
        .and(header("Idempotency-Key", first.id.as_str()))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({
            "job_id": GATEWAY_JOB_ID, "status": "queued", "error": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    api.refresh(&reopened).await.unwrap();
    let saved = reopened.pending_jobs().unwrap().pop().unwrap();
    assert_eq!(saved.remote_id.as_deref(), Some(GATEWAY_JOB_ID));
    assert_eq!(saved.endpoint, endpoint);
    different_project.refresh(&reopened).await.unwrap();
    assert_eq!(reopened.pending_jobs().unwrap()[0].status, "queued");
    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .filter(|request| request.headers["authorization"] == "Bearer different-project-key")
        .all(|request| request.url.path() == "/api/v1/audio/health"));

    let other = MockServer::start().await;
    let other_api = Api::new(
        &format!("{}/api/v1", other.uri()),
        "different-key".to_owned(),
    )
    .unwrap();
    other_api.refresh(&reopened).await.unwrap();
    assert!(other.received_requests().await.unwrap().is_empty());
    assert_eq!(reopened.pending_jobs().unwrap()[0].status, "queued");

    let job_path = format!("/api/v1/audio/jobs/{GATEWAY_JOB_ID}");
    Mock::given(method("GET"))
        .and(path(&job_path))
        .and(header("Authorization", "Bearer rotated-api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "job_id": GATEWAY_JOB_ID, "status": "succeeded", "error": null
        })))
        .expect(1)
        .mount(&server)
        .await;
    let audio = wav(1);
    Mock::given(method("GET"))
        .and(path(format!("{job_path}/result")))
        .and(header("Authorization", "Bearer rotated-api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(audio.clone(), "audio/wav"))
        .expect(1)
        .mount(&server)
        .await;
    let reopened = Store::open(reopened.root().to_owned()).unwrap();
    let api = Api::new(&endpoint, "rotated-api-key".to_owned()).unwrap();
    api.refresh(&reopened).await.unwrap();
    api.refresh(&reopened).await.unwrap();
    let project = reopened.project().unwrap();
    assert_eq!(project.jobs[0].status, "succeeded");
    assert!(project.jobs[0].error.is_none());
    assert_eq!(project.versions.len(), 1);
    assert_eq!(project.versions[0].text, "Lời thoại ban đầu");
    assert_eq!(reopened.play_version(&first.id).unwrap(), audio);
}

#[tokio::test]
async fn gateway_cannot_poll_a_private_uuid_or_a_path_like_public_job_id() {
    let server = MockServer::start().await;
    gateway_health(&server, "issued-api-key", "original-project", 1).await;
    let endpoint = format!("{}/api/v1", server.uri());
    let api = Api::new(&endpoint, "issued-api-key".to_owned()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Gateway project").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Lời thoại mẫu").unwrap();
    store.save_text("Nội dung mới").unwrap();

    for remote_id in ["01d9b627-7c42-4af8-88a6-a446c3de48cf", "../health"] {
        let id = store.enqueue(&endpoint, Some("original-project")).unwrap();
        store
            .update_job(&id, "queued", Some(remote_id), None)
            .unwrap();
    }
    api.refresh(&store).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert!(store
        .project()
        .unwrap()
        .jobs
        .iter()
        .all(|job| job.status == "failed"));
}

#[tokio::test]
async fn gateway_retries_conflicts_marked_retryable_but_stops_for_expiry() {
    let server = MockServer::start().await;
    gateway_health(&server, "issued-api-key", "original-project", 2).await;
    let endpoint = format!("{}/api/v1", server.uri());
    let api = Api::new(&endpoint, "issued-api-key".to_owned()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::create(directory.path(), "Gateway project").unwrap();
    let source = directory.path().join("reference.wav");
    fs::write(&source, wav(1)).unwrap();
    store.set_reference(&source, "Lời thoại mẫu").unwrap();
    store.save_text("Nội dung mới").unwrap();
    let id = store.enqueue(&endpoint, Some("original-project")).unwrap();

    for (http_status, message, expected) in [
        (409, "Previous result is expiring", "pending"),
        (410, "Previous result expired", "failed"),
    ] {
        let response = Mock::given(method("POST"))
            .and(path("/api/v1/audio/generations"))
            .and(header("Idempotency-Key", id.as_str()))
            .respond_with(
                ResponseTemplate::new(http_status).set_body_json(json!({"error": {
                    "message": message, "retryable": true
                }})),
            )
            .expect(1)
            .mount_as_scoped(&server)
            .await;
        api.refresh(&store).await.unwrap();
        let job = store.project().unwrap().jobs.pop().unwrap();
        assert_eq!(job.status, expected);
        assert_eq!(job.error.as_deref(), Some(message));
        drop(response);
    }
}

#[tokio::test]
async fn connection_check_refuses_to_follow_redirects() {
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .and(header("Authorization", "Bearer local-test-token"))
        .respond_with(
            ResponseTemplate::new(307).insert_header("Location", format!("{}/health", other.uri())),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "ok" })))
        .expect(0)
        .mount(&other)
        .await;
    let api = Api::new(&server.uri(), "local-test-token".to_owned()).unwrap();
    assert!(api.check_connection().await.is_err());
}

#[test]
fn settings_keep_the_token_in_the_credential_store_for_its_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let prefix = format!("https://example.com/{}", uuid::Uuid::new_v4());
    let url = format!("{prefix}/api/v1");
    let other = format!("{prefix}/changed/api/v1");
    let settings = crate::settings::SettingsFile::new(path.clone());

    assert!(settings.save(&url, Some("test-secret")).unwrap().has_token);
    assert!(settings.save(&format!("{url}/"), None).unwrap().has_token);
    assert!(!fs::read_to_string(path).unwrap().contains("test-secret"));
    assert!(!settings.save(&other, None).unwrap().has_token);
    assert!(!settings.save(&url, None).unwrap().has_token);
    assert!(
        settings
            .save(&url, Some("temporary-token"))
            .unwrap()
            .has_token
    );
    assert!(!settings.save(&url, Some("")).unwrap().has_token);
}

#[test]
fn settings_can_reconnect_to_a_legacy_https_worker_after_using_the_gateway() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let legacy = format!("https://example.test/{}", uuid::Uuid::new_v4());
    fs::write(&path, json!({"baseUrl": legacy}).to_string()).unwrap();
    let settings = crate::settings::SettingsFile::new(path);
    settings.save(&format!("{legacy}/api/v1/"), None).unwrap();
    assert!(
        settings
            .save(&legacy, Some("private-token"))
            .unwrap()
            .has_token
    );
    assert!(!settings.save(&legacy, Some("")).unwrap().has_token);
}

#[tokio::test]
#[ignore = "Requires an independently running voice API and an authorized reference WAV"]
async fn external_voice_api_recovers_and_plays_a_generation() {
    let connection = std::env::var("AI_VOICE_TEST_API_URL").unwrap();
    let token = std::env::var("AI_VOICE_TEST_API_TOKEN").unwrap();
    let transcript = std::env::var("AI_VOICE_TEST_REF_TEXT")
        .unwrap_or_else(|_| "Reference test audio".to_owned());
    let directory = tempfile::tempdir().unwrap();
    let source = match std::env::var_os("AI_VOICE_TEST_REF_WAV") {
        Some(path) => path.into(),
        None => {
            let path = directory.path().join("reference.wav");
            fs::write(&path, wav(1)).unwrap();
            path
        }
    };
    let store = Store::create(directory.path(), "Contract smoke test").unwrap();
    store.set_reference(&source, &transcript).unwrap();
    store
        .save_text("Xin chào, đây là một bản thử giọng.")
        .unwrap();
    let api = Api::new(&connection, token).unwrap();
    api.check_connection().await.unwrap();
    api.submit(&store).await.unwrap();
    let id = store.project().unwrap().jobs.pop().unwrap().id;
    let root = store.root().to_owned();
    drop(store);

    let reopened = Store::open(root).unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(180);
    while tokio::time::Instant::now() < deadline {
        api.refresh(&reopened).await.unwrap();
        let project = reopened.project().unwrap();
        match project.jobs[0].status.as_str() {
            "succeeded" => {
                assert_eq!(project.versions.len(), 1);
                assert_eq!(project.versions[0].id, id);
                let audio = reopened.play_version(&id).unwrap();
                assert!(
                    hound::WavReader::new(Cursor::new(audio))
                        .unwrap()
                        .duration()
                        > 0
                );
                return;
            }
            "failed" | "cancelled" => {
                panic!("Voice generation failed: {:?}", project.jobs[0].error)
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
    panic!("Voice generation did not finish before the test timeout");
}
