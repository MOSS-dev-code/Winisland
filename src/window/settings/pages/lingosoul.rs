// Modified by MOSS-dev-code, 2026-12;
use winisland_core::assistant::ModelState;
use winisland_core::config::AppConfigField;
use winisland_core::i18n::{tr, tr_args};
use winisland_lingosoul::{ApiFormat, AssistantMode};

use crate::core::assistant::{assistant_status, history_path};
use crate::core::lingosoul_config::{LingoSoulConfig, paths};
use crate::utils::settings_ui::ClickResult;
use crate::utils::settings_ui::items::{CONTENT_PADDING, GROUP_INNER_PAD, SettingsItem};

use super::super::{PluginSettingsRequest, PopupState, SettingsApp};
use super::{PageInput, SettingsPage};

#[derive(Clone, Copy)]
pub(crate) enum LingoSoulField {
    Name,
    WakeWords,
    ApiKey,
    Model,
    BaseUrl,
    Proxy,
}

#[derive(Clone, Copy)]
pub(crate) enum Permission {
    Read,
    Write,
    Execute,
}

#[derive(Clone, Copy)]
pub(crate) enum LingoSoulAction {
    Text(LingoSoulField),
    DefaultMode,
    Format,
    OpenChat,
    OpenHistory,
    Clear,
    Agent,
    Permission(Permission),
    RemoveWorkspace(usize),
    AddWorkspace,
    AddReadDirectory,
    ReadDirectory(usize),
    EditPrompt,
    WakeSensitivity,
    VoiceprintEnabled,
    VoiceprintThreshold,
    EnrollVoiceprint,
    CancelVoiceprint,
    DeleteVoiceprint,
    AllowMediaTools,
    AllowClipboardTools,
    AllowWebTools,
    AllowComputerUse,
    AllowComputerScreenshots,
    AllowComputerAnimations,
    KeepRunningTasks,
    ClearComputerUsePermissions,
    MemoryEnabled,
    MemoryScanComputer,
    MemoryAutoExtract,
    ClearMemory,
}

impl LingoSoulField {
    fn value(self, config: &LingoSoulConfig) -> String {
        match self {
            Self::Name => config.settings.assistant.name.clone(),
            Self::WakeWords => config.wake_words(),
            Self::ApiKey => config.settings.llm.api_key.clone(),
            Self::Model => config.settings.llm.model.clone(),
            Self::BaseUrl => config.settings.llm.base_url.clone(),
            Self::Proxy => config.settings.llm.proxy.clone(),
        }
    }
}

fn save_config(app: &mut SettingsApp, config: &LingoSoulConfig) {
    match config.save() {
        Ok(()) => {
            app.lingosoul_error = None;
            app.plugin_request = Some(PluginSettingsRequest::ReloadLingoSoul);
        }
        Err(error) => app.lingosoul_error = Some(error),
    }
    app.mark_items_dirty();
    app.request_redraw();
}

fn commit_text(app: &mut SettingsApp, value: &str) {
    let Some(field) = app.lingosoul_field.take() else {
        return;
    };
    let mut config = LingoSoulConfig::load();
    let value = value.trim();
    if field.value(&config) == value {
        return;
    }
    match field {
        LingoSoulField::Name => config.settings.assistant.name = value.into(),
        LingoSoulField::WakeWords => config.set_wake_words(value),
        LingoSoulField::ApiKey => config.settings.llm.api_key = value.into(),
        LingoSoulField::Model => config.settings.llm.model = value.into(),
        LingoSoulField::BaseUrl => config.settings.llm.base_url = value.into(),
        LingoSoulField::Proxy => config.settings.llm.proxy = value.into(),
    }
    save_config(app, &config);
}

fn select_format(app: &mut SettingsApp, value: &str) {
    let mut config = LingoSoulConfig::load();
    config.settings.llm.format = match value {
        "openai" => ApiFormat::Openai,
        "anthropic" => ApiFormat::Anthropic,
        _ => return,
    };
    save_config(app, &config);
}

fn select_default_mode(app: &mut SettingsApp, value: &str) {
    let mut config = LingoSoulConfig::load();
    config.settings.assistant.default_mode = match value {
        "chat" => AssistantMode::Chat,
        "work" => AssistantMode::Work,
        _ => return,
    };
    save_config(app, &config);
}

fn field(
    page: &mut SettingsPage<LingoSoulAction>,
    config: &LingoSoulConfig,
    label: &str,
    placeholder: &str,
    field: LingoSoulField,
) {
    page.row_text(
        tr(label),
        field.value(config),
        tr(placeholder),
        matches!(field, LingoSoulField::ApiKey),
        LingoSoulAction::Text(field),
    );
}

fn note(page: &mut SettingsPage<LingoSoulAction>, text: String, width: f32) {
    for paragraph in text.lines() {
        for line in winisland_render::text::FontManager::global().wrap_text(
            paragraph,
            13.0,
            winisland_render::FontWeight::REGULAR,
            width,
        ) {
            page.row_label(line);
        }
    }
}

impl SettingsApp {
    fn build_lingosoul_page(&self) -> SettingsPage<LingoSoulAction> {
        let config = LingoSoulConfig::load();
        let note_width =
            (self.content_width() - CONTENT_PADDING * 2.0 - GROUP_INNER_PAD * 2.0).max(1.0);
        let status = assistant_status();
        let enrolled = status.voiceprint.enrolled;
        let recording = status.voiceprint.recording;
        let can_record = status.enabled
            && status.voice_available
            && matches!(status.models, ModelState::Ready)
            && !recording;
        let mut page = SettingsPage::new();
        page.section(tr("tab_lingosoul"));
        page.group_start();
        page.setting(&self.config, AppConfigField::LingosoulEnabled, true);
        match &status.models {
            ModelState::Missing => note(&mut page, tr("lingosoul_models_missing"), note_width),
            ModelState::Failed(error) => note(
                &mut page,
                tr_args("lingosoul_models_failed", &[error]),
                note_width,
            ),
            ModelState::Ready => {}
        }
        if let Some(error) = self.lingosoul_error.as_ref().or(status.error.as_ref()) {
            note(&mut page, error.clone(), note_width);
        }
        page.row_button(
            tr("lingosoul_chat_open"),
            tr("lingosoul_chat_open_button"),
            status.enabled,
            LingoSoulAction::OpenChat,
        );
        page.group_end();
        if let Some(error) = &config.error {
            page.group_start();
            note(
                &mut page,
                tr_args("lingosoul_config_error", &[error]),
                note_width,
            );
            page.row_label(
                crate::core::lingosoul_config::config_path()
                    .display()
                    .to_string(),
            );
            page.group_end();
            return page;
        }

        page.section(tr("lingosoul_assistant_title"));
        page.group_start();
        page.row_source(
            tr("lingosoul_default_mode"),
            vec![
                (
                    tr("lingosoul_mode_chat"),
                    config.settings.assistant.default_mode == AssistantMode::Chat,
                ),
                (
                    tr("lingosoul_mode_work"),
                    config.settings.assistant.default_mode == AssistantMode::Work,
                ),
            ],
            true,
            LingoSoulAction::DefaultMode,
        );
        note(&mut page, tr("lingosoul_default_mode_note"), note_width);
        field(
            &mut page,
            &config,
            "lingosoul_name",
            "lingosoul_name_hint",
            LingoSoulField::Name,
        );
        field(
            &mut page,
            &config,
            "lingosoul_wake_words",
            "lingosoul_wake_words_hint",
            LingoSoulField::WakeWords,
        );
        page.row_stepper(
            tr("lingosoul_wake_sensitivity"),
            format!("{}%", config.settings.assistant.wake_sensitivity.min(100)),
            true,
            LingoSoulAction::WakeSensitivity,
        );
        note(&mut page, tr("lingosoul_wake_sensitivity_note"), note_width);
        page.setting(&self.config, AppConfigField::LingosoulHoldToTalk, true);
        note(&mut page, tr("lingosoul_hold_to_talk_note"), note_width);
        page.row_switch(
            tr("lingosoul_keep_running_tasks"),
            config.settings.assistant.preserve_running_tasks,
            true,
            LingoSoulAction::KeepRunningTasks,
        );
        note(
            &mut page,
            tr("lingosoul_keep_running_tasks_note"),
            note_width,
        );
        page.group_end();

        page.section(tr("lingosoul_voiceprint_title"));
        page.group_start();
        page.row_switch(
            tr("lingosoul_voiceprint_enabled"),
            enrolled && config.settings.voiceprint.enabled,
            enrolled,
            LingoSoulAction::VoiceprintEnabled,
        );
        note(
            &mut page,
            tr("lingosoul_voiceprint_enabled_note"),
            note_width,
        );
        page.row_stepper(
            tr("lingosoul_voiceprint_threshold"),
            format!("{:.2}", config.settings.voiceprint.threshold),
            enrolled,
            LingoSoulAction::VoiceprintThreshold,
        );
        note(
            &mut page,
            tr("lingosoul_voiceprint_threshold_note"),
            note_width,
        );
        if recording {
            page.row_button(
                tr("lingosoul_voiceprint_recording_title"),
                tr("lingosoul_voiceprint_cancel"),
                true,
                LingoSoulAction::CancelVoiceprint,
            );
        } else {
            page.row_button(
                tr("lingosoul_voiceprint_record"),
                tr(if enrolled {
                    "lingosoul_voiceprint_rerecord_button"
                } else {
                    "lingosoul_voiceprint_record_button"
                }),
                can_record,
                LingoSoulAction::EnrollVoiceprint,
            );
        }
        if enrolled && !recording {
            page.row_button(
                tr("lingosoul_voiceprint_delete"),
                tr("lingosoul_voiceprint_delete_button"),
                true,
                LingoSoulAction::DeleteVoiceprint,
            );
        }
        let voiceprint = &status.voiceprint;
        if recording {
            note(
                &mut page,
                tr_args(
                    "lingosoul_voiceprint_recording",
                    &[
                        &voiceprint.accepted.to_string(),
                        &voiceprint.total.to_string(),
                    ],
                ),
                note_width,
            );
            if let Some(message) = &voiceprint.message {
                note(&mut page, message.clone(), note_width);
            }
        } else {
            if let Some(message) = &voiceprint.message {
                note(&mut page, message.clone(), note_width);
            }
            note(
                &mut page,
                tr(if enrolled {
                    "lingosoul_voiceprint_enrolled_note"
                } else {
                    "lingosoul_voiceprint_empty"
                }),
                note_width,
            );
            if enrolled && voiceprint.samples > 0 {
                note(
                    &mut page,
                    tr_args(
                        "lingosoul_voiceprint_samples",
                        &[&voiceprint.samples.to_string()],
                    ),
                    note_width,
                );
            }
        }
        note(
            &mut page,
            tr("lingosoul_voiceprint_privacy_note"),
            note_width,
        );
        page.group_end();

        page.section(tr("lingosoul_llm_title"));
        page.group_start();
        page.row_source(
            tr("lingosoul_api_format"),
            vec![
                (
                    tr("lingosoul_format_openai"),
                    config.settings.llm.format == ApiFormat::Openai,
                ),
                (
                    tr("lingosoul_format_anthropic"),
                    config.settings.llm.format == ApiFormat::Anthropic,
                ),
            ],
            true,
            LingoSoulAction::Format,
        );
        field(
            &mut page,
            &config,
            "lingosoul_llm_url",
            "lingosoul_llm_url_hint",
            LingoSoulField::BaseUrl,
        );
        field(
            &mut page,
            &config,
            "lingosoul_llm_model",
            "lingosoul_llm_model_hint",
            LingoSoulField::Model,
        );
        field(
            &mut page,
            &config,
            "lingosoul_llm_key",
            "lingosoul_llm_key_hint",
            LingoSoulField::ApiKey,
        );
        field(
            &mut page,
            &config,
            "lingosoul_llm_proxy",
            "lingosoul_llm_proxy_hint",
            LingoSoulField::Proxy,
        );
        note(&mut page, tr("lingosoul_network_note"), note_width);
        page.group_end();

        page.section(tr("lingosoul_prompts_title"));
        page.group_start();
        page.row_button(
            tr("lingosoul_prompt_file"),
            tr("lingosoul_prompt_edit"),
            true,
            LingoSoulAction::EditPrompt,
        );
        page.group_end();

        page.section(tr("lingosoul_tools_title"));
        page.group_start();
        page.row_switch(
            tr("lingosoul_allow_media_tools"),
            config.settings.assistant.allow_media_tools,
            true,
            LingoSoulAction::AllowMediaTools,
        );
        page.row_switch(
            tr("lingosoul_allow_clipboard_tools"),
            config.settings.assistant.allow_clipboard_tools,
            true,
            LingoSoulAction::AllowClipboardTools,
        );
        page.row_switch(
            tr("lingosoul_allow_web_tools"),
            config.settings.assistant.allow_web_tools,
            true,
            LingoSoulAction::AllowWebTools,
        );
        note(&mut page, tr("lingosoul_allow_web_tools_note"), note_width);
        page.row_switch(
            tr("lingosoul_allow_computer_use"),
            config.settings.assistant.allow_computer_use,
            true,
            LingoSoulAction::AllowComputerUse,
        );
        note(
            &mut page,
            tr("lingosoul_allow_computer_use_note"),
            note_width,
        );
        page.row_switch(
            tr("lingosoul_allow_computer_screenshots"),
            config.settings.assistant.allow_computer_screenshots,
            true,
            LingoSoulAction::AllowComputerScreenshots,
        );
        note(
            &mut page,
            tr("lingosoul_allow_computer_screenshots_note"),
            note_width,
        );
        page.row_switch(
            tr("lingosoul_allow_computer_animations"),
            config.settings.assistant.allow_computer_animations,
            true,
            LingoSoulAction::AllowComputerAnimations,
        );
        note(
            &mut page,
            tr("lingosoul_allow_computer_animations_note"),
            note_width,
        );
        let remembered = crate::core::cua_permissions::remembered_count();
        if remembered > 0 {
            note(
                &mut page,
                tr_args(
                    "lingosoul_computer_permissions_count",
                    &[&remembered.to_string()],
                ),
                note_width,
            );
        }
        page.row_button(
            tr("lingosoul_clear_computer_permissions"),
            tr("lingosoul_clear_computer_permissions_button"),
            remembered > 0,
            LingoSoulAction::ClearComputerUsePermissions,
        );
        note(&mut page, tr("lingosoul_tools_note"), note_width);
        page.group_end();

        page.section(tr("lingosoul_local_agent_title"));
        page.group_start();
        let agent = &config.settings.local_agent;
        page.row_switch(
            tr("lingosoul_local_agent_enabled"),
            agent.enabled,
            true,
            LingoSoulAction::Agent,
        );
        if agent.enabled {
            for (index, workspace) in agent.workspaces.iter().enumerate() {
                let label = tr_args("lingosoul_workspace_indexed", &[&(index + 1).to_string()]);
                page.row_button(
                    format!("{label}  {}", workspace.display()),
                    tr("folder_clear"),
                    true,
                    LingoSoulAction::RemoveWorkspace(index),
                );
            }
            page.row_button(
                tr("lingosoul_add_workspace"),
                tr("folder_select"),
                true,
                LingoSoulAction::AddWorkspace,
            );
            for (label, allowed, permission) in [
                (
                    "lingosoul_permission_read",
                    agent.allow_read,
                    Permission::Read,
                ),
                (
                    "lingosoul_permission_write",
                    agent.allow_write,
                    Permission::Write,
                ),
                (
                    "lingosoul_permission_execute",
                    agent.allow_execute,
                    Permission::Execute,
                ),
            ] {
                page.row_switch(
                    tr(label),
                    allowed,
                    true,
                    LingoSoulAction::Permission(permission),
                );
            }
            note(&mut page, tr("lingosoul_agent_scope_note"), note_width);
            if agent.allow_execute {
                note(&mut page, tr("lingosoul_execute_note"), note_width);
            }
            for (index, directory) in agent.read_directories.iter().enumerate() {
                page.row_folder(
                    tr("lingosoul_read_directory"),
                    tr("folder_select"),
                    Some(tr("folder_clear")),
                    Some(directory.display().to_string()),
                    true,
                    LingoSoulAction::ReadDirectory(index),
                );
            }
            page.row_button(
                tr("lingosoul_add_read_directory"),
                tr("folder_select"),
                true,
                LingoSoulAction::AddReadDirectory,
            );
        }
        page.group_end();

        page.section(tr("lingosoul_memory_title"));
        page.group_start();
        let memory_enabled = config.settings.assistant.memory_enabled;
        page.row_switch(
            tr("lingosoul_memory_enabled"),
            memory_enabled,
            true,
            LingoSoulAction::MemoryEnabled,
        );
        note(&mut page, tr("lingosoul_memory_enabled_note"), note_width);
        page.row_switch(
            tr("lingosoul_memory_auto_extract"),
            config.settings.assistant.memory_auto_extract,
            memory_enabled,
            LingoSoulAction::MemoryAutoExtract,
        );
        note(
            &mut page,
            tr("lingosoul_memory_auto_extract_note"),
            note_width,
        );
        page.row_switch(
            tr("lingosoul_memory_scan_computer"),
            config.settings.assistant.memory_scan_computer,
            memory_enabled,
            LingoSoulAction::MemoryScanComputer,
        );
        note(
            &mut page,
            tr("lingosoul_memory_scan_computer_note"),
            note_width,
        );
        let memory_count = winisland_lingosoul::memory_count(&paths());
        note(
            &mut page,
            tr_args("lingosoul_memory_count", &[&memory_count.to_string()]),
            note_width,
        );
        page.row_button(
            tr("lingosoul_memory_clear"),
            tr("lingosoul_memory_clear_button"),
            memory_count > 0,
            LingoSoulAction::ClearMemory,
        );
        note(&mut page, tr("lingosoul_memory_privacy_note"), note_width);
        page.group_end();

        page.section(tr("lingosoul_history_title"));
        page.group_start();
        page.row_button(
            tr("lingosoul_history_folder"),
            tr("lingosoul_history_open"),
            true,
            LingoSoulAction::OpenHistory,
        );
        page.setting(
            &self.config,
            AppConfigField::LingosoulHistoryRetention,
            true,
        );
        page.row_button(
            tr("lingosoul_history_clear"),
            tr("lingosoul_chat_clear"),
            true,
            LingoSoulAction::Clear,
        );
        page.group_end();
        page
    }

    pub(crate) fn build_lingosoul_items(&self) -> Vec<SettingsItem> {
        self.build_lingosoul_page().into_items()
    }

    pub(crate) fn handle_lingosoul_click(&mut self, input: PageInput) {
        let page = self.build_lingosoul_page();
        let result = input.hit_test(&page);
        if self.handle_setting_click(&page, &result, input) {
            return;
        }
        let Some(action) = page.action(&result).copied() else {
            return;
        };
        match (action, &result) {
            (LingoSoulAction::OpenChat, ClickResult::RowButton(_)) => {
                self.plugin_request = Some(PluginSettingsRequest::OpenLingoSoulChat)
            }
            (LingoSoulAction::OpenHistory, ClickResult::RowButton(_)) => {
                let history = history_path();
                let directory = history
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                let result = std::fs::create_dir_all(directory)
                    .map_err(|error| error.to_string())
                    .and_then(|()| {
                        crate::platform::shell()
                            .reveal_path(directory)
                            .map_err(|error| error.to_string())
                    });
                self.lingosoul_error = result.err();
                self.mark_items_dirty();
                self.request_redraw();
            }
            (LingoSoulAction::Clear, ClickResult::RowButton(_)) => {
                self.plugin_request = Some(PluginSettingsRequest::ClearLingoSoulHistory)
            }
            (LingoSoulAction::Text(field), ClickResult::TextField(index)) => {
                self.lingosoul_field = Some(field);
                let rect = input.text_field_rect(&page, *index, self.scroll_y);
                self.begin_text_input(rect, field.value(&LingoSoulConfig::load()), commit_text);
            }
            (LingoSoulAction::DefaultMode, ClickResult::SourceButton(index)) => {
                let config = LingoSoulConfig::load();
                let rect = input.popup_button_rect(&page, *index, self.scroll_y);
                let (width, height) = self.logical_window_size();
                self.show_popup(PopupState::new(
                    select_default_mode,
                    rect,
                    vec![tr("lingosoul_mode_chat"), tr("lingosoul_mode_work")],
                    vec!["chat".into(), "work".into()],
                    usize::from(config.settings.assistant.default_mode == AssistantMode::Work),
                    width,
                    height,
                ));
            }
            (LingoSoulAction::Format, ClickResult::SourceButton(index)) => {
                let config = LingoSoulConfig::load();
                let rect = input.popup_button_rect(&page, *index, self.scroll_y);
                let (width, height) = self.logical_window_size();
                self.show_popup(PopupState::new(
                    select_format,
                    rect,
                    vec![
                        tr("lingosoul_format_openai"),
                        tr("lingosoul_format_anthropic"),
                    ],
                    vec!["openai".into(), "anthropic".into()],
                    usize::from(config.settings.llm.format == ApiFormat::Anthropic),
                    width,
                    height,
                ));
            }
            (LingoSoulAction::Agent, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.local_agent.enabled = !config.settings.local_agent.enabled;
                save_config(self, &config);
            }
            (LingoSoulAction::Permission(permission), ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                let enabled = match permission {
                    Permission::Read => &mut config.settings.local_agent.allow_read,
                    Permission::Write => &mut config.settings.local_agent.allow_write,
                    Permission::Execute => &mut config.settings.local_agent.allow_execute,
                };
                *enabled = !*enabled;
                save_config(self, &config);
            }
            (
                LingoSoulAction::AddWorkspace
                | LingoSoulAction::ReadDirectory(_)
                | LingoSoulAction::AddReadDirectory,
                ClickResult::FolderSelect(_) | ClickResult::RowButton(_),
            ) => {
                let Some(directory) = rfd::FileDialog::new().pick_folder() else {
                    return;
                };
                let mut config = LingoSoulConfig::load();
                match action {
                    LingoSoulAction::AddWorkspace => {
                        if !config.settings.local_agent.workspaces.contains(&directory) {
                            config.settings.local_agent.workspaces.push(directory);
                        }
                    }
                    LingoSoulAction::ReadDirectory(index) => {
                        if let Some(current) =
                            config.settings.local_agent.read_directories.get_mut(index)
                        {
                            *current = directory;
                        }
                    }
                    LingoSoulAction::AddReadDirectory => {
                        if !config
                            .settings
                            .local_agent
                            .read_directories
                            .contains(&directory)
                        {
                            config.settings.local_agent.read_directories.push(directory);
                        }
                    }
                    _ => return,
                }
                save_config(self, &config);
            }
            (LingoSoulAction::ReadDirectory(_), ClickResult::FolderClear(_)) => {
                let mut config = LingoSoulConfig::load();
                match action {
                    LingoSoulAction::ReadDirectory(index)
                        if index < config.settings.local_agent.read_directories.len() =>
                    {
                        config.settings.local_agent.read_directories.remove(index);
                    }
                    _ => return,
                }
                save_config(self, &config);
            }
            (LingoSoulAction::RemoveWorkspace(index), ClickResult::RowButton(_)) => {
                let mut config = LingoSoulConfig::load();
                if index < config.settings.local_agent.workspaces.len() {
                    config.settings.local_agent.workspaces.remove(index);
                    save_config(self, &config);
                }
            }
            (LingoSoulAction::EditPrompt, ClickResult::RowButton(_)) => {
                let result = winisland_lingosoul::initialize_prompts(&paths()).and_then(|()| {
                    crate::platform::shell()
                        .reveal_path(&LingoSoulConfig::load().prompt_path())
                        .map_err(|error| error.to_string())
                });
                self.lingosoul_error = result.err();
                self.mark_items_dirty();
                self.request_redraw();
            }
            (LingoSoulAction::WakeSensitivity, result) if result.step_direction().is_some() => {
                let mut config = LingoSoulConfig::load();
                let delta = if matches!(result, ClickResult::StepperInc(_)) {
                    5_i16
                } else {
                    -5_i16
                };
                let value = i16::from(config.settings.assistant.wake_sensitivity) + delta;
                config.settings.assistant.wake_sensitivity = value.clamp(0, 100) as u8;
                save_config(self, &config);
            }
            (LingoSoulAction::VoiceprintThreshold, result) if result.step_direction().is_some() => {
                let mut config = LingoSoulConfig::load();
                let delta = if matches!(result, ClickResult::StepperInc(_)) {
                    0.05
                } else {
                    -0.05
                };
                let value = (config.settings.voiceprint.threshold + delta).clamp(0.20, 0.95);
                config.settings.voiceprint.threshold = (value * 100.0).round() / 100.0;
                save_config(self, &config);
            }
            (LingoSoulAction::VoiceprintEnabled, ClickResult::Switch(_)) => {
                if !assistant_status().voiceprint.enrolled {
                    return;
                }
                let mut config = LingoSoulConfig::load();
                config.settings.voiceprint.enabled = !config.settings.voiceprint.enabled;
                save_config(self, &config);
            }
            (LingoSoulAction::EnrollVoiceprint, ClickResult::RowButton(_)) => {
                self.plugin_request = Some(PluginSettingsRequest::EnrollVoiceprint);
            }
            (LingoSoulAction::CancelVoiceprint, ClickResult::RowButton(_)) => {
                self.plugin_request = Some(PluginSettingsRequest::CancelVoiceprint);
            }
            (LingoSoulAction::DeleteVoiceprint, ClickResult::RowButton(_)) => {
                let path = paths().voiceprint();
                let result = match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error.to_string()),
                };
                match result {
                    Ok(()) => {
                        let mut config = LingoSoulConfig::load();
                        config.settings.voiceprint.enabled = false;
                        save_config(self, &config);
                    }
                    Err(error) => {
                        self.lingosoul_error = Some(error);
                        self.mark_items_dirty();
                        self.request_redraw();
                    }
                }
            }
            (LingoSoulAction::AllowMediaTools, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_media_tools =
                    !config.settings.assistant.allow_media_tools;
                save_config(self, &config);
            }
            (LingoSoulAction::AllowClipboardTools, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_clipboard_tools =
                    !config.settings.assistant.allow_clipboard_tools;
                save_config(self, &config);
            }
            (LingoSoulAction::AllowWebTools, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_web_tools =
                    !config.settings.assistant.allow_web_tools;
                save_config(self, &config);
            }
            (LingoSoulAction::AllowComputerUse, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_computer_use =
                    !config.settings.assistant.allow_computer_use;
                save_config(self, &config);
            }
            (LingoSoulAction::AllowComputerScreenshots, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_computer_screenshots =
                    !config.settings.assistant.allow_computer_screenshots;
                save_config(self, &config);
            }
            (LingoSoulAction::AllowComputerAnimations, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.allow_computer_animations =
                    !config.settings.assistant.allow_computer_animations;
                save_config(self, &config);
            }
            (LingoSoulAction::KeepRunningTasks, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.preserve_running_tasks =
                    !config.settings.assistant.preserve_running_tasks;
                save_config(self, &config);
            }
            (LingoSoulAction::ClearComputerUsePermissions, ClickResult::RowButton(_)) => {
                match crate::core::cua_permissions::clear() {
                    Ok(()) => self.lingosoul_error = None,
                    Err(error) => self.lingosoul_error = Some(error),
                }
                self.mark_items_dirty();
                self.request_redraw();
            }
            (LingoSoulAction::MemoryEnabled, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.memory_enabled =
                    !config.settings.assistant.memory_enabled;
                save_config(self, &config);
            }
            (LingoSoulAction::MemoryScanComputer, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.memory_scan_computer =
                    !config.settings.assistant.memory_scan_computer;
                save_config(self, &config);
            }
            (LingoSoulAction::MemoryAutoExtract, ClickResult::Switch(_)) => {
                let mut config = LingoSoulConfig::load();
                config.settings.assistant.memory_auto_extract =
                    !config.settings.assistant.memory_auto_extract;
                save_config(self, &config);
            }
            (LingoSoulAction::ClearMemory, ClickResult::RowButton(_)) => {
                match winisland_lingosoul::clear_memory(&paths()) {
                    Ok(()) => {
                        self.lingosoul_error = None;
                        self.plugin_request = Some(PluginSettingsRequest::ReloadLingoSoul);
                    }
                    Err(error) => self.lingosoul_error = Some(error),
                }
                self.mark_items_dirty();
                self.request_redraw();
            }
            _ => {}
        }
    }
}
