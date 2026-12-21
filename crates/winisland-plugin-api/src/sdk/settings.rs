// Modified by MOSS-dev-code, 2026-12;
use std::ffi::c_void;
use std::sync::Mutex;

use crate::abi::{self, IFACE_SETTINGS, PluginStatus, SettingsApiV2};
use crate::types::v2::settings::{
    SETTINGS_ITEM_BUTTON, SETTINGS_ITEM_FLAG_DISABLED, SETTINGS_ITEM_GROUP_END,
    SETTINGS_ITEM_GROUP_START, SETTINGS_ITEM_LABEL, SETTINGS_ITEM_SECTION, SETTINGS_ITEM_STEPPER,
    SETTINGS_ITEM_SWITCH, SettingsChangeV2, SettingsItemV2, SettingsPageDataV2,
};
use crate::types::v2::{PluginToken, ResourceId};

use super::{Error, Host, SettingsApi, copy_fixed, success};

/// One declarative control on a plugin settings page.
#[derive(Clone, Debug)]
pub enum SettingsControl {
    Section(String),
    GroupStart,
    GroupEnd,
    Label(String),
    Switch {
        key: String,
        label: String,
        value: bool,
        enabled: bool,
    },
    Stepper {
        key: String,
        label: String,
        value: f64,
        minimum: f64,
        maximum: f64,
        step: f64,
        enabled: bool,
    },
    Button {
        key: String,
        label: String,
        button: String,
        enabled: bool,
    },
}

type SettingsHandler = Mutex<Box<dyn FnMut(&str, &str) -> Result<(), String> + Send>>;

unsafe extern "C" fn settings_callback(
    data: *mut c_void,
    _page: ResourceId,
    change: *const SettingsChangeV2,
) -> PluginStatus {
    if data.is_null() || change.is_null() {
        return PluginStatus::InvalidArgument;
    }
    // SAFETY: The host calls this with the handler pointer supplied at creation and a complete
    // SettingsChangeV2. The handler stays alive until release confirms no callback is in flight.
    let handler = unsafe { &*data.cast::<SettingsHandler>() };
    // SAFETY: `change` points to a live host-owned structure for the duration of this call.
    let change = unsafe { &*change };
    if change.struct_size < std::mem::size_of::<SettingsChangeV2>() as u32 {
        return PluginStatus::InvalidArgument;
    }
    let fixed = |bytes: &[u8]| -> Result<String, PluginStatus> {
        let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or(bytes);
        String::from_utf8(bytes.to_vec()).map_err(|_| PluginStatus::InvalidArgument)
    };
    let key = match fixed(&change.key) {
        Ok(value) => value,
        Err(status) => return status,
    };
    let value = match fixed(&change.value) {
        Ok(value) => value,
        Err(status) => return status,
    };
    let Ok(mut handler) = handler.lock() else {
        return PluginStatus::Internal;
    };
    match handler(&key, &value) {
        Ok(()) => PluginStatus::Ok,
        Err(_) => PluginStatus::InvalidArgument,
    }
}

struct PageData {
    items: Vec<SettingsItemV2>,
}

impl PageData {
    fn new(key: &str, title: &str, controls: &[SettingsControl]) -> Result<Self, Error> {
        if key.is_empty() || title.trim().is_empty() || controls.is_empty() || controls.len() > 64 {
            return Err(Error::InvalidArgument);
        }
        let mut items = Vec::with_capacity(controls.len());
        for control in controls {
            let mut item = SettingsItemV2::default();
            match control {
                SettingsControl::Section(label) => {
                    item.kind = SETTINGS_ITEM_SECTION;
                    copy_fixed(&mut item.label, label);
                }
                SettingsControl::GroupStart => item.kind = SETTINGS_ITEM_GROUP_START,
                SettingsControl::GroupEnd => item.kind = SETTINGS_ITEM_GROUP_END,
                SettingsControl::Label(label) => {
                    item.kind = SETTINGS_ITEM_LABEL;
                    copy_fixed(&mut item.label, label);
                }
                SettingsControl::Switch {
                    key,
                    label,
                    value,
                    enabled,
                } => {
                    item.kind = SETTINGS_ITEM_SWITCH;
                    item.key = fixed_key(key)?;
                    copy_fixed(&mut item.label, label);
                    copy_fixed(&mut item.value, if *value { "true" } else { "false" });
                    if !enabled {
                        item.flags |= SETTINGS_ITEM_FLAG_DISABLED;
                    }
                }
                SettingsControl::Stepper {
                    key,
                    label,
                    value,
                    minimum,
                    maximum,
                    step,
                    enabled,
                } => {
                    if !value.is_finite()
                        || !minimum.is_finite()
                        || !maximum.is_finite()
                        || !step.is_finite()
                        || minimum > maximum
                        || *step <= 0.0
                        || !(minimum..=maximum).contains(&value)
                    {
                        return Err(Error::InvalidArgument);
                    }
                    item.kind = SETTINGS_ITEM_STEPPER;
                    item.key = fixed_key(key)?;
                    copy_fixed(&mut item.label, label);
                    copy_fixed(&mut item.value, &format_number(*value));
                    item.minimum = *minimum;
                    item.maximum = *maximum;
                    item.step = *step;
                    if !enabled {
                        item.flags |= SETTINGS_ITEM_FLAG_DISABLED;
                    }
                }
                SettingsControl::Button {
                    key,
                    label,
                    button,
                    enabled,
                } => {
                    item.kind = SETTINGS_ITEM_BUTTON;
                    item.key = fixed_key(key)?;
                    copy_fixed(&mut item.label, label);
                    copy_fixed(&mut item.value, button);
                    if !enabled {
                        item.flags |= SETTINGS_ITEM_FLAG_DISABLED;
                    }
                }
            }
            items.push(item);
        }
        let _ = key;
        Ok(Self { items })
    }
}

fn fixed_key(key: &str) -> Result<[u8; 64], Error> {
    if key.is_empty()
        || key.len() >= 64
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(Error::InvalidArgument);
    }
    Ok(crate::str_to_fixed(key))
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        let mut text = format!("{value:.4}");
        while text.ends_with('0') {
            text.pop();
        }
        text
    }
}

/// A plugin-authored settings page with interactive controls.
///
/// Keep this value alive for as long as the page should exist. Changes are delivered on the
/// plugin worker thread; call [`SettingsResource::update`] after changing the underlying state
/// so reopening settings shows the new values.
pub struct SettingsResource {
    host: Host,
    id: ResourceId,
    key: String,
    context: *mut c_void,
    token: PluginToken,
    release: Option<unsafe extern "C" fn(*mut c_void, PluginToken, ResourceId) -> PluginStatus>,
    handler: Option<Box<SettingsHandler>>,
}

// SAFETY: the host table and its context are documented as callable from any plugin worker;
// only the handler closure is mutable, and its Mutex serializes access across callers.
unsafe impl Send for SettingsResource {}

impl SettingsResource {
    pub fn id(&self) -> ResourceId {
        self.id
    }

    pub fn update(&mut self, title: &str, controls: &[SettingsControl]) -> Result<(), Error> {
        let key = self.key.clone();
        let table = self.host.query::<SettingsApiV2>(IFACE_SETTINGS)?;
        let update = table
            .update
            .ok_or(Error::MissingFunction("settings.update"))?;
        let data = PageData::new(&key, title, controls)?;
        let handler = self.handler.as_mut().ok_or(Error::StaleHandle)?;
        let callback_data = (&mut **handler as *mut SettingsHandler).cast::<c_void>();
        let page = Self::page_data(&key, title, &data.items, callback_data);
        // SAFETY: The item array and handler pointer stay live until the host copies the page.
        let status = unsafe { update(self.context, self.token, self.id, &page) };
        success(status)
    }

    fn page_data(
        key: &str,
        title: &str,
        items: &[SettingsItemV2],
        callback_data: *mut c_void,
    ) -> SettingsPageDataV2 {
        let mut data = SettingsPageDataV2::default();
        copy_fixed(&mut data.key, key);
        copy_fixed(&mut data.title, title);
        data.items = items.as_ptr();
        data.item_count = u32::try_from(items.len()).unwrap_or(0);
        data.on_change = Some(settings_callback);
        data.callback_data = callback_data;
        data
    }
}

impl Drop for SettingsResource {
    fn drop(&mut self) {
        let Some(release) = self.release else {
            return;
        };
        // SAFETY: The ID belongs to this resource and the host checks whether a callback is live.
        let status = unsafe { release(self.context, self.token, self.id) };
        if status != PluginStatus::StaleHandle && status != PluginStatus::Ok {
            if let Some(handler) = self.handler.take() {
                // The host may still own a pointer to this handler while a callback is in flight.
                std::mem::forget(handler);
            }
        } else {
            self.handler.take();
        }
    }
}

impl SettingsApi {
    pub fn create_controls<F>(
        &self,
        key: &str,
        title: &str,
        controls: &[SettingsControl],
        handler: F,
    ) -> Result<SettingsResource, Error>
    where
        F: FnMut(&str, &str) -> Result<(), String> + Send + 'static,
    {
        let table = self._host.query::<SettingsApiV2>(abi::IFACE_SETTINGS)?;
        let create = table
            .create
            .ok_or(Error::MissingFunction("settings.create"))?;
        if key.is_empty() || key.len() >= 64 {
            return Err(Error::InvalidArgument);
        }
        let data = PageData::new(key, title, controls)?;
        let mut handler: Box<SettingsHandler> = Box::new(Mutex::new(Box::new(handler)));
        let callback_data = (&mut *handler as *mut SettingsHandler).cast::<c_void>();
        let mut page = SettingsPageDataV2::default();
        copy_fixed(&mut page.key, key);
        copy_fixed(&mut page.title, title);
        page.items = data.items.as_ptr();
        page.item_count = u32::try_from(data.items.len()).map_err(|_| Error::Length)?;
        page.on_change = Some(settings_callback);
        page.callback_data = callback_data;
        let mut id = ResourceId::INVALID;
        // SAFETY: The page, item array, and handler pointer remain live during the host call.
        success(unsafe { create(table.prefix.context, self._host.token, &page, &mut id) })?;
        Ok(SettingsResource {
            host: self._host.clone(),
            id,
            key: key.to_owned(),
            context: table.prefix.context,
            token: self._host.token,
            release: table.release,
            handler: Some(handler),
        })
    }
}
