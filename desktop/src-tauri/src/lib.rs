mod api;
mod audio;
mod project;
mod settings;
mod studio;
mod word;

#[cfg(test)]
mod tests;

use std::sync::Mutex;

use project::{Project, StagedReference, Store};
use settings::{Settings, SettingsFile};
use studio::Studio;
use tauri::{ipc::Response, AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type CommandResult<T> = std::result::Result<T, String>;

struct Editor {
    active: Mutex<Option<Store>>,
    staged_reference: Mutex<Option<StagedReference>>,
    generation: tokio::sync::Mutex<()>,
    settings: SettingsFile,
}

impl Editor {
    fn active(&self) -> CommandResult<Option<Store>> {
        Ok(self
            .active
            .lock()
            .map_err(|_| "The active project is unavailable.")?
            .clone())
    }

    fn project(&self) -> CommandResult<Store> {
        self.active()?
            .ok_or_else(|| "Open or create a project first.".to_owned())
    }

    fn select(&self, store: Store) -> CommandResult<Option<Project>> {
        let project = command(store.project())?;
        self.clear_staged_reference()?;
        *self
            .active
            .lock()
            .map_err(|_| "The active project is unavailable.")? = Some(store);
        Ok(Some(project))
    }

    fn clear_staged_reference(&self) -> CommandResult<()> {
        *self
            .staged_reference
            .lock()
            .map_err(|_| "Không thể truy cập WAV mẫu.")? = None;
        Ok(())
    }
}

fn command<T>(result: Result<T>) -> CommandResult<T> {
    result.map_err(|error| error.to_string())
}

#[tauri::command]
async fn create_project(
    app: AppHandle,
    state: State<'_, Editor>,
    name: String,
) -> CommandResult<Option<Project>> {
    let Some(folder) = app
        .dialog()
        .file()
        .set_title("Choose where to create the project")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let parent = folder.into_path().map_err(|error| error.to_string())?;
    let store = command(Store::create(&parent, &name))?;
    state.select(store)
}

#[tauri::command]
async fn open_project(app: AppHandle, state: State<'_, Editor>) -> CommandResult<Option<Project>> {
    let Some(folder) = app
        .dialog()
        .file()
        .set_title("Mở thư mục dự án ACT Voice")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let root = folder.into_path().map_err(|error| error.to_string())?;
    let store = command(Store::open(root))?;
    state.select(store)
}

#[tauri::command]
async fn choose_word_document(
    app: AppHandle,
    state: State<'_, Editor>,
) -> CommandResult<Option<Vec<String>>> {
    state.project()?;
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Chọn tệp Word")
        .add_filter("Word", &["docx"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|error| error.to_string())?;
    command(word::read(&path)).map(Some)
}

#[tauri::command]
fn get_project(state: State<'_, Editor>) -> CommandResult<Option<Project>> {
    command(state.active()?.map(|store| store.project()).transpose())
}

#[tauri::command]
async fn close_editor(window: tauri::WebviewWindow) -> CommandResult<()> {
    window.destroy().map_err(|error| error.to_string())
}

#[tauri::command]
fn save_script(state: State<'_, Editor>, text: String) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.save_text(&text))?;
    command(store.project())
}

#[tauri::command]
fn save_studio(state: State<'_, Editor>, studio: Studio) -> CommandResult<u64> {
    let store = state.project()?;
    let mut staged = state
        .staged_reference
        .lock()
        .map_err(|_| "Không thể truy cập WAV mẫu.")?;
    if let Some(reference) = staged.as_ref().filter(|sample| {
        studio
            .voices
            .iter()
            .any(|voice| voice.reference_id == sample.id)
    }) {
        let revision = command(store.save_studio_with_reference(&studio, Some(reference)))?;
        *staged = None;
        Ok(revision)
    } else {
        command(store.save_studio(&studio))
    }
}

#[tauri::command]
fn delete_block(
    state: State<'_, Editor>,
    studio: Studio,
    block_id: String,
) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.delete_block(studio, &block_id))?;
    command(store.project())
}

#[tauri::command]
fn delete_all_blocks(state: State<'_, Editor>, studio: Studio) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.delete_all_blocks(studio))?;
    command(store.project())
}

#[tauri::command]
fn delete_recording(
    state: State<'_, Editor>,
    studio: Studio,
    version_id: String,
) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.delete_recording(studio, &version_id))?;
    command(store.project())
}

#[tauri::command]
async fn delete_recording_history(
    state: State<'_, Editor>,
    studio: Studio,
) -> CommandResult<Project> {
    let store = state.project()?;
    tauri::async_runtime::spawn_blocking(move || {
        command(store.delete_recording_history(studio))?;
        command(store.project())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn export_audio(
    app: AppHandle,
    state: State<'_, Editor>,
    version_ids: Vec<String>,
) -> CommandResult<Option<String>> {
    let store = state.project()?;
    if version_ids.is_empty() {
        return Err("Chưa có bản thu để xuất.".into());
    }
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Lưu bản thu gộp")
        .set_file_name("Kich-ban.wav")
        .add_filter("WAV", &["wav"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let destination = file.into_path().map_err(|error| error.to_string())?;
    let destination = if destination
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        destination
    } else {
        destination.with_extension("wav")
    };
    tauri::async_runtime::spawn_blocking(move || {
        command(store.export_audio(&version_ids, &destination))?;
        Ok(Some(destination.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn choose_studio_reference(
    app: AppHandle,
    state: State<'_, Editor>,
) -> CommandResult<Option<(String, String)>> {
    state.project()?;
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Chọn giọng mẫu")
        .add_filter("Audio", audio::REFERENCE_FORMATS)
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let source = file.into_path().map_err(|error| error.to_string())?;
    let sample = command(StagedReference::read(&source))?;
    let selected = (sample.id.clone(), sample.name.clone());
    *state
        .staged_reference
        .lock()
        .map_err(|_| "Không thể truy cập WAV mẫu.")? = Some(sample);
    Ok(Some(selected))
}

#[tauri::command]
fn discard_studio_reference(state: State<'_, Editor>) -> CommandResult<()> {
    state.clear_staged_reference()
}

#[tauri::command]
async fn play_reference(state: State<'_, Editor>, reference_id: String) -> CommandResult<Response> {
    Ok(Response::new(command(
        state.project()?.play_reference(&reference_id),
    )?))
}

#[tauri::command]
async fn choose_reference(
    app: AppHandle,
    state: State<'_, Editor>,
    transcript: String,
) -> CommandResult<Option<Project>> {
    let store = state.project()?;
    let Some(file) = app
        .dialog()
        .file()
        .set_title("Chọn giọng mẫu")
        .add_filter("Audio", audio::REFERENCE_FORMATS)
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let source = file.into_path().map_err(|error| error.to_string())?;
    command(store.set_reference(&source, &transcript))?;
    Ok(Some(command(state.project()?.project())?))
}

#[tauri::command]
fn save_transcript(state: State<'_, Editor>, transcript: String) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.save_transcript(&transcript))?;
    command(store.project())
}

#[tauri::command]
fn get_settings(state: State<'_, Editor>) -> CommandResult<Settings> {
    command(state.settings.get())
}

#[tauri::command]
fn save_settings(
    state: State<'_, Editor>,
    base_url: String,
    token: Option<String>,
) -> CommandResult<Settings> {
    command(state.settings.save(&base_url, token.as_deref()))
}

#[tauri::command]
async fn test_connection(
    state: State<'_, Editor>,
    base_url: String,
    token: Option<String>,
) -> CommandResult<Option<String>> {
    let api = command(state.settings.api_for_check(&base_url, token.as_deref()))?;
    command(api.check_connection().await)
}

#[tauri::command]
async fn speech_capabilities(state: State<'_, Editor>) -> CommandResult<api::SpeechCapabilities> {
    let api = command(state.settings.api())?;
    command(api.speech_capabilities().await)
}

#[tauri::command]
async fn submit_generation(state: State<'_, Editor>) -> CommandResult<Project> {
    let store = state.project()?;
    let _generation = state.generation.lock().await;
    let api = command(state.settings.api())?;
    command(api.submit(&store).await)?;
    command(state.project()?.project())
}

#[tauri::command]
async fn generate_blocks(
    state: State<'_, Editor>,
    block_ids: Vec<String>,
    revision: u64,
    clone_settings: Option<serde_json::Value>,
) -> CommandResult<Project> {
    let store = state.project()?;
    let api = command(state.settings.api())?;
    command(
        api.enqueue_blocks(&store, &block_ids, revision, clone_settings)
            .await,
    )?;
    command(store.project())
}

#[tauri::command]
async fn retry_generation(state: State<'_, Editor>, id: String) -> CommandResult<Project> {
    let store = state.project()?;
    let api = command(state.settings.api())?;
    command(api.retry(&store, &id).await)?;
    command(store.project())
}

#[tauri::command]
fn abandon_generation(state: State<'_, Editor>, id: String) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.abandon_jobs(Some(&id)))?;
    command(store.project())
}

#[tauri::command]
fn abandon_all_generations(state: State<'_, Editor>) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.abandon_jobs(None))?;
    command(store.project())
}

#[tauri::command]
fn clear_finished_generations(state: State<'_, Editor>) -> CommandResult<Project> {
    let store = state.project()?;
    command(store.clear_finished_jobs())?;
    command(store.project())
}

#[tauri::command]
async fn refresh_jobs(state: State<'_, Editor>) -> CommandResult<Project> {
    let store = state.project()?;
    let _generation = state.generation.lock().await;
    if !command(store.pending_jobs())?.is_empty() {
        let api = command(state.settings.api())?;
        command(api.refresh(&store).await)?;
    }
    command(store.project())
}

#[tauri::command]
async fn play_version(
    state: State<'_, Editor>,
    version_id: String,
    edit: Option<audio::AudioEdit>,
) -> CommandResult<Response> {
    let store = state.project()?;
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = match edit {
            Some(edit) => command(
                store
                    .version_file(&version_id)
                    .and_then(|path| audio::render(&path, edit)),
            )?,
            None => command(store.play_version(&version_id))?,
        };
        Ok(Response::new(bytes))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn recording_waveform(
    state: State<'_, Editor>,
    version_id: String,
) -> CommandResult<Vec<f32>> {
    let store = state.project()?;
    tauri::async_runtime::spawn_blocking(move || {
        command(
            store
                .version_file(&version_id)
                .and_then(|path| audio::waveform(&path)),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            app.manage(Editor {
                active: Mutex::new(None),
                staged_reference: Mutex::new(None),
                generation: tokio::sync::Mutex::new(()),
                settings: SettingsFile::new(app.path().app_config_dir()?.join("settings.json")),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            create_project,
            open_project,
            choose_word_document,
            get_project,
            close_editor,
            save_script,
            save_studio,
            delete_block,
            delete_all_blocks,
            delete_recording,
            delete_recording_history,
            export_audio,
            choose_reference,
            choose_studio_reference,
            discard_studio_reference,
            play_reference,
            save_transcript,
            get_settings,
            save_settings,
            test_connection,
            speech_capabilities,
            submit_generation,
            generate_blocks,
            retry_generation,
            abandon_generation,
            abandon_all_generations,
            clear_finished_generations,
            refresh_jobs,
            play_version,
            recording_waveform,
        ])
        .run(tauri::generate_context!())
        .expect("The desktop app could not start");
}
