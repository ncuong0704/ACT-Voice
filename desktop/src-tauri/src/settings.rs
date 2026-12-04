use std::{fmt::Write as _, fs, io, path::PathBuf, sync::Mutex};

use keyring::{Entry, Error::NoEntry};
use serde::{Deserialize, Serialize};

use crate::{
    api::{base_url, Api},
    Result,
};

const DEFAULT_API_URL: &str = "https://ai.vienthongact.vn/api/v1";

pub struct SettingsFile {
    path: PathBuf,
    access: Mutex<Option<Api>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    base_url: String,
    pub has_token: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredSettings {
    base_url: String,
}

impl SettingsFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            access: Mutex::new(None),
        }
    }

    pub fn get(&self) -> Result<Settings> {
        let _guard = self
            .access
            .lock()
            .map_err(|_| "Voice API settings are unavailable.")?;
        let saved = self.read()?;
        let has_token = Self::read_token(&saved.base_url)?.is_some();
        let saved_url = saved.effective_url();
        Ok(Settings {
            base_url: base_url(&saved_url).unwrap_or(saved_url),
            has_token,
        })
    }

    pub fn save(&self, address: &str, token: Option<&str>) -> Result<Settings> {
        let mut cached = self
            .access
            .lock()
            .map_err(|_| "Voice API settings are unavailable.")?;
        let endpoint = base_url(address)?;
        let old_url = self.read()?.base_url;
        let changed = old_url != endpoint;
        let entry = Self::entry(&endpoint)?;
        match token.map(str::trim) {
            Some("") => Self::delete_token(&entry)?,
            Some(token) => {
                validate_token(token)?;
                entry.set_password(token)?;
            }
            None if changed && base_url(&old_url).is_ok_and(|old| old == endpoint) => {
                if let Some(previous) = Self::read_token(&old_url)? {
                    entry.set_password(&previous)?;
                }
            }
            None if changed => Self::delete_token(&entry)?,
            None => {}
        }
        if changed {
            let directory = self
                .path
                .parent()
                .ok_or("The app settings folder is unavailable.")?;
            fs::create_dir_all(directory)?;
            let file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(
                file.as_file(),
                &StoredSettings {
                    base_url: endpoint.clone(),
                },
            )?;
            file.as_file().sync_all()?;
            file.persist(&self.path)?;
            if !old_url.is_empty() {
                Self::delete_token(&Self::entry(&old_url)?)?;
            }
        }
        let stored_token = Self::read_token(&endpoint)?;
        if !stored_token.as_ref().is_some_and(|token| {
            cached
                .as_ref()
                .is_some_and(|api| api.uses_credentials(&endpoint, token))
        }) {
            *cached = None;
        }
        Ok(Settings {
            base_url: endpoint,
            has_token: stored_token.is_some(),
        })
    }

    pub fn api(&self) -> Result<Api> {
        self.api_for(None)
    }

    pub fn api_for_check(&self, address: &str, token: Option<&str>) -> Result<Api> {
        self.api_for(Some((address, token)))
    }

    fn api_for(&self, draft: Option<(&str, Option<&str>)>) -> Result<Api> {
        let mut cached = self
            .access
            .lock()
            .map_err(|_| "Voice API settings are unavailable.")?;
        let saved_url = self.read()?.base_url;
        let (address, supplied_token) = draft.unwrap_or((&saved_url, None));
        let endpoint = base_url(address)?;
        let token = if let Some(token) = supplied_token
            .map(str::trim)
            .filter(|token| !token.is_empty())
        {
            validate_token(token)?;
            token.to_owned()
        } else {
            if !base_url(&saved_url).is_ok_and(|saved| saved == endpoint) {
                return Err("Nhập khóa API của địa chỉ đang kiểm tra.".into());
            }
            Self::read_token(&saved_url)?.ok_or("Nhập khóa API trong Cài đặt.")?
        };
        if let Some(api) = cached
            .as_ref()
            .filter(|api| api.uses_credentials(&endpoint, &token))
        {
            return Ok(api.clone());
        }
        let api = Api::new(&endpoint, token)?;
        *cached = Some(api.clone());
        Ok(api)
    }

    fn read(&self) -> Result<StoredSettings> {
        match fs::read(&self.path) {
            Ok(content) => Ok(serde_json::from_slice(&content)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(StoredSettings::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn entry(url: &str) -> Result<Entry> {
        // Hex preserves distinct case-sensitive URL paths in Windows Credential Manager.
        let mut username = String::with_capacity(url.len() * 2);
        for byte in url.bytes() {
            write!(&mut username, "{byte:02x}")?;
        }
        Ok(Entry::new("com.aivoiceeditor.desktop", &username)?)
    }

    fn delete_token(entry: &Entry) -> Result<()> {
        match entry.delete_credential() {
            Ok(()) | Err(NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn read_token(url: &str) -> Result<Option<String>> {
        if url.is_empty() {
            return Ok(None);
        }
        match Self::entry(url)?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl StoredSettings {
    fn effective_url(self) -> String {
        if self.base_url.trim().is_empty() {
            DEFAULT_API_URL.to_owned()
        } else {
            self.base_url
        }
    }
}

fn validate_token(token: &str) -> Result<()> {
    if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("Nhập khóa API không chứa khoảng trắng hoặc dấu xuống dòng.".into());
    }
    Ok(())
}
