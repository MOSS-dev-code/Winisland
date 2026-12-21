// Modified by MOSS-dev-code, 2026-12;
pub(crate) struct Text {
    pub(crate) title: &'static str,
    pub(crate) reminder_title: &'static str,
    pub(crate) settings_summary: &'static str,
    pub(crate) settings_enabled: &'static str,
    pub(crate) settings_interval: &'static str,
    pub(crate) settings_start: &'static str,
    pub(crate) settings_end: &'static str,
    pub(crate) settings_interval_note: &'static str,
    pub(crate) settings_window_note: &'static str,
    pub(crate) settings_reset: &'static str,
    pub(crate) settings_reset_button: &'static str,
}

const EN: Text = Text {
    title: "Water reminder",
    reminder_title: "Time to drink some water",
    settings_summary: "Every {} minutes, from {:02}:00 to {:02}:00",
    settings_enabled: "Enable water reminders",
    settings_interval: "Reminder interval (minutes)",
    settings_start: "Active hours start (0–23)",
    settings_end: "Active hours end (0–24)",
    settings_interval_note: "Drink water at this interval during the active hours.",
    settings_window_note: "Times outside the window pause the timer. Equal start and end means all day.",
    settings_reset: "Current interval timer",
    settings_reset_button: "Restart",
};

const ZH_CN: Text = Text {
    title: "喝水提醒",
    reminder_title: "该喝水了",
    settings_summary: "每 {} 分钟提醒一次，时段 {:02}:00–{:02}:00",
    settings_enabled: "开启喝水提醒",
    settings_interval: "提醒间隔（分钟）",
    settings_start: "提醒时段开始（时，0–23）",
    settings_end: "提醒时段结束（时，0–24）",
    settings_interval_note: "在提醒时段内，每隔这段时间提醒你喝水。",
    settings_window_note: "时段之外会暂停计时；开始和结束相同表示全天提醒。",
    settings_reset: "本次计时",
    settings_reset_button: "重新计时",
};

pub(crate) fn text(language: &str) -> &'static Text {
    if language == "zh_cn" { &ZH_CN } else { &EN }
}

pub(crate) fn fill_summary(template: &str, interval: &str, start: &str, end: &str) -> String {
    template
        .replacen("{}", interval, 1)
        .replacen("{:02}", start, 1)
        .replacen("{:02}", end, 1)
}

const ICON: &str = include_str!("../../../../resources/in_app/icons/water.fill.svg");

pub(crate) fn icon_path() -> &'static str {
    let Some(start) = ICON.find("d=\"").map(|index| index + 3) else {
        return "";
    };
    let Some(length) = ICON[start..].find('"') else {
        return "";
    };
    &ICON[start..start + length]
}
