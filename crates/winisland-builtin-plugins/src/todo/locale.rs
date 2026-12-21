// Modified by MOSS-dev-code, 2026-12;
pub(crate) struct Text {
    pub(crate) title: &'static str,
    pub(crate) new_task: &'static str,
    pub(crate) empty: &'static str,
    pub(crate) empty_hint: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) new_title: &'static str,
    pub(crate) edit_title: &'static str,
    pub(crate) title_placeholder: &'static str,
    pub(crate) reminder_placeholder: &'static str,
    pub(crate) reminder_hint: &'static str,
    pub(crate) quick_10m: &'static str,
    pub(crate) quick_1h: &'static str,
    pub(crate) quick_tomorrow: &'static str,
    pub(crate) quick_clear: &'static str,
    pub(crate) save: &'static str,
    pub(crate) cancel: &'static str,
    pub(crate) delete: &'static str,
    pub(crate) empty_title: &'static str,
    pub(crate) bad_time: &'static str,
    pub(crate) today: &'static str,
    pub(crate) tomorrow: &'static str,
    pub(crate) reminder_title: &'static str,
    pub(crate) reminder_body: &'static str,
    pub(crate) reminder_more: &'static str,
    pub(crate) settings_reminders: &'static str,
    pub(crate) settings_reminders_note: &'static str,
    pub(crate) settings_default_reminder: &'static str,
    pub(crate) settings_default_reminder_note: &'static str,
    pub(crate) settings_open: &'static str,
    pub(crate) settings_open_button: &'static str,
    pub(crate) settings_clear: &'static str,
    pub(crate) settings_clear_button: &'static str,
    pub(crate) settings_summary: &'static str,
}

const EN: Text = Text {
    title: "To-do",
    new_task: "New",
    empty: "No to-dos yet",
    empty_hint: "Press New, or ask the assistant to add one",
    summary: "{} open  ·  {} done",
    new_title: "New to-do",
    edit_title: "Edit to-do",
    title_placeholder: "What needs doing?",
    reminder_placeholder: "Reminder, e.g. tomorrow 09:00",
    reminder_hint: "Empty = none · 15m · 1h · tomorrow 09:00 · 2026-12-18 18:00",
    quick_10m: "+10m",
    quick_1h: "+1h",
    quick_tomorrow: "Tomorrow 9am",
    quick_clear: "No reminder",
    save: "Save",
    cancel: "Cancel",
    delete: "Delete",
    empty_title: "Enter what you need to do",
    bad_time: "Use 15m, 1h, tomorrow 09:00 or 2026-12-18 18:00",
    today: "Today",
    tomorrow: "Tomorrow",
    reminder_title: "To-do reminder",
    reminder_body: "{}",
    reminder_more: "{} (and {} more)",
    settings_reminders: "Remind me when due",
    settings_reminders_note: "When off, reminders stay saved but do not alert.",
    settings_default_reminder: "Default reminder (minutes, 0 = off)",
    settings_default_reminder_note: "Used when a new task has no reminder time.",
    settings_open: "Show the to-do page on the island",
    settings_open_button: "Open",
    settings_clear: "Delete completed tasks",
    settings_clear_button: "Clear",
    settings_summary: "{} open, {} done",
};

const ZH: Text = Text {
    title: "待办",
    new_task: "新建",
    empty: "还没有待办",
    empty_hint: "点“新建”，或者直接让 AI 助手帮你添加",
    summary: "{} 项待办  ·  {} 项已完成",
    new_title: "新建待办",
    edit_title: "编辑待办",
    title_placeholder: "要做什么？",
    reminder_placeholder: "提醒时间，例如 明天 09:00",
    reminder_hint: "留空不提醒；可填 15m、1h、明天 09:00 或 2026-12-18 18:00",
    quick_10m: "+10分钟",
    quick_1h: "+1小时",
    quick_tomorrow: "明天9:00",
    quick_clear: "不提醒",
    save: "保存",
    cancel: "取消",
    delete: "删除",
    empty_title: "请填写待办内容",
    bad_time: "时间格式不对，可填 15m、1h、明天 09:00 或 2026-12-18 18:00",
    today: "今天",
    tomorrow: "明天",
    reminder_title: "待办提醒",
    reminder_body: "{}",
    reminder_more: "{}（另有 {} 项）",
    settings_reminders: "到点提醒我",
    settings_reminders_note: "关闭后仍会保存任务和提醒时间，但不会弹出提醒。",
    settings_default_reminder: "新任务默认提醒（分钟，0 为关闭）",
    settings_default_reminder_note: "仅用于没有填写提醒时间的任务。",
    settings_open: "在灵动岛上打开待办页面",
    settings_open_button: "打开",
    settings_clear: "清除已完成任务",
    settings_clear_button: "清除",
    settings_summary: "{} 项待办，{} 项已完成",
};

pub(crate) fn text(language: &str) -> &'static Text {
    if language.to_ascii_lowercase().starts_with("zh") {
        &ZH
    } else {
        &EN
    }
}

pub(crate) fn fill(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

pub(crate) fn fill2(template: &str, first: &str, second: &str) -> String {
    template.replacen("{}", first, 1).replacen("{}", second, 1)
}

const ICON: &str = include_str!("../../../../resources/in_app/icons/todo-check.fill.svg");

pub(crate) fn icon_path() -> &'static str {
    let Some(start) = ICON.find("d=\"").map(|index| index + 3) else {
        return "";
    };
    let Some(length) = ICON[start..].find('"') else {
        return "";
    };
    &ICON[start..start + length]
}
